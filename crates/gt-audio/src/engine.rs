use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use gt_core::{
    AudioTelemetry, AutoMixMode, BitPerfectStatus, PlaybackSnapshot, PlaybackStatus,
    ResolvedStream, SignalPathInfo, SoundLabState, TrackAnalysis, TrackOverride,
};
use gt_dsp::{AutoMixBlender, DspChain, SilenceSkipper, TimePitchProcessor, analyze_pcm_stereo};
use gt_output::{AudioOutput, SharedOutputControls, open_output_with_mode};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;
use tokio::runtime::Handle;
use tracing::{error, info, warn};

use crate::analyzer::SpectrumAnalyzer;
use crate::resampler::StereoCubicResampler;
use crate::stream_source::ChunkedHttpSource;

/// Commands sent from the application runtime to the dedicated `gt-audio` playback thread.
#[derive(Debug)]
pub enum EngineCommand {
    Play {
        stream: ResolvedStream,
        override_data: Option<TrackOverride>,
    },
    /// Pre-probes and buffers the next track so transition at EOF is gapless or AutoMixed.
    PreloadNext(ResolvedStream),
    /// Overrides AutoMix mode & window duration (seconds) for the upcoming track transition
    /// (used by Advanced Playlist Intelligence automatic transitions).
    SetNextTransition(Option<(AutoMixMode, u8)>),
    Pause,
    Resume,
    SeekMs(u64),
    Stop,
    SetVolume(f32),
    SetMuted(bool),
    SelectDevice(Option<String>),
    /// Applies updated real-time Sound Lab DSP, EQ, Speed, Reverb, AutoMix & Bit-Perfect settings.
    UpdateSoundLab(SoundLabState),
    /// Updates per-track overrides (trim, volume offset, speed/reverb) live.
    UpdateTrackOverride(Option<TrackOverride>),
    /// Sets or clears A–B section loop markers (ms) on the active track.
    SetAbLoop {
        start_ms: Option<u64>,
        end_ms: Option<u64>,
    },
    Shutdown,
}

/// Asynchronous notifications pushed from the audio thread back to the backend controller.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    Snapshot(PlaybackSnapshot),
    Telemetry(Box<AudioTelemetry>),
    AnalysisReady {
        video_id: String,
        analysis: TrackAnalysis,
    },
    /// Emitted ~15 seconds before track end so the controller can resolve & preload the next track.
    ApproachingEnd {
        video_id: String,
    },
    /// Emitted when a track finishes naturally (either gaplessly swapped or waiting for next).
    TrackFinished {
        video_id: String,
        played_ms: u64,
        gapless_swapped_to: Option<String>,
    },
    Error(String),
}

/// Handle to the dedicated real-time decoding and audio playback engine.
pub struct AudioEngine {
    cmd_tx: Sender<EngineCommand>,
    controls: Arc<SharedOutputControls>,
}

impl AudioEngine {
    pub fn start(
        http: reqwest::Client,
        rt_handle: Handle,
        initial_volume: f32,
        initial_sound_lab: SoundLabState,
        event_tx: Sender<EngineEvent>,
    ) -> Result<Self> {
        let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>();
        let controls = Arc::new(SharedOutputControls::default());
        controls.set_volume(initial_volume);

        let thread_controls = Arc::clone(&controls);
        std::thread::Builder::new()
            .name("gt-audio-engine".into())
            .spawn(move || {
                run_audio_thread(
                    http,
                    rt_handle,
                    thread_controls,
                    initial_sound_lab,
                    cmd_rx,
                    event_tx,
                );
            })
            .context("failed spawning audio engine thread")?;

        Ok(Self { cmd_tx, controls })
    }

    pub fn send(&self, cmd: EngineCommand) {
        if let EngineCommand::SetVolume(v) = cmd {
            self.controls.set_volume(v);
        } else if let EngineCommand::SetMuted(m) = cmd {
            self.controls.set_muted(m);
        }
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn cmd_sender(&self) -> Sender<EngineCommand> {
        self.cmd_tx.clone()
    }
}

struct ActiveTrack {
    stream: ResolvedStream,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    source_sr: u32,
    duration_ms: u64,
    time_base_num: u32,
    time_base_den: u32,
    resampler: StereoCubicResampler,
    position_ms: u64,
    approaching_notified: bool,
    analysis_pcm: Vec<f32>,
    analysis_dispatched: bool,
    cancelled: Arc<AtomicBool>,
}

impl ActiveTrack {
    fn open_stream(
        http: &reqwest::Client,
        rt: &Handle,
        stream: ResolvedStream,
        output_sr: u32,
        speed: f32,
    ) -> Result<Self> {
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Some(local_path) = &stream.local_file_path {
            let file = std::fs::File::open(local_path)
                .with_context(|| format!("failed opening local audio file {local_path}"))?;
            return Self::open_source(Box::new(file), stream, output_sr, speed, cancelled);
        }
        let src = ChunkedHttpSource::open(
            http.clone(),
            rt.clone(),
            stream.url.clone(),
            stream.content_length,
            Arc::clone(&cancelled),
        )?;
        Self::open_source(Box::new(src), stream, output_sr, speed, cancelled)
    }

    pub(crate) fn open_source(
        source: Box<dyn MediaSource>,
        stream: ResolvedStream,
        output_sr: u32,
        speed: f32,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self> {
        let mss = MediaSourceStream::new(source, Default::default());
        let mut hint = Hint::new();
        hint.with_extension(stream.codec.container_hint());

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions {
                    enable_gapless: true,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            )
            .context("failed probing audio container format")?;

        let format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .context("no supported audio track found in container")?;

        let track_id = track.id;
        let source_sr = track
            .codec_params
            .sample_rate
            .unwrap_or(stream.sample_rate_hz.max(44_100));

        let (tb_num, tb_den) = track
            .codec_params
            .time_base
            .map(|tb| (tb.numer, tb.denom))
            .unwrap_or((1, source_sr));

        let duration_ms = track
            .codec_params
            .n_frames
            .map(|frames| (frames * 1000) / source_sr.max(1) as u64)
            .or(stream.duration_ms)
            .unwrap_or(0);

        let decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .context("failed initializing audio codec decoder")?;

        let mut resampler = StereoCubicResampler::new(source_sr, output_sr);
        resampler.set_speed(speed);

        Ok(Self {
            stream,
            format,
            decoder,
            track_id,
            source_sr,
            duration_ms,
            time_base_num: tb_num,
            time_base_den: tb_den,
            resampler,
            position_ms: 0,
            approaching_notified: false,
            analysis_pcm: Vec::with_capacity(48_000 * 12),
            analysis_dispatched: false,
            cancelled,
        })
    }

    fn seek_to_ms(&mut self, target_ms: u64) {
        let secs = target_ms / 1000;
        let frac = (target_ms % 1000) as f64 / 1000.0;
        let seek_to = SeekTo::Time {
            time: Time::new(secs, frac),
            track_id: Some(self.track_id),
        };
        if self.format.seek(SeekMode::Coarse, seek_to).is_ok() {
            self.decoder.reset();
            self.resampler.reset();
            self.position_ms = target_ms.min(self.duration_ms);
        }
    }

    fn decode_next_resampled(
        &mut self,
        sample_buf: &mut Option<SampleBuffer<f32>>,
        stereo_scratch: &mut Vec<f32>,
        out_samples: &mut Vec<f32>,
    ) -> Result<bool, SymphoniaError> {
        loop {
            let packet = self.format.next_packet()?;
            if packet.track_id() != self.track_id {
                continue;
            }
            let ts_ms = (packet.ts() as u128 * self.time_base_num as u128 * 1000)
                / self.time_base_den.max(1) as u128;
            self.position_ms = ts_ms as u64;

            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = *decoded.spec();
                    let capacity = decoded.capacity() as u64;
                    let sb =
                        sample_buf.get_or_insert_with(|| SampleBuffer::<f32>::new(capacity, spec));
                    if sb.capacity() < decoded.capacity() {
                        *sb = SampleBuffer::<f32>::new(capacity, spec);
                    }
                    sb.copy_interleaved_ref(decoded);
                    let raw = sb.samples();
                    let ch = spec.channels.count().max(1);

                    stereo_scratch.clear();
                    if ch == 2 {
                        stereo_scratch.extend_from_slice(raw);
                    } else if ch == 1 {
                        stereo_scratch.reserve(raw.len() * 2);
                        for &s in raw {
                            stereo_scratch.push(s);
                            stereo_scratch.push(s);
                        }
                    } else {
                        for frame in raw.chunks(ch) {
                            stereo_scratch.push(frame[0]);
                            stereo_scratch.push(*frame.get(1).unwrap_or(&frame[0]));
                        }
                    }

                    self.resampler.process(stereo_scratch, out_samples);
                    return Ok(true);
                }
                Err(SymphoniaError::DecodeError(msg)) => {
                    warn!("skipping corrupt audio frame: {msg}");
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn signal_path(
        &self,
        output: Option<&AudioOutput>,
        dsp_bypassed: bool,
        bit_perfect_intact: bool,
    ) -> SignalPathInfo {
        let source_label = if self.stream.local_file_path.is_some() {
            self.stream.resolver_source.clone()
        } else {
            "YouTube Music".to_string()
        };
        SignalPathInfo {
            source_label,
            codec: self.stream.codec.label().to_string(),
            sample_rate_hz: self.source_sr,
            bit_depth: self.stream.bit_depth,
            bitrate_kbps: Some(self.stream.bitrate_bps / 1000),
            bit_perfect_intact,
            output_sample_rate_hz: output.map(|o| o.sample_rate_hz),
            output_sample_format: output.map(|o| o.sample_format_label.clone()),
            output_channels: output.map(|o| o.channels),
            resampling_active: !self.resampler.is_passthrough(),
            dsp_bypassed,
        }
    }
}

fn effective_sound_state(global: &SoundLabState, ov: Option<&TrackOverride>) -> SoundLabState {
    let mut s = global.clone();
    if let Some(ov) = ov {
        if let Some(spd) = ov.speed {
            s.speed = spd;
        }
        if let Some(rev) = ov.reverb {
            s.reverb_mix = rev;
        }
    }
    s.sanitize();
    s
}

fn uses_wsola_time_pitch(eff: &SoundLabState, bit_perfect_intact: bool) -> bool {
    !bit_perfect_intact
        && ((eff.preserve_pitch && (eff.speed - 1.0).abs() > 0.005)
            || eff.pitch_semitones.abs() > 0.05)
}

fn resampler_speed_for(eff: &SoundLabState, bit_perfect_intact: bool) -> f32 {
    if bit_perfect_intact || uses_wsola_time_pitch(eff, bit_perfect_intact) {
        1.0
    } else {
        eff.speed
    }
}

fn run_audio_thread(
    http: reqwest::Client,
    rt: Handle,
    controls: Arc<SharedOutputControls>,
    mut sound_lab: SoundLabState,
    cmd_rx: Receiver<EngineCommand>,
    event_tx: Sender<EngineEvent>,
) {
    let mut selected_device: Option<String> = None;
    let mut output: Option<AudioOutput> = None;
    let mut active: Option<ActiveTrack> = None;
    let mut preloaded: Option<ActiveTrack> = None;
    let mut active_override: Option<TrackOverride> = None;
    let mut ab_loop: (Option<u64>, Option<u64>) = (None, None);

    let mut dsp = DspChain::new(48_000, sound_lab.clone());
    let mut time_pitch = TimePitchProcessor::new(48_000);
    let mut silence_skipper = SilenceSkipper::new(48_000);
    let mut dsp_scratch: Vec<f32> = Vec::with_capacity(8192);
    let mut automix_blender: Option<AutoMixBlender> = None;
    let mut next_transition_override: Option<(AutoMixMode, u8)> = None;
    let mut automix_incoming_buf: Vec<f32> = Vec::with_capacity(8192);
    let mut automix_incoming_cursor: usize = 0;

    let mut pending_samples: Vec<f32> = Vec::with_capacity(8192);
    let mut pending_cursor: usize = 0;
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut next_sample_buf: Option<SampleBuffer<f32>> = None;
    let mut stereo_scratch: Vec<f32> = Vec::with_capacity(8192);
    let mut next_stereo_scratch: Vec<f32> = Vec::with_capacity(8192);
    let mut analyzer = SpectrumAnalyzer::new();
    let mut last_snapshot = Instant::now();
    let mut last_telemetry = Instant::now();

    loop {
        // Drain all waiting commands without blocking when actively decoding.
        loop {
            let cmd = if active.is_some() && !controls.is_paused() {
                match cmd_rx.try_recv() {
                    Ok(c) => c,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            } else {
                match cmd_rx.recv_timeout(Duration::from_millis(80)) {
                    Ok(c) => c,
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            };

            match cmd {
                EngineCommand::Shutdown => return,

                EngineCommand::SetVolume(v) => {
                    controls.set_volume(v);
                }

                EngineCommand::SetMuted(m) => {
                    controls.set_muted(m);
                    emit_snapshot(
                        &event_tx,
                        active.as_ref(),
                        output.as_ref(),
                        &controls,
                        ab_loop,
                        dsp.is_bypassed(),
                    );
                }

                EngineCommand::SetAbLoop { start_ms, end_ms } => {
                    ab_loop = (start_ms, end_ms);
                    emit_snapshot(
                        &event_tx,
                        active.as_ref(),
                        output.as_ref(),
                        &controls,
                        ab_loop,
                        dsp.is_bypassed(),
                    );
                }

                EngineCommand::UpdateSoundLab(mut next_state) => {
                    next_state.sanitize();
                    let bp_changed = next_state.bit_perfect != sound_lab.bit_perfect;
                    sound_lab = next_state;

                    let eff = effective_sound_state(&sound_lab, active_override.as_ref());
                    dsp.update_state(eff.clone());

                    if bp_changed && output.is_some() {
                        let pref_sr = active.as_ref().map(|t| t.source_sr);
                        if let Ok(new_out) = open_output_with_mode(
                            selected_device.as_deref(),
                            pref_sr,
                            sound_lab.bit_perfect,
                            eff.has_active_dsp(),
                            Arc::clone(&controls),
                        ) {
                            let new_sr = new_out.sample_rate_hz;
                            let intact = new_out.bit_perfect_status.intact;
                            dsp.set_sample_rate(new_sr);
                            dsp.set_bypass(intact);
                            time_pitch.set_sample_rate(new_sr);
                            silence_skipper.set_sample_rate(new_sr);
                            if let Some(track) = active.as_mut() {
                                track.resampler =
                                    StereoCubicResampler::new(track.source_sr, new_sr);
                                track.resampler.set_speed(resampler_speed_for(&eff, intact));
                            }
                            output = Some(new_out);
                        }
                    } else {
                        let intact = output.as_ref().is_some_and(|o| o.bit_perfect_status.intact);
                        dsp.set_bypass(intact);
                        if let Some(track) = active.as_mut() {
                            track.resampler.set_speed(resampler_speed_for(&eff, intact));
                        }
                    }
                    let intact = output.as_ref().is_some_and(|o| o.bit_perfect_status.intact);
                    if uses_wsola_time_pitch(&eff, intact) {
                        time_pitch.set_params(eff.speed, eff.pitch_semitones);
                    } else {
                        time_pitch.set_params(1.0, 0.0);
                        time_pitch.reset();
                    }
                    silence_skipper
                        .configure(!intact && eff.skip_silence, eff.skip_silence_threshold_db);
                    emit_snapshot(
                        &event_tx,
                        active.as_ref(),
                        output.as_ref(),
                        &controls,
                        ab_loop,
                        dsp.is_bypassed(),
                    );
                }

                EngineCommand::UpdateTrackOverride(ov) => {
                    active_override = ov;
                    let eff = effective_sound_state(&sound_lab, active_override.as_ref());
                    dsp.update_state(eff.clone());
                    dsp.set_track_volume_db(
                        active_override
                            .as_ref()
                            .and_then(|o| o.volume_db)
                            .unwrap_or(0.0),
                    );
                    let intact = output.as_ref().is_some_and(|o| o.bit_perfect_status.intact);
                    if let Some(track) = active.as_mut() {
                        track.resampler.set_speed(resampler_speed_for(&eff, intact));
                    }
                    if uses_wsola_time_pitch(&eff, intact) {
                        time_pitch.set_params(eff.speed, eff.pitch_semitones);
                    } else {
                        time_pitch.set_params(1.0, 0.0);
                        time_pitch.reset();
                    }
                }

                EngineCommand::SelectDevice(dev_name) => {
                    selected_device = dev_name;
                    let pref_sr = active.as_ref().map(|t| t.source_sr);
                    let eff = effective_sound_state(&sound_lab, active_override.as_ref());
                    match open_output_with_mode(
                        selected_device.as_deref(),
                        pref_sr,
                        sound_lab.bit_perfect,
                        eff.has_active_dsp(),
                        Arc::clone(&controls),
                    ) {
                        Ok(new_out) => {
                            let new_sr = new_out.sample_rate_hz;
                            let intact = new_out.bit_perfect_status.intact;
                            dsp.set_sample_rate(new_sr);
                            dsp.set_bypass(intact);
                            time_pitch.set_sample_rate(new_sr);
                            silence_skipper.set_sample_rate(new_sr);
                            if let Some(track) = active.as_mut() {
                                track.resampler =
                                    StereoCubicResampler::new(track.source_sr, new_sr);
                                track.resampler.set_speed(resampler_speed_for(&eff, intact));
                            }
                            output = Some(new_out);
                            emit_snapshot(
                                &event_tx,
                                active.as_ref(),
                                output.as_ref(),
                                &controls,
                                ab_loop,
                                dsp.is_bypassed(),
                            );
                        }
                        Err(err) => {
                            warn!("failed switching audio output device: {err}");
                            let _ = event_tx.send(EngineEvent::Error(err.to_string()));
                        }
                    }
                }

                EngineCommand::Play {
                    stream,
                    override_data,
                } => {
                    next_transition_override = None;
                    if let Some(prev) = active.take() {
                        prev.cancelled.store(true, Ordering::Relaxed);
                    }
                    preloaded = None;
                    automix_blender = None;
                    automix_incoming_buf.clear();
                    automix_incoming_cursor = 0;
                    pending_samples.clear();
                    pending_cursor = 0;
                    active_override = override_data;
                    ab_loop = (None, None);
                    time_pitch.reset();
                    silence_skipper.reset();

                    let eff = effective_sound_state(&sound_lab, active_override.as_ref());
                    dsp.update_state(eff.clone());
                    dsp.set_track_volume_db(
                        active_override
                            .as_ref()
                            .and_then(|o| o.volume_db)
                            .unwrap_or(0.0),
                    );
                    dsp.reset_buffers();

                    // Re-open output if missing or if Bit-Perfect wants a sample-rate switch.
                    let need_reopen = output.is_none()
                        || (sound_lab.bit_perfect
                            && output
                                .as_ref()
                                .is_some_and(|o| o.sample_rate_hz != stream.sample_rate_hz));

                    if need_reopen {
                        match open_output_with_mode(
                            selected_device.as_deref(),
                            Some(stream.sample_rate_hz),
                            sound_lab.bit_perfect,
                            eff.has_active_dsp(),
                            Arc::clone(&controls),
                        ) {
                            Ok(o) => {
                                dsp.set_sample_rate(o.sample_rate_hz);
                                dsp.set_bypass(o.bit_perfect_status.intact);
                                time_pitch.set_sample_rate(o.sample_rate_hz);
                                silence_skipper.set_sample_rate(o.sample_rate_hz);
                                output = Some(o);
                            }
                            Err(err) => {
                                error!("cannot open audio output: {err}");
                                let _ = event_tx.send(EngineEvent::Error(err.to_string()));
                                continue;
                            }
                        }
                    }

                    let out_sr = output.as_ref().map(|o| o.sample_rate_hz).unwrap_or(48_000);
                    let intact = output.as_ref().is_some_and(|o| o.bit_perfect_status.intact);
                    dsp.set_bypass(intact);
                    if uses_wsola_time_pitch(&eff, intact) {
                        time_pitch.set_params(eff.speed, eff.pitch_semitones);
                    } else {
                        time_pitch.set_params(1.0, 0.0);
                    }
                    silence_skipper
                        .configure(!intact && eff.skip_silence, eff.skip_silence_threshold_db);

                    controls.set_paused(false);
                    controls.set_loudness_gain(stream.loudness_gain());
                    controls.reset_played_frames();

                    let _ = event_tx.send(EngineEvent::Snapshot(PlaybackSnapshot {
                        status: PlaybackStatus::Buffering,
                        position_ms: 0,
                        duration_ms: stream.duration_ms.unwrap_or(0),
                        buffered_fraction: 0.0,
                        muted: controls.is_muted(),
                        loudness_db: stream.loudness_db,
                        output_device: output.as_ref().map(|o| o.device_name.clone()),
                        resolver_source: Some(stream.resolver_source.clone()),
                        bit_perfect_status: output
                            .as_ref()
                            .map(|o| o.bit_perfect_status.clone())
                            .unwrap_or_default(),
                        signal_path: SignalPathInfo {
                            source_label: "YouTube Music".into(),
                            codec: stream.codec.label().into(),
                            sample_rate_hz: stream.sample_rate_hz,
                            bit_depth: stream.bit_depth,
                            bitrate_kbps: Some(stream.bitrate_bps / 1000),
                            bit_perfect_intact: intact,
                            output_sample_rate_hz: output.as_ref().map(|o| o.sample_rate_hz),
                            output_sample_format: output
                                .as_ref()
                                .map(|o| o.sample_format_label.clone()),
                            output_channels: output.as_ref().map(|o| o.channels),
                            resampling_active: stream.sample_rate_hz != out_sr,
                            dsp_bypassed: dsp.is_bypassed(),
                        },
                        ab_loop_start_ms: None,
                        ab_loop_end_ms: None,
                        last_error: None,
                    }));

                    let speed = resampler_speed_for(&eff, intact);
                    match ActiveTrack::open_stream(&http, &rt, stream, out_sr, speed) {
                        Ok(mut track) => {
                            // If container probing revealed a different true sample rate than the
                            // pre-open metadata (e.g. 44.1/96/192 kHz FLAC or AAC), re-lock the
                            // DAC when Bit-Perfect is enabled so we never resample silently!
                            let mut actual_out_sr = out_sr;
                            let mut actual_intact = intact;
                            if sound_lab.bit_perfect && track.source_sr != out_sr {
                                if let Ok(relocked) = open_output_with_mode(
                                    selected_device.as_deref(),
                                    Some(track.source_sr),
                                    true,
                                    eff.has_active_dsp(),
                                    Arc::clone(&controls),
                                ) {
                                    actual_out_sr = relocked.sample_rate_hz;
                                    actual_intact = relocked.bit_perfect_status.intact
                                        && actual_out_sr == track.source_sr;
                                    controls.set_bit_perfect_unity(actual_intact);
                                    dsp.set_sample_rate(actual_out_sr);
                                    dsp.set_bypass(actual_intact);
                                    time_pitch.set_sample_rate(actual_out_sr);
                                    silence_skipper.set_sample_rate(actual_out_sr);
                                    track.resampler =
                                        StereoCubicResampler::new(track.source_sr, actual_out_sr);
                                    track
                                        .resampler
                                        .set_speed(resampler_speed_for(&eff, actual_intact));
                                    output = Some(relocked);
                                } else {
                                    actual_intact = false;
                                    controls.set_bit_perfect_unity(false);
                                    dsp.set_bypass(false);
                                }
                            } else if actual_intact
                                && (track.source_sr != actual_out_sr
                                    || !track.resampler.is_passthrough())
                            {
                                actual_intact = false;
                                controls.set_bit_perfect_unity(false);
                                dsp.set_bypass(false);
                            }

                            if let Some(trim_start) = active_override
                                .as_ref()
                                .and_then(|o| o.trim_start_ms)
                                .filter(|&ms| ms > 0)
                            {
                                track.seek_to_ms(trim_start);
                            }
                            info!(
                                video_id = %track.stream.video_id,
                                source_sr = track.source_sr,
                                out_sr = actual_out_sr,
                                bit_perfect = actual_intact,
                                "started streaming audio playback"
                            );
                            active = Some(track);
                            emit_snapshot(
                                &event_tx,
                                active.as_ref(),
                                output.as_ref(),
                                &controls,
                                ab_loop,
                                dsp.is_bypassed(),
                            );
                        }
                        Err(err) => {
                            error!("failed opening audio stream: {err:#}");
                            let _ = event_tx
                                .send(EngineEvent::Error(format!("Playback failed: {err:#}")));
                        }
                    }
                }

                EngineCommand::SetNextTransition(ov) => {
                    next_transition_override = ov.map(|(m, s)| (m, s.clamp(4, 30)));
                }

                EngineCommand::PreloadNext(stream) => {
                    let out_sr = output.as_ref().map(|o| o.sample_rate_hz).unwrap_or(48_000);
                    let intact = output.as_ref().is_some_and(|o| o.bit_perfect_status.intact);
                    let speed = if intact { 1.0 } else { sound_lab.speed };
                    if preloaded
                        .as_ref()
                        .is_some_and(|p| p.stream.video_id == stream.video_id)
                    {
                        continue;
                    }
                    match ActiveTrack::open_stream(&http, &rt, stream, out_sr, speed) {
                        Ok(next_track) => {
                            info!(
                                video_id = %next_track.stream.video_id,
                                "preloaded next track for gapless/AutoMix transition"
                            );
                            preloaded = Some(next_track);
                        }
                        Err(err) => {
                            warn!("gapless preload skipped: {err}");
                        }
                    }
                }

                EngineCommand::Pause => {
                    controls.set_paused(true);
                    emit_snapshot(
                        &event_tx,
                        active.as_ref(),
                        output.as_ref(),
                        &controls,
                        ab_loop,
                        dsp.is_bypassed(),
                    );
                }

                EngineCommand::Resume => {
                    controls.set_paused(false);
                    emit_snapshot(
                        &event_tx,
                        active.as_ref(),
                        output.as_ref(),
                        &controls,
                        ab_loop,
                        dsp.is_bypassed(),
                    );
                }

                EngineCommand::Stop => {
                    if let Some(prev) = active.take() {
                        prev.cancelled.store(true, Ordering::Relaxed);
                    }
                    preloaded = None;
                    automix_blender = None;
                    next_transition_override = None;
                    ab_loop = (None, None);
                    pending_samples.clear();
                    pending_cursor = 0;
                    time_pitch.reset();
                    silence_skipper.reset();
                    controls.set_paused(true);
                    emit_snapshot(
                        &event_tx,
                        None,
                        output.as_ref(),
                        &controls,
                        ab_loop,
                        dsp.is_bypassed(),
                    );
                }

                EngineCommand::SeekMs(target_ms) => {
                    if let Some(track) = active.as_mut() {
                        track.seek_to_ms(target_ms);
                        pending_samples.clear();
                        pending_cursor = 0;
                        dsp.reset_buffers();
                        time_pitch.reset();
                        silence_skipper.reset();
                        emit_snapshot(
                            &event_tx,
                            Some(track),
                            output.as_ref(),
                            &controls,
                            ab_loop,
                            dsp.is_bypassed(),
                        );
                    }
                }
            }
        }

        if controls.is_paused() {
            continue;
        }

        let (Some(out), Some(track)) = (output.as_mut(), active.as_mut()) else {
            continue;
        };

        // Drain any leftover processed samples into the wait-free ring buffer.
        while pending_cursor < pending_samples.len() {
            let slots = out.producer.slots();
            if slots < 256 {
                std::thread::sleep(Duration::from_millis(6));
                break;
            }
            let avail = pending_samples.len() - pending_cursor;
            let to_push = avail.min(slots);
            for &s in &pending_samples[pending_cursor..pending_cursor + to_push] {
                let _ = out.producer.push(s);
            }
            pending_cursor += to_push;
        }

        if pending_cursor < pending_samples.len() {
            if last_snapshot.elapsed() >= Duration::from_millis(200) {
                last_snapshot = Instant::now();
                emit_snapshot(
                    &event_tx,
                    active.as_ref(),
                    output.as_ref(),
                    &controls,
                    ab_loop,
                    dsp.is_bypassed(),
                );
            }
            continue;
        }

        pending_samples.clear();
        pending_cursor = 0;

        // Enforce A–B section loop cleanly before trim/EOF handling!
        if let (Some(a_ms), Some(b_ms)) = ab_loop
            && b_ms > a_ms.saturating_add(250)
            && track.position_ms >= b_ms
        {
            track.seek_to_ms(a_ms);
            dsp.reset_buffers();
            time_pitch.reset();
            silence_skipper.reset();
            emit_snapshot(
                &event_tx,
                active.as_ref(),
                output.as_ref(),
                &controls,
                ab_loop,
                dsp.is_bypassed(),
            );
            continue;
        }

        let effective_end_ms = active_override
            .as_ref()
            .and_then(|o| o.trim_end_ms)
            .filter(|&e| e > 0 && (track.duration_ms == 0 || e < track.duration_ms))
            .unwrap_or(track.duration_ms);

        // Enforce per-track Trim End override cleanly.
        let hit_trim_end = effective_end_ms > 0
            && active_override
                .as_ref()
                .and_then(|o| o.trim_end_ms)
                .is_some()
            && track.position_ms >= effective_end_ms;

        if hit_trim_end {
            let finished_vid = track.stream.video_id.clone();
            let played_ms = track.position_ms;
            ab_loop = (None, None);
            let swapped_to =
                swap_to_preloaded(&mut active, &mut preloaded, &mut automix_blender, &controls);
            next_transition_override = None;
            let _ = event_tx.send(EngineEvent::TrackFinished {
                video_id: finished_vid,
                played_ms,
                gapless_swapped_to: swapped_to,
            });
            emit_snapshot(
                &event_tx,
                active.as_ref(),
                output.as_ref(),
                &controls,
                ab_loop,
                dsp.is_bypassed(),
            );
            continue;
        }

        let (eff_automix_mode, eff_automix_secs) =
            next_transition_override.unwrap_or((sound_lab.automix_mode, sound_lab.automix_seconds));
        let preload_window_ms = (eff_automix_secs as u64 * 1000).max(12_000) + 6_000;
        if !track.approaching_notified
            && effective_end_ms > preload_window_ms + 2_000
            && effective_end_ms.saturating_sub(track.position_ms) <= preload_window_ms
        {
            track.approaching_notified = true;
            let _ = event_tx.send(EngineEvent::ApproachingEnd {
                video_id: track.stream.video_id.clone(),
            });
        }

        match track.decode_next_resampled(
            &mut sample_buf,
            &mut stereo_scratch,
            &mut pending_samples,
        ) {
            Ok(_) => {
                // Collect first ~8 seconds of PCM for background BPM & Camelot Key analysis.
                if !track.analysis_dispatched {
                    let target_samples = out.sample_rate_hz as usize * 2 * 8;
                    let remaining = target_samples.saturating_sub(track.analysis_pcm.len());
                    let take = remaining.min(pending_samples.len());
                    track
                        .analysis_pcm
                        .extend_from_slice(&pending_samples[..take]);
                    if track.analysis_pcm.len() >= target_samples {
                        track.analysis_dispatched = true;
                        let pcm = std::mem::take(&mut track.analysis_pcm);
                        let sr = out.sample_rate_hz;
                        let vid = track.stream.video_id.clone();
                        let tx = event_tx.clone();
                        std::thread::spawn(move || {
                            let analysis = analyze_pcm_stereo(&pcm, sr);
                            let _ = tx.send(EngineEvent::AnalysisReady {
                                video_id: vid,
                                analysis,
                            });
                        });
                    }
                }

                // AutoMix DJ Transition blending during the final transition window when preloaded!
                let automix_window_ms = eff_automix_secs as u64 * 1000;
                let in_automix = !out.bit_perfect_status.intact
                    && eff_automix_mode != AutoMixMode::Off
                    && preloaded.is_some()
                    && effective_end_ms > automix_window_ms
                    && effective_end_ms.saturating_sub(track.position_ms) <= automix_window_ms;

                if in_automix && let Some(next_track) = preloaded.as_mut() {
                    let blender = automix_blender.get_or_insert_with(|| {
                        AutoMixBlender::new(eff_automix_mode, out.sample_rate_hz)
                    });
                    let rem_ms = effective_end_ms.saturating_sub(track.position_ms);
                    let progress =
                        1.0 - (rem_ms as f32 / automix_window_ms.max(1) as f32).clamp(0.0, 1.0);

                    while automix_incoming_buf
                        .len()
                        .saturating_sub(automix_incoming_cursor)
                        < pending_samples.len()
                    {
                        if automix_incoming_cursor > 0 {
                            automix_incoming_buf.drain(..automix_incoming_cursor);
                            automix_incoming_cursor = 0;
                        }
                        if next_track
                            .decode_next_resampled(
                                &mut next_sample_buf,
                                &mut next_stereo_scratch,
                                &mut automix_incoming_buf,
                            )
                            .is_err()
                        {
                            break;
                        }
                    }

                    let avail_in = automix_incoming_buf
                        .len()
                        .saturating_sub(automix_incoming_cursor);
                    let blend_samples = pending_samples.len().min(avail_in) & !1;
                    for i in (0..blend_samples).step_by(2) {
                        let (l, r) = blender.blend_frame(
                            pending_samples[i],
                            pending_samples[i + 1],
                            automix_incoming_buf[automix_incoming_cursor + i],
                            automix_incoming_buf[automix_incoming_cursor + i + 1],
                            progress,
                        );
                        pending_samples[i] = l;
                        pending_samples[i + 1] = r;
                    }
                    automix_incoming_cursor += blend_samples;
                }

                // Independent WSOLA Time-Stretch / Pitch-Shift (bypassed automatically if Bit-Perfect intact).
                if !out.bit_perfect_status.intact && time_pitch.is_active() {
                    dsp_scratch.clear();
                    std::mem::swap(&mut dsp_scratch, &mut pending_samples);
                    time_pitch.process(&dsp_scratch, &mut pending_samples);
                }

                // Real-Time Podcast Skip Silence (bypassed automatically if Bit-Perfect intact).
                if !out.bit_perfect_status.intact && sound_lab.skip_silence {
                    dsp_scratch.clear();
                    std::mem::swap(&mut dsp_scratch, &mut pending_samples);
                    silence_skipper.process(&dsp_scratch, &mut pending_samples);
                }

                // Run real-time Studio DSP chain (automatically bypassed bit-for-bit if Bit-Perfect intact).
                dsp.process_interleaved(&mut pending_samples);

                if !pending_samples.is_empty()
                    && last_telemetry.elapsed() >= Duration::from_millis(33)
                {
                    last_telemetry = Instant::now();
                    let tel = analyzer.analyze_stereo(&pending_samples);
                    let _ = event_tx.send(EngineEvent::Telemetry(Box::new(tel)));
                }
            }
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                let finished_vid = track.stream.video_id.clone();
                let played_ms = track.position_ms.max(track.duration_ms);
                ab_loop = (None, None);
                let swapped_to =
                    swap_to_preloaded(&mut active, &mut preloaded, &mut automix_blender, &controls);
                next_transition_override = None;
                let _ = event_tx.send(EngineEvent::TrackFinished {
                    video_id: finished_vid,
                    played_ms,
                    gapless_swapped_to: swapped_to,
                });
                emit_snapshot(
                    &event_tx,
                    active.as_ref(),
                    output.as_ref(),
                    &controls,
                    ab_loop,
                    dsp.is_bypassed(),
                );
            }
            Err(err) => {
                warn!("format reader ended: {err}");
                let finished_vid = track.stream.video_id.clone();
                let played_ms = track.position_ms;
                active = None;
                automix_blender = None;
                ab_loop = (None, None);
                let _ = event_tx.send(EngineEvent::TrackFinished {
                    video_id: finished_vid,
                    played_ms,
                    gapless_swapped_to: None,
                });
                emit_snapshot(
                    &event_tx,
                    None,
                    output.as_ref(),
                    &controls,
                    ab_loop,
                    dsp.is_bypassed(),
                );
            }
        }

        if last_snapshot.elapsed() >= Duration::from_millis(200) {
            last_snapshot = Instant::now();
            emit_snapshot(
                &event_tx,
                active.as_ref(),
                output.as_ref(),
                &controls,
                ab_loop,
                dsp.is_bypassed(),
            );
        }
    }
}

fn swap_to_preloaded(
    active: &mut Option<ActiveTrack>,
    preloaded: &mut Option<ActiveTrack>,
    automix_blender: &mut Option<AutoMixBlender>,
    controls: &SharedOutputControls,
) -> Option<String> {
    *automix_blender = None;
    if let Some(next_track) = preloaded.take() {
        let next_id = next_track.stream.video_id.clone();
        controls.set_loudness_gain(next_track.stream.loudness_gain());
        *active = Some(next_track);
        Some(next_id)
    } else {
        *active = None;
        None
    }
}

fn emit_snapshot(
    event_tx: &Sender<EngineEvent>,
    active: Option<&ActiveTrack>,
    output: Option<&AudioOutput>,
    controls: &SharedOutputControls,
    ab_loop: (Option<u64>, Option<u64>),
    dsp_bypassed: bool,
) {
    let mut bp_status = output
        .map(|o| o.bit_perfect_status.clone())
        .unwrap_or_else(|| BitPerfectStatus {
            requested: false,
            intact: false,
            reason: "Audio output idle".into(),
        });

    let snapshot = match active {
        Some(track) => {
            // Live end-to-end verification: never claim Bit-Perfect intact if the actual probed
            // container rate mismatches the hardware output rate, if resampling is active, or if
            // the hardware endpoint is mono.
            let verified_intact = bp_status.intact
                && output.is_some_and(|o| o.sample_rate_hz == track.source_sr && o.channels >= 2)
                && track.resampler.is_passthrough()
                && dsp_bypassed
                && controls.is_bit_perfect_unity();

            if bp_status.intact && !verified_intact {
                bp_status.intact = false;
                if let Some(out) = output {
                    bp_status.reason = format!(
                        "Not intact — resampling active ({:.1} kHz → {:.1} kHz)",
                        track.source_sr as f32 / 1000.0,
                        out.sample_rate_hz as f32 / 1000.0
                    );
                }
            }

            PlaybackSnapshot {
                status: if controls.is_paused() {
                    PlaybackStatus::Paused
                } else {
                    PlaybackStatus::Playing
                },
                position_ms: track.position_ms,
                duration_ms: track.duration_ms,
                buffered_fraction: 1.0,
                muted: controls.is_muted(),
                loudness_db: track.stream.loudness_db,
                output_device: output.map(|o| o.device_name.clone()),
                resolver_source: Some(track.stream.resolver_source.clone()),
                signal_path: track.signal_path(output, dsp_bypassed, verified_intact),
                bit_perfect_status: bp_status,
                ab_loop_start_ms: ab_loop.0,
                ab_loop_end_ms: ab_loop.1,
                last_error: None,
            }
        }
        None => PlaybackSnapshot {
            status: PlaybackStatus::Idle,
            position_ms: 0,
            duration_ms: 0,
            buffered_fraction: 0.0,
            muted: controls.is_muted(),
            loudness_db: None,
            output_device: output.map(|o| o.device_name.clone()),
            resolver_source: None,
            bit_perfect_status: bp_status,
            signal_path: SignalPathInfo {
                output_sample_rate_hz: output.map(|o| o.sample_rate_hz),
                output_sample_format: output.map(|o| o.sample_format_label.clone()),
                output_channels: output.map(|o| o.channels),
                dsp_bypassed,
                ..SignalPathInfo::default()
            },
            ab_loop_start_ms: None,
            ab_loop_end_ms: None,
            last_error: None,
        },
    };
    let _ = event_tx.send(EngineEvent::Snapshot(snapshot));
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use gt_core::AudioCodec;
    use rtrb::RingBuffer;

    use super::*;

    fn make_synthetic_wav_at_rate(sample_rate: u32, num_frames: u32) -> (Vec<u8>, Vec<i16>) {
        let channels: u16 = 2;
        let bits_per_sample: u16 = 16;
        let data_bytes = num_frames * channels as u32 * (bits_per_sample as u32 / 8);
        let mut buf = Vec::with_capacity(44 + data_bytes as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&channels.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        let byte_rate = sample_rate * channels as u32 * (bits_per_sample as u32 / 8);
        buf.extend_from_slice(&byte_rate.to_le_bytes());
        let block_align = channels * (bits_per_sample / 8);
        buf.extend_from_slice(&block_align.to_le_bytes());
        buf.extend_from_slice(&bits_per_sample.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());
        let mut pcm = Vec::with_capacity((num_frames * 2) as usize);
        for i in 0..num_frames {
            let l = ((2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin()
                * 20_000.0) as i16;
            let r = ((2.0 * std::f32::consts::PI * 660.0 * i as f32 / sample_rate as f32).cos()
                * 18_000.0) as i16;
            pcm.push(l);
            pcm.push(r);
            buf.extend_from_slice(&l.to_le_bytes());
            buf.extend_from_slice(&r.to_le_bytes());
        }
        (buf, pcm)
    }

    fn make_synthetic_stream(sample_rate_hz: u32, len: usize) -> ResolvedStream {
        ResolvedStream {
            video_id: format!("test_wav_{sample_rate_hz}"),
            url: "memory://test.wav".into(),
            mime_type: "audio/wav".into(),
            codec: AudioCodec::Pcm,
            itag: 0,
            bitrate_bps: sample_rate_hz * 32,
            sample_rate_hz,
            bit_depth: Some(16),
            channels: 2,
            content_length: Some(len as u64),
            duration_ms: Some(50),
            local_file_path: None,
            loudness_db: Some(-6.5),
            expires_at_epoch: None,
            playback_tracking_url: None,
            watchtime_tracking_url: None,
            resolver_source: "synthetic".into(),
        }
    }

    #[test]
    fn decodes_and_resamples_synthetic_audio_stream_end_to_end() {
        let (wav, _) = make_synthetic_wav_at_rate(44_100, 2205);
        let stream = make_synthetic_stream(44_100, wav.len());

        let mut track = ActiveTrack::open_source(
            Box::new(Cursor::new(wav)),
            stream,
            48_000,
            1.0,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("probe synthetic wav");

        assert_eq!(track.source_sr, 44_100);
        assert!(!track.resampler.is_passthrough());

        let mut out = Vec::new();
        let mut sb = None;
        let mut scratch = Vec::new();
        while track
            .decode_next_resampled(&mut sb, &mut scratch, &mut out)
            .is_ok()
        {}

        assert!(out.len() > 4500 && out.len() < 5100);
    }

    #[test]
    fn proves_bit_perfect_exact_preservation_across_sample_rates_and_dsp_bypass() {
        // Test every audiophile sample rate from Red Book 44.1 kHz up to Hi-Res 192 kHz.
        for &sr in &[44_100u32, 48_000, 88_200, 96_000, 192_000] {
            let (wav, expected_i16) = make_synthetic_wav_at_rate(sr, 512);
            let stream = make_synthetic_stream(sr, wav.len());

            let mut track = ActiveTrack::open_source(
                Box::new(Cursor::new(wav)),
                stream,
                sr,
                1.0,
                Arc::new(AtomicBool::new(false)),
            )
            .expect("probe wav");
            assert_eq!(track.source_sr, sr);
            assert!(
                track.resampler.is_passthrough(),
                "expected 1:1 passthrough resampler at {sr} Hz"
            );

            // Configure aggressive Sound Lab DSP (EQ +12 dB, bass boost, reverb, crossfeed, vocal remover)
            // alongside Bit-Perfect bypass and verify zero bit modification!
            let mut sl = SoundLabState {
                bit_perfect: true,
                eq_enabled: true,
                bass_boost_db: 9.0,
                reverb_mix: 0.5,
                crossfeed: 0.8,
                vocal_remover: 0.9,
                ..Default::default()
            };
            sl.graphic_10_gains = [12.0; 10];
            let mut dsp = DspChain::new(sr, sl);
            dsp.set_bypass(true);
            assert!(dsp.is_bypassed());

            let mut decoded_f32 = Vec::new();
            let mut sb = None;
            let mut scratch = Vec::new();
            while track
                .decode_next_resampled(&mut sb, &mut scratch, &mut decoded_f32)
                .is_ok()
            {}
            assert_eq!(decoded_f32.len(), expected_i16.len());

            let pre_dsp_bits: Vec<u32> = decoded_f32.iter().map(|s| s.to_bits()).collect();
            dsp.process_interleaved(&mut decoded_f32);
            let post_dsp_bits: Vec<u32> = decoded_f32.iter().map(|s| s.to_bits()).collect();
            assert_eq!(
                pre_dsp_bits, post_dsp_bits,
                "DSP chain mutated samples while Bit-Perfect bypassed at {sr} Hz"
            );

            // Push through lock-free ring buffer and render through real output callback with
            // low volume (25%), heavy loudness attenuation (0.4), and mute active — Bit-Perfect
            // unity-gain must preserve every single IEEE-754 bit and exact i16 codepoint!
            let controls = SharedOutputControls::default();
            controls.set_volume(0.25);
            controls.set_loudness_gain(0.4);
            controls.set_muted(true);
            controls.set_bit_perfect_unity(true);

            let (mut prod_f32, mut cons_f32) = RingBuffer::<f32>::new(decoded_f32.len() + 64);
            let (mut prod_i16, mut cons_i16) = RingBuffer::<f32>::new(decoded_f32.len() + 64);
            for &s in &decoded_f32 {
                prod_f32.push(s).unwrap();
                prod_i16.push(s).unwrap();
            }

            let mut out_f32 = vec![0.0_f32; decoded_f32.len()];
            let mut g1 = 0.1;
            gt_output::render_output_buffer(&mut out_f32, 2, &mut cons_f32, &controls, &mut g1);
            let out_bits: Vec<u32> = out_f32.iter().map(|s| s.to_bits()).collect();
            assert_eq!(
                out_bits, pre_dsp_bits,
                "F32 output callback mutated bits at {sr} Hz"
            );

            let mut out_i16 = vec![0i16; expected_i16.len()];
            let mut g2 = 0.1;
            gt_output::render_output_buffer(&mut out_i16, 2, &mut cons_i16, &controls, &mut g2);
            assert_eq!(
                out_i16, expected_i16,
                "I16 output callback did not reproduce exact PCM samples at {sr} Hz"
            );
        }
    }

    #[test]
    fn proves_non_bit_perfect_engages_dsp_and_resampling_and_reports_signal_path() {
        let (wav, _) = make_synthetic_wav_at_rate(44_100, 1024);
        let stream = make_synthetic_stream(44_100, wav.len());

        let mut track = ActiveTrack::open_source(
            Box::new(Cursor::new(wav)),
            stream,
            48_000,
            1.0,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("probe wav");

        let mut sl = SoundLabState {
            bit_perfect: false,
            eq_enabled: true,
            bass_boost_db: 6.0,
            ..Default::default()
        };
        sl.graphic_10_gains = [6.0; 10];
        let mut dsp = DspChain::new(48_000, sl);
        assert!(!dsp.is_bypassed());

        let sp = track.signal_path(None, dsp.is_bypassed(), false);
        assert!(sp.resampling_active);
        assert!(!sp.dsp_bypassed);
        assert!(!sp.bit_perfect_intact);

        let mut decoded = Vec::new();
        let mut sb = None;
        let mut scratch = Vec::new();
        while track
            .decode_next_resampled(&mut sb, &mut scratch, &mut decoded)
            .is_ok()
        {}

        let before = decoded.clone();
        dsp.process_interleaved(&mut decoded);
        assert_ne!(
            before, decoded,
            "DSP chain should actively process audio when Bit-Perfect is off"
        );
    }
}
