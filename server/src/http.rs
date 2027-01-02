//! A small HTTP/1.1 server: request parsing, responses, keep-alive and server-sent events.
//!
//! Written here rather than pulled from a framework because what the API needs is one JSON endpoint, two status
//! endpoints and SSE - a fraction of what an async stack brings in, and a thread per connection on localhost costs
//! less than the runtime it would serve. Request bodies are read in full, bounded by `max_request_bytes`;
//! responses are either a buffer or a stream flushed event by event.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A parsed request.
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
    pub peer: SocketAddr,
    pub started: Instant,
    /// Set when the client asked for `Connection: close`.
    pub client_close: bool,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(|s| s.as_str())
    }

    pub fn query_param(&self, name: &str) -> Option<&str> {
        self.query.get(name).map(|s| s.as_str())
    }

    /// The bearer token, if the request carries one.
    pub fn bearer(&self) -> Option<&str> {
        let v = self.header("authorization")?;
        match v.split_once(' ') {
            Some((k, rest)) if k.eq_ignore_ascii_case("bearer") => Some(rest.trim()),
            _ => Some(v.trim()),
        }
    }

    /// The boundary of a `multipart/form-data` body, if there is one.
    pub fn boundary(&self) -> Option<&str> {
        let ct = self.header("content-type")?;
        for part in ct.split(';') {
            let p = part.trim();
            if let Some(rest) = p.strip_prefix("boundary=") {
                return Some(rest.trim().trim_matches('"'));
            }
        }
        None
    }

    pub fn content_length(&self) -> usize {
        self.header("content-length").and_then(|v| v.trim().parse().ok()).unwrap_or(0)
    }
}

/// Errors that stop a request before a response has been written.
#[derive(Debug)]
pub enum HttpError {
    BadRequest(String),
    Unauthorized(String),
    NotFound(String),
    PayloadTooLarge(usize),
    UnsupportedMediaType(String),
    TooManyRequests,
    Internal(String),
}

impl HttpError {
    pub fn status(&self) -> u16 {
        match self {
            HttpError::BadRequest(_) => 400,
            HttpError::Unauthorized(_) => 401,
            HttpError::NotFound(_) => 404,
            HttpError::PayloadTooLarge(_) => 413,
            HttpError::UnsupportedMediaType(_) => 415,
            HttpError::TooManyRequests => 503,
            HttpError::Internal(_) => 500,
        }
    }
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::BadRequest(m) => write!(f, "{m}"),
            HttpError::Unauthorized(m) => write!(f, "{m}"),
            HttpError::NotFound(m) => write!(f, "{m}"),
            HttpError::PayloadTooLarge(n) => write!(f, "the request body is larger than the {n} byte limit"),
            HttpError::UnsupportedMediaType(m) => write!(f, "{m}"),
            HttpError::TooManyRequests => write!(f, "the server is at its connection limit"),
            HttpError::Internal(m) => write!(f, "{m}"),
        }
    }
}

/// Writes responses on a connection.
pub struct Conn<'a> {
    stream: &'a mut TcpStream,
    /// Set by the handler when it wants the connection closed afterwards.
    pub close: bool,
}

impl<'a> Conn<'a> {
    /// A complete response: status, headers and body.
    pub fn respond(&mut self, status: u16, content_type: &str, body: &[u8], extra: &[(&str, String)]) -> std::io::Result<()> {
        let mut head = format!("HTTP/1.1 {} {}\r\n", status, reason(status));
        head.push_str(&format!("Content-Type: {content_type}\r\nContent-Length: {}\r\n", body.len()));
        for (k, v) in extra {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str(&format!("Date: {}\r\n\r\n", http_date()));
        self.stream.write_all(head.as_bytes())?;
        self.stream.write_all(body)?;
        self.stream.flush()
    }

    /// Begin a `text/event-stream` response.
    pub fn begin_stream(&mut self) -> std::io::Result<()> {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\nDate: {}\r\n\r\n",
            http_date()
        );
        self.stream.write_all(head.as_bytes())?;
        self.stream.flush()
    }

    /// One SSE event. `event` may be `None` for the default message event.
    pub fn event(&mut self, data: &str, event: Option<&str>) -> std::io::Result<()> {
        if let Some(e) = event {
            self.stream.write_all(format!("event: {e}\n").as_bytes())?;
        }
        self.stream.write_all(b"data: ")?;
        self.stream.write_all(data.as_bytes())?;
        self.stream.write_all(b"\n\n")?;
        self.stream.flush()
    }

    /// End an SSE response with the `[DONE]` sentinel OpenAI clients look for.
    ///
    /// An event stream has no Content-Length, so the only way a client can tell the end is the socket closing;
    /// a reader that waits for more events would otherwise block forever.
    pub fn finish_stream(&mut self) -> std::io::Result<()> {
        self.event("[DONE]", None)?;
        self.stream.flush()?;
        self.close = true;
        Ok(())
    }
}

pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

/// An HTTP date, so responses carry one without pulling in a time crate.
pub fn http_date() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    http_date_from(secs)
}

pub fn http_date_from(secs: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let days = secs / 86400;
    let rem = secs % 86400;
    let mut y = 1970i64;
    let mut d0 = days as i64;
    loop {
        let len = if is_leap(y) { 366 } else { 365 };
        if d0 < len {
            break;
        }
        d0 -= len;
        y += 1;
    }
    let mut month = 0;
    loop {
        let len = days_in_month(y, month);
        if d0 < len {
            break;
        }
        d0 -= len;
        month += 1;
    }
    format!(
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
        DAYS[(((days as i64) + 4) % 7) as usize],
        d0 + 1,
        MONTHS[month],
        y,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: usize) -> i64 {
    [31, 28 + if is_leap(y) { 1 } else { 0 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][m]
}

/// What the server does with a request. Implementations write the response themselves.
pub trait Handler: Send + Sync + 'static {
    fn handle(&self, req: Request, conn: &mut Conn) -> Result<(), HttpError>;
}

#[derive(Clone)]
pub struct ServerConfig {
    pub max_request_bytes: usize,
    pub max_connections: usize,
    pub idle_timeout: Duration,
    pub read_timeout: Duration,
    pub keep_alive: bool,
}

pub struct Server {
    listener: TcpListener,
    cfg: ServerConfig,
    handler: Arc<dyn Handler>,
    stop: Arc<AtomicBool>,
    pub active: Arc<AtomicU64>,
    pub accepted: Arc<AtomicU64>,
    pub rejected: Arc<AtomicU64>,
}

impl Server {
    pub fn bind(addr: SocketAddr, cfg: ServerConfig, handler: Arc<dyn Handler>) -> std::io::Result<Server> {
        let listener = TcpListener::bind(addr)?;
        // Non-blocking so `run` can poll the stop flag instead of blocking in `accept`.
        listener.set_nonblocking(true)?;
        Ok(Server {
            listener,
            cfg,
            handler,
            stop: Arc::new(AtomicBool::new(false)),
            active: Arc::new(AtomicU64::new(0)),
            accepted: Arc::new(AtomicU64::new(0)),
            rejected: Arc::new(AtomicU64::new(0)),
        })
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Stop the accept loop.
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        // Connecting to our own listener makes a blocked `accept` return.
        if let Ok(a) = self.listener.local_addr() {
            let _ = TcpStream::connect(a);
        }
    }

    /// Accept and serve until `shutdown`.
    pub fn run(&self, external_stop: &AtomicBool) -> std::io::Result<()> {
        let mut n = 0u32;
        while !self.stop.load(Ordering::Relaxed) && !external_stop.load(Ordering::Relaxed) {
            let (mut stream, peer) = match self.listener.accept() {
                Ok(x) => x,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::Interrupted => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionAborted => continue,
                Err(e) => return Err(e),
            };
            if self.active.load(Ordering::Relaxed) as usize >= self.cfg.max_connections {
                self.rejected.fetch_add(1, Ordering::Relaxed);
                reject(&mut stream);
                continue;
            }
            n += 1;
            self.accepted.fetch_add(1, Ordering::Relaxed);
            self.active.fetch_add(1, Ordering::Relaxed);
            let handler = self.handler.clone();
            let cfg = self.cfg.clone();
            let active = self.active.clone();
            let stop = self.stop.clone();
            std::thread::Builder::new()
                .stack_size(4 << 20)
                .name(format!("conn-{n}"))
                .spawn(move || {
                    let _ = serve_connection(stream, peer, &handler, &cfg);
                    active.fetch_sub(1, Ordering::Relaxed);
                    let _ = stop;
                })
                .map_err(|e| std::io::Error::other(format!("cannot start a connection thread: {e}")))?;
        }
        Ok(())
    }
}

/// Refuse a connection at the limit.
///
/// The client is usually mid-upload, so the body is read and dropped before the reply goes out: closing a socket
/// that still holds unread bytes makes Windows reset the connection, and the client then sees a dead socket
/// instead of the 503 that explains what happened.
fn reject(stream: &mut TcpStream) {
    stream.set_nodelay(true).ok();
    stream.set_read_timeout(Some(Duration::from_millis(250))).ok();
    let dup = match stream.try_clone() {
        Ok(d) => d,
        Err(_) => {
            let _ = write_simple(stream, 503, "the server is at its connection limit; retry in a moment");
            return;
        }
    };
    let mut reader = std::io::BufReader::with_capacity(8 * 1024, dup);
    let mut line = String::new();
    let mut len = 0usize;
    while let Ok(n) = reader.read_line(&mut line) {
        if n == 0 || line.trim_end().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
        line.clear();
    }
    // Drop up to 8 MiB; past that the reply is more important than finishing the read.
    let mut buf = vec![0u8; 8 * 1024];
    let mut left = len.min(8 * 1024 * 1024);
    while left > 0 {
        let want = buf.len().min(left);
        match reader.read(&mut buf[..want]) {
            Ok(0) | Err(_) => break,
            Ok(n) => left -= n,
        }
    }
    let _ = write_simple(stream, 503, "the server is at its connection limit; retry in a moment");
}

fn write_simple(stream: &mut TcpStream, status: u16, message: &str) -> std::io::Result<()> {
    let body = format!("{{\"error\":{{\"message\":{}}}}}", json_string(message));
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nDate: {}\r\n\r\n",
        status,
        reason(status),
        body.len(),
        http_date()
    );
    stream.set_nodelay(true).ok();
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

fn serve_connection(stream: TcpStream, peer: SocketAddr, handler: &Arc<dyn Handler>, cfg: &ServerConfig) -> std::io::Result<()> {
    // The listener is non-blocking so the accept loop can notice a shutdown, and on Windows an accepted socket
    // inherits that mode. A connection thread must block: with WouldBlock surfacing as an error, any request
    // whose body did not arrive in one burst would be abandoned mid-read.
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    let mut reader = BufReader::with_capacity(32 * 1024, stream.try_clone()?);
    let mut writer = stream;
    let mut keep_going = true;
    while keep_going {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(()); // an idle connection the peer dropped
        }
        let mut headers: HashMap<String, String> = HashMap::new();
        let (method, target, http_version) = {
            let mut it = line.split_whitespace();
            (
                it.next().unwrap_or("").to_string(),
                it.next().unwrap_or("").to_string(),
                it.next().unwrap_or("HTTP/1.0"),
            )
        };
        let mut header_bytes = 0usize;
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h)? == 0 {
                return Ok(());
            }
            header_bytes += h.len();
            if header_bytes > 64 * 1024 {
                return write_simple(&mut writer, 431, "request headers too large");
            }
            let trimmed = h.trim_end();
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let connection = headers.get("connection").map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        let client_close = connection.contains("close") || (http_version == "HTTP/1.0" && !connection.contains("keep-alive"));
        let chunked = headers
            .get("transfer-encoding")
            .map(|v| v.to_ascii_lowercase().contains("chunked"))
            .unwrap_or(false);

        let mut body: Vec<u8> = vec![];
        if chunked {
            loop {
                let mut size_line = String::new();
                if reader.read_line(&mut size_line)? == 0 {
                    break;
                }
                let size = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or("").trim(), 16).unwrap_or(0);
                if size == 0 {
                    loop {
                        let mut t = String::new();
                        if reader.read_line(&mut t)? == 0 || t.trim().is_empty() {
                            break;
                        }
                    }
                    break;
                }
                let mut buf = vec![0u8; size];
                reader.read_exact(&mut buf)?;
                body.extend_from_slice(&buf);
                let mut crlf = [0u8; 2];
                let _ = reader.read_exact(&mut crlf);
                if body.len() > cfg.max_request_bytes {
                    return write_simple(&mut writer, 413, "the request body is larger than the limit");
                }
            }
        } else {
            let len = headers.get("content-length").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
            if len > cfg.max_request_bytes {
                return write_simple(&mut writer, 413, "the request body is larger than the limit");
            }
            if len > 0 {
                body.resize(len, 0);
                reader.read_exact(&mut body)?;
            }
        }

        writer.set_read_timeout(if cfg.read_timeout.is_zero() { None } else { Some(cfg.read_timeout) }).ok();
        let (path, query) = split_target(&target);
        let req = Request {
            method: method.clone(),
            path: percent_decode(&path),
            query,
            headers,
            body,
            peer,
            started: Instant::now(),
            client_close,
        };
        let mut conn = Conn { stream: &mut writer, close: false };
        let result = handler.handle(req, &mut conn);
        let close = conn.close || client_close || !cfg.keep_alive;
        if let Err(e) = result {
            let payload = format!(
                "{{\"error\":{{\"message\":{},\"type\":\"{}_error\"}}}}",
                json_string(&e.to_string()),
                err_type(e.status())
            );
            let _ = conn.respond(e.status(), "application/json", payload.as_bytes(), &[("Connection", "close".into())]);
            return Ok(());
        }
        keep_going = !close;
    }
    Ok(())
}

fn split_target(target: &str) -> (String, HashMap<String, String>) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut q = HashMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        if let Some((k, v)) = pair.split_once('=') {
            q.entry(percent_decode(k)).or_insert_with(|| percent_decode(v));
        } else {
            q.entry(percent_decode(pair)).or_insert_with(String::new);
        }
    }
    (path.to_string(), q)
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Quote a string as JSON.
pub fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn err_type(status: u16) -> &'static str {
    match status {
        400 | 415 | 422 => "invalid_request",
        401 => "authentication",
        404 => "invalid_request",
        _ => "server",
    }
}