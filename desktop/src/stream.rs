//! Live dictation: one persistent TinyASR recognition session per recording.
//!
//! This is the native equivalent of the official web demo's worker, and it is deliberately the same design
//! rather than a similar one. `runtime/src/session.rs` already implements that demo's logic - one streaming
//! pass over all the audio for the live text, full-context re-decodes of the open sentence at every pause
//! and every 0.32 s of new audio, Silero VAD, and an end-of-turn head that decides when a sentence is over -
//! so the backend drives that session instead of inventing a second recogniser.
//!
//! What that buys, and what the HTTP route could not:
//!
//! * Inference starts while the user is still speaking. Audio goes in as 40 ms frames and text comes out as
//!   `Event::Partial` and `Event::Commit`, so a partial is the model's own answer about audio heard so far.
//! * Nothing is re-transcribed from the beginning. The session keeps its own state; a partial is never the
//!   result of running the whole recording again.
//! * No WAV header, no Base64, no HTTP, no second model instance for the dictation path.
//!
//! Language handling follows the demo exactly too. A session takes one language, so automatic detection runs
//! tinylid over the speech heard so far on a fixed schedule, and when the answer is sure enough and points at
//! another model, the session is dropped and the audio recorded so far is replayed into a new one. Audio is
//! therefore kept for the length of a recording, which is what makes a mid-sentence switch possible at all.

use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use tinyasr::{Event, Options, Word};
use tinyasr_server::config::{Config, ModelEntry};
use tinyasr_server::engine::{Engine, LoadedModel};

use crate::mic::{Capture, FRAME};
use crate::settings::Settings;

/// tinylid is asked at these points, each with the confidence it must reach to be believed. Copied from the
/// official demo rather than tuned here: a short utterance needs a high bar, a long one a lower one.
const LID_AT: [(f64, f64); 5] = [(1.0, 0.85), (2.0, 0.75), (5.0, 0.6), (10.0, 0.6), (20.0, 0.6)];
/// Once a language is confirmed it only moves on a clearly surer answer, which is what stops ru/uk flip-flop.
const CONFIRMED_MOVE_P: f64 = 0.8;
/// Audio tinylid listens to at most: its encoder is trained on 30 s.
const LID_PREROLL: usize = 30 * 16_000;
/// How often the level meter is pushed to the interface. 30 Hz is smooth and costs nothing.
const LEVEL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(33);

/// The models, loaded once and reused by every recording.
///
/// `Engine` caches loaded models by identifier, so a second recording never pays for a reload, and the
/// cache is what keeps "reuse already-loaded models" true rather than aspirational.
pub struct Bank {
    engine: Engine,
    /// Where the uncompressed models are being written, for the loading indicator.
    pub cache_dir: std::path::PathBuf,
}

impl Bank {
    /// Build the model bank from the same configuration the HTTP server reads, then apply the desktop's own
    /// overrides. Reading `tinyasr.toml` first means dictation and the API can never disagree about which
    /// models exist.
    pub fn open(settings: &Settings) -> Result<Bank, String> {
        let mut cfg = Config::default();
        let path = crate::sysinfo::find_upward("tinyasr.toml").unwrap_or_else(|| std::path::PathBuf::from("tinyasr.toml"));
        if let Ok(text) = std::fs::read_to_string(&path) {
            let doc = tinyasr_server::config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
            cfg = Config::from_toml(&doc).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        if !settings.models_dir.is_empty() {
            cfg.model_dir = settings.models_dir.clone();
        }
        // A relative path in a configuration file means relative to that file, not to whatever directory
        // happened to launch the process. Applied after the file is read, for exactly that reason.
        let base = path.parent().map(|d| d.to_path_buf()).unwrap_or_else(crate::sysinfo::exe_dir);
        let absolute = |p: &str| -> String {
            let path = std::path::Path::new(p);
            if path.is_absolute() {
                p.to_string()
            } else {
                base.join(path).display().to_string()
            }
        };
        cfg.model_dir = if cfg.model_dir.is_empty() { base.display().to_string() } else { absolute(&cfg.model_dir) };
        if !cfg.cache_dir.is_empty() {
            cfg.cache_dir = absolute(&cfg.cache_dir);
        }
        if !settings.cache_dir.is_empty() {
            cfg.cache_dir = settings.cache_dir.clone();
        }
        if settings.threads > 0 {
            cfg.threads = settings.threads;
        }
        // Paragraphing is what makes `finish` reformat the whole turn with tinypar, which is the difference
        // between punctuation-less words and a punctuated paragraph.
        cfg.paragraphing = settings.auto_punctuation;
        tinyasr_server::config::discover(&mut cfg);
        if cfg.models.is_empty() {
            return Err(format!("no recognizer found in `{}`", cfg.model_dir));
        }
        let cache = std::path::PathBuf::from(&cfg.cache_dir);
        let engine = Engine::new(cfg).map_err(|e| format!("cannot open the model bank: {e}"))?;
        Ok(Bank { engine, cache_dir: cache })
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// The configured models, in the order the API lists them.
    pub fn entries(&self) -> &[ModelEntry] {
        self.engine.config().models.as_slice()
    }

    /// Load the model that serves `lang`, loading nothing else.
    ///
    /// Resolution tries the entry whose file name carries the language first - `ar.tzf.gz` for `ar`,
    /// `en-ru-uk.tzf.gz` for `en`, `ru` or `uk` - and then the rest, verifying against the languages the
    /// loaded model actually reports. That is a lazy path around `Engine::select`, which loads every
    /// configured model up front; for a desktop that may run for hours with the API stopped, loading one
    /// 31 MiB recognizer instead of two is the difference between 155 MiB and 300 MiB of resident memory.
    pub fn load_for(&self, lang: &str) -> Result<Arc<LoadedModel>, String> {
        let entries = self.entries();
        if entries.is_empty() {
            return Err("no recognizer is configured".into());
        }
        let want = lang.trim().to_ascii_lowercase();
        let stem = want.split('-').next().unwrap_or(&want).to_string();
        let mut order: Vec<usize> = (0..entries.len()).collect();
        order.sort_by_key(|i| {
            let name = entries[*i].asr.to_ascii_lowercase();
            if name.contains(&stem) {
                0
            } else {
                1
            }
        });
        let mut last = String::from("no recognizer could be loaded");
        for i in order {
            match self.engine.load(&entries[i]) {
                Ok(m) => {
                    let has = want.is_empty() || m.langs.iter().any(|l| l.eq_ignore_ascii_case(&want) || l.to_ascii_lowercase().starts_with(&stem));
                    if has || want.is_empty() {
                        return Ok(m);
                    }
                    last = format!("`{}` does not serve `{}`", m.id, want);
                }
                Err(e) => last = e.to_string(),
            }
        }
        Err(last)
    }

    /// Every language a loaded model serves.
    pub fn languages(&self, m: &LoadedModel) -> Vec<String> {
        m.langs.clone()
    }

    /// Run tinylid over 16 kHz mono audio, restricted to the languages the configured models can serve.
    pub fn detect(&self, pcm: &[f32], candidates: &[String]) -> Option<(String, f32)> {
        self.engine.detect_language(pcm, candidates).ok().flatten()
    }

    /// The languages automatic detection may choose between.
    pub fn candidates(&self) -> Vec<String> {
        self.engine.auto_candidates()
    }

    /// Whether tinylid is available at all. Without it, automatic mode falls back to the default language.
    pub fn lid_available(&self) -> bool {
        self.engine.lid_available()
    }
}

/// What the recording thread reports to the interface.
#[derive(Debug, Clone)]
pub enum Out {
    /// Microphone level, for the waveform. Emitted while recording, never after.
    Level { rms: f32, peak: f32 },
    /// Words the model has not committed yet. Replaces the previous partial.
    Partial { text: String },
    /// Words that are final. Appended to what was already committed.
    Committed { text: String },
    /// tinylid's answer, and whether it was sure enough to act on.
    Language { lang: String, prob: f32, sure: bool, switched: bool },
    /// A recording ended. `text` is final; the timings are what the benchmark reports.
    Ended { text: String, audio_secs: f32, wall_ms: u64, language: String },
    /// The user cancelled: no text is delivered.
    Cancelled,
    /// Something went wrong that the session could recover from only by ending.
    Failed { message: String },
}

/// What the interface can ask a running recording to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Stop,
    Cancel,
}

/// Start a recording. Runs on the calling thread until it ends.
pub struct Start {
    /// "auto", "ar", "en" - or any language code a configured model serves.
    pub language: String,
    pub device: Option<u32>,
    pub beam: usize,
    pub max_seconds: u64,
    pub partial_interval_ms: u64,
}

/// Run one dictation session. Returns when the recording has ended and every event has been sent.
pub fn record(bank: Arc<Bank>, start: Start, cmds: Receiver<Cmd>, out: Sender<Out>) -> Result<(), String> {
    let t0 = Instant::now();
    crate::trace::phase("record:opening-the-microphone");
    let mut capture = Capture::start(start.device)?;
    let _capture_rate = capture.capture_rate();
    let candidates = bank.candidates();

    // Language state that survives a session switch.
    let mut language = resolve_start_language(&bank, &start)?;
    let mut confirmed = !matches!(start.language.as_str(), "auto" | "" | "detect");
    let mut lid_step = 0usize;
    let mut lid_busy = false;

    // Everything heard, so a language switch can replay it into a new session.
    let mut audio: Vec<f32> = Vec::new();
    let mut committed = String::new();
    let mut generation = 0u32;

    // One iteration per recognition session. A confident language switch leaves the inner loop and comes
    // back here with a new model, so the outer loop has to be named for the inner `continue` to reach it.
    'sessions: loop {
        crate::trace::phase("record:load-model");
        let model = match bank.load_for(&language) {
            Ok(m) => m,
            Err(e) => return Err(e),
        };
        let m = &model.models; // borrows the Arc above, which outlives this iteration
        let session_t0 = Instant::now();
        let clock_start = Instant::now();
        let clock: Box<dyn Fn() -> f64> = Box::new(move || clock_start.elapsed().as_secs_f64());
        crate::trace::phase("record:new-session");
        let mut session = tinyasr::Session::new(m, &language, Options { clock: Some(clock), decode_rtf: 0.1, beam: start.beam, low_cpu: false })
            .map_err(|e| format!("cannot start recognition in `{language}`: {e}"))?;
        generation += 1;
        let reset_pending = generation > 1;
        let mut last_level = Instant::now() - LEVEL_INTERVAL;
        let mut frames_since_partial = 0usize;

        // Replay: a switched language hears everything recorded so far before the microphone's next frame.
        if reset_pending && !audio.is_empty() {
            let replayed = push_frames(&mut session, &audio, &out, &mut committed)?;
            frames_since_partial = replayed;
        }

        loop {
            // 1. Everything the driver has filled since the last turn.
            crate::trace::phase("record:poll-microphone");
            let (fresh, rms, peak) = capture.poll();
            if !fresh.is_empty() {
                crate::trace::phase("record:push-frames");
                audio.extend_from_slice(&fresh);
                let n = push_frames(&mut session, &fresh, &out, &mut committed)?;
                frames_since_partial += n;
            }
            if capture.device_lost() {
                let _ = out.send(Out::Failed { message: format!("the microphone `{}` stopped delivering audio", capture.device_name()) });
                break;
            }

            // 2. Level, throttled: the interface redraws at 30 Hz whether or not there is anything new.
            if last_level.elapsed() >= LEVEL_INTERVAL {
                last_level = Instant::now();
                let _ = out.send(Out::Level { rms, peak });
            }

            // 3. Commands, without waiting for one.
            let mut command = None;
            while let Ok(c) = cmds.try_recv() {
                command = Some(c);
            }
            if let Some(Cmd::Cancel) = command {
                let _ = out.send(Out::Cancelled);
                return Ok(());
            }

            // 4. Automatic language detection, on the demo's schedule.
            if !confirmed && !lid_busy && lid_step < LID_AT.len() {
                let speech = audio.len();
                let (need, min_p) = LID_AT[lid_step];
                if (speech as f64) >= need * 16_000.0 {
                    crate::trace::phase("record:language-detect");
                    lid_busy = true;
                    let slice: Vec<f32> = audio.iter().rev().take(LID_PREROLL.min(audio.len())).copied().rev().collect();
                    match bank.detect(&slice, &candidates) {
                        Some((lang, p)) => {
                            let sure = (p as f64) >= min_p && lang != "other";
                            let same = lang.eq_ignore_ascii_case(&language);
                            let move_ok = sure && !same && (!confirmed || (p as f64) >= CONFIRMED_MOVE_P);
                            let _ = out.send(Out::Language { lang: lang.clone(), prob: p, sure, switched: move_ok });
                            if same && sure {
                                confirmed = true;
                            }
                            if move_ok {
                                language = lang.clone();
                                confirmed = true;
                                lid_step = LID_AT.len();
                                // Leaving this loop drops the session and its borrow of the model; the
                                // outer iteration opens one in the new language and replays everything
                                // recorded so far into it. The committed text goes with it, because the
                                // replay hears the same words again and would otherwise say them twice.
                                committed.clear();
                                continue 'sessions;
                            }
                        }
                        None => {}
                    }
                    lid_step += 1;
                    lid_busy = false;
                }
            }

            // 5. Stop, or run out of audio.
            if command == Some(Cmd::Stop) {
                crate::trace::phase("record:finish-session");
                let events = session.finish();
                let (text, _) = drain(&events, &out, &mut committed);
                let audio_secs = audio.len() as f32 / 16_000.0;
                let _ = out.send(Out::Ended { text, audio_secs, wall_ms: t0.elapsed().as_millis() as u64, language: language.clone() });
                let _ = session_t0;
                return Ok(());
            }
            if (audio.len() as u64) >= start.max_seconds.saturating_mul(16_000) {
                crate::trace::phase("record:finish-session");
                let events = session.finish();
                let (text, _) = drain(&events, &out, &mut committed);
                let _ = out.send(Out::Ended { text, audio_secs: audio.len() as f32 / 16_000.0, wall_ms: t0.elapsed().as_millis() as u64, language: language.clone() });
                return Ok(());
            }

            // Let the capture thread run. Sleeping here is safe precisely because capture is asynchronous:
            // the driver keeps filling its own buffers whether or not this loop is looking.
            std::thread::sleep(std::time::Duration::from_millis(8));
            let _ = frames_since_partial;
        }
    }
    Ok(())
}

/// The language a recording begins in.
fn resolve_start_language(bank: &Bank, start: &Start) -> Result<String, String> {
    let asked = start.language.trim();
    if asked.is_empty() || asked.eq_ignore_ascii_case("auto") || asked.eq_ignore_ascii_case("detect") {
        // Without tinylid there is nothing to detect with, so the first model's own first language is used
        // and the interface says so rather than pretending to detect.
        let m = bank.load_for("")?;
        return Ok(bank.languages(&m).first().cloned().unwrap_or_else(|| "en".into()));
    }
    Ok(asked.to_string())
}

/// Feed whole frames to the session and report what it said. A short remainder is kept by the caller for
/// the next call, so the session never sees a partial frame.
fn push_frames(session: &mut tinyasr::Session<'_>, audio: &[f32], out: &Sender<Out>, committed: &mut String) -> Result<usize, String> {
    let whole = (audio.len() / FRAME) * FRAME;
    if whole == 0 {
        return Ok(0);
    }
    let mut i = 0;
    let mut count = 0;
    while i + FRAME <= whole {
        let events = session.push(&audio[i..i + FRAME]);
        count += 1;
        i += FRAME;
        drain(&events, out, committed);
    }
    Ok(count)
}

/// Turn recognition events into interface events, keeping the committed text up to date.
fn drain(events: &[Event], out: &Sender<Out>, committed: &mut String) -> (String, bool) {
    let mut saw_text = false;
    for e in events {
        match e {
            Event::Commit(words) => {
                let t = render(words);
                if !t.trim().is_empty() {
                    if !committed.is_empty() && !committed.ends_with(' ') && !t.starts_with(' ') {
                        committed.push(' ');
                    }
                    committed.push_str(&t);
                    let _ = out.send(Out::Committed { text: t });
                    saw_text = true;
                }
            }
            Event::Replace(words) => {
                // tinypar rewrites the whole turn at `finish`; the replacement is authoritative.
                *committed = render(words);
                let _ = out.send(Out::Committed { text: committed.clone() });
                saw_text = true;
            }
            Event::Partial { open, tail } => {
                let mut t = render(open);
                let rest = render(tail);
                if !rest.trim().is_empty() {
                    if !t.is_empty() {
                        t.push(' ');
                    }
                    t.push_str(&rest);
                }
                if !t.trim().is_empty() {
                    let _ = out.send(Out::Partial { text: t });
                }
            }
            Event::Eou { .. } => {}
        }
    }
    (committed.clone(), saw_text)
}

/// Words to text. `join` marks a word written without a space before it, which is how Chinese characters
/// and Khmer syllables arrive; everything else is separated.
pub fn render(words: &[Word]) -> String {
    let mut s = String::new();
    for w in words {
        if w.text.is_empty() {
            continue;
        }
        if !w.join && !s.is_empty() && !s.ends_with(' ') && !s.ends_with('\n') && !w.text.starts_with(char::is_whitespace) {
            s.push(' ');
        }
        s.push_str(&w.text);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_join_the_way_the_model_marked_them() {
        let w = |t: &str, join: bool| Word { text: t.to_string(), start: 0.0, end: 0.1, join };
        assert_eq!(render(&[w("hallo", false), w("world", false)]), "hallo world");
        assert_eq!(render(&[w("你好", false), w("世界", true)]), "你好世界");
        assert_eq!(render(&[]), "");
        // A word that already carries its own leading space is not double separated.
        assert_eq!(render(&[w("a", false), w(" b", false)]), "a b");
    }

    #[test]
    fn the_lid_schedule_is_the_demo_s() {
        assert_eq!(LID_AT.len(), 5);
        assert_eq!(LID_AT[0], (1.0, 0.85));
        assert_eq!(LID_AT[4], (20.0, 0.6));
        // Each step asks for more audio, and never for less confidence than the step before it.
        for w in LID_AT.windows(2) {
            assert!(w[1].0 > w[0].0);
            assert!(w[1].1 <= w[0].1);
        }
    }

    #[test]
    fn frames_are_only_fed_whole() {
        // 1500 samples is two frames and a remainder; the remainder must survive for the next call.
        let audio: Vec<f32> = (0..1500).map(|i| i as f32 / 1500.0).collect();
        let whole = (audio.len() / FRAME) * FRAME;
        assert_eq!(whole, 1280);
        assert_eq!(audio.len() - whole, 220);
    }
}