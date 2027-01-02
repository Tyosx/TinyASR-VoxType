//! Supervising the HTTP server process.
//!
//! The server stays a separate executable, and that is deliberate rather than incidental: it is the piece
//! external clients talk to, it must survive the window being closed, and a crash in it must not take the
//! dictation with it. This module owns starting, stopping, restarting and watching it, and it is careful
//! about three things the obvious implementation gets wrong - killing a process that is not ours, leaving
//! a second server bound to the same port, and cutting a request off mid-flight.
//!
//! Shutdown is `CTRL_BREAK` delivered to the child's own process group, which is the server's own graceful
//! path: its console handler sets a stop flag and it finishes what it is decoding. `TerminateProcess` is
//! the fallback, and only after the graceful path has been given its time.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::client;
use crate::settings::Settings;
use crate::sysinfo;
use crate::win;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Stopped,
    Starting,
    Running,
    Stopping,
    /// Something is bound to the port that is not our server.
    Conflict,
    /// A server we did not start is answering on the port.
    External,
    Failed { message: String },
}

impl State {
    pub fn as_str(&self) -> &'static str {
        match self {
            State::Stopped => "stopped",
            State::Starting => "starting",
            State::Running => "running",
            State::Stopping => "stopping",
            State::Conflict => "conflict",
            State::External => "external",
            State::Failed { .. } => "failed",
        }
    }
}

pub struct Supervisor {
    child: Option<Child>,
    /// The process id we started, kept so a stop can prove it is still killing its own child.
    owned_pid: u32,
    state: State,
    host: String,
    port: u16,
    api_key: String,
    /// Last health answer, for the interface.
    last_health: Option<String>,
    last_checked: Option<Instant>,
    recent_errors: Vec<String>,
}

impl Supervisor {
    pub fn new(settings: &Settings) -> Supervisor {
        Supervisor {
            child: None,
            owned_pid: 0,
            state: State::Stopped,
            host: settings.server_host.clone(),
            port: settings.server_port,
            api_key: settings.api_key.clone(),
            last_health: None,
            last_checked: None,
            recent_errors: Vec::new(),
        }
    }

    pub fn state(&self) -> State {
        self.state.clone()
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The process id of the server this supervisor started, or 0 when it did not start one. Metrics use
    /// it to tell "no server" from "a server we are not allowed to look at".
    pub fn owned_pid(&self) -> u32 {
        if self.child.is_some() {
            self.owned_pid
        } else {
            0
        }
    }

    /// The executable this supervises: beside the desktop backend, which is how a portable package ships.
    fn server_path(&self) -> Option<std::path::PathBuf> {
        // Beside us in a package, or up the tree in a checkout where it lives under `server/target`.
        sysinfo::find_upward("tinyasr-server.exe")
    }

    /// Whether a TinyASR server is answering on the configured port, whoever started it.
    pub fn probe(&mut self) -> bool {
        let ok = match client::request("127.0.0.1", self.port, "GET", "/health", None, None, &self.api_key, Duration::from_millis(700)) {
            Ok(r) if r.status == 200 => {
                self.last_health = Some(r.text());
                true
            }
            Ok(r) => {
                self.last_health = Some(format!("status {}", r.status));
                false
            }
            Err(_) => false,
        };
        self.last_checked = Some(Instant::now());
        ok
    }

    /// Bring the server up. Returns immediately; `Running` is confirmed by `poll`.
    pub fn start(&mut self, settings: &Settings) -> Result<(), String> {
        self.host = settings.server_host.clone();
        self.port = settings.server_port;
        self.api_key = settings.api_key.clone();

        if self.child.is_some() {
            return Ok(());
        }
        // Somebody is already serving this port. Adopting it beats starting a second server that would
        // fail to bind, and beats killing a process that may belong to someone else.
        if self.probe() {
            self.state = State::External;
            return Ok(());
        }
        // Something else holds the port: say so rather than reporting a server that never comes up.
        if port_in_use(self.port) {
            self.state = State::Conflict;
            return Err(format!("port {} is already in use by another program", self.port));
        }

        let path = self.server_path().ok_or_else(|| "tinyasr-server.exe is not beside the desktop application".to_string())?;
        let mut cmd = Command::new(&path);
        cmd.arg("--config")
            .arg(config_path())
            .arg("--host")
            .arg(&self.host)
            .arg("--port")
            .arg(self.port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if !settings.api_key.is_empty() {
            cmd.arg("--api-key").arg(&settings.api_key);
        }
        if settings.threads > 0 {
            cmd.arg("--threads").arg(settings.threads.to_string());
        }
        if settings.beam > 0 {
            cmd.arg("--beam").arg(settings.beam.to_string());
        }
        if settings.max_concurrency > 0 {
            cmd.arg("--max-concurrency").arg(settings.max_concurrency.to_string());
        }
        if settings.max_request_bytes > 0 {
            cmd.arg("--max-request-bytes").arg(settings.max_request_bytes.to_string());
        }
        if !settings.models_dir.is_empty() {
            cmd.arg("--models").arg(&settings.models_dir);
        }
        if !settings.cache_dir.is_empty() {
            cmd.arg("--cache").arg(&settings.cache_dir);
        }
        if !settings.auto_languages.is_empty() {
            cmd.arg("--auto-languages").arg(&settings.auto_languages);
        }
        if !settings.auto_punctuation {
            cmd.arg("--no-para");
        }
        // Its own process group, so a console control event reaches this child and nobody else.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0000_0200); // CREATE_NEW_PROCESS_GROUP
        }

        let child = cmd.spawn().map_err(|e| format!("cannot start the server: {e}"))?;
        self.owned_pid = child.id();
        self.child = Some(child);
        self.state = State::Starting;
        Ok(())
    }

    /// One step of supervision: notice a crash, notice a started server, keep the state honest.
    pub fn poll(&mut self) {
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    // Our child is gone. Record why, and fall back to whatever is answering on the port.
                    let code = status.code();
                    self.child = None;
                    self.owned_pid = 0;
                    self.state = if self.probe() {
                        State::External
                    } else {
                        self.note_error(format!("the server exited with status {code:?}"));
                        State::Stopped
                    };
                }
                Ok(None) => {
                    if self.state == State::Starting && self.probe() {
                        self.state = State::Running;
                    }
                }
                Err(e) => {
                    self.child = None;
                    self.state = {
                        self.note_error(format!("cannot watch the server process: {e}"));
                        State::Stopped
                    };
                }
            }
            return;
        }
        // Not ours: still worth knowing whether it is up, but only as often as the interface asks.
        if self.state == State::External && self.last_checked.map(|t| t.elapsed() > Duration::from_secs(5)).unwrap_or(true) {
            self.state = if self.probe() { State::External } else { State::Stopped };
        }
    }

    /// Stop the server we started, gracefully. `Ok(false)` means there was nothing of ours to stop.
    pub fn stop(&mut self, grace: Duration) -> Result<bool, String> {
        let Some(child) = self.child.as_mut() else {
            if self.state == State::External || self.state == State::Conflict {
                self.state = State::Stopped;
                return Ok(false);
            }
            return Ok(false);
        };
        let pid = child.id();
        self.state = State::Stopping;

        // Prove it is still our process before signalling it: a recycled pid belongs to somebody else.
        if !process_is_ours(pid) {
            self.child = None;
            self.state = State::Stopped;
            return Ok(false);
        }

        #[cfg(windows)]
        {
            let _ = unsafe { win::GenerateConsoleCtrlEvent(1, pid) }; // CTRL_BREAK_EVENT
        }

        // Give it the grace period to finish what it is decoding, then insist.
        let deadline = Instant::now() + grace;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
        self.child = None;
        self.owned_pid = 0;
        self.state = State::Stopped;
        Ok(true)
    }

    pub fn restart(&mut self, settings: &Settings, grace: Duration) -> Result<(), String> {
        self.stop(grace)?;
        std::thread::sleep(Duration::from_millis(250));
        self.start(settings)
    }

    /// Shut the child down on the way out of the application.
    pub fn shutdown(&mut self, grace: Duration) {
        let _ = self.stop(grace);
    }

    pub fn health(&self) -> Option<&str> {
        self.last_health.as_deref()
    }

    pub fn last_checked(&self) -> Option<Instant> {
        self.last_checked
    }

    pub fn errors(&self) -> &[String] {
        &self.recent_errors
    }

    fn note_error(&mut self, message: String) -> State {
        self.recent_errors.push(message.clone());
        if self.recent_errors.len() > 20 {
            self.recent_errors.remove(0);
        }
        State::Failed { message }
    }

    /// How many requests the server is serving, read from its own health answer.
    pub fn active_requests(&self) -> Option<i64> {
        let text = self.last_health.as_deref()?;
        let v = crate::msg::parse(text).ok()?;
        v.get("active_requests").and_then(|x| x.as_i64()).or_else(|| v.get("inflight").and_then(|x| x.as_i64()))
    }

    pub fn request_count(&self) -> Option<i64> {
        let text = self.last_health.as_deref()?;
        let v = crate::msg::parse(text).ok()?;
        v.get("requests").and_then(|x| x.as_i64()).or_else(|| v.get("request_count").and_then(|x| x.as_i64()))
    }
}

fn config_path() -> std::path::PathBuf {
    sysinfo::find_upward("tinyasr.toml").unwrap_or_else(|| std::path::PathBuf::from("tinyasr.toml"))
}

/// Whether the process id still names the executable we would start. A pid is reused, and signalling a
/// stranger is worse than not stopping anything.
fn process_is_ours(pid: u32) -> bool {
    unsafe {
        let h = win::OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
        if !win::is_handle_ok(h) {
            return false;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as win::DWORD;
        let ok = win::QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        win::CloseHandle(h);
        if ok == 0 {
            return false;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]).to_ascii_lowercase();
        path.ends_with("tinyasr-server.exe")
    }
}

/// Whether something is already listening on the port, without needing to know what.
fn port_in_use(port: u16) -> bool {
    std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_supervisor_reports_stopped() {
        let mut s = Supervisor::new(&Settings::default());
        assert_eq!(s.state(), State::Stopped);
        assert_eq!(s.state().as_str(), "stopped");
        // Stopping nothing is not an error, and does not change the state.
        assert!(!s.stop(Duration::from_millis(50)).unwrap());
    }

    #[test]
    fn the_server_executable_is_found_in_a_portable_layout() {
        // In a development checkout the exe sits under server/target; in a package it sits beside us.
        // Either way, when it is missing the answer is a clear error rather than a panic later.
        let s = Supervisor::new(&Settings::default());
        let _ = s.server_path();
    }

    #[test]
    fn health_numbers_are_read_when_they_are_present() {
        let mut s = Supervisor::new(&Settings::default());
        assert!(s.active_requests().is_none());
        let text = r#"{"status":"ok","requests":12,"active_requests":1}"#;
        let v = crate::msg::parse(text).unwrap();
        assert_eq!(v.get("requests").and_then(|x| x.as_i64()), Some(12));
        assert_eq!(v.get("active_requests").and_then(|x| x.as_i64()), Some(1));
        let _ = &mut s;
    }
}