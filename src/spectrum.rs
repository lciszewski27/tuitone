//! Real-time audio spectrum from the stream itself (no mpv involvement).
//!
//! A background thread downloads the stream, decodes it with Symphonia
//! (AAC/FLAC/MP3/Vorbis/PCM + pure-Rust Opus), runs an FFT over ~43 ms
//! windows and stores per-band energy indexed by track time. The UI looks
//! the spectrum up for the current playback position, so pause/seek stay
//! in sync for free.
//!
//! Manifests (DASH/HLS) and undecodable streams return `None` immediately —
//! the UI then falls back to the decorative bars.

use std::collections::{HashMap, VecDeque};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

pub const BANDS: usize = 24;
pub const FFT_SIZE: usize = 2048;
/// Lowest/highest analysis frequency.
const FMIN: f64 = 60.0;
const FMAX: f64 = 16_000.0;
/// Hard cap for the analysis download (bytes).
const MAX_BYTES: usize = 200 * 1024 * 1024;
/// Oldest frame kept (covers ~11 min at 23 fps).
const MAX_FRAMES: usize = 16_384;

pub type BandLevels = [f32; BANDS];

struct TimedFrame {
    time: f64,
    bands: BandLevels,
}

pub struct SpectrumAnalyzer {
    frames: Arc<Mutex<VecDeque<TimedFrame>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for SpectrumAnalyzer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl SpectrumAnalyzer {
    /// Spawn analysis of a direct audio URL. Returns `None` immediately for
    /// manifests/playlists (DASH/HLS) or non-HTTP URLs — nothing is fetched.
    pub fn start(
        url: &str,
        headers: &HashMap<String, String>,
        format_hint: Option<&str>,
    ) -> Option<Self> {
        let u = url.trim().to_lowercase();
        if !(u.starts_with("https://") || u.starts_with("http://")) {
            return None;
        }
        let hint = format_hint.unwrap_or("").to_lowercase();
        let looks_manifest = hint.contains("dash")
            || hint.contains("hls")
            || hint.contains("mpd")
            || hint.contains("m3u")
            || hint.contains("mpegurl");
        let path_end = u.split(['?', '#']).next().unwrap_or("");
        let looks_manifest =
            looks_manifest || path_end.ends_with(".mpd") || path_end.ends_with(".m3u8");
        if looks_manifest {
            return None;
        }
        let frames = Arc::new(Mutex::new(VecDeque::<TimedFrame>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_frames = frames.clone();
        let worker_stop = stop.clone();
        let url = url.to_string();
        let headers = headers.clone();
        std::thread::spawn(move || {
            analyze_stream(&url, &headers, &worker_frames, &worker_stop);
        });
        Some(Self { frames, stop })
    }

    /// Spectrum for a playback position (holds the newest frame at/under it).
    /// Returns `None` when nothing is decoded yet or the decoder fell more
    /// than ~2 s behind (caller should show its idle state then).
    pub fn spectrum_at(&self, pos_secs: f64) -> Option<BandLevels> {
        let frames = self.frames.lock().ok()?;
        if frames.is_empty() {
            return None;
        }
        let mut best: Option<BandLevels> = None;
        for f in frames.iter() {
            if f.time <= pos_secs + 0.05 {
                best = Some(f.bands);
            } else {
                break;
            }
        }
        let newest = frames.back().map(|f| f.time).unwrap_or(0.0);
        if newest < pos_secs - 2.0 {
            return None;
        }
        best
    }
}

fn analyze_stream(
    url: &str,
    headers: &HashMap<String, String>,
    out: &Arc<Mutex<VecDeque<TimedFrame>>>,
    stop: &Arc<AtomicBool>,
) {
    if stop.load(Ordering::Relaxed) {
        return;
    }
    let bytes = match download_capped(url, headers, stop) {
        Some(b) if !b.is_empty() => b,
        _ => return,
    };
    if stop.load(Ordering::Relaxed) {
        return;
    }
    decode_to_bands(&bytes, url, out, stop);
}

fn download_capped(
    url: &str,
    headers: &HashMap<String, String>,
    stop: &Arc<AtomicBool>,
) -> Option<Vec<u8>> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent("tuitone/0.1 (spectrum analysis; +https://github.com/lciszewski27/tuitone)")
        .build()
        .ok()?;
    let mut req = client.get(url);
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let mut resp = req.send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_BYTES as u64 {
            return None;
        }
    }
    // `take` caps the body even when the server lies about (or omits) length.
    let mut limited = std::io::Read::take(&mut resp, MAX_BYTES as u64 + 1);
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut limited, &mut buf).ok()?;
    if buf.len() > MAX_BYTES || buf.is_empty() {
        return None;
    }
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    Some(buf)
}

fn decode_to_bands(
    bytes: &[u8],
    url: &str,
    out: &Arc<Mutex<VecDeque<TimedFrame>>>,
    stop: &Arc<AtomicBool>,
) {
    use symphonia::core::codecs::registry::CodecRegistry;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
    use symphonia::core::meta::MetadataOptions;

    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder::<symphonia_opus::OpusDecoder>();

    let cursor = std::io::Cursor::new(bytes.to_vec());
    let mss = MediaSourceStream::new(
        Box::new(cursor) as Box<dyn symphonia::core::io::MediaSource>,
        MediaSourceStreamOptions::default(),
    );
    let mut hint = Hint::new();
    if let Some(ext) = extension_hint(url) {
        hint.with_extension(ext);
    }
    let mut format = match symphonia::default::get_probe().probe(
        &hint,
        mss,
        FormatOptions::default(),
        MetadataOptions::default(),
    ) {
        Ok(f) => f,
        Err(_) => return,
    };
    let track = match format.default_track(TrackType::Audio) {
        Some(t) => t,
        None => return,
    };
    let track_id = track.id;
    let params = match track.codec_params.as_ref().and_then(|p| p.audio()) {
        Some(p) => p.clone(),
        None => return,
    };
    let mut decoder = match codecs.make_audio_decoder(
        &params,
        &symphonia::core::codecs::audio::AudioDecoderOptions::default(),
    ) {
        Ok(d) => d,
        Err(_) => return,
    };

    let mut mono = Vec::<f32>::new();
    let mut sample_rate: u32;
    let mut total_samples: u64 = 0;
    let mut bad_packets = 0u32;
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(_) => break,
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(_) => {
                bad_packets += 1;
                if bad_packets > 100 {
                    return;
                }
                continue;
            }
        };
        bad_packets = 0;
        sample_rate = decoded.spec().rate().max(8000);
        append_mono(&decoded, &mut mono);
        // Emit one frame per FFT_SIZE decoded samples.
        while mono.len() >= FFT_SIZE {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let window: Vec<f32> = mono.drain(..FFT_SIZE).collect();
            total_samples += FFT_SIZE as u64;
            let bands = spectrum_bands(&window, sample_rate);
            let t = total_samples as f64 / sample_rate as f64;
            if let Ok(mut frames) = out.lock() {
                if frames.len() >= MAX_FRAMES {
                    frames.pop_front();
                }
                frames.push_back(TimedFrame { time: t, bands });
            }
        }
    }
}

/// Append decoded audio as mono f32 (channels averaged).
fn append_mono(decoded: &symphonia::core::audio::GenericAudioBufferRef, mono: &mut Vec<f32>) {
    use symphonia::core::audio::conv::FromSample;
    use symphonia::core::audio::sample::Sample;
    use symphonia::core::audio::{Audio, AudioBuffer, GenericAudioBufferRef};

    fn push<S: Sample>(buf: &AudioBuffer<S>, mono: &mut Vec<f32>)
    where
        f32: FromSample<S>,
    {
        let nch = buf.spec().channels().count().max(1);
        let nfr = buf.frames();
        let mut mix = vec![0.0f32; nfr];
        for ch in 0..nch {
            for (i, sample) in buf[ch].iter().take(nfr).enumerate() {
                mix[i] += f32::from_sample(*sample);
            }
        }
        mono.extend(mix.into_iter().map(|acc| acc / nch as f32));
    }

    match decoded {
        GenericAudioBufferRef::U8(b) => push(b, mono),
        GenericAudioBufferRef::U16(b) => push(b, mono),
        GenericAudioBufferRef::U24(b) => push(b, mono),
        GenericAudioBufferRef::U32(b) => push(b, mono),
        GenericAudioBufferRef::S8(b) => push(b, mono),
        GenericAudioBufferRef::S16(b) => push(b, mono),
        GenericAudioBufferRef::S24(b) => push(b, mono),
        GenericAudioBufferRef::S32(b) => push(b, mono),
        GenericAudioBufferRef::F32(b) => push(b, mono),
        GenericAudioBufferRef::F64(b) => push(b, mono),
    }
}

/// Hann-windowed radix-2 FFT magnitudes (~43 ms windows) mapped to
/// [`BANDS`] log-spaced bands between [`FMIN`] and [`FMAX`] Hz.
/// Output is 0.0 (silence) .. 1.0 (full scale).
pub fn spectrum_bands(mono: &[f32], sample_rate: u32) -> BandLevels {
    debug_assert_eq!(mono.len(), FFT_SIZE);
    // Hann window.
    let mut re = [0.0f64; FFT_SIZE];
    let mut im = [0.0f64; FFT_SIZE];
    for (i, s) in mono.iter().enumerate().take(FFT_SIZE) {
        let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / FFT_SIZE as f64).cos();
        re[i] = *s as f64 * w;
    }
    fft_in_place(&mut re, &mut im);
    // Power per band (log-spaced).
    let mut power = [0.0f64; BANDS];
    let mut count = [0u32; BANDS];
    let sr = sample_rate.max(8000) as f64;
    let log_lo = FMIN.log2();
    let log_span = FMAX.log2() - log_lo;
    for k in 1..FFT_SIZE / 2 {
        let freq = k as f64 * sr / FFT_SIZE as f64;
        if freq < FMIN || freq > FMAX {
            continue;
        }
        let b = (((freq.log2() - log_lo) / log_span) * BANDS as f64).floor() as usize;
        let b = b.min(BANDS - 1);
        power[b] += re[k] * re[k] + im[k] * im[k];
        count[b] += 1;
    }
    let mut out = [0.0f32; BANDS];
    for b in 0..BANDS {
        let avg = if count[b] > 0 {
            power[b] / count[b] as f64
        } else {
            0.0
        };
        // Average power of a full-scale sine lands near 0 dB in this scaling.
        let db = 10.0 * (avg + 1e-12).log10();
        out[b] = ((db + 70.0) / 65.0).clamp(0.0, 1.0) as f32;
    }
    out
}

/// In-place iterative radix-2 FFT (forward).
fn fft_in_place(re: &mut [f64; FFT_SIZE], im: &mut [f64; FFT_SIZE]) {
    let n = FFT_SIZE;
    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f64::consts::PI / len as f64;
        let (w_sin, w_cos) = ang.sin_cos();
        let half = len / 2;
        let mut i = 0;
        while i < n {
            let (mut wr, mut wi) = (1.0, 0.0);
            for k in 0..half {
                let ur = re[i + k];
                let ui = im[i + k];
                let vr = re[i + k + half] * wr - im[i + k + half] * wi;
                let vi = re[i + k + half] * wi + im[i + k + half] * wr;
                re[i + k] = ur + vr;
                im[i + k] = ui + vi;
                re[i + k + half] = ur - vr;
                im[i + k + half] = ui - vi;
                let tmp = wr;
                wr = wr * w_cos - wi * w_sin;
                wi = tmp * w_sin + wi * w_cos;
            }
            i += len;
        }
        len <<= 1;
    }
}

fn extension_hint(url: &str) -> Option<&str> {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let ext = path.rsplit('.').next()?;
    match ext.to_lowercase().as_str() {
        "webm" | "mkv" | "mka" => Some("webm"),
        "mp4" | "m4a" | "aac" => Some("m4a"),
        "ogg" | "oga" | "opus" => Some("ogg"),
        "mp3" => Some("mp3"),
        "flac" => Some("flac"),
        "wav" => Some("wav"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_440() -> Vec<f32> {
        // Quiet (-60 dBFS) so no band clips at 1.0 and the peak is unique.
        (0..FFT_SIZE)
            .map(|i| {
                (0.001 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin()) as f32
            })
            .collect()
    }

    #[test]
    fn tone_lands_in_expected_band() {
        // 440 Hz at 48 kHz: band = floor(24 * log2(440/60) / log2(16000/60)) = 8.
        let bands = spectrum_bands(&sine_440(), 48_000);
        let peak = bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(i, _)| i)
            .unwrap();
        assert_eq!(peak, 8);
        assert!(bands[8] > 0.5, "peak band strong, got {}", bands[8]);
        assert!(
            bands
                .iter()
                .enumerate()
                .all(|(i, v)| i == 8 || *v < bands[8]),
            "peak is the global maximum"
        );
    }

    #[test]
    fn silence_maps_to_zero() {
        let bands = spectrum_bands(&vec![0.0; FFT_SIZE], 48_000);
        assert!(bands.iter().all(|v| *v == 0.0));
    }
}
