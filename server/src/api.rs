//! The OpenAI-compatible HTTP API: `/v1/audio/transcriptions`, `/v1/models`, `/health`.
//!
//! Parameters the runtime cannot honour are rejected with a message that says why, rather than accepted and
//! ignored: a transducer with beam search has no sampling, so `temperature` must be 0, and `prompt` is applied as
//! context biasing - the runtime's own mechanism - which is what the field can honestly mean here.

use std::sync::Arc;
use std::time::Instant;

use crate::audio::{AudioDecoder, NATIVE_FORMATS};
use crate::engine::{Engine, EngineError, Item, Selection};
use crate::http::{Conn, Handler, HttpError, Request, json_string};
use crate::metrics;
use crate::multipart;
use crate::payload;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Api {
    pub engine: Arc<Engine>,
    pub api_key: String,
    pub started: Instant,
    pub requests: std::sync::atomic::AtomicU64,
    pub transcriptions: std::sync::atomic::AtomicU64,
    pub failures: std::sync::atomic::AtomicU64,
    /// Peak working set seen so far, for the report.
    pub peak: std::sync::atomic::AtomicUsize,
}

impl Api {
    pub fn new(engine: Arc<Engine>, api_key: String) -> Api {
        Api {
            engine,
            api_key,
            started: Instant::now(),
            requests: std::sync::atomic::AtomicU64::new(0),
            transcriptions: std::sync::atomic::AtomicU64::new(0),
            failures: std::sync::atomic::AtomicU64::new(0),
            peak: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn authorize(&self, req: &Request) -> Result<(), HttpError> {
        if self.api_key.is_empty() {
            return Ok(());
        }
        match req.bearer() {
            Some(t) if t == self.api_key => Ok(()),
            _ => Err(HttpError::Unauthorized("missing or invalid API key: send `Authorization: Bearer <key>`".into())),
        }
    }
}

fn bump(arc: &std::sync::atomic::AtomicU64) {
    arc.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

fn note_peak(api: &Api) {
    if let Some(u) = metrics::sample() {
        api.peak.fetch_max(u.peak_working_set, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Handler for Api {
    fn handle(&self, req: Request, conn: &mut Conn) -> Result<(), HttpError> {
        bump(&self.requests);
        note_peak(self);
        let path = req.path.trim_end_matches('/').to_string();
        let path = if path.is_empty() { "/".to_string() } else { path };
        let result = match (req.method.as_str(), path.as_str()) {
            ("GET", "/health") | ("GET", "/") => self.health(conn),
            ("GET", "/v1/models") => {
                self.authorize(&req)?;
                self.models(conn)
            }
            ("POST", "/v1/audio/transcriptions") => {
                self.authorize(&req)?;
                self.transcribe(req, conn)
            }
            ("POST", "/v1/audio/translations") => Err(HttpError::BadRequest(
                "`/v1/audio/translations` is not supported: TinyASR transcribes in the spoken language and does not translate. Use `/v1/audio/transcriptions`."
                    .into(),
            )),
            ("GET", "/v1/languages") => {
                self.authorize(&req)?;
                self.languages(conn)
            }
            (_, "/v1/audio/transcriptions") => Err(HttpError::BadRequest("use POST for `/v1/audio/transcriptions`".into())),
            _ => Err(HttpError::NotFound(format!("no route for {} {}", req.method, path))),
        };
        if result.is_err() {
            bump(&self.failures);
        }
        result
    }
}

impl Api {
    fn json(conn: &mut Conn, status: u16, body: String) -> Result<(), HttpError> {
        conn.respond(status, "application/json; charset=utf-8", body.as_bytes(), &[]).map_err(|e| HttpError::Internal(e.to_string()))
    }

    fn health(&self, conn: &mut Conn) -> Result<(), HttpError> {
        let up = self.started.elapsed().as_secs();
        let usage = metrics::sample();
        let models: Vec<String> = self.engine.config().models.iter().map(|m| m.id.clone()).collect();
        let langs: Vec<String> = self.engine.auto_candidates();
        let mut body = String::new();
        body.push_str(&format!("{{\"status\":\"ok\",\"version\":{},\"runtime_version\":{},\"uptime_secs\":{},\"models\":{}", json_string(VERSION), tinyasr::version(), up, json_array(&models)));
        body.push_str(&format!(",\"auto_languages\":{}", json_array(&langs)));
        body.push_str(&format!(",\"language_detection\":{}", self.engine.lid_available()));
        body.push_str(&format!(",\"threads\":{}", self.engine.threads()));
        body.push_str(&format!(",\"cache_dir\":{}", json_string(&self.engine.cache_dir().to_string_lossy())));
        body.push_str(&format!(",\"formats\":{}", json_string(NATIVE_FORMATS)));
        if let Some(u) = usage {
            body.push_str(&format!(",\"working_set_mib\":{:.1},\"peak_working_set_mib\":{:.1}", u.working_set_mib(), u.peak_working_set_mib()));
        }
        body.push_str(&format!(",\"requests\":{},\"transcriptions\":{},\"failures\":{}}}", self.requests.load(std::sync::atomic::Ordering::Relaxed), self.transcriptions.load(std::sync::atomic::Ordering::Relaxed), self.failures.load(std::sync::atomic::Ordering::Relaxed)));
        Self::json(conn, 200, body)
    }

    fn models(&self, conn: &mut Conn) -> Result<(), HttpError> {
        let cfg = self.engine.config();
        let mut list = String::new();
        let now = self.started.elapsed().as_secs() as i64;
        // Every configured model, plus the two aliases clients expect.
        let mut ids: Vec<(String, String)> = cfg.models.iter().map(|m| (m.id.clone(), m.description.clone())).collect();
        if !ids.iter().any(|(id, _)| id == "tinyasr") {
            ids.push(("tinyasr".into(), "Default TinyASR model; picks the configured model for the language.".into()));
        }
        if !ids.iter().any(|(id, _)| id == "whisper-1") {
            ids.push(("whisper-1".into(), "Compatibility alias for the default TinyASR model.".into()));
        }
        for (id, description) in &ids {
            if !list.is_empty() {
                list.push(',');
            }
            list.push_str(&format!("{{\"id\":{},\"object\":\"model\",\"created\":{},\"owned_by\":\"tinyasr\",\"description\":{}}}", json_string(id), now, json_string(description)));
        }
        Self::json(conn, 200, format!("{{\"object\":\"list\",\"data\":[{list}]}}"))
    }

    /// What language identification can answer, and what each model serves.
    fn languages(&self, conn: &mut Conn) -> Result<(), HttpError> {
        let cfg = self.engine.config();
        let mut models = String::new();
        for m in cfg.models.iter() {
            let langs = self.engine.all().ok().and_then(|all| all.into_iter().find(|x| x.id == m.id)).map(|x| x.langs.clone());
            if !models.is_empty() {
                models.push(',');
            }
            models.push_str(&format!("{{\"id\":{},\"languages\":{}}}", json_string(&m.id), json_array(&langs.unwrap_or_default())));
        }
        let lid = self.engine.lid_languages();
        Self::json(
            conn,
            200,
            format!(
                "{{\"auto\":{},\"detectable\":{},\"models\":[{}]}}",
                json_array(&cfg.auto_languages),
                json_array(&lid),
                models
            ),
        )
    }

    // ------------------------------------------------------- transcription

    fn transcribe(&self, req: Request, conn: &mut Conn) -> Result<(), HttpError> {
        let params = parse_transcribe_request(&req)?;
        let (models, sel) = self.engine.select(params.model.as_deref(), params.language.as_deref()).map_err(|e| engine_error(&e))?;
        let beam = self.engine.config().beam;

        let mut decoder = AudioDecoder::new(&params.audio, params.filename.as_deref(), self.engine.config().max_audio_seconds)
            .map_err(|e| audio_error(&e))?;
        let info_at_start = decoder.info().clone();

        let prompt = params.prompt.clone();
        let mut emitted: Vec<Item> = vec![];
        let mut segments: Vec<Segment> = vec![];
        let t0 = Instant::now();

        if params.stream {
            conn.begin_stream().map_err(|e| HttpError::Internal(e.to_string()))?;
            let streamed = run(&self.engine, &models, &sel, beam, prompt.as_deref(), &mut decoder, &mut |items| {
                segments.push(segment_of(&items));
                let text = join_items(&items);
                if !text.trim().is_empty() {
                    let payload = format!(
                        "{{\"id\":\"tr-{}\",\"object\":\"transcription.delta\",\"model\":{},\"delta\":{{\"text\":{}}}}}",
                        t0.elapsed().as_millis(),
                        json_string(&sel.model_id),
                        json_string(&text)
                    );
                    let _ = conn.event(&payload, None);
                }
                emitted.extend(items);
            });
            let stats = match streamed {
                Ok(stats) => stats,
                // Headers are already on the wire, so the failure travels as an SSE error event.
                Err(e) => {
                    let payload = format!(
                        "{{\"error\":{{\"message\":{},\"type\":\"invalid_request_error\"}}}}",
                        json_string(&e.to_string())
                    );
                    let _ = conn.event(&payload, None);
                    let _ = conn.finish_stream();
                    return Err(e);
                }
            };
            let _ = conn.finish_stream();
            bump(&self.transcriptions);
            crate::log_debug!(
                "transcribe stream {} -> {} [{} {:.1}s, {}ms]",
                params.filename.as_deref().unwrap_or("-"),
                sel.language,
                sel.model_id,
                stats.audio_secs,
                t0.elapsed().as_millis()
            );
            let _ = info_at_start;
            return Ok(());
        }

        let stats = run(&self.engine, &models, &sel, beam, prompt.as_deref(), &mut decoder, &mut |items| {
            segments.push(segment_of(&items));
            emitted.extend(items);
        })?;
        bump(&self.transcriptions);

        let body = match params.response_format.as_str() {
            "json" => format!("{{\"text\":{}}}", json_string(&join_items(&emitted))),
            "text" => join_items(&emitted),
            "srt" => srt(&segments, &emitted),
            "vtt" => vtt(&segments, &emitted),
            "verbose_json" => verbose_json(&sel, &emitted, &segments, stats.audio_secs),
            other => {
                return Err(HttpError::BadRequest(format!(
                    "unsupported `response_format` `{other}`. Supported: json, text, verbose_json, srt, vtt."
                )))
            }
        };
        let content_type = match params.response_format.as_str() {
            "text" => "text/plain; charset=utf-8",
            "srt" => "application/x-subrip; charset=utf-8",
            "vtt" => "text/vtt; charset=utf-8",
            _ => "application/json; charset=utf-8",
        };
        crate::log_debug!(
            "transcribe {} -> {} [{} {:.1}s, {}ms, rtf {:.2}]",
            params.filename.as_deref().unwrap_or("-"),
            sel.language,
            sel.model_id,
            stats.audio_secs,
            t0.elapsed().as_millis(),
            stats.rtf()
        );
        conn.respond(200, content_type, body.as_bytes(), &[]).map_err(|e| HttpError::Internal(e.to_string()))
    }
}

/// Run the transcription, feeding decoded blocks in and receiving pieces out.
fn run(
    engine: &Engine,
    models: &[Arc<crate::engine::LoadedModel>],
    sel: &Selection,
    beam: usize,
    prompt: Option<&str>,
    decoder: &mut AudioDecoder,
    emit: &mut dyn FnMut(Vec<Item>),
) -> Result<crate::engine::RunStats, HttpError> {
    let mut source = || decoder.next_block().map_err(EngineError::Audio);
    let mut emit_boxed = |items: Vec<Item>| emit(items);
    let (stats, _resolved) = engine
        .run_transcription(models, sel, beam, prompt, &mut source, &mut emit_boxed)
        .map_err(|e| engine_error(&e))?;
    // A file that decodes to zero samples is not audio: some containers probe successfully and then yield
    // nothing. Answering 200 with an empty transcript would hide that.
    if stats.samples == 0 {
        return Err(HttpError::BadRequest(
            "the upload decoded to no audio samples; it is not a recognised audio format".into(),
        ));
    }
    Ok(stats)
}

fn audio_error(e: &crate::audio::AudioError) -> HttpError {
    match e {
        crate::audio::AudioError::Unsupported(m) => HttpError::UnsupportedMediaType(format!("{m}. Natively supported: {NATIVE_FORMATS}.")),
        crate::audio::AudioError::Empty => HttpError::BadRequest("the uploaded file is empty".into()),
        crate::audio::AudioError::TooLong(s) => HttpError::BadRequest(format!("{s:.0}")),
        _ => HttpError::BadRequest(e.to_string()),
    }
}

fn engine_error(e: &EngineError) -> HttpError {
    match e {
        EngineError::UnknownModel(_) => HttpError::BadRequest(e.to_string()),
        EngineError::Language(_) | EngineError::NoSpeech => HttpError::BadRequest(e.to_string()),
        EngineError::Audio(a) => audio_error(a),
        _ => HttpError::Internal(e.to_string()),
    }
}

// ------------------------------------------------------------- parameters

/// A validated `/v1/audio/transcriptions` request.
pub struct TranscribeParams {
    pub audio: Vec<u8>,
    pub filename: Option<String>,
    pub model: Option<String>,
    pub language: Option<String>,
    pub response_format: String,
    pub prompt: Option<String>,
    pub stream: bool,
    pub timestamps: bool,
}

/// Parameters a client may send that this server cannot act on.
const SAMPLING_PARAMS: [(&str, &str); 5] = [
    ("temperature", "the decoder is deterministic (greedy or beam search), so only `temperature=0` is accepted"),
    ("top_p", "there is no nucleus sampling to configure"),
    ("frequency_penalty", "there is no sampling to penalise"),
    ("presence_penalty", "there is no sampling to penalise"),
    ("seed", "decoding is deterministic, so a seed changes nothing"),
];

/// Read a JSON request body: the audio out of it, and the rest of it as multipart-equivalent fields.
///
/// Both come from one parse, and the diagnostic is logged before either can fail - a client whose shape this
/// server does not know yet is exactly the case worth seeing in the log.
fn json_request(req: &Request) -> Result<(Vec<u8>, Option<String>, Vec<(String, String)>), HttpError> {
    let ct = req.header("content-type").unwrap_or("");
    let root = payload::parse(&req.body).map_err(|e| HttpError::BadRequest(format!("the request body is not valid JSON: {e}")))?;
    crate::log_info!(
        "transcription request is JSON: content_type={} bytes={} {}",
        if ct.is_empty() { "(none)" } else { ct },
        req.body.len(),
        payload::describe(&root)
    );
    let found = payload::find_audio(&root).ok_or_else(|| no_audio_in(&root))?;
    let field = found.field.clone();
    let decoded = payload::decode_audio(&field, found.value).map_err(|e| {
        HttpError::BadRequest(format!("the `{field}` field is not audio: {e}. Send it base64, or as a `data:audio/...;base64,...` URL."))
    })?;
    if decoded.bytes.is_empty() {
        return Err(HttpError::BadRequest(format!("the `{}` field decoded to no bytes", decoded.field)));
    }
    let fields = payload::flatten(&root);
    // The container the client declares beside the audio, which beats anything a data URL implies.
    let declared = ["format", "container", "codec", "mime_type"]
        .iter()
        .filter_map(|k| found.sibling(k).or_else(|| root.get(k).and_then(payload::as_hint)))
        .find_map(|v| declared_extension(&v));
    let name = fields
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("filename"))
        .map(|(_, v)| v.clone())
        .or_else(|| declared.as_ref().map(|e| format!("upload.{e}")))
        .or_else(|| decoded.mime.as_deref().and_then(payload::mime_extension).map(|e| format!("upload.{e}")));
    Ok((decoded.bytes, name, fields))
}

/// Turn the container a client declares into a file extension, for the decoder's probe hint only.
///
/// `input_audio.format` is how the OpenAI-style clients say what their `data` holds. Anything unrecognised is
/// dropped rather than guessed at: the hint table returns no hint for an unknown extension, and the decoder
/// probes the content instead, which is what happens for a multipart upload too.
fn declared_extension(v: &str) -> Option<String> {
    let v = v.trim().to_ascii_lowercase();
    if v.is_empty() {
        return None;
    }
    if v.contains('/') {
        return payload::mime_extension(&v).map(|e| e.to_string());
    }
    let clean: String = v.trim_start_matches('.').chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

/// Say what arrived when no audio field was found: the field names, which are schema and not content.
fn no_audio_in(root: &payload::Json) -> HttpError {
    let seen = match root {
        payload::Json::Obj(kv) if !kv.is_empty() => {
            let names: Vec<&str> = kv.iter().map(|(k, _)| k.as_str()).collect();
            format!(" it carried {} field(s): {}. Send the audio base64 in a `file`, `audio` or `input` field, or post it as multipart/form-data.", kv.len(), names.join(", "))
        }
        _ => ".".to_string(),
    };
    HttpError::BadRequest(format!("the JSON body has no audio{seen}"))
}

fn parse_transcribe_request(req: &Request) -> Result<TranscribeParams, HttpError> {
    let mut audio: Option<Vec<u8>> = None;
    let mut filename: Option<String> = None;
    let mut fields: Vec<(String, String)> = vec![];

    if let Some(boundary) = req.boundary() {
        let parts = multipart::parse(&req.body, boundary)?;
        for p in parts {
            if p.name == "file" {
                if p.data.is_empty() {
                    return Err(HttpError::BadRequest("the `file` part is empty".into()));
                }
                audio = Some(p.data.to_vec());
                filename = p.filename.clone().or_else(|| Some(p.name.clone()));
            } else if !p.name.is_empty() {
                if let Some(t) = p.text() {
                    fields.push((p.name.clone(), t.to_string()));
                }
            }
        }
    } else if req.header("content-type").unwrap_or("").to_ascii_lowercase().contains("application/json") || payload::looks_like_json(&req.body) {
        // A client that posts JSON instead of multipart. The body is sniffed as well as the header checked,
        // so a client that omits or mislabels `Content-Type` still reaches the same pipeline.
        let (bytes, name, f) = json_request(req)?;
        audio = Some(bytes);
        filename = name;
        fields = f;
    } else {
        // Some desktop clients post the bytes directly instead of multipart.
        let ct = req.header("content-type").unwrap_or("").to_ascii_lowercase();
        if req.body.is_empty() {
            return Err(HttpError::BadRequest("send the audio as a multipart `file` part (or as a raw `audio/*` body)".into()));
        }
        if !(ct.starts_with("audio/") || ct.contains("octet-stream") || ct.is_empty()) {
            return Err(HttpError::UnsupportedMediaType(format!(
                "`{}` is not multipart/form-data; send the audio in a `file` part, or as JSON carrying base64 audio",
                ct
            )));
        }
        audio = Some(req.body.clone());
        filename = req.query_param("filename").map(|s| s.to_string());
    }

    let audio = audio.ok_or_else(|| HttpError::BadRequest("a `file` part is required".into()))?;
    let get = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());

    // Parameters the runtime cannot honour are rejected, not ignored.
    for (name, why) in SAMPLING_PARAMS {
        if let Some(v) = get(name) {
            if name == "temperature" && (v.trim() == "0" || v.trim() == "0.0" || v.trim() == "-0" || v.trim() == "0e0") {
                continue;
            }
            return Err(HttpError::BadRequest(format!(
                "`{name}` is not supported: {why}. Omit it or send its default value."
            )));
        }
    }
    if let Some(v) = get("timestamp_granularities") {
        for g in v.split([',', ' ']).filter(|s| !s.is_empty()) {
            if g != "word" && g != "segment" {
                return Err(HttpError::BadRequest(format!(
                    "unsupported `timestamp_granularities` entry `{g}`; supported: word, segment"
                )));
            }
        }
    }

    let response_format = get("response_format").unwrap_or_else(|| "json".to_string());
    let stream = matches!(get("stream").as_deref(), Some("true") | Some("True") | Some("1"));
    Ok(TranscribeParams {
        audio,
        filename,
        model: get("model"),
        language: get("language"),
        response_format,
        prompt: get("prompt").filter(|s| !s.trim().is_empty()),
        stream,
        timestamps: true,
    })
}

// --------------------------------------------------------------- responses

/// One decoded piece: the runtime's sentence-sized chunks, which is what a "segment" means here.
#[derive(Debug, Clone)]
pub struct Segment {
    pub text: String,
    pub start: f32,
    pub end: f32,
}

fn segment_of(items: &[Item]) -> Segment {
    Segment {
        text: join_items(items),
        start: items.first().map(|i| i.start).unwrap_or(0.0),
        end: items.last().map(|i| i.end).unwrap_or(0.0),
    }
}

/// Concatenate pieces the way a reader expects: a space between words, none around joined ones.
pub fn join_items(items: &[Item]) -> String {
    let mut out = String::new();
    for it in items {
        if it.text.is_empty() {
            continue;
        }
        if !out.is_empty() && !it.join {
            if !out.ends_with(' ') && !out.ends_with('\n') {
                out.push(' ');
            }
        }
        out.push_str(&it.text);
    }
    out
}

fn json_array(items: &[String]) -> String {
    let v: Vec<String> = items.iter().map(|s| json_string(s)).collect();
    format!("[{}]", v.join(","))
}

fn verbose_json(sel: &Selection, items: &[Item], segments: &[Segment], duration: f32) -> String {
    let text = join_items(items);
    let words: Vec<String> = items
        .iter()
        .map(|i| format!("{{\"word\":{},\"start\":{:.3},\"end\":{:.3}}}", json_string(&i.text), i.start, i.end))
        .collect();
    let segs: Vec<String> = segments
        .iter()
        .enumerate()
        .map(|(n, s)| {
            format!(
                "{{\"id\":{},\"seek\":{:.3},\"start\":{:.3},\"end\":{:.3},\"text\":{},\"tokens\":[],\"temperature\":0.0,\"avg_logprob\":0.0,\"compression_ratio\":0.0,\"no_speech_prob\":0.0}}",
                n, s.start, s.start, s.end, json_string(&s.text)
            )
        })
        .collect();
    format!(
        "{{\"task\":\"transcribe\",\"language\":{},\"duration\":{:.3},\"text\":{},\"model\":{},\"words\":[{}],\"segments\":[{}]}}",
        json_string(&sel.language),
        duration,
        json_string(&text),
        json_string(&sel.model_id),
        words.join(","),
        segs.join(",")
    )
}

fn stamp(t: f32) -> String {
    let total_ms = (t.max(0.0) * 1000.0).round() as i64;
    format!(
        "{:02}:{:02}:{:02},{:03}",
        total_ms / 3_600_000,
        (total_ms / 60_000) % 60,
        (total_ms / 1000) % 60,
        total_ms % 1000
    )
}

fn cue_lines(segments: &[Segment], items: &[Item]) -> Vec<(f32, f32, String)> {
    if !segments.is_empty() {
        return segments.iter().map(|s| (s.start, s.end, s.text.clone())).filter(|(_, _, t)| !t.trim().is_empty()).collect();
    }
    // No segments (an empty result): fall back to whole-file cues so the file is still valid.
    let end = items.last().map(|i| i.end).unwrap_or(0.0);
    vec![(0.0, end, join_items(items))]
}

fn srt(segments: &[Segment], items: &[Item]) -> String {
    let mut out = String::new();
    for (n, (start, end, text)) in cue_lines(segments, items).into_iter().enumerate() {
        out.push_str(&format!("{}\n{} --> {}\n{}\n\n", n + 1, stamp(start), stamp(end), text));
    }
    out
}

fn vtt(segments: &[Segment], items: &[Item]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for (start, end, text) in cue_lines(segments, items) {
        out.push_str(&format!("{} --> {}\n{}\n\n", stamp(start).replace(',', "."), stamp(end).replace(',', "."), text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn request(body: &[u8], content_type: &str) -> Request {
        let mut headers = HashMap::new();
        headers.insert("content-type".to_string(), content_type.to_string());
        Request {
            method: "POST".into(),
            path: "/v1/audio/transcriptions".into(),
            query: HashMap::new(),
            headers,
            body: body.to_vec(),
            peer: "127.0.0.1:1".parse().unwrap(),
            started: Instant::now(),
            client_close: false,
        }
    }

    #[test]
    fn the_declared_container_becomes_a_probe_hint() {
        assert_eq!(declared_extension("wav").as_deref(), Some("wav"));
        assert_eq!(declared_extension(".WAV").as_deref(), Some("wav"));
        assert_eq!(declared_extension("audio/wav").as_deref(), Some("wav"));
        assert_eq!(declared_extension("audio/mpeg").as_deref(), Some("mp3"));
        // Unrecognised values are dropped rather than guessed at: the decoder probes the content instead.
        assert_eq!(declared_extension("application/pdf"), None);
        assert_eq!(declared_extension(""), None);
        assert_eq!(declared_extension("   "), None);
        assert_eq!(declared_extension("..."), None);
    }

    #[test]
    fn an_input_audio_request_reaches_the_same_parameters_as_multipart() {
        let req = request(br#"{"model":"whisper-1","input_audio":{"data":"UklGRg==","format":"wav"}}"#, "application/json");
        let p = parse_transcribe_request(&req).unwrap();
        assert_eq!(p.audio, *b"RIFF", "the base64 must reach the decoder");
        assert_eq!(p.filename.as_deref(), Some("upload.wav"), "the declared format must become the hint");
        assert_eq!(p.model.as_deref(), Some("whisper-1"));
        assert_eq!(p.response_format, "json");
        assert!(!p.stream);

        // The same audio with no declared format still decodes: the content is probed either way.
        let req = request(br#"{"input_audio":{"data":"UklGRg=="}}"#, "application/json");
        let p = parse_transcribe_request(&req).unwrap();
        assert_eq!(p.audio, *b"RIFF");
        assert_eq!(p.filename, None);
    }
}