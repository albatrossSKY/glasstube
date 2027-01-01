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
    pub sample_format_label: String,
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

pub fn sample_format_label(fmt: SampleFormat) -> &'static str {
    match fmt {
        SampleFormat::F32 => "F32",
        SampleFormat::F64 => "F64",
        SampleFormat::I32 => "I32",
        SampleFormat::U32 => "U32",
        SampleFormat::I16 => "I16",
        SampleFormat::U16 => "U16",
        SampleFormat::I8 => "I8",
        SampleFormat::U8 => "U8",
        _ => "PCM",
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
        let format_label = sample_format_label(sample_format).to_string();
        let bit_perfect_status = evaluate_bit_perfect_status(
            bit_perfect_requested,
            matched_exact_rate,
            dsp_active,
            sample_rate_hz,
            preferred_sample_rate_hz,
            channels,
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
                        sample_format_label: format_label,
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
    output_channels: u16,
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

    if output_channels < 2 {
        return BitPerfectStatus {
            requested: true,
            intact: false,
            reason: format!(
                "Not intact — output device '{}' is mono (stereo downmix active)",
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

/// Renders one hardware audio callback buffer from the lock-free SPSC ring buffer into `data`.
///
/// Extracted directly from the `cpal` real-time callback so both live playback and automated
/// bit-perfect verification tests execute the exact same sample-handling path:
/// - When `controls.is_bit_perfect_unity()` is `true` and `out_channels >= 2`, stereo samples
///   are passed through at exact unity gain (`1.0`) with zero volume scaling, zero loudness
///   normalization, and zero clipping/smoothing arithmetic.
/// - When `out_channels == 1`, stereo input is safely downmixed to mono `(l + r) * 0.5`.
/// - When `controls.is_paused()` is `true`, silence is emitted without consuming buffered audio.
pub fn render_output_buffer<T>(
    data: &mut [T],
    out_channels: usize,
    consumer: &mut Consumer<f32>,
    controls: &SharedOutputControls,
    smooth_gain: &mut f32,
) -> u64
where
    T: SizedSample + FromSample<f32>,
{
    let out_channels = out_channels.max(1);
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
            *smooth_gain += (target_gain - *smooth_gain) * 0.004;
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
                (l * *smooth_gain).clamp(-1.0, 1.0),
                (r * *smooth_gain).clamp(-1.0, 1.0),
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
    frames_consumed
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
                render_output_buffer(
                    data,
                    out_channels,
                    &mut consumer,
                    &controls,
                    &mut smooth_gain,
                );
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
    use cpal::Sample;

    use super::*;

    #[test]
    fn evaluates_bit_perfect_intact_mismatch_mono_and_disabled() {
        for sr in [44_100u32, 48_000, 88_200, 96_000, 192_000] {
            let ok = evaluate_bit_perfect_status(true, true, false, sr, Some(sr), 2, "Studio DAC");
            assert!(ok.intact, "expected bit-perfect intact at {sr} Hz");
            assert!(ok.reason.starts_with("Intact"));
            assert!(!ok.reason.contains("bypassed"));

            let ok_dsp =
                evaluate_bit_perfect_status(true, true, true, sr, Some(sr), 2, "Studio DAC");
            assert!(ok_dsp.intact);
            assert!(ok_dsp.reason.contains("Sound Lab bypassed"));
        }

        let mismatch =
            evaluate_bit_perfect_status(true, false, false, 48_000, Some(44_100), 2, "DAC");
        assert!(!mismatch.intact);
        assert!(mismatch.reason.contains("Not intact"));
        assert!(mismatch.reason.contains("48.0 kHz"));
        assert!(mismatch.reason.contains("44.1 kHz"));

        let mono =
            evaluate_bit_perfect_status(true, true, false, 48_000, Some(48_000), 1, "BT Headset");
        assert!(!mono.intact);
        assert!(mono.reason.contains("mono"));

        let disabled =
            evaluate_bit_perfect_status(false, true, false, 48_000, Some(48_000), 2, "Speakers");
        assert!(!disabled.requested);
        assert!(!disabled.intact);
        assert!(disabled.reason.contains("System Mixer"));
    }

    #[test]
    fn bit_perfect_render_preserves_f32_samples_bit_for_bit_ignoring_volume_and_loudness() {
        let controls = SharedOutputControls::default();
        controls.set_volume(0.20);
        controls.set_loudness_gain(0.35);
        controls.set_muted(true);
        controls.set_bit_perfect_unity(true);

        let input: Vec<f32> = vec![
            0.0,
            -0.0,
            0.123_456_79,
            -0.987_654_3,
            0.5,
            -0.5,
            0.999_999_9,
            -1.0,
            1e-7,
            -1e-7,
            0.707_106_77,
            -0.333_333_34,
        ];
        let (mut prod, mut cons) = RingBuffer::<f32>::new(64);
        for &s in &input {
            prod.push(s).unwrap();
        }

        let mut out = vec![0.0_f32; input.len()];
        let mut smooth_gain = 0.05;
        let frames = render_output_buffer(&mut out, 2, &mut cons, &controls, &mut smooth_gain);
        assert_eq!(frames, (input.len() / 2) as u64);
        assert_eq!(controls.played_frames(), (input.len() / 2) as u64);

        // Exact IEEE-754 bit-for-bit equality — zero gain drift, zero rounding!
        for (idx, (&actual, &expected)) in out.iter().zip(input.iter()).enumerate() {
            assert_eq!(
                actual.to_bits(),
                expected.to_bits(),
                "sample {idx} bit mismatch in bit-perfect F32 output"
            );
        }
    }

    #[test]
    fn bit_perfect_render_preserves_exact_integer_pcm_across_i32_and_i16() {
        let controls = SharedOutputControls::default();
        controls.set_volume(0.1);
        controls.set_loudness_gain(0.25);
        controls.set_bit_perfect_unity(true);

        // Test exact 16-bit PCM codepoints round-tripping through f32 -> i16 & i32.
        let i16_codes: [i16; 8] = [-32768, -16384, -1024, 0, 512, 8192, 16384, 32767];
        let f32_samples: Vec<f32> = i16_codes.iter().map(|&s| f32::from_sample(s)).collect();

        let (mut prod16, mut cons16) = RingBuffer::<f32>::new(32);
        let (mut prod32, mut cons32) = RingBuffer::<f32>::new(32);
        for &s in &f32_samples {
            prod16.push(s).unwrap();
            prod32.push(s).unwrap();
        }

        let mut out16 = vec![0i16; f32_samples.len()];
        let mut g16 = 0.1;
        render_output_buffer(&mut out16, 2, &mut cons16, &controls, &mut g16);
        assert_eq!(out16, i16_codes);

        let mut out32 = vec![0i32; f32_samples.len()];
        let mut g32 = 0.1;
        render_output_buffer(&mut out32, 2, &mut cons32, &controls, &mut g32);
        for (&actual, &expected_f32) in out32.iter().zip(f32_samples.iter()) {
            assert_eq!(actual, i32::from_sample(expected_f32));
        }
    }

    #[test]
    fn non_bit_perfect_applies_volume_loudness_mute_pause_and_mono_downmix() {
        let controls = SharedOutputControls::default();
        controls.set_volume(0.5); // quadratic volume -> 0.25
        controls.set_loudness_gain(0.8); // target gain -> 0.20
        controls.set_bit_perfect_unity(false);

        let (mut prod, mut cons) = RingBuffer::<f32>::new(64);
        prod.push(0.8).unwrap();
        prod.push(-0.4).unwrap();
        prod.push(1.0).unwrap();
        prod.push(0.5).unwrap();

        // Paused emits silence and does NOT consume frames from ring buffer.
        controls.set_paused(true);
        let mut paused_out = vec![1.0_f32; 4];
        let mut smooth = 0.20;
        let consumed = render_output_buffer(&mut paused_out, 2, &mut cons, &controls, &mut smooth);
        assert_eq!(consumed, 0);
        assert!(paused_out.iter().all(|&s| s == 0.0));
        assert!(smooth < 0.20, "pause ramps smooth_gain smoothly toward 0.0");

        // Unpause at steady-state gain: stereo output scales by exact target gain (0.20).
        controls.set_paused(false);
        smooth = 0.20;
        let mut stereo_out = vec![0.0_f32; 2];
        let consumed = render_output_buffer(&mut stereo_out, 2, &mut cons, &controls, &mut smooth);
        assert_eq!(consumed, 1);
        assert!((stereo_out[0] - 0.16).abs() < 1e-4);
        assert!((stereo_out[1] + 0.08).abs() < 1e-4);

        // Mono endpoint downmixes (L + R) * 0.5!
        let mut mono_out = vec![0.0_f32; 1];
        let consumed = render_output_buffer(&mut mono_out, 1, &mut cons, &controls, &mut smooth);
        assert_eq!(consumed, 1);
        assert!((mono_out[0] - ((1.0 * 0.20 + 0.5 * 0.20) * 0.5)).abs() < 1e-4);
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
