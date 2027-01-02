//! Request bodies that are not multipart: a small JSON reader, a base64 decoder, and a diagnostic that
//! describes a request without printing its contents.
//!
//! Hand-written for the same reason as the rest of this crate. An external client that posts JSON should reach
//! the same transcription pipeline as a multipart one, and neither needs a serde stack to make that happen.
//! Nothing here looks at the inference engine: it turns bytes into bytes and reports what it saw.

use std::fmt::Write as _;

/// A parsed JSON value. Object keys keep their document order, so a diagnostic reports the schema as sent.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    /// Look a key up, ignoring case: clients disagree about `Model` versus `model`.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(kv) => kv.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The value's type name, for diagnostics.
    pub fn kind(&self) -> &'static str {
        match self {
            Json::Null => "null",
            Json::Bool(_) => "boolean",
            Json::Num(_) => "number",
            Json::Str(_) => "string",
            Json::Arr(_) => "array",
            Json::Obj(_) => "object",
        }
    }
}

/// Parse a JSON document. Only what a request body can hold; anything else is reported with its byte offset.
pub fn parse(src: impl AsRef<[u8]>) -> Result<Json, String> {
    let src = src.as_ref();
    let mut p = Parser { b: src, i: 0 };
    p.ws();
    if p.b.is_empty() {
        return Err("empty body".into());
    }
    let v = p.value()?;
    p.ws();
    if p.i != p.b.len() {
        return Err(format!("trailing data at byte {}", p.i));
    }
    Ok(v)
}

/// Whether a body starts like a JSON object or array.
///
/// Content sniffing rather than trusting `Content-Type`: a client that forgets the header should still be
/// understood. No container this server decodes begins with `{` or `[` - they open with a binary magic number.
pub fn looks_like_json(body: &[u8]) -> bool {
    matches!(body.iter().find(|&&b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n')), Some(b'{' | b'['))
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while matches!(self.b.get(self.i), Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n')) {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn value(&mut self) -> Result<Json, String> {
        match self.peek().ok_or_else(|| "unexpected end of JSON".to_string())? {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => Ok(Json::Str(self.string()?)),
            b't' => self.literal("true", Json::Bool(true)),
            b'f' => self.literal("false", Json::Bool(false)),
            b'n' => self.literal("null", Json::Null),
            b'-' | b'0'..=b'9' => self.number(),
            c => Err(format!("unexpected `{}` at byte {}", c as char, self.i)),
        }
    }

    fn literal(&mut self, word: &str, v: Json) -> Result<Json, String> {
        if self.b[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            Ok(v)
        } else {
            Err(format!("expected `{word}` at byte {}", self.i))
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-')) {
            self.i += 1;
        }
        let s = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| "bad number".to_string())?;
        s.parse::<f64>().map(Json::Num).map_err(|_| format!("bad number `{s}` at byte {start}"))
    }

    fn object(&mut self) -> Result<Json, String> {
        self.i += 1; // `{`
        let mut kv: Vec<(String, Json)> = vec![];
        self.ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(Json::Obj(kv));
        }
        loop {
            self.ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected a key at byte {}", self.i));
            }
            let k = self.string()?;
            self.ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected `:` after `{k}` at byte {}", self.i));
            }
            self.i += 1;
            self.ws();
            let v = self.value()?;
            kv.push((k, v));
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Json::Obj(kv));
                }
                _ => return Err(format!("expected `,` or `}}` at byte {}", self.i)),
            }
        }
    }

    fn array(&mut self) -> Result<Json, String> {
        self.i += 1; // `[`
        let mut items: Vec<Json> = vec![];
        self.ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            self.ws();
            items.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(format!("expected `,` or `]` at byte {}", self.i)),
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.i += 1; // opening quote
        // Collected as bytes so multi-byte UTF-8 passes through untouched and is decoded once at the end.
        let mut raw: Vec<u8> = Vec::with_capacity(16);
        loop {
            let c = *self.b.get(self.i).ok_or_else(|| "unterminated string".to_string())?;
            self.i += 1;
            if c == b'"' {
                return Ok(String::from_utf8_lossy(&raw).into_owned());
            }
            if c != b'\\' {
                raw.push(c);
                continue;
            }
            let e = *self.b.get(self.i).ok_or_else(|| "unterminated escape".to_string())?;
            self.i += 1;
            match e {
                b'"' => raw.push(b'"'),
                b'\\' => raw.push(b'\\'),
                b'/' => raw.push(b'/'),
                b'b' => raw.push(0x08),
                b'f' => raw.push(0x0C),
                b'n' => raw.push(b'\n'),
                b'r' => raw.push(b'\r'),
                b't' => raw.push(b'\t'),
                b'u' => {
                    let hi = self.hex4()?;
                    // A high surrogate is only meaningful paired with the low one that follows it.
                    let cp = if (0xD800..0xDC00).contains(&hi) {
                        if self.peek() == Some(b'\\') && self.b.get(self.i + 1) == Some(&b'u') {
                            self.i += 2;
                            let lo = self.hex4()?;
                            if (0xDC00..0xE000).contains(&lo) {
                                0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                            } else {
                                0xFFFD
                            }
                        } else {
                            0xFFFD
                        }
                    } else {
                        hi
                    };
                    let mut buf = [0u8; 4];
                    raw.extend_from_slice(char::from_u32(cp).unwrap_or('\u{FFFD}').encode_utf8(&mut buf).as_bytes());
                }
                _ => return Err(format!("unknown escape `\\{}` at byte {}", e as char, self.i)),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        if self.i + 4 > self.b.len() {
            return Err("truncated \\u escape".into());
        }
        let s = std::str::from_utf8(&self.b[self.i..self.i + 4]).map_err(|_| "bad \\u escape".to_string())?;
        let v = u32::from_str_radix(s, 16).map_err(|_| format!("bad \\u escape `{s}`"))?;
        self.i += 4;
        Ok(v)
    }
}

// --------------------------------------------------------------- base64

fn sextet(c: u8) -> Option<u32> {
    Some(match c {
        b'A'..=b'Z' => (c - b'A') as u32,
        b'a'..=b'z' => (c - b'a' + 26) as u32,
        b'0'..=b'9' => (c - b'0' + 52) as u32,
        b'+' | b'-' => 62, // the standard and URL-safe alphabets, accepted together
        b'/' | b'_' => 63,
        _ => return None,
    })
}

/// Decode base64 in either alphabet, with or without padding, ignoring line breaks.
///
/// Malformed input is an error rather than a short decode: silently truncating an audio recording would
/// produce a transcript of half a sentence and no way to notice.
pub fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len() / 4 * 3 + 3);
    let mut acc: u32 = 0;
    let mut nbits: u32 = 0;
    for (i, &c) in bytes.iter().enumerate() {
        if matches!(c, b'\n' | b'\r' | b' ' | b'\t') {
            continue;
        }
        if c == b'=' {
            // Padding is only legal once, at the very end.
            if bytes[i..].iter().any(|&x| !matches!(x, b'=' | b'\n' | b'\r' | b' ' | b'\t')) {
                return Err(format!("`=` appears inside the base64 data, at byte {i}"));
            }
            break;
        }
        let Some(v) = sextet(c) else {
            return Err(format!("`{}` is not a base64 character (byte {i})", c as char));
        };
        acc = (acc << 6) | v;
        nbits += 6;
        if nbits >= 8 {
            nbits -= 8;
            out.push(((acc >> nbits) & 0xFF) as u8);
        }
    }
    if nbits == 6 {
        return Err("the base64 data ends on a dangling character".into());
    }
    Ok(out)
}

/// Split `data:[<mime>][;base64],<payload>` into its media type and payload.
pub fn split_data_url(s: &str) -> Option<(&str, &str)> {
    let (meta, payload) = s.strip_prefix("data:")?.split_once(',')?;
    Some((meta, payload))
}

/// The file extension a media type implies, for the decoder's probe hint only - the content is probed anyway.
pub fn mime_extension(mime: &str) -> Option<&'static str> {
    Some(match mime.trim().to_ascii_lowercase().as_str() {
        "audio/wav" | "audio/wave" | "audio/x-wav" | "audio/vnd.wave" | "audio/wavx" => "wav",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/mpeg" | "audio/mp3" | "audio/mp2" => "mp3",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" | "audio/aac" => "m4a",
        _ => return None,
    })
}

// --------------------------------------------------------------- audio in a JSON request

/// Field names that may carry the audio. `input_audio` first: that is how the OpenAI realtime-style clients
/// name it, and this server has seen that shape from a real desktop client.
const AUDIO_FIELDS: [&str; 9] = ["input_audio", "file", "audio", "input", "data", "audio_data", "file_data", "base64", "pcm"];
/// Keys under which a client may nest the whole request instead of putting it at the top level.
const NESTED: [&str; 4] = ["request", "body", "parameters", "params"];
/// Keys inside an object-valued audio field.
const AUDIO_IN_OBJECT: [&str; 6] = ["data", "file", "audio", "base64", "bytes", "content"];

/// Audio found in a request, already decoded.
pub struct DecodedAudio {
    pub bytes: Vec<u8>,
    /// Which field it came from, so an error can name it.
    pub field: String,
    /// `base64` or `data-url`.
    pub encoding: &'static str,
    /// The media type a data URL declared, if any.
    pub mime: Option<String>,
}

/// Audio found in a request.
///
/// `parent` is the object holding `value`, so a sibling key can say what those bytes are: a real client sends
/// `{"input_audio":{"data":"<base64>","format":"wav"}}`, with the container beside the audio rather than in it.
pub struct AudioRef<'a> {
    pub value: &'a Json,
    /// Where it was found, dotted, so an error can name it.
    pub field: String,
    pub parent: Option<&'a Json>,
}

impl AudioRef<'_> {
    /// A sibling value read leniently, when it is not empty.
    pub fn sibling(&self, key: &str) -> Option<String> {
        self.parent.and_then(|p| p.get(key)).and_then(as_hint).filter(|s| !s.trim().is_empty())
    }
}

/// A field carries audio when it is a non-empty string, or an object holding one.
fn audio_ref<'a>(owner: &'a Json, v: &'a Json, field: String) -> Option<AudioRef<'a>> {
    match v {
        Json::Str(s) if !s.trim().is_empty() => Some(AudioRef { value: v, field, parent: Some(owner) }),
        Json::Obj(_) => AUDIO_IN_OBJECT
            .iter()
            .find_map(|k| v.get(k))
            .filter(|inner| matches!(inner, Json::Str(s) if !s.trim().is_empty()))
            .map(|inner| AudioRef { value: inner, field, parent: Some(v) }),
        _ => None,
    }
}

/// Find the audio in a JSON request, checking the usual field names and one level of nesting.
pub fn find_audio(root: &Json) -> Option<AudioRef<'_>> {
    for name in AUDIO_FIELDS {
        if let Some(v) = root.get(name) {
            if let Some(r) = audio_ref(root, v, name.to_string()) {
                return Some(r);
            }
        }
    }
    for name in NESTED {
        if let Some(sub) = root.get(name) {
            for inner_name in AUDIO_FIELDS {
                if let Some(v) = sub.get(inner_name) {
                    if let Some(r) = audio_ref(sub, v, format!("{name}.{inner_name}")) {
                        return Some(r);
                    }
                }
            }
        }
    }
    None
}

/// A value read as a short hint: strings as written, numbers as written.
pub fn as_hint(v: &Json) -> Option<String> {
    match v {
        Json::Str(s) => Some(s.clone()),
        Json::Num(n) => Some(fmt_num(*n)),
        _ => None,
    }
}

/// Decode an audio field: a `data:` URL, or bare base64.
pub fn decode_audio(field: &str, node: &Json) -> Result<DecodedAudio, String> {
    let Json::Str(s) = node else {
        return Err(format!("the `{field}` field is a {}, not a string", node.kind()));
    };
    let s = s.trim();
    if s.is_empty() {
        return Err(format!("the `{field}` field is empty"));
    }
    if let Some((meta, payload)) = split_data_url(s) {
        let mime = meta.split(';').next().unwrap_or("").trim();
        return Ok(DecodedAudio {
            bytes: base64_decode(payload)?,
            field: field.to_string(),
            encoding: "data-url",
            mime: if mime.is_empty() { None } else { Some(mime.to_string()) },
        });
    }
    Ok(DecodedAudio { bytes: base64_decode(s)?, field: field.to_string(), encoding: "base64", mime: None })
}

// --------------------------------------------------------------- parameters and diagnostics

/// A number as a client would have written it, so `temperature: 0` reads as `0` and not `0.0`.
fn fmt_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// Flatten a JSON request into the same `name -> value` pairs a multipart body produces, so both travel
/// through one set of parameter checks.
///
/// Scalars become their text form, arrays join with commas (`timestamp_granularities` is an array in JSON and
/// a repeated field in multipart), and `null` is dropped. Objects are not parameters: they are searched for
/// audio instead.
pub fn flatten(root: &Json) -> Vec<(String, String)> {
    let mut out = vec![];
    let Json::Obj(kv) = root else { return out };
    for (k, v) in kv {
        match v {
            Json::Null => {}
            Json::Str(s) => out.push((k.clone(), s.clone())),
            Json::Bool(b) => out.push((k.clone(), b.to_string())),
            Json::Num(n) => out.push((k.clone(), fmt_num(*n))),
            Json::Arr(a) => {
                let joined: Vec<String> = a
                    .iter()
                    .filter_map(|x| match x {
                        Json::Str(s) => Some(s.clone()),
                        Json::Num(n) => Some(fmt_num(*n)),
                        _ => None,
                    })
                    .collect();
                out.push((k.clone(), joined.join(",")));
            }
            Json::Obj(_) => {}
        }
    }
    out
}

/// Values safe to print: identifiers and enums, never audio or free text.
const PRINTABLE: [&str; 6] = ["model", "language", "response_format", "stream", "task", "timestamp_granularities"];

/// Describe a request as `name=type(detail)` pairs - its schema, not its contents.
///
/// A log line that carries the audio, a prompt or a credential is a leak, so long strings are reduced to
/// their length and only the whitelisted names above show a value. Enough to identify an unknown client's
/// shape; not enough to reconstruct what it said.
pub fn describe(root: &Json) -> String {
    let mut out = String::new();
    match root {
        Json::Obj(kv) => {
            let _ = write!(out, "json object, {} field(s)", kv.len());
            for (k, v) in kv {
                let _ = write!(out, " {}", describe_field(k, v));
            }
        }
        Json::Arr(a) => {
            let _ = write!(out, "json array of {}", a.len());
        }
        other => {
            let _ = write!(out, "json {}", other.kind());
        }
    }
    out
}

fn describe_field(k: &str, v: &Json) -> String {
    let known = PRINTABLE.contains(&k.to_ascii_lowercase().as_str());
    let mut s = format!("{k}={}", v.kind());
    match v {
        Json::Str(t) => {
            let trimmed = t.trim();
            if let Some((meta, _)) = split_data_url(trimmed) {
                let mime = meta.split(';').next().unwrap_or("").trim();
                let _ = write!(s, "(len={}, data-url mime={})", t.len(), if mime.is_empty() { "-" } else { mime });
            } else if known {
                let shown: String = trimmed.chars().take(48).collect();
                let _ = write!(s, "={shown:?}");
            } else if k.eq_ignore_ascii_case("filename") {
                // The extension says which container to expect; the name itself may be a person's meeting.
                let _ = write!(s, "(len={}, ext={})", t.len(), t.rsplit_once('.').map(|(_, e)| e).unwrap_or("-"));
            } else {
                let _ = write!(s, "(len={})", t.len());
            }
        }
        Json::Arr(a) => {
            let _ = write!(s, "(len={})", a.len());
        }
        Json::Obj(o) => {
            let names: Vec<&str> = o.iter().map(|(n, _)| n.as_str()).collect();
            let _ = write!(s, "(keys={})", names.join(","));
        }
        Json::Num(n) => {
            let _ = write!(s, "={}", fmt_num(*n));
        }
        Json::Bool(b) => {
            let _ = write!(s, "={b}");
        }
        Json::Null => {}
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in s.chunks(3) {
            let n = ((c[0] as u32) << 16) | ((c.get(1).copied().unwrap_or(0) as u32) << 8) | c.get(2).copied().unwrap_or(0) as u32;
            out.push(A[(n >> 18) as usize & 63] as char);
            out.push(A[(n >> 12) as usize & 63] as char);
            if c.len() > 1 {
                out.push(A[(n >> 6) as usize & 63] as char);
            } else {
                out.push('=');
            }
            if c.len() > 2 {
                out.push(A[n as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
        out
    }

    #[test]
    fn parses_the_shapes_a_client_sends() {
        let v = parse(br#"{"model":"whisper-1","language":"ar","stream":false,"temperature":0,"file":"AAECAw=="}"#).unwrap();
        assert_eq!(v.get("model").unwrap().kind(), "string");
        assert_eq!(v.get("MODEL").unwrap().kind(), "string", "keys are matched case-insensitively");
        assert_eq!(v.get("temperature").unwrap(), &Json::Num(0.0));
        assert_eq!(v.get("file").unwrap(), &Json::Str("AAECAw==".into()));
        assert_eq!(parse(b"[]").unwrap(), Json::Arr(vec![]));
        assert_eq!(parse(b"{}").unwrap(), Json::Obj(vec![]));
        assert_eq!(parse(b"  null  ").unwrap(), Json::Null);
        assert!(parse(br#"{"a":1,}"#).is_err(), "a trailing comma is not JSON");
        assert!(parse(br#"{"a":}"#).is_err());
    }

    #[test]
    fn decodes_escapes_and_surrogate_pairs() {
        // \u0645\u062d = "مح", and a surrogate pair for U+1F600.
        let v = parse(r#"{"t":"\u0645\u062d \uD83D\uDE00\n"}"#).unwrap();
        assert_eq!(v.get("t").unwrap(), &Json::Str("مح \u{1F600}\n".into()));
        assert!(parse(r#"{"t":"\q"}"#).is_err());
        assert!(parse(r#"{"t":"abc"#).is_err(), "unterminated string");
    }

    #[test]
    fn base64_round_trips_and_rejects_damage() {
        for data in [b"".to_vec(), b"a".to_vec(), b"ab".to_vec(), b"abc".to_vec(), b"RIFF----WAVEfmt ".to_vec(), vec![0xFFu8; 512]] {
            let encoded = b64(&data);
            assert_eq!(base64_decode(&encoded).unwrap(), data, "round trip of {}", encoded.len());
            // The same bytes with line breaks, and with the padding removed, must decode identically.
            let unpadded = encoded.trim_end_matches('=');
            let mut wrapped = String::new();
            for (i, c) in encoded.chars().enumerate() {
                if i > 0 && i % 4 == 0 {
                    wrapped.push_str("\r\n");
                }
                wrapped.push(c);
            }
            assert_eq!(base64_decode(&unpadded).unwrap(), data, "unpadded");
            assert_eq!(base64_decode(&wrapped).unwrap(), data, "line-wrapped");
        }
        assert!(base64_decode("A").is_err(), "a dangling sextet");
        assert!(base64_decode("AA*A").is_err(), "a character outside the alphabet");
        assert!(base64_decode("A=AA").is_err(), "padding in the middle");
    }

    #[test]
    fn reads_audio_from_every_place_a_client_may_put_it() {
        let a = b64(b"RIFFfakewavdata");
        for body in [
            format!(r#"{{"file":"{a}"}}"#),
            format!(r#"{{"audio":"{a}"}}"#),
            format!(r#"{{"input":"{a}"}}"#),
            format!(r#"{{"input_audio":"{a}"}}"#),
            format!(r#"{{"file":{{"filename":"x.wav","data":"{a}"}}}}"#),
            format!(r#"{{"input_audio":{{"data":"{a}","format":"wav"}}}}"#),
            format!(r#"{{"request":{{"audio":"{a}"}}}}"#),
            format!(r#"{{"data":"data:audio/wav;base64,{a}"}}"#),
        ] {
            let v = parse(body.as_bytes()).unwrap();
            let r = find_audio(&v).unwrap_or_else(|| panic!("no audio found in {body}"));
            let d = decode_audio(&r.field, r.value).unwrap();
            assert_eq!(d.bytes, b"RIFFfakewavdata".to_vec(), "wrong bytes for {body}");
        }
        assert!(find_audio(&parse(br#"{"model":"whisper-1"}"#).unwrap()).is_none(), "metadata only is not audio");
    }

    #[test]
    fn data_urls_carry_their_media_type() {
        let v = parse(r#"{"file":"data:audio/mpeg;base64,QUJD"}"#).unwrap();
        let r = find_audio(&v).unwrap();
        let d = decode_audio(&r.field, r.value).unwrap();
        assert_eq!(d.encoding, "data-url");
        assert_eq!(d.mime.as_deref(), Some("audio/mpeg"));
        assert_eq!(mime_extension(d.mime.as_deref().unwrap()), Some("mp3"));
        assert_eq!(mime_extension("application/pdf"), None);
    }

    #[test]
    fn reads_the_shape_a_real_client_sends() {
        // Exactly what the desktop client posted, taken from the diagnostic line in the server log:
        //   input_audio=object(keys=data,format)
        let v = parse(r#"{"model":"whisper-1","input_audio":{"data":"UklGRg==","format":"wav"}}"#).unwrap();
        let r = find_audio(&v).expect("`input_audio` must be recognised");
        assert_eq!(r.field, "input_audio");
        assert_eq!(decode_audio(&r.field, r.value).unwrap().bytes, *b"RIFF", "the bytes must decode");
        assert_eq!(r.sibling("format").as_deref(), Some("wav"), "the declared container must be readable");
        assert_eq!(r.sibling("model"), None, "the hint comes from the audio's own object, not the whole request");

        // The same bytes as a data URL inside `input_audio`.
        let v = parse(r#"{"input_audio":{"data":"data:audio/wav;base64,UklGRg==","format":"wav"}}"#).unwrap();
        let r = find_audio(&v).unwrap();
        let d = decode_audio(&r.field, r.value).unwrap();
        assert_eq!(d.encoding, "data-url");
        assert_eq!(d.mime.as_deref(), Some("audio/wav"));

        // Base64 straight in the field, with the format written beside it.
        let v = parse(r#"{"input_audio":"UklGRg==","format":"wav"}"#).unwrap();
        let r = find_audio(&v).unwrap();
        assert_eq!(r.sibling("format").as_deref(), Some("wav"));
        assert_eq!(decode_audio(&r.field, r.value).unwrap().bytes, *b"RIFF");
    }

    #[test]
    fn flattens_json_types_into_multipart_equivalents() {
        let v = parse(r#"{"model":"whisper-1","temperature":0,"stream":true,"timestamp_granularities":["word"],"note":null,"inner":{"a":1}}"#).unwrap();
        let f = flatten(&v);
        let get = |k: &str| f.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("model").as_deref(), Some("whisper-1"));
        assert_eq!(get("temperature").as_deref(), Some("0"), "0 must not read as 0.0");
        assert_eq!(get("stream").as_deref(), Some("true"));
        assert_eq!(get("timestamp_granularities").as_deref(), Some("word"), "arrays become comma lists");
        assert!(get("note").is_none(), "null is dropped");
        assert!(get("inner").is_none(), "objects are not parameters");
    }

    #[test]
    fn the_diagnostic_names_fields_without_printing_contents() {
        let secret = "my private meeting recording";
        let audio = b64(&vec![7u8; 300]);
        let v = parse(
            format!(r#"{{"model":"whisper-1","file":"{audio}","prompt":"{secret}","filename":"meeting-with-sam.wav","audio_data":"data:audio/wav;base64,QUJD","temperature":0}}"#)
                .as_bytes(),
        )
        .unwrap();
        let d = describe(&v);
        assert!(d.contains("model=string=\"whisper-1\""), "identifiers are shown: {d}");
        assert!(d.contains("temperature=number=0"), "numbers are shown: {d}");
        assert!(d.contains("data-url mime=audio/wav"), "the media type is shown: {d}");
        assert!(d.contains("ext=wav"), "the extension is shown: {d}");
        assert!(!d.contains(&audio), "the base64 payload must not appear: {d}");
        assert!(!d.contains(secret), "free text must not appear: {d}");
        assert!(!d.contains("meeting-with-sam"), "a file name must not appear: {d}");
        assert!(d.contains("prompt=string(len="), "a long string shows only its length: {d}");
        assert!(describe(&parse(br#"{"a":[1,2]}"#).unwrap()).contains("a=array(len=2)"));
    }

    #[test]
    fn only_json_looking_bodies_are_sniffed() {
        assert!(looks_like_json(b"  {\"a\":1}"));
        assert!(looks_like_json(b"\r\n[1,2]"));
        assert!(!looks_like_json(b"RIFF....WAVE"));
        assert!(!looks_like_json(b"\xFF\xFB...."), "an MP3 frame");
        assert!(!looks_like_json(b""));
    }
}