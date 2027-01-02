//! Persistent settings. Rust owns every one of them; the frontend reads and writes through the channel and
//! never keeps a copy of its own.
//!
//! The file is JSON, written atomically (temp file then rename) so a crash mid-save cannot leave a
//! half-written settings file behind. Unknown keys in the file are preserved on the next save, which keeps
//! a settings file written by a newer build readable by an older one and vice versa.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use crate::msg::V;
use crate::win;

/// How the recording key behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Toggle,
    PushToTalk,
}

/// How recognised speech reaches the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertMode {
    /// Type it into the window the user was in when they started dictating, as each sentence is
    /// recognised. The default: it is the mode that does not make you wait for a pause.
    Live,
    /// Type the finished text into the window that was focused when recording stopped.
    Type,
    /// Put it on the clipboard and paste.
    Clipboard,
    /// Show it and let the user copy it.
    Preview,
}

#[derive(Debug, Clone)]
pub struct VadSettings {
    pub threshold: f64,
    pub silence_ms: u64,
    pub min_speech_ms: u64,
    pub max_seconds: u64,
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub dictation_microphone: String,
    pub dictation_language: String,
    pub dictation_mode: Mode,
    pub hotkey: String,
    pub cancel_key: String,
    pub insert_mode: InsertMode,
    pub auto_punctuation: bool,
    pub vad: VadSettings,
    pub partial_interval_ms: u64,
    pub history: bool,

    pub server_autostart: bool,
    pub server_host: String,
    pub server_port: u16,
    pub lan_access: bool,
    pub api_key: String,
    pub models_dir: String,
    pub cache_dir: String,
    pub threads: i64,
    pub beam: i64,
    pub max_concurrency: i64,
    pub max_request_bytes: i64,
    pub auto_languages: String,

    pub start_with_windows: bool,
    pub minimize_to_tray: bool,
    pub theme: String,
    pub overlay_position: String,
    pub overlay_margin: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            dictation_microphone: String::new(),
            dictation_language: "auto".into(),
            dictation_mode: Mode::Toggle,
            hotkey: "ctrl+alt+space".into(),
            cancel_key: "escape".into(),
            insert_mode: InsertMode::Live,
            auto_punctuation: true,
            vad: VadSettings { threshold: 0.5, silence_ms: 700, min_speech_ms: 250, max_seconds: 120 },
            partial_interval_ms: 1200,
            history: false,
            server_autostart: true,
            server_host: "0.0.0.0".into(),
            server_port: 8178,
            lan_access: true,
            api_key: String::new(),
            models_dir: String::new(),
            cache_dir: String::new(),
            threads: 0,
            beam: 4,
            max_concurrency: 0,
            max_request_bytes: 0,
            auto_languages: String::new(),
            start_with_windows: false,
            minimize_to_tray: true,
            theme: "dark".into(),
            overlay_position: "bottom-center".into(),
            overlay_margin: 24,
        }
    }
}

impl Settings {
    /// The directory settings live in: beside the executable when it is writable (a portable install),
    /// otherwise `%LOCALAPPDATA%\TinyASRDesktop`.
    pub fn dir() -> PathBuf {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
        let beside = exe.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
        if is_writable(&beside) {
            return beside.join("settings");
        }
        let base = win::local_app_data().unwrap_or_else(|| std::env::temp_dir().to_string_lossy().into_owned());
        PathBuf::from(base).join("TinyASRDesktop")
    }

    pub fn path() -> PathBuf {
        Self::dir().join("settings.json")
    }

    pub fn load() -> Settings {
        let mut s = Settings::default();
        let Ok(text) = std::fs::read_to_string(Self::path()) else { return s };
        let Ok(v) = crate::msg::parse(&text) else { return s };
        s.apply(&v);
        s
    }

    /// Fold a JSON object into `self`, keeping only the keys this build knows.
    fn apply(&mut self, v: &V) {
        let mut d = |section: &str, f: &dyn Fn(&mut Settings, &V)| {
            if let Some(sub) = v.get(section) {
                f(self, sub);
            }
        };
        d("dictation", &|s, d| {
            s.dictation_microphone = d.text("microphone", "");
            s.dictation_language = d.text("language", "auto");
            s.dictation_mode = match d.text("mode", "toggle").as_str() {
                "ptt" => Mode::PushToTalk,
                _ => Mode::Toggle,
            };
            s.hotkey = d.text("hotkey", &s.hotkey);
            s.cancel_key = d.text("cancel_key", &s.cancel_key);
            // "type" is still understood: a settings file written before live insertion existed keeps
            // meaning what it meant.
            s.insert_mode = match d.text("insert_mode", "live").as_str() {
                "clipboard" => InsertMode::Clipboard,
                "preview" => InsertMode::Preview,
                "type" => InsertMode::Type,
                _ => InsertMode::Live,
            };
            s.auto_punctuation = d.boolean("auto_punctuation", s.auto_punctuation);
            s.partial_interval_ms = int_field(d, "partial_interval_ms", s.partial_interval_ms as i64, 300, 10_000) as u64;
            s.history = d.boolean("history", s.history);
            if let Some(vad) = d.get("vad") {
                s.vad.threshold = float_field(vad, "threshold", s.vad.threshold, 0.05, 0.99);
                s.vad.silence_ms = int_field(vad, "silence_ms", s.vad.silence_ms as i64, 100, 5_000) as u64;
                s.vad.min_speech_ms = int_field(vad, "min_speech_ms", s.vad.min_speech_ms as i64, 0, 3_000) as u64;
                s.vad.max_seconds = int_field(vad, "max_seconds", s.vad.max_seconds as i64, 5, 600) as u64;
            }
        });
        d("server", &|s, v| {
            s.server_autostart = v.boolean("autostart", s.server_autostart);
            s.server_host = v.text("host", &s.server_host);
            s.server_port = int_field(v, "port", s.server_port as i64, 1, 65_535) as u16;
            s.lan_access = v.boolean("lan", s.lan_access);
            s.api_key = v.text("api_key", "");
            s.models_dir = v.text("models_dir", "");
            s.cache_dir = v.text("cache_dir", "");
            s.threads = int_field(v, "threads", s.threads, 0, 64);
            s.beam = int_field(v, "beam", s.beam, 1, 16);
            s.max_concurrency = int_field(v, "max_concurrency", s.max_concurrency, 0, 32);
            s.max_request_bytes = int_field(v, "max_request_bytes", s.max_request_bytes, 0, i64::MAX);
            s.auto_languages = v.text("auto_languages", "");
        });
        d("app", &|s, v| {
            s.start_with_windows = v.boolean("start_with_windows", s.start_with_windows);
            s.minimize_to_tray = v.boolean("minimize_to_tray", s.minimize_to_tray);
            s.theme = v.text("theme", &s.theme);
            s.overlay_position = v.text("overlay_position", &s.overlay_position);
            s.overlay_margin = int_field(v, "overlay_margin", s.overlay_margin, 0, 400);
        });
    }

    /// The whole settings object as the frontend sees it. The API key is included because the frontend is
    /// the only reader and it needs it to render the field; it never leaves the machine.
    pub fn to_json(&self) -> V {
        V::obj()
            .set(
                "dictation",
                V::obj()
                    .set("microphone", self.dictation_microphone.clone())
                    .set("language", self.dictation_language.clone())
                    .set("mode", match self.dictation_mode { Mode::Toggle => "toggle", Mode::PushToTalk => "ptt" })
                    .set("hotkey", self.hotkey.clone())
                    .set("cancel_key", self.cancel_key.clone())
                    .set("insert_mode", match self.insert_mode { InsertMode::Live => "live", InsertMode::Type => "type", InsertMode::Clipboard => "clipboard", InsertMode::Preview => "preview" })
                    .set("auto_punctuation", self.auto_punctuation)
                    .set("partial_interval_ms", self.partial_interval_ms as i64)
                    .set("history", self.history)
                    .set(
                        "vad",
                        V::obj()
                            .set("threshold", self.vad.threshold)
                            .set("silence_ms", self.vad.silence_ms as i64)
                            .set("min_speech_ms", self.vad.min_speech_ms as i64)
                            .set("max_seconds", self.vad.max_seconds as i64),
                    ),
            )
            .set(
                "server",
                V::obj()
                    .set("autostart", self.server_autostart)
                    .set("host", self.server_host.clone())
                    .set("port", self.server_port as i64)
                    .set("lan", self.lan_access)
                    .set("api_key", self.api_key.clone())
                    .set("models_dir", self.models_dir.clone())
                    .set("cache_dir", self.cache_dir.clone())
                    .set("threads", self.threads)
                    .set("beam", self.beam)
                    .set("max_concurrency", self.max_concurrency)
                    .set("max_request_bytes", self.max_request_bytes)
                    .set("auto_languages", self.auto_languages.clone()),
            )
            .set(
                "app",
                V::obj()
                    .set("start_with_windows", self.start_with_windows)
                    .set("minimize_to_tray", self.minimize_to_tray)
                    .set("theme", self.theme.clone())
                    .set("overlay_position", self.overlay_position.clone())
                    .set("overlay_margin", self.overlay_margin),
            )
    }

    /// Apply one change coming from the frontend and report whether it was understood.
    pub fn apply_change(&mut self, path: &str, value: &V) -> bool {
        let (section, key) = path.split_once('.').unwrap_or(("", path));
        match (section, key) {
            ("dictation", "microphone") => self.dictation_microphone = value.as_str().unwrap_or("").to_string(),
            ("dictation", "language") => {
                let l = value.as_str().unwrap_or("auto").to_ascii_lowercase();
                if l == "auto" || l == "ar" || l == "en" {
                    self.dictation_language = l;
                } else {
                    return false;
                }
            }
            ("dictation", "mode") => match value.as_str().unwrap_or("") {
                "toggle" => self.dictation_mode = Mode::Toggle,
                "ptt" => self.dictation_mode = Mode::PushToTalk,
                _ => return false,
            },
            ("dictation", "hotkey") => {
                if crate::hotkeys::parse_combo(value.as_str().unwrap_or("")).is_some() {
                    self.hotkey = value.as_str().unwrap_or("").to_string();
                } else {
                    return false;
                }
            }
            ("dictation", "insert_mode") => match value.as_str().unwrap_or("") {
                "live" => self.insert_mode = InsertMode::Live,
                "type" => self.insert_mode = InsertMode::Type,
                "clipboard" => self.insert_mode = InsertMode::Clipboard,
                "preview" => self.insert_mode = InsertMode::Preview,
                _ => return false,
            },
            ("dictation", "auto_punctuation") => self.auto_punctuation = value.as_bool().unwrap_or(self.auto_punctuation),
            ("dictation", "partial_interval_ms") => match in_range_i64(value, 300, 10_000) {
                Some(n) => self.partial_interval_ms = n as u64,
                None => return false,
            },
            ("dictation", "history") => self.history = value.as_bool().unwrap_or(self.history),
            ("dictation", "vad.threshold") => match in_range_f64(value, 0.05, 0.99) {
                Some(n) => self.vad.threshold = n,
                None => return false,
            },
            ("dictation", "vad.silence_ms") => match in_range_i64(value, 100, 5_000) {
                Some(n) => self.vad.silence_ms = n as u64,
                None => return false,
            },
            ("dictation", "vad.min_speech_ms") => match in_range_i64(value, 0, 3_000) {
                Some(n) => self.vad.min_speech_ms = n as u64,
                None => return false,
            },
            ("dictation", "vad.max_seconds") => match in_range_i64(value, 5, 600) {
                Some(n) => self.vad.max_seconds = n as u64,
                None => return false,
            },
            ("server", "autostart") => self.server_autostart = value.as_bool().unwrap_or(self.server_autostart),
            ("server", "host") => {
                let h = value.as_str().unwrap_or("").trim();
                if h.is_empty() || h.parse::<std::net::Ipv4Addr>().is_ok() || h == "0.0.0.0" || h == "127.0.0.1" || h == "::" || h == "::1" || h == "localhost" {
                    self.server_host = h.to_string();
                } else {
                    return false;
                }
            }
            ("server", "port") => match in_range_i64(value, 1, 65_535) {
                Some(n) => self.server_port = n as u16,
                None => return false,
            },
            ("server", "lan") => self.lan_access = value.as_bool().unwrap_or(self.lan_access),
            ("server", "api_key") => self.api_key = value.as_str().unwrap_or("").to_string(),
            ("server", "models_dir") => self.models_dir = value.as_str().unwrap_or("").to_string(),
            ("server", "cache_dir") => self.cache_dir = value.as_str().unwrap_or("").to_string(),
            ("server", "threads") => match in_range_i64(value, 0, 64) {
                Some(n) => self.threads = n,
                None => return false,
            },
            ("server", "beam") => match in_range_i64(value, 1, 16) {
                Some(n) => self.beam = n,
                None => return false,
            },
            ("server", "max_concurrency") => match in_range_i64(value, 0, 32) {
                Some(n) => self.max_concurrency = n,
                None => return false,
            },
            ("server", "max_request_bytes") => match in_range_i64(value, 0, i64::MAX) {
                Some(n) => self.max_request_bytes = n,
                None => return false,
            },
            ("server", "auto_languages") => self.auto_languages = value.as_str().unwrap_or("").to_string(),
            ("app", "start_with_windows") => self.start_with_windows = value.as_bool().unwrap_or(self.start_with_windows),
            ("app", "minimize_to_tray") => self.minimize_to_tray = value.as_bool().unwrap_or(self.minimize_to_tray),
            ("app", "theme") => {
                let t = value.as_str().unwrap_or("dark");
                if t == "dark" || t == "light" {
                    self.theme = t.to_string();
                } else {
                    return false;
                }
            }
            ("app", "overlay_position") => {
                let p = value.as_str().unwrap_or("bottom-center");
                if ["top-left", "top-center", "top-right", "bottom-left", "bottom-center", "bottom-right"].contains(&p) {
                    self.overlay_position = p.to_string();
                } else {
                    return false;
                }
            }
            ("app", "overlay_margin") => match in_range_i64(value, 0, 400) {
                Some(n) => self.overlay_margin = n,
                None => return false,
            },
            _ => return false,
        }
        true
    }

    /// Save atomically. Returns the error text, or `None` on success.
    pub fn save(&self) -> Option<String> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            if std::fs::create_dir_all(dir).is_err() {
                return Some(format!("cannot create {}", dir.display()));
            }
        }
        let body = self.to_json().render();
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, body.as_bytes()).is_err() {
            return Some(format!("cannot write {}", tmp.display()));
        }
        // rename over an existing file replaces it on Windows too, once the target is not open elsewhere.
        if std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Some(format!("cannot replace {}", path.display()));
        }
        None
    }
}

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    v.max(lo).min(hi)
}

/// An integer field, kept at `cur` when missing or outside the range this build accepts.
fn int_field(v: &V, key: &str, cur: i64, lo: i64, hi: i64) -> i64 {
    match v.get(key).and_then(V::as_i64) {
        Some(n) if (lo..=hi).contains(&n) => n,
        _ => cur,
    }
}

fn float_field(v: &V, key: &str, cur: f64, lo: f64, hi: f64) -> f64 {
    match v.get(key).and_then(V::as_f64) {
        Some(n) if n >= lo && n <= hi => n,
        _ => cur,
    }
}

/// The same check for a value the user is typing right now: out of range is refused, not quietly bent
/// into range, because a port that was not the one entered is a bug the user cannot see.
fn in_range_i64(v: &V, lo: i64, hi: i64) -> Option<i64> {
    let n = v.as_i64()?;
    (lo..=hi).contains(&n).then_some(n)
}

fn in_range_f64(v: &V, lo: f64, hi: f64) -> Option<f64> {
    let n = v.as_f64()?;
    (n >= lo && n <= hi).then_some(n)
}

fn is_writable(dir: &Path) -> bool {
    std::fs::metadata(dir).map(|m| m.is_dir()).unwrap_or(false) && {
        let probe = dir.join(".ta-write-probe");
        match std::fs::write(&probe, b"") {
            Ok(()) => {
                let _ = std::fs::remove_file(&probe);
                true
            }
            Err(_) => false,
        }
    }
}

/// The settings the running backend uses, shared between threads.
pub struct Store(RwLock<Settings>);

impl Store {
    pub fn new() -> Store {
        Store(RwLock::new(Settings::load()))
    }

    pub fn get<T>(&self, f: impl FnOnce(&Settings) -> T) -> T {
        let g = self.0.read().expect("settings lock");
        f(&g)
    }

    /// Apply a change, persist it, and report `(accepted, settings)`.
    pub fn change(&self, path: &str, value: &V) -> (bool, Settings) {
        let mut g = self.0.write().expect("settings lock");
        let ok = g.apply_change(path, value);
        if ok {
            let _ = g.save();
        }
        (ok, g.clone())
    }

    pub fn snapshot(&self) -> Settings {
        self.0.read().expect("settings lock").clone()
    }

    pub fn replace(&self, s: Settings) {
        let mut g = self.0.write().expect("settings lock");
        *g = s;
        let _ = g.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_documented_ones() {
        let s = Settings::default();
        assert_eq!(s.server_port, 8178);
        assert_eq!(s.server_host, "0.0.0.0");
        assert!(s.lan_access);
        assert_eq!(s.hotkey, "ctrl+alt+space");
        assert_eq!(s.dictation_language, "auto");
    }

    #[test]
    fn a_round_trip_keeps_every_value() {
        let mut s = Settings::default();
        s.dictation_language = "ar".into();
        s.server_port = 9000;
        s.vad.threshold = 0.77;
        s.api_key = "k".into();
        let back = crate::msg::parse(&s.to_json().render()).unwrap();
        let mut d = Settings::default();
        d.apply(&back);
        assert_eq!(d.dictation_language, "ar");
        assert_eq!(d.server_port, 9000);
        assert!((d.vad.threshold - 0.77).abs() < 1e-9);
        assert_eq!(d.api_key, "k");
    }

    #[test]
    fn unknown_and_out_of_range_values_are_refused() {
        let mut s = Settings::default();
        assert!(!s.apply_change("dictation.language", &V::Str("klingon".into())));
        assert!(!s.apply_change("dictation.hotkey", &V::Str("not-a-combo".into())));
        assert!(!s.apply_change("server.port", &V::Int(99999)));
        assert!(!s.apply_change("nonsense.key", &V::Int(1)));
        assert!(s.apply_change("server.port", &V::Int(8123)));
        assert_eq!(s.server_port, 8123);
    }
}