use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, FromSample, SampleFormat, SampleRate, SizedSample, Stream, StreamConfig,
    SupportedStreamConfigRange,
};
use gt_core::BitPerfectStatus;
use rtrb::{Consumer, Producer, RingBuffer};
use thiserror::Error;
use tracing::{error, info, warn};

/// ~0.5 seconds of stereo float audio at 96 kHz (well-buffered against scheduler jitter).
const RING_BUFFER_SAMPLES: usize = 96_000;

#[derive(Debug, Error)]
pub enum OutputError {
    #[error("no audio output device available on this system")]
    NoDevice,

    #[error("audio device '{0}' was not found")]
    DeviceNotFound(String),

    #[error("could not read supported output stream config: {0}")]
    Config(String),

    #[error("failed building audio output stream: {0}")]
    BuildStream(String),

    #[error("failed starting audio output stream: {0}")]
    PlayStream(String),
}

/// Lock-free atomic audio parameters shared with the real-time audio callback thread.
#[derive(Debug)]
pub struct SharedOutputControls {
    volume_bits: AtomicU32,
    loudness_gain_bits: AtomicU32,
    muted: AtomicBool,
    paused: AtomicBool,
    /// When true, samples are handed through at exact unity gain (`1.0`) with zero volume scaling.
    bit_perfect_unity: AtomicBool,
    played_frames: AtomicU64,
}

impl Default for SharedOutputControls {
    fn default() -> Self {
        Self {
            volume_bits: AtomicU32::new(0.85_f32.to_bits()),
            loudness_gain_bits: AtomicU32::new(1.0_f32.to_bits()),
            muted: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            bit_perfect_unity: AtomicBool::new(false),
            played_frames: AtomicU64::new(0),
        }
    }
}

impl SharedOutputControls {
    pub fn set_volume(&self, v: f32) {
        self.volume_bits
            .store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    pub fn set_loudness_gain(&self, gain: f32) {
        self.loudness_gain_bits
            .store(gain.clamp(0.05, 2.0).to_bits(), Ordering::Relaxed);
    }

    pub fn loudness_gain(&self) -> f32 {
        f32::from_bits(self.loudness_gain_bits.load(Ordering::Relaxed))
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn set_bit_perfect_unity(&self, unity: bool) {
        self.bit_perfect_unity.store(unity, Ordering::Relaxed);
    }

    pub fn is_bit_perfect_unity(&self) -> bool {
        self.bit_perfect_unity.load(Ordering::Relaxed)
    }

    pub fn reset_played_frames(&self) {
        self.played_frames.store(0, Ordering::Relaxed);
    }

    pub fn played_frames(&self) -> u64 {
        self.played_frames.load(Ordering::Relaxed)
    }
}

/// Active cross-platform `cpal` output stream paired with a wait-free SPSC sample ring buffer.
pub struct AudioOutput {
    _stream: Stream,
    pub device_name: String,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub bit_perfect_status: BitPerfectStatus,
    pub producer: Producer<f32>,
    pub controls: Arc<SharedOutputControls>,
}

/// Enumerates all available OS audio output device names.
pub fn list_output_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for dev in devices {
        if let Ok(name) = dev.name()
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    names
}

/// Opens a live audio output stream, attempting native sample-rate matching and unity-gain
/// bypass when `bit_perfect_requested` is true.
pub fn open_output(
    device_name: Option<&str>,
    controls: Arc<SharedOutputControls>,
) -> Result<AudioOutput, OutputError> {
    open_output_with_mode(device_name, None, false, false, controls)
}

/// Cross-platform audio output opener supporting per-track native sample-rate locking,
/// Bit-Perfect unity-gain diagnostics, and automatic format fallback (crucial on Windows WASAPI
/// devices whose `default_output_config()` reports F32 while the endpoint only accepts I16/I32).
pub fn open_output_with_mode(
    device_name: Option<&str>,
    preferred_sample_rate_hz: Option<u32>,
    bit_perfect_requested: bool,
    dsp_active: bool,
    controls: Arc<SharedOutputControls>,
) -> Result<AudioOutput, OutputError> {
    let host = cpal::default_host();
    let primary_device: Device = match device_name {
        Some(target) => {
            let devices = host.output_devices().map_err(|_| OutputError::NoDevice)?;
            let mut matched = None;
            for dev in devices {
                if dev.name().ok().as_deref() == Some(target) {
                    matched = Some(dev);
                    break;
                }
            }
            matched.ok_or_else(|| OutputError::DeviceNotFound(target.to_string()))?
        }
        None => host.default_output_device().ok_or(OutputError::NoDevice)?,
    };

    match open_on_device(
        &primary_device,
        preferred_sample_rate_hz,
        bit_perfect_requested,
        dsp_active,
        Arc::clone(&controls),
    ) {
        Ok(out) => Ok(out),
        Err(first_err) => {
            // If an explicitly selected device failed completely (e.g. disconnected headset),
            // attempt falling back to the system default device before surfacing an error.
            if device_name.is_some()
                && let Some(fallback_dev) = host.default_output_device()
            {
                let fallback_name = fallback_dev.name().unwrap_or_default();
                if Some(fallback_name.as_str()) != device_name {
                    warn!(
                        failed_device = ?device_name,
                        fallback = %fallback_name,
                        error = %first_err,
                        "selected audio device failed; falling back to system default output"
                    );
                    if let Ok(out) = open_on_device(
                        &fallback_dev,
                        preferred_sample_rate_hz,
                        false,
                        dsp_active,
                        controls,
                    ) {
                        return Ok(out);
                    }
                }
            }
            Err(first_err)
        }
    }
}

fn format_rank(fmt: SampleFormat) -> u8 {
    match fmt {
        SampleFormat::F32 => 0,
        SampleFormat::I32 => 1,
        SampleFormat::I16 => 2,
        SampleFormat::U16 => 3,
        SampleFormat::F64 => 4,
        SampleFormat::U32 => 5,
        SampleFormat::U8 => 6,
        SampleFormat::I8 => 7,
        _ => 8,
    }
}

fn pick_rate_for_range(range: &SupportedStreamConfigRange, preferred: Option<u32>) -> SampleRate {
    let min = range.min_sample_rate().0;
    let max = range.max_sample_rate().0;
    if let Some(pref) = preferred
        && pref >= min
        && pref <= max
    {
        return SampleRate(pref);
    }
    for standard in [48_000, 44_100] {
        if standard >= min && standard <= max {
            return SampleRate(standard);
        }
    }
    range.max_sample_rate()
}

fn open_on_device(
    device: &Device,
    preferred_sample_rate_hz: Option<u32>,
    bit_perfect_requested: bool,
    dsp_active: bool,
    controls: Arc<SharedOutputControls>,
) -> Result<AudioOutput, OutputError> {
    let actual_name = device
        .name()
        .unwrap_or_else(|_| "System Default".to_string());

    let mut candidates: Vec<(SampleFormat, StreamConfig, bool)> = Vec::new();
    let supported: Vec<SupportedStreamConfigRange> = device
        .supported_output_configs()
        .map(|it| it.collect())
        .unwrap_or_default();

    // 1. If Bit-Perfect is requested, try matching the track's exact native sample rate first.
    if bit_perfect_requested && let Some(target_sr) = preferred_sample_rate_hz {
        let mut bp_ranges: Vec<&SupportedStreamConfigRange> = supported
            .iter()
            .filter(|r| {
                r.channels() >= 2
                    && r.min_sample_rate().0 <= target_sr
                    && r.max_sample_rate().0 >= target_sr
            })
            .collect();
        bp_ranges.sort_by_key(|r| format_rank(r.sample_format()));
        for r in bp_ranges {
            let mut cfg: StreamConfig = r.with_sample_rate(SampleRate(target_sr)).into();
            cfg.buffer_size = BufferSize::Default;
            candidates.push((r.sample_format(), cfg, true));
        }
    }

    // 2. Try the OS-reported default output config (shared-mode mix format).
    if let Ok(default_cfg) = device.default_output_config() {
        let fmt = default_cfg.sample_format();
        let mut cfg: StreamConfig = default_cfg.into();
        cfg.buffer_size = BufferSize::Default;
        let exact = preferred_sample_rate_hz.is_none_or(|t| t == cfg.sample_rate.0);
        candidates.push((fmt, cfg, exact));
    }

    // 3. Fallback across all supported output configs ranked by quality (F32 > I32 > I16 > U16 > U8)
    // and channel preference (stereo before mono). This cleanly handles Windows WASAPI endpoints
    // (such as Arctis Chat / Bluetooth Hands-Free) whose default_output_config reports F32 even
    // though the endpoint only accepts I16 or U8!
    let mut ranked: Vec<&SupportedStreamConfigRange> = supported.iter().collect();
    ranked.sort_by_key(|r| {
        let ch_penalty = if r.channels() == 2 {
            0
        } else if r.channels() > 2 {
            1
        } else {
            2
        };
        (ch_penalty, format_rank(r.sample_format()))
    });
    for r in ranked {
        let sr = pick_rate_for_range(r, preferred_sample_rate_hz);
        let mut cfg: StreamConfig = r.with_sample_rate(sr).into();
        cfg.buffer_size = BufferSize::Default;
        let exact = preferred_sample_rate_hz.is_none_or(|t| t == cfg.sample_rate.0);
        let duplicate = candidates.iter().any(|(f, c, _)| {
            *f == r.sample_format()
                && c.channels == cfg.channels
                && c.sample_rate == cfg.sample_rate
        });
        if !duplicate {
            candidates.push((r.sample_format(), cfg, exact));
        }
    }

    if candidates.is_empty() {
        return Err(OutputError::Config(format!(
            "device '{actual_name}' reported no usable output configurations"
        )));
    }

    let mut last_err = OutputError::Config("no compatible output stream format".into());
    for (sample_format, stream_cfg, matched_exact_rate) in candidates {
        let sample_rate_hz = stream_cfg.sample_rate.0;
        let channels = stream_cfg.channels;
        let bit_perfect_status = evaluate_bit_perfect_status(
            bit_perfect_requested,
            matched_exact_rate,
            dsp_active,
            sample_rate_hz,
            preferred_sample_rate_hz,
            &actual_name,
        );
        controls.set_bit_perfect_unity(bit_perfect_status.intact);

        let (producer, consumer) = RingBuffer::<f32>::new(RING_BUFFER_SAMPLES);
        match build_stream_for_format(
            sample_format,
            device,
            &stream_cfg,
            consumer,
            Arc::clone(&controls),
        ) {
            Ok(stream) => match stream.play() {
                Ok(()) => {
                    info!(
                        device = %actual_name,
                        ?sample_format,
                        sample_rate_hz,
                        channels,
                        bit_perfect_intact = bit_perfect_status.intact,
                        reason = %bit_perfect_status.reason,
                        "opened cross-platform audio output stream"
                    );
                    return Ok(AudioOutput {
                        _stream: stream,
                        device_name: actual_name,
                        sample_rate_hz,
                        channels,
                        bit_perfect_status,
                        producer,
                        controls,
                    });
                }
                Err(err) => {
                    warn!(
                        device = %actual_name,
                        ?sample_format,
                        sample_rate_hz,
                        channels,
                        "stream.play() failed, trying next audio format: {err}"
                    );
                    last_err = OutputError::PlayStream(err.to_string());
                }
            },
            Err(err) => {
                warn!(
                    device = %actual_name,
                    ?sample_format,
                    sample_rate_hz,
                    channels,
                    "audio format rejected by device, trying next fallback: {err}"
                );
                last_err = err;
            }
        }
    }

    Err(last_err)
}

fn build_stream_for_format(
    sample_format: SampleFormat,
    device: &Device,
    stream_cfg: &StreamConfig,
    consumer: Consumer<f32>,
    controls: Arc<SharedOutputControls>,
) -> Result<Stream, OutputError> {
    match sample_format {
        SampleFormat::F32 => build_stream::<f32>(device, stream_cfg, consumer, controls),
        SampleFormat::I16 => build_stream::<i16>(device, stream_cfg, consumer, controls),
        SampleFormat::U16 => build_stream::<u16>(device, stream_cfg, consumer, controls),
        SampleFormat::I32 => build_stream::<i32>(device, stream_cfg, consumer, controls),
        SampleFormat::U32 => build_stream::<u32>(device, stream_cfg, consumer, controls),
        SampleFormat::F64 => build_stream::<f64>(device, stream_cfg, consumer, controls),
        SampleFormat::I8 => build_stream::<i8>(device, stream_cfg, consumer, controls),
        SampleFormat::U8 => build_stream::<u8>(device, stream_cfg, consumer, controls),
        other => Err(OutputError::BuildStream(format!(
            "unsupported sample format {other:?}"
        ))),
    }
}

pub fn evaluate_bit_perfect_status(
    requested: bool,
    matched_exact_rate: bool,
    dsp_active: bool,
    output_sr: u32,
    source_sr: Option<u32>,
    device_name: &str,
) -> BitPerfectStatus {
    if !requested {
        return BitPerfectStatus {
            requested: false,
            intact: false,
            reason: format!(
                "System Mixer ({:.1} kHz · {})",
                output_sr as f32 / 1000.0,
                device_name
            ),
        };
    }

    if !matched_exact_rate {
        let src = source_sr.unwrap_or(output_sr);
        return BitPerfectStatus {
            requested: true,
            intact: false,
            reason: format!(
                "Not intact — DAC locked at {:.1} kHz (track is {:.1} kHz)",
                output_sr as f32 / 1000.0,
                src as f32 / 1000.0
            ),
        };
    }

    let backend_tag = {
        #[cfg(target_os = "windows")]
        {
            "WASAPI Direct"
        }
        #[cfg(target_os = "linux")]
        {
            "ALSA Direct"
        }
        #[cfg(target_os = "macos")]
        {
            "CoreAudio Direct"
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        {
            "Direct Output"
        }
    };

    let note = if dsp_active {
        " · Sound Lab bypassed"
    } else {
        ""
    };

    BitPerfectStatus {
        requested: true,
        intact: true,
        reason: format!(
            "Intact — {:.1} kHz unity gain ({backend_tag}{note})",
            output_sr as f32 / 1000.0
        ),
    }
}

fn build_stream<T>(
    device: &Device,
    config: &StreamConfig,
    mut consumer: Consumer<f32>,
    controls: Arc<SharedOutputControls>,
) -> Result<Stream, OutputError>
where
    T: SizedSample + FromSample<f32>,
{
    let out_channels = config.channels.max(1) as usize;
    let mut smooth_gain = controls.volume() * controls.loudness_gain();

    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                let paused = controls.is_paused();
                let bit_perfect = controls.is_bit_perfect_unity();
                let target_gain = if paused || (!bit_perfect && controls.is_muted()) {
                    0.0
                } else if bit_perfect {
                    1.0
                } else {
                    let vol = controls.volume();
                    (vol * vol) * controls.loudness_gain()
                };

                let mut frames_consumed = 0u64;

                for frame in data.chunks_mut(out_channels) {
                    if !bit_perfect {
                        smooth_gain += (target_gain - smooth_gain) * 0.004;
                    }

                    if paused {
                        for sample in frame.iter_mut() {
                            *sample = T::from_sample(0.0_f32);
                        }
                        continue;
                    }

                    let (l, r) = match (consumer.pop(), consumer.pop()) {
                        (Ok(l), Ok(r)) => {
                            frames_consumed += 1;
                            (l, r)
                        }
                        (Ok(l), Err(_)) => {
                            frames_consumed += 1;
                            (l, l)
                        }
                        _ => (0.0, 0.0),
                    };

                    // In Bit-Perfect mode, pass decoded samples unchanged (unity gain 1.0).
                    let (l_out, r_out) = if bit_perfect {
                        (l, r)
                    } else {
                        (
                            (l * smooth_gain).clamp(-1.0, 1.0),
                            (r * smooth_gain).clamp(-1.0, 1.0),
                        )
                    };

                    if out_channels == 1 {
                        frame[0] = T::from_sample((l_out + r_out) * 0.5);
                    } else {
                        frame[0] = T::from_sample(l_out);
                        frame[1] = T::from_sample(r_out);
                        for extra in frame.iter_mut().skip(2) {
                            *extra = T::from_sample(0.0_f32);
                        }
                    }
                }

                if frames_consumed > 0 {
                    controls
                        .played_frames
                        .fetch_add(frames_consumed, Ordering::Relaxed);
                }
            },
            |err| {
                error!("audio output stream callback error: {err}");
            },
            None,
        )
        .map_err(|e| OutputError::BuildStream(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_bit_perfect_intact_and_mismatch_diagnostics() {
        let ok = evaluate_bit_perfect_status(true, true, false, 44_100, Some(44_100), "DAC");
        assert!(ok.intact);
        assert!(ok.reason.starts_with("Intact"));

        let mismatch = evaluate_bit_perfect_status(true, false, false, 48_000, Some(44_100), "DAC");
        assert!(!mismatch.intact);
        assert!(mismatch.reason.contains("Not intact"));
    }

    #[test]
    #[ignore = "local hardware diagnostic"]
    fn probe_local_audio_devices() {
        let host = cpal::default_host();
        if let Ok(devs) = host.output_devices() {
            for dev in devs {
                let name = dev.name().unwrap_or_default();
                let res = open_output(Some(&name), Arc::new(SharedOutputControls::default()));
                println!(
                    "DEV: {name} => {:?}",
                    res.as_ref()
                        .map(|o| (&o.device_name, o.sample_rate_hz, o.channels))
                );
                assert!(res.is_ok(), "failed opening {name}: {:?}", res.err());
            }
        }
    }
}
