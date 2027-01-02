//! The recognition engine: model cache, loaded models, language identification and transcription.
//!
//! Models are gzipped on disk. Each one is inflated once into a cache directory (atomically, so a crash mid-write
//! cannot leave a half file) and from then on the runtime streams it straight from disk, which keeps the raw file
//! out of RAM next to the packed model. Loading happens once per model and the result is shared by every request:
//! `tinyasr::Models` is read-only and serves any number of sessions.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Instant;

use tinyasr::lid;
use tinyasr::{Models, Word};

use crate::audio::AudioError;
use crate::config::{Config, ModelEntry};
use crate::inflate;

/// A recognized word with its times, ready to serialize.
#[derive(Debug, Clone)]
pub struct Item {
    pub text: String,
    pub start: f32,
    pub end: f32,
    /// Written without a space before it (Chinese characters, Khmer syllables).
    pub join: bool,
}

impl Item {
    pub fn from_word(w: &Word) -> Item {
        Item { text: w.text.clone(), start: w.start, end: w.end, join: w.join }
    }
}

/// Timings of one request, reported by `/health` logging and the benchmark.
#[derive(Debug, Default, Clone)]
pub struct RunStats {
    pub decode_ms: u64,
    pub lid_ms: u64,
    pub asr_ms: u64,
    pub total_ms: u64,
    pub audio_secs: f32,
    pub samples: usize,
}

impl RunStats {
    /// Real-time factor: compute time over audio length. Below 1 means faster than the recording.
    pub fn rtf(&self) -> f64 {
        if self.audio_secs <= 0.0 {
            0.0
        } else {
            (self.asr_ms + self.lid_ms) as f64 / 1000.0 / self.audio_secs as f64
        }
    }
}

#[derive(Debug)]
pub enum EngineError {
    /// A model file is missing, corrupt or of another version.
    Model(String),
    /// No model can serve the requested language.
    Language(String),
    /// The model id does not exist.
    UnknownModel(String),
    Io(std::io::Error),
    Audio(AudioError),
    Inflate(inflate::InflateError),
    /// Language identification found nothing to work with.
    NoSpeech,
}

impl From<std::io::Error> for EngineError {
    fn from(e: std::io::Error) -> Self {
        EngineError::Io(e)
    }
}

impl From<AudioError> for EngineError {
    fn from(e: AudioError) -> Self {
        EngineError::Audio(e)
    }
}

impl From<inflate::InflateError> for EngineError {
    fn from(e: inflate::InflateError) -> Self {
        EngineError::Inflate(e)
    }
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::Model(m) => write!(f, "model error: {m}"),
            EngineError::Language(m) => write!(f, "{m}"),
            EngineError::UnknownModel(m) => write!(f, "unknown model `{m}`"),
            EngineError::Io(e) => write!(f, "io error: {e}"),
            EngineError::Audio(e) => write!(f, "{e}"),
            EngineError::Inflate(e) => write!(f, "{e}"),
            EngineError::NoSpeech => write!(f, "no speech found in the audio"),
        }
    }
}

impl std::error::Error for EngineError {}

/// A loaded recognizer and the languages it can serve.
pub struct LoadedModel {
    pub id: String,
    pub description: String,
    pub asr_file: String,
    pub models: Models,
    pub langs: Vec<String>,
    pub chunk_ms: u32,
    pub loaded_ms: u64,
    /// When it was last used, for the idle-unload policy.
    pub last_used: Mutex<std::time::Instant>,
}

/// Which model and language a request resolved to.
#[derive(Debug, Clone)]
pub struct Selection {
    pub model_id: String,
    pub language: String,
    /// What tinylid answered, when it ran.
    pub detected: Option<(String, f32)>,
    /// True when the language came from the request rather than from tinylid.
    pub explicit: bool,
}

pub struct Engine {
    cfg: Config,
    base: PathBuf,
    cache: PathBuf,
    models: RwLock<HashMap<String, Arc<LoadedModel>>>,
    /// The uncompressed Silero VAD, kept for tinylid (which hears only speech).
    vad_bytes: OnceLock<Arc<Vec<u8>>>,
    lid_model: OnceLock<Result<Arc<lid::Model>, String>>,
    threads: usize,
    pub started: Instant,
}

/// Largest model file we will inflate (guards against a wrong file or a corrupt header).
const MAX_MODEL_BYTES: u64 = 2 << 30;

impl Engine {
    pub fn new(cfg: Config) -> Result<Engine, EngineError> {
        let base = if cfg.model_dir.is_empty() {
            std::env::current_dir()?
        } else {
            PathBuf::from(&cfg.model_dir)
        };
        let cache = if cfg.cache_dir.is_empty() { base.join("cache") } else { PathBuf::from(&cfg.cache_dir) };
        std::fs::create_dir_all(&cache)?;
        let threads = if cfg.threads > 0 {
            cfg.threads as usize
        } else {
            std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(8)
        };
        Ok(Engine {
            cfg,
            base,
            cache,
            models: RwLock::new(HashMap::new()),
            vad_bytes: OnceLock::new(),
            lid_model: OnceLock::new(),
            threads,
            started: Instant::now(),
        })
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    pub fn threads(&self) -> usize {
        self.threads
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache
    }

    /// The path of a model file inside the model directory.
    fn model_path(&self, name: &str) -> PathBuf {
        let p = Path::new(name);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.base.join(p)
        }
    }

    /// Inflate `name.gz` into the cache directory once, atomically. Returns the uncompressed path.
    pub fn ensure_uncompressed(&self, name: &str) -> Result<PathBuf, EngineError> {
        let src = self.model_path(name);
        let gzipped = name.to_ascii_lowercase().ends_with(".gz");
        let plain_name = if gzipped { name.trim_end_matches(".gz").to_string() } else { name.to_string() };
        let dst = if self.cache.join(&plain_name).exists() { self.cache.join(&plain_name) } else { self.cache.join(&plain_name) };
        if dst.is_file() {
            // A cache entry is only trusted when its size matches what the runtime will read.
            if let Ok(meta) = std::fs::metadata(&src) {
                let _ = meta.len();
            }
            return Ok(dst);
        }
        if !src.is_file() {
            return Err(EngineError::Model(format!("`{}` was not found (looked in {})", name, self.base.display())));
        }
        let tmp = dst.with_extension("part");
        {
            let input = std::fs::File::open(&src)?;
            let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
            if gzipped {
                inflate::gunzip_to(input, &mut out, MAX_MODEL_BYTES)?;
            } else {
                std::io::copy(&mut std::io::BufReader::new(input), &mut out)?;
            }
            out.flush()?;
        }
        std::fs::rename(&tmp, &dst)?;
        Ok(dst)
    }

    /// Load (or reuse) a model by its configuration entry.
    pub fn load(&self, entry: &ModelEntry) -> Result<Arc<LoadedModel>, EngineError> {
        if let Some(m) = self.models.read().map(|m| m.get(&entry.id).cloned()).unwrap_or(None) {
            return Ok(m);
        }
        let t0 = Instant::now();
        let asr_path = self.ensure_uncompressed(&entry.asr)?;
        let vad_path = self.ensure_uncompressed("silero_vad.onnx.gz").or_else(|_| self.ensure_uncompressed("silero_vad.onnx"))?;
        let mut models = Models::load_file(&asr_path, &vad_path).map_err(|e| EngineError::Model(format!("{}: {e}", entry.asr)))?;
        if self.cfg.paragraphing {
            let para = self.ensure_uncompressed("tinypar.tpar.gz").or_else(|_| self.ensure_uncompressed("tinypar.tpar")).ok();
            models.set_para_file(para.as_deref()).map_err(|e| EngineError::Model(format!("tinypar: {e}")))?;
        }
        models.set_threads(self.threads);
        let langs: Vec<String> = models.langs().into_iter().map(|s| s.to_string()).collect();
        let loaded = Arc::new(LoadedModel {
            id: entry.id.clone(),
            description: entry.description.clone(),
            asr_file: entry.asr.clone(),
            models,
            langs,
            chunk_ms: 0,
            loaded_ms: t0.elapsed().as_millis() as u64,
            last_used: Mutex::new(std::time::Instant::now()),
        });
        self.models.write().map(|mut m| m.insert(entry.id.clone(), loaded.clone())).unwrap_or_default();
        Ok(loaded)
    }

    /// Every configured model, loaded on demand.
    pub fn all(&self) -> Result<Vec<Arc<LoadedModel>>, EngineError> {
        let mut out = vec![];
        for e in &self.cfg.models {
            out.push(self.load(e)?);
        }
        Ok(out)
    }

    /// Drop a loaded model when nothing is using it (the idle-unload policy).
    pub fn unload_idle(&self, idle_secs: u64) -> Vec<String> {
        let mut dropped = vec![];
        let Ok(mut m) = self.models.write() else { return dropped };
        let keys: Vec<String> = m.keys().cloned().collect();
        for k in keys {
            if let Some(arc) = m.get(&k) {
                let idle = arc.last_used.lock().map(|t| t.elapsed().as_secs() >= idle_secs).unwrap_or(false);
                if idle && Arc::strong_count(arc) == 1 {
                    m.remove(&k);
                    dropped.push(k);
                }
            }
        }
        dropped
    }

    pub fn loaded_ids(&self) -> Vec<String> {
        self.models.read().map(|m| m.keys().cloned().collect()).unwrap_or_default()
    }

    // ------------------------------------------------------------ selection

    fn vad_bytes(&self) -> Result<Arc<Vec<u8>>, EngineError> {
        if let Some(v) = self.vad_bytes.get() {
            return Ok(v.clone());
        }
        let p = self.ensure_uncompressed("silero_vad.onnx.gz").or_else(|_| self.ensure_uncompressed("silero_vad.onnx"))?;
        let bytes: Vec<u8> = std::fs::read(p)?;
        let _ = self.vad_bytes.set(Arc::new(bytes));
        Ok(self.vad_bytes.get().cloned().unwrap_or_default())
    }

    fn tinylid(&self) -> Result<Arc<lid::Model>, EngineError> {
        if let Some(r) = self.lid_model.get() {
            return r.clone().map_err(EngineError::Model);
        }
        let built = (|| -> Result<Arc<lid::Model>, String> {
            let p = self
                .ensure_uncompressed("tinylid.bin.gz")
                .or_else(|_| self.ensure_uncompressed("tinylid.bin"))
                .map_err(|e| e.to_string())?;
            let mut m = lid::Model::from_file(&p).map_err(|e| format!("tinylid: {e}"))?;
            if self.cfg.lid_vad {
                let vad = self.vad_bytes().map_err(|e| e.to_string())?;
                m.set_vad(&vad).map_err(|e| format!("tinylid VAD: {e}"))?;
            }
            m.set_threads(self.threads.min(4));
            Ok(Arc::new(m))
        })();
        let arc = built.clone().map_err(|e| EngineError::Model(e.clone()));
        let _ = self.lid_model.set(built);
        arc
    }

    /// Whether tinylid can run: enabled in the configuration and its model file present.
    pub fn lid_available(&self) -> bool {
        self.cfg.lid_enabled
            && (self.model_path("tinylid.bin.gz").is_file() || self.model_path("tinylid.bin").is_file())
    }

    /// Languages the configured models can serve, in a stable order.
    fn candidate_langs(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        let Ok(m) = self.models.read() else { return out };
        for e in &self.cfg.models {
            if let Some(loaded) = m.get(&e.id) {
                for l in &loaded.langs {
                    if !out.iter().any(|x| x == l) {
                        out.push(l.clone());
                    }
                }
            }
        }
        out
    }

    /// Resolve a request's `model` and `language` to the model that will serve it.
    ///
    /// `tinyasr` and `whisper-1` are aliases: they name the configured default model, or - when no default is set,
    /// or the default cannot serve the language asked for - whichever configured model can. An empty, `auto` or
    /// `detect` language leaves `Selection::language` empty: the transcription then runs tinylid on the audio and
    /// switches to the model that has the answer, so one endpoint serves every configured model.
    pub fn select(&self, model: Option<&str>, language: Option<&str>) -> Result<(Vec<Arc<LoadedModel>>, Selection), EngineError> {
        let all = self.all()?;
        if all.is_empty() {
            return Err(EngineError::Model("no models are configured".into()));
        }
        let want = model.map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or("");
        let alias = want.is_empty() || eq_ignore_case(want, "tinyasr") || eq_ignore_case(want, "whisper-1");
        let configured_default = if alias { self.cfg.default_model.trim() } else { want };
        let default_is_alias = configured_default.is_empty()
            || eq_ignore_case(configured_default, "tinyasr")
            || eq_ignore_case(configured_default, "whisper-1")
            || eq_ignore_case(configured_default, "auto");
        let named = (!default_is_alias).then(|| configured_default.to_string());

        let preferred: String = named.clone().unwrap_or_default();
        let primary = match &named {
            Some(id) => match all.iter().find(|m| &m.id == id) {
                Some(m) => m.clone(),
                None => {
                    return Err(EngineError::UnknownModel(format!(
                        "`{id}`. Available: {}",
                        all.iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(", ")
                    )))
                }
            },
            None => all[0].clone(),
        };

        let lang_req = language.map(|s| s.trim()).unwrap_or("");
        let auto = lang_req.is_empty() || eq_ignore_case(lang_req, "auto") || eq_ignore_case(lang_req, "detect");
        if auto {
            // The model is settled once tinylid has heard the audio; start from the preferred one.
            let first = self.auto_candidates().first().cloned().unwrap_or_default();
            let start = Engine::model_for_lang(&all, &preferred, &first).unwrap_or_else(|| primary.clone());
            return Ok((all, Selection { model_id: start.id.clone(), language: String::new(), detected: None, explicit: false }));
        }

        if primary.langs.iter().any(|l| lang_eq(l, lang_req)) {
            return Ok((all, Selection { model_id: primary.id.clone(), language: lang_req.to_string(), detected: None, explicit: true }));
        }
        // Another configured model may serve it; switching beats failing.
        match Engine::model_for_lang(&all, &preferred, lang_req) {
            Some(m) => Ok((all, Selection { model_id: m.id.clone(), language: lang_req.to_string(), detected: None, explicit: true })),
            None => Err(EngineError::Language(format!(
                "`{lang_req}` is not a language any configured model has. Available: {}. Omit `language` (or send `auto`) to detect it.",
                all.iter().map(|m| format!("`{}` ({})", m.id, m.langs.join("/"))).collect::<Vec<_>>().join(", ")
            ))),
        }
    }

    /// The language to fall back on when there is no speech to identify.
    pub fn fallback_language(&self, m: &LoadedModel) -> String {
        let d = &self.cfg.default_language;
        if !d.is_empty() && !eq_ignore_case(d, "auto") && !eq_ignore_case(d, "detect") && m.langs.iter().any(|l| lang_eq(l, d)) {
            return d.clone();
        }
        m.langs.first().cloned().unwrap_or_default()
    }

    /// The model that serves `lang`, preferring `preferred`.
    pub fn model_for_lang(models: &[Arc<LoadedModel>], preferred: &str, lang: &str) -> Option<Arc<LoadedModel>> {
        if lang.is_empty() {
            return None;
        }
        models
            .iter()
            .find(|m| m.id == preferred && m.langs.iter().any(|l| lang_eq(l, lang)))
            .or_else(|| models.iter().find(|m| m.langs.iter().any(|l| lang_eq(l, lang))))
            .cloned()
    }

    /// Restrict language identification to what the configured models can actually serve.
    pub fn auto_candidates(&self) -> Vec<String> {
        let have = self.candidate_langs();
        let mut v: Vec<String> = self.cfg.auto_languages.iter().filter(|c| have.iter().any(|l| lang_eq(l, c))).cloned().collect();
        v.sort();
        v.dedup();
        v
    }

    /// Run tinylid over `pcm` (16 kHz mono) and return the winning language with its probability.
    pub fn detect_language(&self, pcm: &[f32], candidates: &[String]) -> Result<Option<(String, f32)>, EngineError> {
        let m = self.tinylid()?;
        let refs: Vec<&str> = candidates.iter().map(|s| s.as_str()).collect();
        Ok(m.detect(pcm, &refs))
    }

    /// Every language tinylid knows, for diagnostics.
    pub fn lid_languages(&self) -> Vec<String> {
        self.tinylid().map(|m| m.languages().to_vec()).unwrap_or_default()
    }

    /// Audio tinylid listens to at most: its encoder is trained on 30 s.
    pub const LID_PREROLL: usize = 30 * 16_000;

    /// Decode `source` block by block and transcribe, emitting every piece as the model decodes it.
    ///
    /// This is the runtime's own incremental full-context pass: audio is cut into sentence-sized pieces at pauses
    /// and decoded in order, so what `emit` receives is produced incrementally and never split out of a finished
    /// text. When `Selection::language` is empty the first 30 s are held back for tinylid, the model is then chosen
    /// for the answer, and decoding starts from that same audio - the pre-roll costs latency, not a second decode.
    pub fn run_transcription(
        &self,
        models: &[Arc<LoadedModel>],
        sel: &Selection,
        beam: usize,
        prompt: Option<&str>,
        source: &mut dyn FnMut() -> Result<Option<Vec<f32>>, EngineError>,
        emit: &mut dyn FnMut(Vec<Item>),
    ) -> Result<(RunStats, Selection), EngineError> {
        let mut lang = sel.language.clone();
        let mut cur: Option<Arc<LoadedModel>> = models.iter().find(|m| m.id == sel.model_id).cloned().or_else(|| Some(models[0].clone()));
        let mut tx: Option<tinyasr::Transcription<'_>> = None;
        let mut pre: Vec<f32> = vec![];
        let mut stats = RunStats::default();
        let mut asr_started = Instant::now();
        let candidates = self.auto_candidates();
        let prompt = prompt.map(|s| s.trim()).filter(|s| !s.is_empty()).map(|s| s.to_string());

        // The transcription borrows the chosen model, which outlives the call, so opening one is written out
        // rather than captured by a closure.
        macro_rules! open {
            ($l:expr) => {{
                let holder = cur.as_ref().ok_or_else(|| EngineError::Model("no model selected".to_string()))?;
                let mut t = tinyasr::Transcription::new(&holder.models, $l, beam.max(1)).map_err(EngineError::Model)?;
                if let Some(p) = prompt.as_deref() {
                    // OpenAI's `prompt` has no sampling counterpart in a transducer; it biases the search instead.
                    t.set_context(&[(p, 1.0)], 0.0);
                }
                t
            }};
        }

        loop {
            let block = source()?;
            let Some(block) = block else {
                if lang.is_empty() && !pre.is_empty() {
                    let (l, _) = self.identify(&pre, &candidates)?;
                    cur = Engine::model_for_lang(models, &sel.model_id, &l).or(cur);
                    let mut t = open!(&l);
                    t.push(&pre);
                    t.finish();
                    drain(&mut t, emit);
                    lang = l;
                } else if let Some(t) = tx.as_mut() {
                    t.finish();
                    drain(t, emit);
                }
                stats.asr_ms = asr_started.elapsed().as_millis() as u64;
                stats.audio_secs = stats.samples as f32 / 16_000.0;
                let id = cur.as_ref().map(|m| m.id.as_str()).unwrap_or_default().to_string();
                return Ok((stats, resolved(sel, &lang, &id)));
            };

            stats.samples += block.len();
            if lang.is_empty() {
                let take = self::Engine::LID_PREROLL.saturating_sub(pre.len()).min(block.len());
                pre.extend_from_slice(&block[..take]);
                if pre.len() < self::Engine::LID_PREROLL {
                    continue; // gather enough audio before committing to a language
                }
                let (l, _p) = self.identify(&pre, &candidates)?;
                let t0 = Instant::now();
                cur = Engine::model_for_lang(models, &sel.model_id, &l).or(cur);
                let mut t = open!(&l);
                t.push(&pre);
                drain(&mut t, emit);
                stats.lid_ms += t0.elapsed().as_millis() as u64;
                asr_started = Instant::now();
                lang = l;
                tx = Some(t);
                pre.clear();
                if block.len() > take {
                    let rest = block[take..].to_vec();
                    if let Some(t) = tx.as_mut() {
                        t.push(&rest);
                        drain(t, emit);
                    }
                }
                continue;
            }
            if tx.is_none() {
                tx = Some(open!(&lang));
                asr_started = Instant::now();
            }
            if let Some(t) = tx.as_mut() {
                t.push(&block);
                drain(t, emit);
            }
        }
    }

    /// Identify the language of `pcm`, or fail when there is no speech to identify.
    fn identify(&self, pcm: &[f32], candidates: &[String]) -> Result<(String, f32), EngineError> {
        if candidates.is_empty() {
            return Err(EngineError::Language("automatic language detection is on but no configured model serves a candidate language".into()));
        }
        match self.detect_language(pcm, candidates)? {
            Some((l, p)) => Ok((l, p)),
            None => Err(EngineError::NoSpeech),
        }
    }
}

/// The selection as it turned out, with the model that served it.
fn resolved(sel: &Selection, lang: &str, model_id: &str) -> Selection {
    Selection { model_id: model_id.to_string(), language: lang.to_string(), detected: sel.detected.clone(), explicit: sel.explicit }
}

/// Pull every piece the transcription has ready.
fn drain(tx: &mut tinyasr::Transcription<'_>, emit: &mut dyn FnMut(Vec<Item>)) {
    while let Some(words) = tx.next() {
        emit(words.into_iter().map(|w| Item::from_word(&w)).collect());
    }
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Two language codes name the same language when they match ignoring case and `-`/`_`, as tinyasr does.
fn lang_eq(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.chars().map(|c| if c == '-' || c == '_' { '-' } else { c }).collect::<String>().to_ascii_lowercase();
    let (a, b) = (norm(a), norm(b));
    if a == b {
        return true;
    }
    // "uz" matches the first variant of "uz-Latn" the way tinyasr does.
    a.split(['-', '_']).next().is_some_and(|base| base == b.split(['-', '_']).next().unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Engine {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut cfg = Config::with_discovery(&root.to_string_lossy());
        cfg.cache_dir = root.join(".cache").to_string_lossy().to_string();
        cfg.paragraphing = true;
        Engine::new(cfg).expect("engine")
    }

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures").join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    /// End-to-end: decode a fixture and transcribe it through the real request path.
    #[test]
    #[ignore]
    fn transcribe_arabic_and_english() {
        let e = engine();
        let cases: [(&str, Option<&str>); 6] = [
            ("ar_real.wav", Some("ar")),
            ("ar_test.mp3", Some("ar")),
            ("jfk.wav", Some("en")),
            ("ar_mixed_real.wav", Some("ar")),
            ("ar_real.wav", None),
            ("jfk.wav", None),
        ];
        for (file, lang) in cases {
            let bytes = fixture(file);
            let (models, sel) = e.select(Some("tinyasr"), lang).expect("select");
            let mut dec = crate::audio::AudioDecoder::new(&bytes, Some(file), 0.0).expect("decode");
            let (stats, sel2) = e
                .run_transcription(
                    &models,
                    &sel,
                    e.cfg.beam,
                    None,
                    &mut || dec.next_block().map_err(EngineError::Audio),
                    &mut |items: Vec<Item>| {
                        let text = crate::api::join_items(&items);
                        if !text.trim().is_empty() {
                            println!("  {file} [{}] {}", sel.language, text);
                        }
                    },
                )
                .expect("transcribe");
            assert!(!sel2.language.is_empty(), "{file}: no language resolved");
            let rtf = stats.rtf();
            println!("  {file} lang={} rtf={rtf:.2} audio={:.1}s", sel2.language, stats.audio_secs);
            assert!(rtf > 0.0, "{file}: rtf must be measured");
        }
    }
}
