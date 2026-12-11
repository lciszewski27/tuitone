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
    /// ffmpeg child used for HLS/DASH (killed on drop).
    child: Arc<Mutex<Option<std::process::Child>>>,
}

impl Drop for SpectrumAnalyzer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut slot) = self.child.lock() {
            if let Some(mut child) = slot.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

impl SpectrumAnalyzer {
    /// Spawn analysis of a stream URL. Progressive HTTP audio is decoded with
    /// Symphonia; DASH/HLS manifests (including local cached manifests) are
    /// decoded with `ffmpeg_binary` when available. Returns `None` for
    /// unsupported URLs or when no decoder can handle a manifest.
    pub fn start(
        url: &str,
        headers: &HashMap<String, String>,
        format_hint: Option<&str>,
        ffmpeg_binary: &str,
    ) -> Option<Self> {
        let u = url.trim().to_lowercase();
        let is_http = u.starts_with("https://") || u.starts_with("http://");
        let is_file = u.starts_with("file://");
        if !(is_http || is_file) {
            return None;
        }
        let hint = format_hint.unwrap_or("").to_lowercase();
        let path_end = u.split(['?', '#']).next().unwrap_or("");
        let is_dash = hint.contains("dash") || hint.contains("mpd") || path_end.ends_with(".mpd");
        let is_hls = hint.contains("hls")
            || hint.contains("m3u")
            || hint.contains("mpegurl")
            || path_end.ends_with(".m3u8");
        let looks_manifest = is_dash || is_hls;
        let ffmpeg = ffmpeg_binary.trim().to_string();
        let can_ffmpeg = !ffmpeg.is_empty();
        if looks_manifest && !can_ffmpeg {
            return None;
        }
        // Local files (`file://…`) are first-class: module streams that were
        // materialized as a local manifest, and local media, both need the
        // analyzer. Only require ffmpeg when the URL is a manifest.
        if !is_http && !is_file && !looks_manifest {
            return None;
        }
        let frames = Arc::new(Mutex::new(VecDeque::<TimedFrame>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(None));
        let worker_frames = frames.clone();
        let worker_stop = stop.clone();
        let worker_child = child.clone();
        let url = url.to_string();
        let headers = headers.clone();
        let force_format = if is_dash {
            Some("dash")
        } else if is_hls {
            Some("hls")
        } else {
            None
        };
        let hint_owned = format_hint
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty());
        std::thread::spawn(move || {
            if looks_manifest {
                analyze_ffmpeg(
                    &ffmpeg,
                    &url,
                    &headers,
                    force_format,
                    &worker_frames,
                    &worker_stop,
                    &worker_child,
                );
            } else {
                analyze_stream(
                    &url,
                    &headers,
                    &ffmpeg,
                    hint_owned.as_deref(),
                    &worker_frames,
                    &worker_stop,
                    &worker_child,
                );
            }
        });
        Some(Self {
            frames,
            stop,
            child,
        })
    }

    /// Spectrum for a playback position (linearly interpolated between the
    /// surrounding FFT frames). Returns `None` when nothing is decoded yet
    /// or the decoder fell more than ~2 s behind.
    pub fn spectrum_at(&self, pos_secs: f64) -> Option<BandLevels> {
        let frames = self.frames.lock().ok()?;
        if frames.is_empty() {
            return None;
        }
        let newest = frames.back().map(|f| f.time).unwrap_or(0.0);
        if newest < pos_secs - 2.0 {
            return None;
        }
        let mut prev: Option<&TimedFrame> = None;
        let mut next: Option<&TimedFrame> = None;
        for f in frames.iter() {
            if f.time <= pos_secs {
                prev = Some(f);
            } else {
                next = Some(f);
                break;
            }
        }
        match (prev, next) {
            (Some(a), Some(b)) if b.time > a.time => {
                let alpha = ((pos_secs - a.time) / (b.time - a.time)).clamp(0.0, 1.0) as f32;
                let mut out = [0.0f32; BANDS];
                for (i, slot) in out.iter_mut().enumerate() {
                    *slot = a.bands[i] * (1.0 - alpha) + b.bands[i] * alpha;
                }
                Some(out)
            }
            (Some(a), _) => Some(a.bands),
            (None, Some(b)) if b.time <= pos_secs + 0.1 => Some(b.bands),
            _ => None,
        }
    }
}

/// Byte budget for the stream-first attempt: while no frame has been
/// produced yet, reading stops at this many bytes (EOF to the demuxer),
/// so containers that need seeking (e.g. MP4 with moov at the end)
/// fail the attempt in well under a second instead of downloading the
/// whole file only to re-download it for the buffered attempt — the
/// long "decoding…" users saw on plain YTM streams. Once frames flow,
/// the budget no longer applies.
const STREAM_FIRST_BUDGET: usize = 4 * 1024 * 1024;

struct StoppableReader<R> {
    inner: R,
    stop: Arc<AtomicBool>,
    read_bytes: usize,
    budget: usize,
    frames: Arc<Mutex<VecDeque<TimedFrame>>>,
}

impl<R: std::io::Read> std::io::Read for StoppableReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) || self.read_bytes >= MAX_BYTES {
            return Ok(0);
        }
        if self.budget > 0 && self.read_bytes >= self.budget {
            let empty = self.frames.lock().map(|f| f.is_empty()).unwrap_or(true);
            if empty {
                return Ok(0);
            }
        }
        let n = self.inner.read(buf)?;
        self.read_bytes = self.read_bytes.saturating_add(n);
        Ok(n)
    }
}

fn build_http_client() -> Option<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent("tuitone/0.1 (spectrum analysis; +https://github.com/lciszewski27/tuitone)")
        .build()
        .ok()
}

fn open_response(
    client: &reqwest::blocking::Client,
    url: &str,
    headers: &HashMap<String, String>,
) -> Option<reqwest::blocking::Response> {
    let mut req = client.get(url);
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let resp = req.send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_BYTES as u64 {
            return None;
        }
    }
    Some(resp)
}

fn analyze_stream(
    url: &str,
    headers: &HashMap<String, String>,
    ffmpeg: &str,
    format_hint: Option<&str>,
    out: &Arc<Mutex<VecDeque<TimedFrame>>>,
    stop: &Arc<AtomicBool>,
    child: &Arc<Mutex<Option<std::process::Child>>>,
) {
    if stop.load(Ordering::Relaxed) {
        return;
    }
    let is_file = url.trim().to_lowercase().starts_with("file://");
    // A local file is already on disk: read it once and reuse the buffer for
    // both attempts. Remote media is streamed first, then fetched a second
    // time only if the container needs seeking.
    if is_file {
        if let Some(buf) = read_local_bounded(url) {
            if !stop.load(Ordering::Relaxed)
                && decode_buffer_to_bands(buf, url, format_hint, out, stop)
            {
                return;
            }
        }
    } else if let Some(client) = build_http_client() {
        // 1) Stream-first: decode frames as audio arrives (< 0.5 s startup).
        if let Some(resp) = open_response(&client, url, headers) {
            let reader = StoppableReader {
                inner: resp,
                stop: stop.clone(),
                read_bytes: 0,
                budget: STREAM_FIRST_BUDGET,
                frames: out.clone(),
            };
            let mss = symphonia::core::io::MediaSourceStream::new(
                Box::new(symphonia::core::io::ReadOnlySource::new(reader))
                    as Box<dyn symphonia::core::io::MediaSource>,
                symphonia::core::io::MediaSourceStreamOptions::default(),
            );
            if decode_mss_to_bands(mss, extension_hint(url).or(format_hint), out, stop) {
                return;
            }
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        // 2) Fallback for containers that require seeking (e.g. non-faststart MP4).
        if let Some(resp) = open_response(&client, url, headers) {
            let mut limited = std::io::Read::take(resp, MAX_BYTES as u64 + 1);
            let mut buf = Vec::new();
            if std::io::Read::read_to_end(&mut limited, &mut buf).is_ok()
                && buf.len() <= MAX_BYTES
                && !buf.is_empty()
                && !stop.load(Ordering::Relaxed)
                && decode_buffer_to_bands(buf, url, format_hint, out, stop)
            {
                return;
            }
        }
    }
    if stop.load(Ordering::Relaxed) {
        return;
    }
    // 3) Last resort for codecs/containers Symphonia does not handle.
    if !ffmpeg.trim().is_empty() {
        analyze_ffmpeg(ffmpeg, url, headers, None, out, stop, child);
    }
}

/// Read a `file://` URL into memory, capped at [`MAX_BYTES`].
fn read_local_bounded(url: &str) -> Option<Vec<u8>> {
    let path = local_path(url)?;
    let meta = std::fs::metadata(&path).ok()?;
    if meta.len() > MAX_BYTES as u64 || meta.len() == 0 {
        return None;
    }
    let mut f = std::fs::File::open(&path).ok()?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    use std::io::Read as _;
    (&mut f)
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() <= MAX_BYTES && !buf.is_empty()).then_some(buf)
}

/// `file:///a/b.flac` (and the `file:/a/b.flac` variant) → `/a/b.flac`.
/// Only local paths are accepted — never a URL that could reach the network.
fn local_path(url: &str) -> Option<std::path::PathBuf> {
    let rest = url
        .trim()
        .strip_prefix("file://")
        .or_else(|| url.trim().strip_prefix("file:"))?;
    // Drop a `localhost` authority if present, keep absolute/relative paths.
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let rest = percent_decode(rest);
    if rest.is_empty() {
        return None;
    }
    #[cfg(windows)]
    {
        // `file:///C:/x` → `C:/x`
        let p = rest.strip_prefix('/').unwrap_or(&rest);
        Some(std::path::PathBuf::from(p))
    }
    #[cfg(not(windows))]
    {
        Some(std::path::PathBuf::from(rest))
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Probe + decode an in-memory buffer. Tries the URL suffix hint first, then
/// the caller's format hint, then no hint at all — a mismatched extension (or
/// an extensionless CDN URL) must not lose a perfectly decodable FLAC.
fn decode_buffer_to_bands(
    buf: Vec<u8>,
    url: &str,
    format_hint: Option<&str>,
    out: &Arc<Mutex<VecDeque<TimedFrame>>>,
    stop: &Arc<AtomicBool>,
) -> bool {
    let mut hints: Vec<Option<String>> = Vec::new();
    if let Some(ext) = extension_hint(url) {
        hints.push(Some(ext.to_string()));
    }
    if let Some(h) = format_hint.map(str::trim).filter(|h| !h.is_empty()) {
        let h = h.to_lowercase();
        if hints.iter().all(|x| x.as_deref() != Some(h.as_str())) {
            hints.push(Some(h));
        }
    }
    // The last entry is always the no-hint fallback; run it last and let it take
    // ownership of the buffer so earlier attempts can borrow (no 200 MiB clone).
    let last = hints.pop().unwrap_or(None);
    for hint in hints {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let mss = symphonia::core::io::MediaSourceStream::new(
            Box::new(std::io::Cursor::new(buf.clone()))
                as Box<dyn symphonia::core::io::MediaSource>,
            symphonia::core::io::MediaSourceStreamOptions::default(),
        );
        if decode_mss_to_bands(mss, hint.as_deref(), out, stop) {
            return true;
        }
    }
    if stop.load(Ordering::Relaxed) {
        return false;
    }
    let mss = symphonia::core::io::MediaSourceStream::new(
        Box::new(std::io::Cursor::new(buf)) as Box<dyn symphonia::core::io::MediaSource>,
        symphonia::core::io::MediaSourceStreamOptions::default(),
    );
    decode_mss_to_bands(mss, last.as_deref(), out, stop)
}

/// Decode any URL/manifest ffmpeg understands into mono f32 PCM and feed the
/// same FFT pipeline. Used for DASH/HLS module streams (ffmpeg handles the
/// manifest, segment concatenation and encryption) and as a final fallback for
/// containers Symphonia cannot probe.
fn analyze_ffmpeg(
    binary: &str,
    url: &str,
    headers: &HashMap<String, String>,
    force_format: Option<&str>,
    out: &Arc<Mutex<VecDeque<TimedFrame>>>,
    stop: &Arc<AtomicBool>,
    child_slot: &Arc<Mutex<Option<std::process::Child>>>,
) {
    use std::process::{Command, Stdio};

    if stop.load(Ordering::Relaxed) {
        return;
    }
    let mut cmd = Command::new(binary);
    cmd.arg("-hide_banner")
        .arg("-nostdin")
        .arg("-loglevel")
        .arg("error");
    if !headers.is_empty() {
        let mut block = String::new();
        for (k, v) in headers {
            block.push_str(k);
            block.push_str(": ");
            block.push_str(v);
            block.push_str("\r\n");
        }
        cmd.arg("-headers").arg(block);
    }
    if let Some(fmt) = force_format {
        cmd.arg("-f").arg(fmt);
    }
    cmd.arg("-protocol_whitelist")
        .arg("file,http,https,tcp,tls,crypto,data")
        .arg("-i")
        .arg(url)
        .args([
            "-map",
            "0:a:0",
            "-vn",
            "-sn",
            "-dn",
            "-ac",
            "1",
            "-ar",
            "48000",
            "-f",
            "f32le",
            "-acodec",
            "pcm_f32le",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return;
    };
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        return;
    };
    if let Ok(mut slot) = child_slot.lock() {
        *slot = Some(child);
        // Race: the analyzer may have been dropped (stop set, slot still
        // empty) while ffmpeg was spawning. Its Drop already ran and saw
        // nothing to kill, so re-check here and kill immediately.
        if stop.load(Ordering::Relaxed) {
            if let Some(mut c) = slot.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            return;
        }
    } else {
        let _ = child.kill();
        return;
    }

    const RATE: u32 = 48_000;
    let mut mono: Vec<f32> = Vec::with_capacity(FFT_SIZE * 2);
    let mut carry: Vec<u8> = Vec::with_capacity(8192);
    let mut buf = [0u8; 8192];
    let mut total_samples: u64 = 0;
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let n = match std::io::Read::read(&mut stdout, &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        carry.extend_from_slice(&buf[..n]);
        let usable = carry.len() - carry.len() % 4;
        for chunk in carry[..usable].as_chunks::<4>().0 {
            mono.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
            if mono.len() >= FFT_SIZE {
                let window: Vec<f32> = mono.drain(..FFT_SIZE).collect();
                total_samples += FFT_SIZE as u64;
                let bands = spectrum_bands(&window, RATE);
                let t = total_samples as f64 / RATE as f64;
                if let Ok(mut frames) = out.lock() {
                    if frames.len() >= MAX_FRAMES {
                        frames.pop_front();
                    }
                    frames.push_back(TimedFrame { time: t, bands });
                }
            }
        }
        carry.drain(..usable);
    }
    if let Ok(mut slot) = child_slot.lock() {
        if let Some(mut child) = slot.take() {
            if stop.load(Ordering::Relaxed) {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
    }
}

fn decode_mss_to_bands(
    mss: symphonia::core::io::MediaSourceStream,
    hint_ext: Option<&str>,
    out: &Arc<Mutex<VecDeque<TimedFrame>>>,
    stop: &Arc<AtomicBool>,
) -> bool {
    use symphonia::core::codecs::registry::CodecRegistry;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::meta::MetadataOptions;

    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder::<symphonia_opus::OpusDecoder>();

    let mut hint = Hint::new();
    if let Some(ext) = hint_ext {
        hint.with_extension(ext);
    }
    let mut format = match symphonia::default::get_probe().probe(
        &hint,
        mss,
        FormatOptions::default(),
        MetadataOptions::default(),
    ) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let track = match format.default_track(TrackType::Audio) {
        Some(t) => t,
        None => return false,
    };
    let track_id = track.id;
    let params = match track.codec_params.as_ref().and_then(|p| p.audio()) {
        Some(p) => p.clone(),
        None => return false,
    };
    let mut decoder = match codecs.make_audio_decoder(
        &params,
        &symphonia::core::codecs::audio::AudioDecoderOptions::default(),
    ) {
        Ok(d) => d,
        Err(_) => return false,
    };

    let mut mono = Vec::<f32>::new();
    let mut sample_rate: u32;
    let mut total_samples: u64 = 0;
    let mut bad_packets = 0u32;
    let mut emitted = false;
    loop {
        if stop.load(Ordering::Relaxed) {
            return emitted;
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
                    return emitted;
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
                return emitted;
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
                emitted = true;
            }
        }
    }
    emitted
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
    // Power per band (log-spaced), distributing each FFT bin between the two
    // neighbouring bands instead of snapping to one. Snapping made narrow
    // bars jump by whole bands between adjacent pixels; this keeps the
    // spectrum continuous, which is what makes it read as an equalizer.
    let mut power = [0.0f64; BANDS];
    let mut weight = [0.0f64; BANDS];
    let sr = sample_rate.max(8000) as f64;
    let log_lo = FMIN.log2();
    let log_span = FMAX.log2() - log_lo;
    let last = (BANDS - 1) as f64;
    for k in 1..FFT_SIZE / 2 {
        let freq = k as f64 * sr / FFT_SIZE as f64;
        if freq < FMIN || freq > FMAX {
            continue;
        }
        let pos = (((freq.log2() - log_lo) / log_span) * last).clamp(0.0, last);
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(BANDS - 1);
        let frac = pos - lo as f64;
        let p = re[k] * re[k] + im[k] * im[k];
        power[lo] += p * (1.0 - frac);
        weight[lo] += 1.0 - frac;
        if hi != lo {
            power[hi] += p * frac;
            weight[hi] += frac;
        }
    }
    // Normalize by Hann-windowed full-scale sine power (N/4)^2 so 0 dBFS
    // lands at 0 dB instead of clipping every band to 1.0.
    let full_scale_power = (FFT_SIZE as f64 * 0.25).powi(2);
    let mut out = [0.0f32; BANDS];
    for b in 0..BANDS {
        let avg = if weight[b] > 0.0 {
            power[b] / (weight[b] * full_scale_power)
        } else {
            0.0
        };
        let db = 10.0 * (avg + 1e-12).log10();
        out[b] = ((db + 62.0) / 58.0).clamp(0.0, 1.0) as f32;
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

    fn sine_440(amp: f64) -> Vec<f32> {
        (0..FFT_SIZE)
            .map(|i| {
                (amp * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin()) as f32
            })
            .collect()
    }

    #[test]
    fn tone_lands_in_expected_band() {
        // 440 Hz at 48 kHz: band = floor(24 * log2(440/60) / log2(16000/60)) = 8.
        let bands = spectrum_bands(&sine_440(0.1), 48_000);
        let peak = bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(i, _)| i)
            .unwrap();
        assert_eq!(peak, 8);
        assert!(bands[8] > 0.5 && bands[8] < 1.0, "got {}", bands[8]);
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

    #[test]
    fn local_path_handles_file_urls() {
        assert_eq!(
            local_path("file:///tmp/a b.flac").as_deref(),
            Some(std::path::Path::new("/tmp/a b.flac"))
        );
        assert_eq!(
            local_path("file:///tmp/a%20b.flac").as_deref(),
            Some(std::path::Path::new("/tmp/a b.flac"))
        );
        assert_eq!(
            local_path("file:/tmp/x.flac").as_deref(),
            Some(std::path::Path::new("/tmp/x.flac"))
        );
        assert!(local_path("https://example.com/x.flac").is_none());
        assert!(local_path("").is_none());
    }

    /// FLAC over HTTP: the common case for a lossless module stream.
    #[tokio::test]
    #[ignore = "network test; run with --ignored"]
    async fn http_flac_yields_bands() {
        let a = SpectrumAnalyzer::start(
            "https://filesamples.com/samples/audio/flac/sample1.flac",
            &HashMap::new(),
            Some("flac"),
            "ffmpeg",
        )
        .expect("analyzer starts");
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(250));
            if a.spectrum_at(1.0).is_some() {
                return;
            }
        }
        panic!("no bands decoded after 10 s");
    }

    /// A local FLAC (module streams are materialized as `file://`): 6 s of a
    /// 440 Hz sine must decode and land in band 8.
    #[tokio::test]
    #[ignore = "local file test; needs /tmp/spec_test/tone.flac"]
    async fn file_url_flac_yields_bands() {
        let a = SpectrumAnalyzer::start(
            "file:///tmp/spec_test/tone.flac",
            &HashMap::new(),
            Some("flac"),
            "ffmpeg",
        )
        .expect("file:// FLAC must be analyzable");
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            if let Some(b) = a.spectrum_at(1.0) {
                let peak = b
                    .iter()
                    .enumerate()
                    .max_by(|x, y| x.1.partial_cmp(y.1).unwrap())
                    .map(|(i, _)| i)
                    .unwrap();
                assert_eq!(peak, 8, "440 Hz lands in band 8: {b:?}");
                assert!(b[8] > 0.3, "audible tone decoded: {b:?}");
                return;
            }
        }
        panic!("no bands decoded from a local FLAC");
    }

    /// TIDAL-style CDN URLs have no suffix: decoding must not depend on it.
    #[tokio::test]
    #[ignore = "local file test; needs /tmp/spec_test/audio_no_ext"]
    async fn extensionless_file_without_hint_still_decodes() {
        let a = SpectrumAnalyzer::start(
            "file:///tmp/spec_test/audio_no_ext",
            &HashMap::new(),
            None,
            "ffmpeg",
        )
        .expect("extensionless local audio must be analyzable");
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            if let Some(b) = a.spectrum_at(1.0) {
                assert!(b.iter().any(|v| *v > 0.3), "decoded without a hint: {b:?}");
                return;
            }
        }
        panic!("no bands decoded without an extension hint");
    }
}
