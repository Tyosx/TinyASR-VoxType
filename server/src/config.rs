//! Configuration: a small TOML-subset parser plus the server's settings.
//!
//! Only the subset a server configuration needs is supported - comments, `[section]`, `[[array]]`, and string,
//! integer, float, boolean and single-line array values - which keeps the executable free of a TOML/serde stack.
//! Anything outside the subset is reported with the line it is on instead of being guessed at.

use std::collections::BTreeMap;
use std::fmt;

/// A parsed TOML-subset document.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Value {
    #[default]
    Empty,
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Array(Vec<Value>),
    Table(BTreeMap<String, Value>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Table(m) => m.get(key),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Float(f) if f.fract() == 0.0 => Some(*f as i64),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            Value::Int(i) => Some(*i != 0),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&Vec<Value>> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    /// A string or integer read as a string (model ids, language codes).
    pub fn as_text(&self) -> Option<String> {
        match self {
            Value::Str(s) => Some(s.clone()),
            Value::Int(i) => Some(i.to_string()),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Parse a TOML-subset document.
pub fn parse(src: &str) -> Result<Value, ParseError> {
    let mut root = BTreeMap::new();
    // The table current keys land in.
    let mut path: Vec<String> = vec![];
    for (idx, raw) in src.lines().enumerate() {
        let cleaned = strip_comment(raw);
        let line = cleaned.trim();
        let lineno = idx + 1;
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("[[") {
            let name = rest.strip_suffix("]]").ok_or_else(|| err(lineno, "unterminated [[array]] header"))?.trim();
            path = name.split('.').map(|s| s.trim().trim_matches('"').to_string()).collect();
            let parent = ensure_table(&mut root, &path[..path.len() - 1], lineno)?;
            let leaf = path.last().cloned().unwrap_or_default();
            let entry = parent
                .entry(leaf.clone())
                .or_insert_with(|| Value::Array(vec![Value::Table(BTreeMap::new())]));
            match entry {
                // Every `[[name]]` header starts a new element.
                Value::Array(items) => items.push(Value::Table(BTreeMap::new())),
                _ => return Err(err(lineno, &format!("{leaf} is not an array of tables"))),
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest.strip_suffix(']').ok_or_else(|| err(lineno, "unterminated [section] header"))?.trim();
            path = name.split('.').map(|s| s.trim().trim_matches('"').to_string()).collect();
            if path.iter().any(|p| p.is_empty()) {
                return Err(err(lineno, "empty section name"));
            }
            ensure_table(&mut root, &path, lineno)?;
            continue;
        }
        let (key, value) = line.split_once('=').ok_or_else(|| err(lineno, "expected `key = value`"))?;
        let key = key.trim().trim_matches('"').to_string();
        if key.is_empty() {
            return Err(err(lineno, "empty key"));
        }
        let table = table_at(&mut root, &path, lineno)?;
        table.insert(key, parse_value(value.trim(), lineno)?);
    }
    Ok(Value::Table(root))
}

fn err(line: usize, message: &str) -> ParseError {
    ParseError { line, message: message.to_string() }
}

/// Remove a trailing `#` comment that is not inside a quoted string.
fn strip_comment(line: &str) -> String {
    let bytes: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut quote: Option<char> = None;
    for (i, c) in bytes.iter().enumerate() {
        match quote {
            Some(q) => {
                out.push(*c);
                if *c == q && (i == 0 || bytes[i - 1] != '\\') {
                    quote = None;
                }
            }
            None => {
                if *c == '"' || *c == '\'' {
                    quote = Some(*c);
                    out.push(*c);
                } else if *c == '#' {
                    break;
                } else {
                    out.push(*c);
                }
            }
        }
    }
    out
}

fn ensure_table<'a>(root: &'a mut BTreeMap<String, Value>, path: &[String], line: usize) -> Result<&'a mut BTreeMap<String, Value>, ParseError> {
    let mut node = root;
    for (i, key) in path.iter().enumerate() {
        let last = i + 1 == path.len();
        let entry = node.entry(key.clone()).or_insert_with(|| {
            if last {
                Value::Table(BTreeMap::new())
            } else {
                Value::Table(BTreeMap::new())
            }
        });
        match entry {
            Value::Table(m) => node = m,
            Value::Array(items) if last => {
                if let Some(Value::Table(m)) = items.last_mut() {
                    node = m;
                } else {
                    return Err(err(line, &format!("{key} is not a table")));
                }
            }
            _ => return Err(err(line, &format!("{key} is already defined and is not a table"))),
        }
    }
    Ok(node)
}

fn table_at<'a>(root: &'a mut BTreeMap<String, Value>, path: &[String], line: usize) -> Result<&'a mut BTreeMap<String, Value>, ParseError> {
    if path.is_empty() {
        return Ok(root);
    }
    ensure_table(root, path, line)
}

fn parse_value(text: &str, line: usize) -> Result<Value, ParseError> {
    if text.is_empty() {
        return Err(err(line, "missing value"));
    }
    if let Some(rest) = text.strip_prefix('"') {
        let mut s = String::new();
        let mut chars = rest.chars();
        loop {
            match chars.next() {
                None => return Err(err(line, "unterminated string")),
                Some('"') => break,
                Some('\\') => match chars.next() {
                    Some('n') => s.push('\n'),
                    Some('t') => s.push('\t'),
                    Some('"') => s.push('"'),
                    Some('\\') => s.push('\\'),
                    Some(c) => {
                        s.push('\\');
                        s.push(c);
                    }
                    None => return Err(err(line, "unterminated escape")),
                },
                Some(c) => s.push(c),
            }
        }
        return Ok(Value::Str(s));
    }
    if let Some(rest) = text.strip_prefix('\'') {
        let end = rest.find('\'').ok_or_else(|| err(line, "unterminated literal string"))?;
        return Ok(Value::Str(rest[..end].to_string()));
    }
    if text == "true" {
        return Ok(Value::Bool(true));
    }
    if text == "false" {
        return Ok(Value::Bool(false));
    }
    if let Some(rest) = text.strip_prefix('[') {
        let inner = rest.strip_suffix(']').ok_or_else(|| err(line, "unterminated array"))?;
        let mut items = vec![];
        for part in split_array(inner) {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            items.push(parse_value(p, line)?);
        }
        return Ok(Value::Array(items));
    }
    if let Ok(i) = text.parse::<i64>() {
        return Ok(Value::Int(i));
    }
    if let Ok(f) = text.parse::<f64>() {
        return Ok(Value::Float(f));
    }
    Err(err(line, &format!("unsupported value `{text}`")))
}

/// Split an array body on commas that are not inside quotes.
fn split_array(inner: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in inner.chars() {
        match quote {
            Some(q) => {
                cur.push(c);
                if c == q {
                    quote = None;
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                    cur.push(c);
                } else if c == ',' {
                    out.push(std::mem::take(&mut cur));
                } else {
                    cur.push(c);
                }
            }
        }
    }
    out.push(cur);
    out
}

// ---------------------------------------------------------------- settings

/// One ASR model the server can serve.
#[derive(Debug, Clone)]
pub struct ModelEntry {
    /// The identifier clients pass in `model`.
    pub id: String,
    /// The recognizer file, gzipped or not, inside [`ModelPaths::dir`].
    pub asr: String,
    /// What it is, for `/v1/models`.
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub api_key: String,
    pub log_level: String,
    pub log_file: String,
    pub max_request_bytes: usize,
    pub max_concurrency: usize,
    pub request_timeout_secs: u64,
    pub idle_timeout_secs: u64,
    pub keep_alive_secs: u64,

    pub model_dir: String,
    pub cache_dir: String,
    pub threads: i64,
    pub preload: bool,
    pub unload_idle_secs: u64,
    pub vad_bytes_cache: bool,

    pub default_model: String,
    pub default_language: String,
    pub auto_languages: Vec<String>,
    pub beam: usize,

    /// Longest audio accepted, in seconds (0 disables the limit). Bounds decode memory.
    pub max_audio_seconds: f32,
    pub paragraphing: bool,
    pub timestamps: bool,
    pub lid_enabled: bool,
    pub lid_vad: bool,

    pub models: Vec<ModelEntry>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            host: "127.0.0.1".into(),
            port: 8178,
            api_key: String::new(),
            log_level: "info".into(),
            log_file: String::new(),
            max_request_bytes: 64 * 1024 * 1024,
            max_concurrency: 2,
            request_timeout_secs: 300,
            idle_timeout_secs: 15,
            keep_alive_secs: 15,
            model_dir: ".".into(),
            cache_dir: String::new(),
            threads: 0,
            preload: true,
            unload_idle_secs: 0,
            vad_bytes_cache: true,
            default_model: "tinyasr".into(),
            default_language: "auto".into(),
            auto_languages: vec!["ar".into(), "en".into()],
            beam: 4,
            max_audio_seconds: 900.0,
            paragraphing: true,
            timestamps: true,
            lid_enabled: true,
            lid_vad: true,
            models: vec![],
        }
    }
}

impl Config {
    /// Read settings from a TOML document, leaving defaults for anything absent.
    pub fn from_toml(v: &Value) -> Result<Config, ParseError> {
        let mut c = Config::default();
        if let Some(t) = v.get("server") {
            if let Some(s) = t.get("host").and_then(|x| x.as_str()) {
                c.host = s.to_string();
            }
            if let Some(p) = t.get("port").and_then(|x| x.as_i64()) {
                c.port = u16::try_from(p).map_err(|_| ParseError { line: 0, message: "server.port out of range".into() })?;
            }
            if let Some(s) = t.get("api_key").and_then(|x| x.as_str()) {
                c.api_key = s.to_string();
            }
            if let Some(s) = t.get("log_level").and_then(|x| x.as_str()) {
                c.log_level = s.to_string();
            }
            if let Some(n) = t.get("max_request_bytes").and_then(|x| x.as_i64()) {
                c.max_request_bytes = usize::try_from(n).unwrap_or(c.max_request_bytes);
            }
            if let Some(n) = t.get("max_concurrency").and_then(|x| x.as_i64()) {
                c.max_concurrency = n.max(1) as usize;
            }
            if let Some(n) = t.get("request_timeout_secs").and_then(|x| x.as_i64()) {
                c.request_timeout_secs = n.max(1) as u64;
            }
            if let Some(n) = t.get("idle_timeout_secs").and_then(|x| x.as_i64()) {
                c.idle_timeout_secs = n.max(0) as u64;
            }
            if let Some(n) = t.get("keep_alive_secs").and_then(|x| x.as_i64()) {
                c.keep_alive_secs = n.max(0) as u64;
            }
            if let Some(f) = t.get("max_audio_seconds").and_then(|x| x.as_i64()) {
                c.max_audio_seconds = (f as f32).max(0.0);
            }
        }
        if let Some(t) = v.get("models") {
            if let Some(s) = t.get("dir").and_then(|x| x.as_str()) {
                c.model_dir = s.to_string();
            }
            if let Some(s) = t.get("cache_dir").and_then(|x| x.as_str()) {
                c.cache_dir = s.to_string();
            }
            if let Some(n) = t.get("threads").and_then(|x| x.as_i64()) {
                c.threads = n;
            }
            if let Some(b) = t.get("preload").and_then(|x| x.as_bool()) {
                c.preload = b;
            }
            if let Some(n) = t.get("unload_idle_secs").and_then(|x| x.as_i64()) {
                c.unload_idle_secs = n.max(0) as u64;
            }
            if let Some(b) = t.get("cache_vad").and_then(|x| x.as_bool()) {
                c.vad_bytes_cache = b;
            }
        }
        if let Some(t) = v.get("defaults") {
            if let Some(s) = t.get("model").and_then(|x| x.as_str()) {
                c.default_model = s.to_string();
            }
            if let Some(s) = t.get("language").and_then(|x| x.as_str()) {
                c.default_language = s.to_string();
            }
            if let Some(a) = t.get("auto_languages").and_then(|x| x.as_array()) {
                let langs: Vec<String> = a.iter().filter_map(|x| x.as_text()).collect();
                if !langs.is_empty() {
                    c.auto_languages = langs;
                }
            }
            if let Some(n) = t.get("beam").and_then(|x| x.as_i64()) {
                c.beam = (n as usize).clamp(1, 16);
            }
        }
        if let Some(t) = v.get("output") {
            if let Some(b) = t.get("paragraphing").and_then(|x| x.as_bool()) {
                c.paragraphing = b;
            }
            if let Some(b) = t.get("timestamps").and_then(|x| x.as_bool()) {
                c.timestamps = b;
            }
        }
        if let Some(t) = v.get("lid") {
            if let Some(b) = t.get("enabled").and_then(|x| x.as_bool()) {
                c.lid_enabled = b;
            }
            if let Some(b) = t.get("vad").and_then(|x| x.as_bool()) {
                c.lid_vad = b;
            }
        }
        if let Some(t) = v.get("logging") {
            if let Some(s) = t.get("file").and_then(|x| x.as_str()) {
                c.log_file = s.to_string();
            }
        }
        // [[model]] entries
        if let Some(Value::Array(items)) = v.get("model") {
            for item in items {
                let id = item.get("id").and_then(|x| x.as_str()).unwrap_or_default().to_string();
                let asr = item.get("asr").and_then(|x| x.as_str()).unwrap_or_default().to_string();
                let description = item.get("description").and_then(|x| x.as_str()).unwrap_or_default().to_string();
                if id.is_empty() || asr.is_empty() {
                    continue;
                }
                c.models.push(ModelEntry { id, asr, description });
            }
        }
        Ok(c)
    }

    /// A default configuration that discovers models from `model_dir`.
    pub fn with_discovery(model_dir: &str) -> Config {
        let mut c = Config::default();
        c.model_dir = model_dir.to_string();
        discover(&mut c);
        c
    }
}

/// Fill in the model list from the files in `model_dir` when the configuration does not name models.
pub fn discover(c: &mut Config) {
    if !c.models.is_empty() {
        return;
    }
    let dir = std::path::Path::new(&c.model_dir);
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut found: Vec<(String, String)> = vec![];
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let lower = name.to_lowercase();
        if lower.ends_with(".tzf") || lower.ends_with(".tzf.gz") {
            found.push((lower, name));
        }
    }
    found.sort();
    // A single model is the default; several get one entry each and `tinyasr` maps to the first.
    for (lower, name) in found {
        let stem = lower.trim_end_matches(".gz").trim_end_matches(".tzf").to_string();
        let id = if stem.is_empty() { name.clone() } else { stem.replace('.', "-") };
        c.models.push(ModelEntry { id, asr: name, description: String::new() });
    }
    if c.models.len() == 1 {
        c.models[0].id = "tinyasr".to_string();
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections_and_model_entries() {
        let doc = parse(
            r#"
            # comment
            [server]
            host = "0.0.0.0"   # trailing comment
            port = 9000
            api_key = ""
            [models]
            dir = "m"
            [[model]]
            id = "a"
            asr = "a.tzf.gz"
            [[model]]
            id = "b"
            asr = "b.tzf.gz"
            [defaults]
            auto_languages = ["ar", "en"]
            beam = 4
            [output]
            paragraphing = false
            "#,
        )
        .unwrap();
        let c = Config::from_toml(&doc).unwrap();
        assert_eq!(c.host, "0.0.0.0");
        assert_eq!(c.port, 9000);
        assert_eq!(c.api_key, "");
        assert_eq!(c.model_dir, "m");
        assert_eq!(c.models.len(), 2, "both [[model]] entries must survive: {:?}", c.models.iter().map(|m| &m.id).collect::<Vec<_>>());
        assert_eq!(c.models[0].id, "a");
        assert_eq!(c.models[1].asr, "b.tzf.gz");
        assert_eq!(c.auto_languages, vec!["ar".to_string(), "en".to_string()]);
        assert_eq!(c.beam, 4);
        assert!(!c.paragraphing);
    }

    #[test]
    fn rejects_malformed_lines() {
        assert!(parse("[server\nport = 1").is_err());
        assert!(parse("port 1").is_err());
        assert!(parse("[server]\nport = \"x\"\n").is_ok()); // a wrong type is ignored, not fatal
        assert!(parse("[server]\nweird = @nope\n").is_err());
    }
}
