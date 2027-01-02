//! Audio in: container/codec decoding, down-mix to mono, resampling to 16 kHz.
//!
//! Decoding is done by `symphonia` (pure Rust, no C toolchain, no FFmpeg install) for WAV, FLAC, MP3, OGG/Vorbis,
//! M4A/AAC/ALAC and ADPCM. A codec symphonia does not have - Opus in WebM, the usual shape of a browser or Telegram
//! recording - falls back to an `ffmpeg` subprocess when one can be found; without it the request fails with a
//! message naming the formats that do work, rather than returning silence.
//!
//! Decoding is incremental: packets are decoded, mixed to mono and resampled in blocks as they arrive, so a long
//! upload never holds more than the uploaded bytes plus about a second of PCM. Block boundaries keep the filter's
//! history, so the result matches resampling the whole clip in one pass.

use std::io::Read;
use std::process::{Command, Stdio};

use symphonia::core::audio::GenericAudioBufferRef;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::formats::TrackType;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use tinyasr::lid::resample;

/// What the server was handed.
#[derive(Debug, Clone)]
pub struct AudioInfo {
    pub container: String,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: usize,
    /// Length of the 16 kHz output produced so far.
    pub duration_secs: f32,
    /// How the bytes were turned into PCM.
    pub decoder: Decoder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decoder {
    Symphonia,
    Ffmpeg,
}

impl Decoder {
    pub fn name(self) -> &'static str {
        match self {
            Decoder::Symphonia => "symphonia",
            Decoder::Ffmpeg => "ffmpeg",
        }
    }
}

#[derive(Debug)]
pub enum AudioError {
    /// The container or codec could not be read.
    Unsupported(String),
    /// The bytes are not audio at all.
    Empty,
    /// Decoding stopped partway.
    Decode(String),
    /// Longer than the configured limit.
    TooLong(f32),
    Io(std::io::Error),
}

impl From<std::io::Error> for AudioError {
    fn from(e: std::io::Error) -> Self {
        AudioError::Io(e)
    }
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AudioError::Unsupported(m) => write!(f, "unsupported audio: {m}"),
            AudioError::Empty => write!(f, "the uploaded file is empty"),
            AudioError::Decode(m) => write!(f, "could not decode audio: {m}"),
            AudioError::TooLong(s) => write!(f, "audio is longer than the {s:.0} second limit"),
            AudioError::Io(e) => write!(f, "io error: {e}"),
        }
    }
}

impl std::error::Error for AudioError {}

/// Formats this build decodes natively, for error messages and `/health`.
pub const NATIVE_FORMATS: &str = "wav, flac, mp3, ogg/vorbis, m4a/aac/alac, adpcm wav";

/// Extension -> symphonia probe hint. The content is probed either way; the hint only helps ambiguous files.
fn hint_for(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().trim_start_matches('.') {
        "wav" | "wave" | "bwf" => "wav",
        "flac" => "flac",
        "mp3" => "mp3",
        "m4a" | "mp4" | "aac" | "m4b" => "isomp4",
        "ogg" | "oga" => "ogg",
        "opus" => "ogg",
        "webm" | "weba" | "mkv" => "matroska",
        "mp1" | "mp2" => "mpa",
        _ => return None,
    })
}

/// Samples of 16 kHz output held before [`AudioDecoder::next_block`] hands them over.
const BLOCK_SAMPLES: usize = 16_000;

enum Inner {
    Sym(SymDecoder),
    Ffmpeg { child: std::process::Child, reader: std::io::BufReader<std::process::ChildStdout> },
    Done,
}

struct SymDecoder {
    format: Box<dyn symphonia::core::formats::FormatReader>,
    decoder: Box<dyn symphonia::core::codecs::audio::AudioDecoder>,
    track_id: u32,
}

/// Decodes one upload into 16 kHz mono float, block by block.
pub struct AudioDecoder {
    inner: Inner,
    info: AudioInfo,
    /// Resampled output not handed out yet.
    pending: Vec<f32>,
    /// Mono samples at the source rate, not resampled yet.
    raw: Vec<f32>,
    /// The last `taps` mono samples, so a block's resampling filter has its history.
    history: Vec<f32>,
    taps: usize,
    up: usize,
    down: usize,
    finished: bool,
    emitted: usize,
    max_seconds: f32,
    /// The temporary file the ffmpeg fallback reads, removed on drop.
    temp_input: Option<std::path::PathBuf>,
}

impl AudioDecoder {
    /// Start decoding `bytes`. `filename` only supplies an extension hint.
    pub fn new(bytes: &[u8], filename: Option<&str>, max_seconds: f32) -> Result<AudioDecoder, AudioError> {
        if bytes.is_empty() {
            return Err(AudioError::Empty);
        }
        let ext = filename.and_then(|f| f.rsplit_once('.').map(|(_, e)| e.to_string())).unwrap_or_default();
        match sym_decoder(bytes, &ext) {
            Ok(mut sym) => {
                let (info, shape) = sym.info()?;
                Ok(AudioDecoder {
                    inner: Inner::Sym(sym),
                    info,
                    pending: vec![],
                    raw: vec![],
                    history: vec![],
                    taps: shape.0,
                    up: shape.1,
                    down: shape.2,
                    finished: false,
                    emitted: 0,
                    max_seconds,
                    temp_input: None,
                })
            }
            // No native decoder (Opus in WebM, GSM, ...): try ffmpeg before giving up, and report the native
            // error when that is not available either.
            Err(first) => match ffmpeg_decoder(bytes, max_seconds) {
                Ok(d) => Ok(d),
                Err(_) => Err(first),
            },
        }
    }

    /// Decode the whole upload at once (convenient for short clips and tests).
    pub fn decode_all(&mut self) -> Result<(Vec<f32>, AudioInfo), AudioError> {
        let mut out = Vec::new();
        while let Some(b) = self.next_block()? {
            out.extend_from_slice(&b);
        }
        let info = self.info.clone();
        Ok((out, info))
    }

    pub fn info(&self) -> &AudioInfo {
        &self.info
    }

    /// The next block of 16 kHz mono, or `None` when the stream is exhausted.
    pub fn next_block(&mut self) -> Result<Option<Vec<f32>>, AudioError> {
        if self.finished && self.pending.is_empty() {
            return Ok(None);
        }
        while self.pending.len() < BLOCK_SAMPLES {
            let more = match &mut self.inner {
                Inner::Sym(_) => self.pump_symphonia()?,
                Inner::Ffmpeg { .. } => self.pump_ffmpeg()?,
                Inner::Done => false,
            };
            if !more {
                self.inner = Inner::Done;
                self.finished = true;
                break;
            }
        }
        if self.pending.is_empty() {
            return Ok(None);
        }
        let n = self.pending.len().min(BLOCK_SAMPLES);
        let block: Vec<f32> = self.pending.drain(..n).collect();
        self.emitted += block.len();
        self.info.duration_secs = self.emitted as f32 / 16_000.0;
        if self.max_seconds > 0.0 && self.info.duration_secs > self.max_seconds {
            return Err(AudioError::TooLong(self.max_seconds));
        }
        Ok(Some(block))
    }

    fn pump_symphonia(&mut self) -> Result<bool, AudioError> {
        let mono = match &mut self.inner {
            Inner::Sym(s) => s.next()?,
            _ => return Ok(false),
        };
        match mono {
            Some(m) => {
                self.raw.extend_from_slice(&m);
                if self.raw.len() >= BLOCK_SAMPLES {
                    let out = self.resample_pending(false);
                    self.pending.extend(out);
                }
                Ok(true)
            }
            None => {
                let out = self.resample_pending(true);
                self.pending.extend(out);
                Ok(false)
            }
        }
    }

    fn pump_ffmpeg(&mut self) -> Result<bool, AudioError> {
        let Inner::Ffmpeg { reader, child } = &mut self.inner else { return Ok(false) };
        let mut buf = [0u8; 1 << 15];
        let mut got = 0usize;
        loop {
            match reader.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(AudioError::Io(e)),
            }
            if got == buf.len() {
                break;
            }
        }
        if got == 0 {
            let _ = child.wait();
            return Ok(false);
        }
        for chunk in buf[..got & !3].chunks_exact(4) {
            self.pending.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        Ok(true)
    }

    /// Resample `history + raw`, dropping the outputs that belong to the history region.
    fn resample_pending(&mut self, flush: bool) -> Vec<f32> {
        if self.raw.is_empty() {
            return vec![];
        }
        let combined: Vec<f32> = if self.history.is_empty() {
            std::mem::take(&mut self.raw)
        } else {
            let mut v = Vec::with_capacity(self.history.len() + self.raw.len());
            v.extend_from_slice(&self.history);
            v.extend_from_slice(&self.raw);
            self.raw.clear();
            v
        };
        let had_history = self.taps > 0 && self.history.len() == self.taps;
        let combined_len = combined.len();
        let resampled = if self.info.sample_rate == tinyasr::SAMPLE_RATE {
            resample(&combined, tinyasr::SAMPLE_RATE, tinyasr::SAMPLE_RATE)
        } else {
            resample(&combined, self.info.sample_rate, tinyasr::SAMPLE_RATE)
        };
        // An output whose whole filter window sits inside the history was already produced by the previous block.
        let skip = if had_history {
            let half = self.taps / 2;
            (self.taps + half).saturating_mul(self.up).div_ceil(self.down.max(1))
        } else {
            0
        };
        let out: Vec<f32> = if skip == 0 { resampled } else { resampled.into_iter().skip(skip).collect() };
        let keep = self.taps.min(combined_len);
        self.history = if flush || keep == 0 { vec![] } else { combined[combined_len - keep..].to_vec() };
        out
    }
}

impl SymDecoder {
    fn info(&mut self) -> Result<(AudioInfo, (usize, usize, usize)), AudioError> {
        let params = self.decoder.codec_params();
        let rate = params.sample_rate.unwrap_or(0);
        let channels = params.channels.as_ref().map(|c| c.count()).unwrap_or(0);
        let info = AudioInfo {
            container: self.format.format_info().short_name.to_string(),
            codec: format!("{:?}", params.codec),
            sample_rate: rate,
            channels,
            duration_secs: 0.0,
            decoder: Decoder::Symphonia,
        };
        Ok((info, filter_shape(rate)))
    }

    /// Decode the next packet into mono f32 at the source rate.
    fn next(&mut self) -> Result<Option<Vec<f32>>, AudioError> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(None),
                Err(SymError::IoError(_)) => return Ok(None),
                Err(SymError::DecodeError(m)) => return Err(AudioError::Decode(m.to_string())),
                Err(e) => return Err(AudioError::Decode(e.to_string())),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(buf) => {
                    let mono = to_mono_f32(&buf);
                    if mono.is_empty() {
                        continue;
                    }
                    return Ok(Some(mono));
                }
                // A damaged packet is skipped, the way a player would.
                Err(SymError::IoError(_)) | Err(SymError::DecodeError(_)) | Err(SymError::Unsupported(_)) => continue,
                Err(e) => return Err(AudioError::Decode(e.to_string())),
            }
        }
    }
}

fn sym_decoder(bytes: &[u8], ext: &str) -> Result<SymDecoder, AudioError> {
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes.to_vec())), Default::default());
    let mut hint = Hint::new();
    if let Some(h) = hint_for(ext) {
        hint.with_extension(h);
    }
    let format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| AudioError::Unsupported(format!("{}: {e}", describe(ext))))?;
    let (track_id, params) = {
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| AudioError::Unsupported(format!("{}: no audio track", describe(ext))))?;
        let params = match &track.codec_params {
            Some(symphonia::core::codecs::CodecParameters::Audio(a)) => a.clone(),
            _ => return Err(AudioError::Unsupported(format!("{}: the codec parameters are missing", describe(ext)))),
        };
        (track.id, params)
    };
    let decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(|e| AudioError::Unsupported(format!("{}: {} ({e})", describe(ext), native_hint(ext))))?;
    Ok(SymDecoder { format, decoder, track_id })
}

fn describe(ext: &str) -> String {
    if ext.is_empty() {
        "file".to_string()
    } else {
        format!("{ext} file")
    }
}

fn native_hint(ext: &str) -> String {
    format!("natively supported: {NATIVE_FORMATS}; set `ffmpeg_path` or put ffmpeg on PATH for anything else (a {ext} upload usually needs it)")
}

/// Interleaved samples of any PCM or float format, mixed down to mono.
fn to_mono_f32(buf: &GenericAudioBufferRef<'_>) -> Vec<f32> {
    let n = buf.samples_interleaved();
    if n == 0 {
        return vec![];
    }
    let mut interleaved = vec![0f32; n];
    buf.copy_to_vec_interleaved::<f32>(&mut interleaved);
    let ch = buf.spec().channels().count().max(1);
    if ch == 1 {
        return interleaved;
    }
    let frames = interleaved.len() / ch;
    let mut mono = Vec::with_capacity(frames);
    for f in 0..frames {
        let mut acc = 0.0f32;
        for c in 0..ch {
            acc += interleaved[f * ch + c];
        }
        mono.push(acc / ch as f32);
    }
    mono
}

/// The resampler's tap count and ratio, so block boundaries can be handled without recomputation.
fn filter_shape(rate: u32) -> (usize, usize, usize) {
    if rate == 0 || rate == tinyasr::SAMPLE_RATE {
        return (0, 1, 1);
    }
    let to = tinyasr::SAMPLE_RATE as u64;
    let from = rate as u64;
    let g = gcd(from, to);
    let (up, down) = (to / g, from / g);
    let cutoff = (to as f64 / from as f64).min(1.0);
    let taps = (2.0 * (16.0 / cutoff).ceil()) as usize;
    (taps, up as usize, down as usize)
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 {
        a.max(1)
    } else {
        gcd(b, a % b)
    }
}

// ------------------------------------------------------------------ ffmpeg

/// Where ffmpeg is: `TINYASR_FFMPEG`, then the configured path, then PATH.
pub fn ffmpeg_path(configured: &str) -> Option<std::path::PathBuf> {
    let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    for candidate in [configured, &std::env::var("TINYASR_FFMPEG").unwrap_or_default()].iter() {
        if !candidate.is_empty() {
            let p = std::path::Path::new(candidate);
            if p.is_file() {
                return Some(p.to_path_buf());
            }
        }
    }
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).map(|d| d.join(name)).find(|p| p.is_file())
}

/// Decode with an external ffmpeg: mono 16 kHz float32 straight to our buffers.
fn ffmpeg_decoder(bytes: &[u8], max_seconds: f32) -> Result<AudioDecoder, AudioError> {
    let Some(ff) = ffmpeg_path("") else {
        return Err(AudioError::Unsupported("no native decoder and no ffmpeg on PATH".into()));
    };
    // Some containers need to seek to probe; a temporary file is more reliable than a pipe.
    let mut file = std::env::temp_dir();
    file.push(format!("tinyasr-{}-{}.input", std::process::id(), rand_suffix()));
    std::fs::write(&file, bytes)?;
    let mut cmd = Command::new(ff);
    cmd.arg("-nostdin")
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-i")
        .arg(&file)
        .arg("-map")
        .arg("0:a:0")
        .arg("-f")
        .arg("f32le")
        .arg("-ac")
        .arg("1")
        .arg("-ar")
        .arg(tinyasr::SAMPLE_RATE.to_string())
        .arg("pipe:1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| AudioError::Decode(format!("ffmpeg did not start: {e}")))?;
    let reader = std::io::BufReader::new(child.stdout.take().ok_or_else(|| AudioError::Decode("ffmpeg has no stdout".into()))?);
    let info = AudioInfo {
        container: "external".into(),
        codec: "ffmpeg".into(),
        sample_rate: tinyasr::SAMPLE_RATE,
        channels: 1,
        duration_secs: 0.0,
        decoder: Decoder::Ffmpeg,
    };
    let _ = max_seconds;
    Ok(AudioDecoder {
        inner: Inner::Ffmpeg { child, reader },
        info,
        pending: vec![],
        raw: vec![],
        history: vec![],
        taps: 0,
        up: 1,
        down: 1,
        finished: false,
        emitted: 0,
        max_seconds,
        temp_input: Some(file),
    })
}

fn rand_suffix() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos() as u64 ^ d.as_secs()).unwrap_or(0)
}

impl Drop for AudioDecoder {
    fn drop(&mut self) {
        if let Some(p) = self.temp_input.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Option<Vec<u8>> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures").join(name);
        std::fs::read(p).ok()
    }

    /// Decodes every fixture that is present and reports what came out. Skipped when `../fixtures` is absent.
    #[test]
    #[ignore]
    fn decode_fixtures() {
        for name in ["ar_real.wav", "ar_mixed_real.wav", "jfk.wav", "ar_test.mp3", "ar_test.flac", "ar_test.ogg", "ar_test.m4a", "ar_test.webm", "stereo_48k.wav"] {
            let Some(bytes) = fixture(name) else { continue };
            let mut d = AudioDecoder::new(&bytes, Some(name), 0.0).unwrap_or_else(|e| panic!("{name}: {e}"));
            let (pcm, info) = d.decode_all().unwrap_or_else(|e| panic!("{name}: {e}"));
            let peak = pcm.iter().fold(0.0f32, |a, b| a.max(b.abs()));
            println!(
                "{name}: {} {} @{}Hz x{} -> {:.2}s of 16k mono, peak {peak:.3}, via {}",
                info.container, info.codec, info.sample_rate, info.channels,
                pcm.len() as f32 / 16000.0, info.decoder.name()
            );
            assert!(pcm.len() > 1600, "{name}: too few samples");
            assert!(peak > 0.01, "{name}: silence");
        }
    }
}
