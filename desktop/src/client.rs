//! A minimal HTTP/1.1 client for the transcription API.
//!
//! Hand-written because the request is one shape - a POST with a known body - and the response is one
//! shape, which is far less code and far less startup than pulling in a client stack. It speaks just
//! enough: `Connection: close`, `Content-Length`, and chunked transfer as a fallback for a server that
//! prefers it.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// One call to the server, and how long it took.
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub elapsed: Duration,
}

impl Reply {
    /// The body as text, when it is valid UTF-8.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The `text` field of a transcription response, and the `error.message` of a failure.
    pub fn json_field(&self, key: &str) -> Option<String> {
        let v = crate::msg::parse(std::str::from_utf8(&self.body).ok()?).ok()?;
        // An OpenAI error nests under `error`, which is itself an object carrying `message`.
        if let Some(err) = v.get("error") {
            if let Some(m) = err.get("message").and_then(|m| m.as_str()) {
                return Some(m.to_string());
            }
        }
        v.get(key).and_then(|x| x.as_str()).map(str::to_string)
    }
}

pub fn request(host: &str, port: u16, method: &str, path: &str, body: Option<&[u8]>, content_type: Option<&str>, api_key: &str, timeout: Duration) -> Result<Reply, String> {
    let start = Instant::now();
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {host}:{port}: {e}"))?
        .next()
        .ok_or_else(|| format!("{host}:{port} resolved to nothing"))?;
    let timeout_at = start + timeout;

    let mut stream = TcpStream::connect(addr).map_err(|e| format!("cannot reach the server at {host}:{port}: {e}"))?;
    stream.set_read_timeout(Some(remaining(timeout_at))).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(remaining(timeout_at))).map_err(|e| e.to_string())?;
    stream.set_nodelay(true).ok();

    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nAccept: */*\r\nConnection: close\r\n");
    if let Some(ct) = content_type {
        req.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    if !api_key.is_empty() {
        req.push_str(&format!("Authorization: Bearer {api_key}\r\n"));
    }
    req.push_str(&format!("Content-Length: {}\r\n\r\n", body.map(|b| b.len()).unwrap_or(0)));

    stream.write_all(req.as_bytes()).map_err(|e| format!("cannot send the request: {e}"))?;
    if let Some(b) = body {
        stream.write_all(b).map_err(|e| format!("cannot send the request body: {e}"))?;
    }
    stream.flush().ok();

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| format!("the server closed the response early: {e}"))?;
    let (head_len, head) = split_headers(&raw)?;
    let (status, headers) = parse_head(std::str::from_utf8(head).map_err(|_| "the response head is not text")?)?;
    let body = decode_body(&raw[head_len..], &headers)?;
    Ok(Reply { status, body, elapsed: start.elapsed() })
}

fn remaining(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(50))
}

fn split_headers(raw: &[u8]) -> Result<(usize, &[u8]), String> {
    raw.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| Ok((i + 4, &raw[..i])))
        .unwrap_or_else(|| Err("the response has no header terminator".to_string()))
}

fn parse_head(head: &str) -> Result<(u16, Vec<(String, String)>), String> {
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or("an empty response")?;
    let mut parts = status_line.split_whitespace();
    let _version = parts.next();
    let status = parts.next().and_then(|s| s.parse::<u16>().ok()).ok_or_else(|| format!("malformed status line `{status_line}`"))?;
    let headers = lines
        .filter(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Ok((status, headers))
}

/// Read the payload: by length when the server says so, chunk by chunk when it is chunked, and to the end
/// of the stream otherwise. Every branch is bounded, so a lying header cannot make this allocate forever.
fn decode_body(rest: &[u8], headers: &[(String, String)]) -> Result<Vec<u8>, String> {
    if headers.iter().any(|(k, v)| k == "transfer-encoding" && v.contains("chunked")) {
        return decode_chunked(rest);
    }
    if let Some((_, v)) = headers.iter().find(|(k, _)| k == "content-length") {
        let n: usize = v.parse().map_err(|_| format!("bad Content-Length `{v}`"))?;
        return Ok(rest.iter().take(n).copied().collect());
    }
    Ok(rest.to_vec())
}

fn decode_chunked(mut input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let line_end = input.windows(2).position(|w| w == b"\r\n").ok_or("truncated chunk header")?;
        let head = std::str::from_utf8(&input[..line_end]).map_err(|_| "chunk header is not text")?;
        let size_text = head.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| format!("bad chunk size `{size_text}`"))?;
        input = &input[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if input.len() < size {
            return Err("truncated chunk body".to_string());
        }
        out.extend_from_slice(&input[..size]);
        input = &input[size..];
        // A chunk is followed by CRLF.
        if input.len() >= 2 && &input[..2] == b"\r\n" {
            input = &input[2..];
        }
    }
}

/// Build a `multipart/form-data` body. Field order is fixed: the file last, which is what most servers
/// expect and what the OpenAI client sends.
pub fn multipart(fields: &[(&str, &str)], file_name: &str, file_type: &str, file: &[u8]) -> Vec<u8> {
    const BOUNDARY: &str = "--tinylid9f2c4e7a1b3d5e8f";
    let mut out: Vec<u8> = Vec::with_capacity(file.len() + fields.len() * 96 + 256);
    for (k, v) in fields {
        out.extend_from_slice(format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    out.extend_from_slice(format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: {file_type}\r\n\r\n").as_bytes());
    out.extend_from_slice(file);
    out.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    out
}

pub fn multipart_content_type() -> &'static str {
    "multipart/form-data; boundary=--tinylid9f2c4e7a1b3d5e8f"
}

/// A 44-byte RIFF header around PCM16 mono audio, which is what every decoder here accepts.
pub fn wav_header(samples: usize, rate: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    let data_len = (samples * 2) as u32;
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(data_len + 36).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * 2).to_le_bytes()); // byte rate
    h[32..34].copy_from_slice(&2u16.to_le_bytes()); // block align
    h[34..36].copy_from_slice(&16u16.to_le_bytes()); // bits per sample
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_len.to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wav_header_describes_the_audio_that_follows() {
        let h = wav_header(1600, 16_000);
        assert_eq!(&h[0..4], b"RIFF");
        assert_eq!(&h[8..12], b"WAVE");
        assert_eq!(&h[12..16], b"fmt ");
        assert_eq!(u32::from_le_bytes([h[24], h[25], h[26], h[27]]), 16_000);
        assert_eq!(u16::from_le_bytes([h[22], h[23]]), 1);
        assert_eq!(u32::from_le_bytes([h[40], h[41], h[42], h[43]]), 3200);
        assert_eq!(u32::from_le_bytes([h[4], h[5], h[6], h[7]]), 3200 + 36);
    }

    #[test]
    fn chunked_bodies_are_reassembled() {
        // "abc" + "de" + terminator
        let wire = b"3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(wire).unwrap(), b"abcde");
    }

    #[test]
    fn a_truncated_chunk_is_an_error_not_a_short_read() {
        assert!(decode_chunked(b"9\r\nabc\r\n").is_err());
        assert!(decode_chunked(b"zz\r\nabc").is_err());
    }

    #[test]
    fn multipart_carries_every_field_and_the_file() {
        let body = multipart(&[("model", "whisper-1"), ("language", "ar")], "a.wav", "audio/wav", b"RIFF....");
        let s = String::from_utf8_lossy(&body).into_owned();
        assert!(s.contains("name=\"model\"") && s.contains("whisper-1"));
        assert!(s.contains("name=\"language\"") && s.contains("ar"));
        assert!(s.contains("filename=\"a.wav\"") && s.contains("RIFF...."));
        assert!(s.ends_with("--tinylid9f2c4e7a1b3d5e8f--\r\n"));
        // The boundary in the header must be the one in the body, or the server sees one big blob.
        assert!(multipart_content_type().ends_with("boundary=--tinylid9f2c4e7a1b3d5e8f"));
    }
}