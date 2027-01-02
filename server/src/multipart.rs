//! `multipart/form-data` parsing, without copying the parts.
//!
//! OpenAI clients send the audio and its parameters as one multipart body. Parts are returned as slices of the
//! request buffer, so a 20 MiB recording is not duplicated on the way to the decoder.

use crate::http::HttpError;

/// One part of a multipart body.
pub struct Part<'a> {
    pub name: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub data: &'a [u8],
}

impl<'a> Part<'a> {
    /// The part's fields as a string, trimmed; `None` when it is not valid UTF-8.
    pub fn text(&self) -> Option<&'a str> {
        std::str::from_utf8(self.data).ok().map(|s| s.trim())
    }
}

/// Split a body into its parts. `boundary` is what the Content-Type header carried.
pub fn parse<'a>(body: &'a [u8], boundary: &str) -> Result<Vec<Part<'a>>, HttpError> {
    if boundary.is_empty() {
        return Err(HttpError::BadRequest("the multipart boundary is missing".into()));
    }
    let delim = format!("--{boundary}");
    let mut parts = vec![];
    let mut search_from = 0usize;
    // The preamble before the first boundary is ignored, per RFC 2046.
    while let Some(rel) = find(&body[search_from..], delim.as_bytes()) {
        let start = search_from + rel;
        let after = start + delim.len();
        // End of the body: a boundary followed by "--"
        if body.get(after..after + 2) == Some(&b"--"[..]) {
            break;
        }
        // Skip the CRLF (or the transport padding) that follows the boundary.
        let mut data_start = after;
        if body.get(data_start..data_start + 2) == Some(&b"\r\n"[..]) {
            data_start += 2;
        } else if body.get(data_start..data_start + 1) == Some(&b"\n"[..]) {
            data_start += 1;
        }
        // The next boundary, if any, ends this part; the trailing CRLF belongs to the boundary.
        let part_end = find(&body[data_start..], delim.as_bytes()).map(|r| data_start + r).unwrap_or(body.len());
        let mut data_end = part_end;
        if data_end >= 2 && &body[data_end - 2..data_end] == b"\r\n" {
            data_end -= 2;
        } else if data_end >= 1 && body[data_end - 1] == b'\n' {
            data_end -= 1;
        }
        let (headers, data) = split_headers(&body[data_start..data_end]);
        let mut name = String::new();
        let mut filename = None;
        let mut content_type = None;
        for (k, v) in headers {
            match k.to_ascii_lowercase().as_str() {
                "content-disposition" => {
                    for (pk, pv) in parse_params(&v) {
                        match pk.to_ascii_lowercase().as_str() {
                            "name" => name = pv,
                            "filename" => filename = Some(pv),
                            _ => {}
                        }
                    }
                }
                "content-type" => content_type = Some(v),
                _ => {}
            }
        }
        parts.push(Part { name, filename, content_type, data });
        search_from = part_end;
    }
    if parts.is_empty() {
        return Err(HttpError::BadRequest("the multipart body has no parts".into()));
    }
    Ok(parts)
}

/// Split a part into its header block and its payload at the first blank line.
///
/// A blank line is an empty line, which RFC 2046 allows to be written `CRLF CRLF`, `LFLF`, `CRLFLF` or `LFCRLF`;
/// the search has to accept all four, because `CRLF CRLF` contains no two consecutive `LF` bytes.
fn split_headers(block: &[u8]) -> (Vec<(String, String)>, &[u8]) {
    for i in 0..block.len() {
        // A blank line starting at `i`: nothing between the line break that ends it and the one before.
        for (brk, tail) in [(&b"\r\n\r\n"[..], 4usize), (&b"\n\n"[..], 2), (&b"\r\n\n"[..], 3), (&b"\n\r\n"[..], 3)] {
            if block[i..].starts_with(brk) {
                return (parse_headers(&block[..i]), &block[i + tail..]);
            }
        }
    }
    // No blank line. A part with headers and a binary payload that happens to contain no line break at all
    // is kept whole rather than mis-read as headers with an empty payload.
    if block.windows(2).any(|w| w == b"\r\n" || w == b"\n") {
        (parse_headers(block), &block[..0])
    } else {
        (vec![], block)
    }
}

fn parse_headers(head: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(head);
    let mut out = vec![];
    for line in text.split(|c| c == '\n' || c == '\r') {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

/// Split `type/x; name="a"; filename=b` into its parameter pairs.
fn parse_params(value: &str) -> Vec<(String, String)> {
    let mut segments: Vec<String> = vec![];
    let mut cur = String::new();
    let mut in_quotes = false;
    for c in value.chars() {
        if c == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if c == ';' && !in_quotes {
            segments.push(std::mem::take(&mut cur));
            continue;
        }
        cur.push(c);
    }
    segments.push(cur);
    let mut out = vec![];
    for seg in segments {
        if let Some((k, v)) = seg.split_once('=') {
            out.push((unquote(k.trim()), unquote(v.trim())));
        }
    }
    out
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_fields_and_files() {
        let boundary = "----abc123";
        let mut body: Vec<u8> = format!("--{boundary}\r\n").into_bytes();
        body.extend_from_slice(b"Content-Disposition: form-data; name=\"model\"\r\n\r\ntinyasr\r\n");
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Disposition: form-data; name=\"file\"; filename=\"clip.wav\"\r\nContent-Type: audio/wav\r\n\r\n");
        body.extend_from_slice(&[1u8, 2, 3, 4, 5]);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let parts = parse(&body, boundary).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].name, "model");
        assert_eq!(parts[0].text(), Some("tinyasr"));
        assert_eq!(parts[1].name, "file");
        assert_eq!(parts[1].filename.as_deref(), Some("clip.wav"));
        assert_eq!(parts[1].data, &[1, 2, 3, 4, 5]);
    }

    #[test]
    fn crlf_headers_with_a_binary_payload_without_line_breaks() {
        // What curl sends for a .wav: CRLF headers, then a payload that contains no LF at all.
        // `CRLFCRLF` holds no two consecutive LF bytes, so a blank line must be recognised as CRLF CRLF.
        let boundary = "----xyz";
        let payload: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        let mut body = format!("--{boundary}\r\n").into_bytes();
        body.extend_from_slice(b"Content-Disposition: form-data; name=\"file\"; filename=\"clip.wav\"\r\nContent-Type: audio/x-wav\r\n\r\n");
        body.extend_from_slice(&payload);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let parts = parse(&body, boundary).unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].name, "file");
        assert_eq!(parts[0].filename.as_deref(), Some("clip.wav"));
        assert_eq!(parts[0].data, &payload[..], "the payload must survive byte for byte");
    }

    #[test]
    fn handles_lf_only_and_missing_final_crlf() {
        let boundary = "b";
        let body = format!("--b\nContent-Disposition: form-data; name=file; filename=x.mp3\n\nHELLO").into_bytes();
        let parts = parse(&body, boundary).unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].text(), Some("HELLO"));
        assert_eq!(parts[0].filename.as_deref(), Some("x.mp3"));
    }
}