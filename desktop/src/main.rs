//! VoxType backend: the process the Qt frontend drives.
//!
//! Everything the application does lives here - capture, recognition, hotkeys, text insertion, the HTTP
//! server's lifecycle, settings, metrics - and the frontend draws what it is told. The two meet over a
//! loopback socket carrying length-prefixed JSON, which is the only thing either side knows about the
//! other's internals.
#![allow(clippy::all)]

mod autostart;
mod channel;
mod client;
mod hotkeys;
mod mic;
mod msg;
mod serverctl;
mod settings;
mod stream;
mod sysinfo;
mod trace;
mod typer;
mod win;

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use channel::Channel;
use msg::V;
use settings::{Settings, Store};
use stream::{Cmd, Out, Start};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    // First, so a fault anywhere afterwards leaves a record instead of nothing.
    trace::install();
    let args: Vec<String> = std::env::args().collect();
    let code = match run(&args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("tinyasr-backend: {e}");
            1
        }
    };
    std::process::exit(code);
}

fn run(args: &[String]) -> Result<(), String> {
    match args.get(1).map(|s| s.as_str()) {
        Some("--version") | Some("-V") => {
            println!("tinyasr-backend {VERSION}");
            Ok(())
        }
        Some("--help") | Some("-h") => {
            println!(
                "tinyasr-backend {VERSION} - the backend behind the VoxType interface\n\n\
                 usage: tinyasr-backend.exe [options]\n\n\
                 options:\n\
                 \x20 --handshake FILE       publish the control channel's address there for the frontend\n\
                 \x20 --selftest             check the machine and the models, then exit\n\
                 \x20 --minimized            start hidden in the tray\n\
                 \x20 --version              print the version\n\
                 \x20 --help                 this text\n"
            );
            Ok(())
        }
        Some("--selftest") => selftest(),
        Some("--handshake") => {
            let path = args.get(2).ok_or("--handshake needs a file")?.clone();
            serve(&path, args.iter().skip(3).map(|s| s.as_str()).collect::<Vec<_>>())
        }
        Some(other) => Err(format!("unrecognised argument `{other}` (try --help)")),
        None => {
            // Started with no arguments: an operator ran it by hand. Say what it is rather than opening a
            // socket nobody will connect to.
            println!("tinyasr-backend {VERSION}");
            println!("the backend of the VoxType interface; the interface starts it for you.");
            println!("run with --selftest to check this machine, or --help for the options.");
            Ok(())
        }
    }
}

// ------------------------------------------------------------------ handshake

/// Take over from the frontend: read the token it left, publish where we are listening, then serve.
fn serve(handshake_path: &str, extra: Vec<&str>) -> Result<(), String> {
    let request = std::fs::read_to_string(handshake_path).map_err(|e| format!("cannot read {handshake_path}: {e}"))?;
    let token = msg::parse(&request)
        .map_err(|e| format!("{handshake_path} is not the handshake the frontend promised: {e}"))?
        .get("token")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string();
    if token.is_empty() {
        return Err("the handshake carries no token".into());
    }

    let ch = Channel::bind(&token).map_err(|e| format!("cannot open the control channel: {e}"))?;
    let addr = ch.addr();
    let state = V::obj().set("port", addr.port() as i64).set("token", token.clone()).set("pid", std::process::id() as i64);
    // Written before the accept loop starts, so the frontend can connect the moment it reads the file.
    write_atomic(handshake_path, &state.render())?;
    if let Some(dir) = instance_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("instance.json"), state.render());
    }

    ch.spawn_accept();
    let app = App::new(ch, extra.contains(&"--minimized"))?;
    let result = app.run();
    if let Some(dir) = instance_dir() {
        let _ = std::fs::remove_file(dir.join("instance.json"));
    }
    result
}

fn write_atomic(path: &str, body: &str) -> Result<(), String> {
    let tmp = format!("{path}.tmp");
    std::fs::write(&tmp, body).map_err(|e| format!("{tmp}: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{path}: {e}"))
}

fn instance_dir() -> Option<std::path::PathBuf> {
    win::local_app_data().map(|d| std::path::PathBuf::from(d).join("TinyASRDesktop"))
}

// -------------------------------------------------------------------- app

/// A recording in flight.
struct Running {
    cmds: Sender<Cmd>,
    events: Receiver<Out>,
    done: Arc<std::sync::atomic::AtomicBool>,
    started: Instant,
    language: String,
}

struct App {
    ch: Channel,
    store: Arc<Store>,
    supervisor: Mutex<serverctl::Supervisor>,
    bank: Mutex<Option<Arc<stream::Bank>>>,
    recording: Option<Running>,
    /// Live insertion for the recording in flight. Held here rather than in `Running` because the
    /// recording thread reports through this one and the target must survive until `final` is sent.
    live: Option<typer::LiveTyper>,
    hotkeys: Option<hotkeys::HotkeyManager>,
    minimized: bool,
    last_text: String,
    /// CPU samplers, kept between ticks so a percentage is always divided by a real interval.
    backend_cpu: sysinfo::CpuSampler,
    server_cpu: sysinfo::CpuSampler,
    server_cpu_pid: u32,
    stopping: std::sync::atomic::AtomicBool,
}

impl App {
    fn new(ch: Channel, minimized: bool) -> Result<App, String> {
        let store = Arc::new(Store::new());
        let snapshot = store.snapshot();
        Ok(App {
            ch,
            store: store.clone(),
            supervisor: Mutex::new(serverctl::Supervisor::new(&snapshot)),
            bank: Mutex::new(None),
            recording: None,
            live: None,
            hotkeys: None,
            minimized,
            last_text: String::new(),
            backend_cpu: sysinfo::CpuSampler::new(std::process::id()),
            server_cpu: sysinfo::CpuSampler::new(0),
            server_cpu_pid: 0,
            stopping: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// The main loop. One thread, waking only when there is something to do.
    fn run(mut self) -> Result<(), String> {
        if self.store.get(|s| s.server_autostart) {
            let s = self.store.snapshot();
            if let Err(e) = self.supervisor.lock().expect("supervisor").start(&s) {
                self.emit_error(&e);
            }
        }
        if let Err(e) = self.install_hotkeys() {
            // A shortcut another application owns must not stop the rest of the program from working.
            self.emit_error(&format!("no global shortcut is registered: {e}"));
        }

        let mut last_metrics = Instant::now();
        while !self.stopping.load(std::sync::atomic::Ordering::Relaxed) {
            // While a recording runs the loop is responsive; while it does not, it mostly sleeps.
            let tick = if self.recording.is_some() { 20 } else { 250 };
            trace::phase("main:wait-for-command");
            if let Some(cmd) = self.ch.next_command(tick) {
                trace::phase("main:dispatch");
                if self.dispatch(&cmd) {
                    break;
                }
            }
            trace::phase("main:pump-hotkeys");
            self.pump_hotkeys();
            trace::phase("main:pump-recording");
            self.pump_recording();
            trace::phase("main:supervisor-poll");
            self.supervisor.lock().expect("supervisor").poll();
            if last_metrics.elapsed() >= Duration::from_millis(1000) {
                last_metrics = Instant::now();
                trace::phase("main:metrics");
                let v = self.metrics_snapshot();
                self.ch.broadcast(&v);
            }
        }
        trace::phase("main:loop-exited");

        // Dictation first, so a recording in flight is abandoned before the model bank is handed back, and
        // the server last, so an external client is not cut off by our own exit.
        if let Some(r) = self.recording.as_mut() {
            let _ = r.cmds.send(Cmd::Cancel);
        }
        self.supervisor.lock().expect("supervisor").shutdown(Duration::from_millis(3000));
        Ok(())
    }

    // ---- hotkeys

    fn install_hotkeys(&mut self) -> Result<(), String> {
        let s = self.store.snapshot();
        let combo = hotkeys::parse_combo(&s.hotkey).ok_or_else(|| format!("`{}` is not a valid shortcut", s.hotkey))?;
        let cancel = hotkeys::parse_combo(&s.cancel_key).unwrap_or_else(|| hotkeys::parse_combo("escape").expect("escape parses"));
        hotkeys::publish(&combo, &cancel);
        let ptt = s.dictation_mode == settings::Mode::PushToTalk;
        self.hotkeys = Some(hotkeys::HotkeyManager::new(combo, ptt)?);
        Ok(())
    }

    fn pump_hotkeys(&mut self) {
        let Some(m) = self.hotkeys.as_ref() else { return };
        let mut events = Vec::new();
        m.drain(&mut events);
        for e in events {
            match e {
                hotkeys::HotkeyEvent::ChordDown => {
                    let ptt = self.store.get(|s| s.dictation_mode == settings::Mode::PushToTalk);
                    if ptt {
                        if self.recording.is_none() {
                            self.start_recording();
                        }
                    } else if self.recording.is_some() {
                        self.stop_recording();
                    } else {
                        self.start_recording();
                    }
                }
                hotkeys::HotkeyEvent::ChordUp => {
                    if self.recording.is_some() {
                        self.stop_recording();
                    }
                }
                hotkeys::HotkeyEvent::Cancel => {
                    if let Some(r) = self.recording.as_mut() {
                        let _ = r.cmds.send(Cmd::Cancel);
                    }
                }
            }
        }
    }

    // ---- recording

    fn start_recording(&mut self) {
        if self.recording.is_some() {
            return;
        }
        trace::phase("app:start-recording");
        let s = self.store.snapshot();
        // Captured before the recording thread exists. The hotkey press is the moment the user's caret is
        // where they want the text; a notification stealing focus, or a model taking a second to load,
        // must not be allowed to move it.
        self.live = Some(typer::LiveTyper::begin(s.insert_mode));
        let bank = match self.bank_for(&s) {
            Ok(b) => b,
            Err(e) => {
                self.emit_error(&e);
                return;
            }
        };
        let device = if s.dictation_microphone.is_empty() { None } else { s.dictation_microphone.parse::<u32>().ok() };
        let start = Start {
            language: s.dictation_language.clone(),
            device,
            beam: s.beam as usize,
            max_seconds: s.vad.max_seconds,
            partial_interval_ms: s.partial_interval_ms,
        };
        let language = start.language.clone();
        let (cmds_tx, cmds_rx) = channel::<Cmd>();
        let (out_tx, out_rx) = channel::<Out>();
        // A sender for the paths where the recording thread cannot report for itself.
        let rescue_tx = out_tx.clone();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_flag = done.clone();
        let handle = std::thread::Builder::new()
            .name("ta-dictation".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                // A failure here ends one recording, not the application, and the interface is told either way.
                trace::phase("app:recording-thread-start");
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| stream::record(bank, start, cmds_rx, out_tx)));
                trace::phase("app:recording-thread-returned");
                match outcome {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        let _ = rescue_tx.send(Out::Failed { message: e });
                    }
                    Err(p) => {
                        let text = if let Some(s) = p.downcast_ref::<&str>() {
                            (*s).to_string()
                        } else if let Some(s) = p.downcast_ref::<String>() {
                            s.clone()
                        } else {
                            "the recording thread failed".to_string()
                        };
                        let _ = rescue_tx.send(Out::Failed { message: text });
                    }
                }
                done_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            });

        match handle {
            Ok(_) => {
                hotkeys::set_recording(true);
                self.ch.broadcast(&V::obj().set("type", "state").set("dictation", "recording").set("language", language.clone()));
                self.recording = Some(Running { cmds: cmds_tx, events: out_rx, done, started: Instant::now(), language });
            }
            Err(e) => self.emit_error(&format!("cannot start the recording thread: {e}")),
        }
    }

    fn stop_recording(&mut self) {
        if let Some(r) = self.recording.as_mut() {
            let _ = r.cmds.send(Cmd::Stop);
            // Between this command and the final transcript the recognizers are still closing the turn.
            // Saying so is the only way the indicator can tell "working" from "open", because nothing
            // else the interface sees happens during that gap.
            self.ch.broadcast(&V::obj().set("type", "state").set("dictation", "processing"));
        }
    }

    fn pump_recording(&mut self) {
        let mut events = Vec::new();
        let mut thread_gone = false;
        if let Some(r) = self.recording.as_ref() {
            while let Ok(e) = r.events.try_recv() {
                events.push(e);
            }
            // The thread always reports how it ended, but a killed one would not, and the interface must
            // not be left showing a recording that no longer exists.
            thread_gone = r.done.load(std::sync::atomic::Ordering::SeqCst) && events.is_empty();
        }
        for e in events {
            trace::phase("app:handle-out");
            self.handle_out(e);
        }
        if thread_gone {
            self.recording = None;
            hotkeys::set_recording(false);
            // The thread died without reporting. Whatever it had typed live stays typed - there is no
            // final transcript to reconcile it against - but the reference to the target goes.
            self.live = None;
            self.ch.broadcast(&V::obj().set("type", "state").set("dictation", "idle"));
        }
    }

    fn handle_out(&mut self, e: Out) {
        match e {
            Out::Level { rms, peak } => {
                self.ch.broadcast(&V::obj().set("type", "level").set("rms", rms).set("peak", peak));
            }
            Out::Partial { text } => {
                self.ch.broadcast(&V::obj().set("type", "partial").set("text", text).set("provisional", true));
            }
            Out::Committed { text } => {
                // Typed as it is recognised. `feed` is a no-op unless the mode is live, and it remembers
                // exactly what it put into the window so the end of the recording can put it right.
                if let Some(live) = self.live.as_mut() {
                    live.feed(&text);
                }
                self.ch.broadcast(&V::obj().set("type", "committed").set("text", text).set("provisional", false));
            }
            Out::Language { lang, prob, sure, switched } => {
                self.ch.broadcast(&V::obj().set("type", "language").set("language", lang).set("probability", prob).set("sure", sure).set("switched", switched));
            }
            Out::Cancelled => {
                self.recording = None;
                hotkeys::set_recording(false);
                // Cancelling has to take the words back, or a cancelled recording would leave them behind
                // in the document it was typing into.
                let note = self.live.as_mut().and_then(|l| l.discard());
                self.live = None;
                if let Some(units) = note {
                    self.ch.broadcast(&V::obj().set("type", "notice").set("text", format!("{units} characters were taken back")));
                }
                self.ch.broadcast(&V::obj().set("type", "state").set("dictation", "idle"));
            }
            Out::Failed { message } => {
                self.recording = None;
                hotkeys::set_recording(false);
                self.live = None;
                self.emit_error(&message);
            }
            Out::Ended { text, audio_secs, wall_ms, language } => {
                self.recording = None;
                hotkeys::set_recording(false);
                self.last_text = text.clone();
                let s = self.store.snapshot();
                // A live recording has already put its text in the window, so the only thing left is to
                // check it against the final transcript and put right whatever the last pass changed.
                // A recording that is not live takes the target now, while the user is still looking at
                // the application they were in.
                let mut live = self.live.take();
                let outcome = match live.as_mut().and_then(|l| l.finish(&text)) {
                    Some(o) => o,
                    None => typer::deliver(typer::capture().as_ref(), &text, s.insert_mode, Duration::from_millis(250)),
                };
                let (mode, reason) = match &outcome {
                    typer::Outcome::Typed { units } => ("typed", format!("{units} characters typed")),
                    typer::Outcome::TypedLive { units, corrected } => (
                        "typed",
                        if *corrected { format!("{units} characters typed live and corrected after the final pass") } else { format!("{units} characters typed live") },
                    ),
                    typer::Outcome::Pasted => ("pasted", "pasted with the clipboard".to_string()),
                    typer::Outcome::Shown { reason } => ("shown", reason.clone()),
                };
                self.ch.broadcast(
                    &V::obj()
                        .set("type", "final")
                        .set("text", text.clone())
                        .set("language", language)
                        .set("audio_secs", audio_secs)
                        .set("wall_ms", wall_ms as i64)
                        .set("insert", mode)
                        .set("reason", reason)
                        .set("dictation", "idle")
                        .set("state", "idle"),
                );
                // The same transition a cancelled or failed recording reports, so that anything tracking
                // `state` frames sees one signal for every way a recording can end.
                self.ch.broadcast(&V::obj().set("type", "state").set("dictation", "idle"));
            }
        }
    }

    /// The model bank, opened on first use. Opening it reads the configuration only; the recognizers
    /// themselves load when a recording asks for one, so starting the application stays fast.
    fn bank_for(&mut self, s: &Settings) -> Result<Arc<stream::Bank>, String> {
        if let Some(b) = self.bank.lock().expect("bank lock").as_ref() {
            return Ok(b.clone());
        }
        let bank = Arc::new(stream::Bank::open(s)?);
        *self.bank.lock().expect("bank lock") = Some(bank.clone());
        Ok(bank)
    }

    // ---- commands

    /// Handle one command from the frontend. Returns true when the application should exit.
    fn dispatch(&mut self, cmd: &V) -> bool {
        let action = cmd.get("action").and_then(|a| a.as_str()).unwrap_or("").to_string();
        let id = cmd.get("id").and_then(|i| i.as_i64()).unwrap_or(0);
        let result = self.act(&action, cmd);
        let reply = match result {
            Ok(v) => V::obj().set("type", "reply").set("id", id).set("ok", true).set("data", v),
            Err(e) => V::obj().set("type", "reply").set("id", id).set("ok", false).set("error", e),
        };
        self.ch.broadcast(&reply);
        action == "shutdown"
    }

    fn act(&mut self, action: &str, cmd: &V) -> Result<V, String> {
        match action {
            "ping" => Ok(V::obj().set("pong", true)),
            "activate" => {
                self.ch.broadcast(&V::obj().set("type", "activate"));
                Ok(V::obj())
            }
            "state" => Ok(self.full_state()),
            "settings" => Ok(self.store.snapshot().to_json()),
            "settings.set" => {
                let path = cmd.get("path").and_then(|p| p.as_str()).unwrap_or("");
                let value = cmd.get("value").cloned().unwrap_or(V::Null);
                let (ok, after) = self.store.change(path, &value);
                if ok {
                    self.apply_settings();
                    Ok(V::obj().set("applied", true).set("settings", after.to_json()))
                } else {
                    Err(format!("`{path}` is not a setting this build accepts, or the value is out of range"))
                }
            }
            // The interface reports a key press; naming the chord and deciding it is usable stays here, so
            // the string the settings end up holding is one `parse_combo` produced rather than one the
            // interface assembled and hoped for.
            "dictation.capture_hotkey" => {
                let vk = cmd.get("vk").and_then(|v| v.as_i64()).unwrap_or(0) as u32;
                let held = |name: &str| cmd.get(name).and_then(|v| v.as_bool()).unwrap_or(false);
                let chord = crate::hotkeys::chord_from_keys(
                    vk,
                    held("ctrl"),
                    held("alt"),
                    held("shift"),
                    held("win"),
                )
                .ok_or_else(|| format!("`{vk:#04x}` is not a key this build can put in a shortcut"))?;
                let (ok, after) = self.store.change("dictation.hotkey", &V::from(chord.canonical()));
                if !ok {
                    return Err("`dictation.hotkey` could not be written".to_string());
                }
                self.apply_settings();
                Ok(V::obj()
                    .set("applied", true)
                    .set("hotkey", chord.canonical())
                    .set("settings", after.to_json()))
            }
            "dictation.start" => {
                self.start_recording();
                Ok(V::obj())
            }
            "dictation.stop" => {
                self.stop_recording();
                Ok(V::obj())
            }
            "dictation.toggle" => {
                if self.recording.is_some() {
                    self.stop_recording();
                } else {
                    self.start_recording();
                }
                Ok(V::obj())
            }
            "dictation.cancel" => {
                if let Some(r) = self.recording.as_mut() {
                    let _ = r.cmds.send(Cmd::Cancel);
                }
                Ok(V::obj())
            }
            "server.start" => {
                let s = self.store.snapshot();
                let mut g = self.supervisor.lock().expect("supervisor");
                g.start(&s)?;
                Ok(V::obj().set("state", g.state().as_str()))
            }
            "server.stop" => {
                let mut g = self.supervisor.lock().expect("supervisor");
                let stopped = g.stop(Duration::from_millis(3000))?;
                Ok(V::obj().set("stopped", stopped).set("state", g.state().as_str()))
            }
            "server.restart" => {
                let s = self.store.snapshot();
                let mut g = self.supervisor.lock().expect("supervisor");
                g.restart(&s, Duration::from_millis(3000))?;
                Ok(V::obj().set("state", g.state().as_str()))
            }
            "server.status" => {
                let s = self.store.snapshot();
                let mut g = self.supervisor.lock().expect("supervisor");
                g.probe();
                Ok(self.server_status(&g, &s))
            }
            "mics.list" => Ok(V::arr(mic::list_devices().into_iter().map(|d| V::obj().set("index", d.index as i64).set("name", d.name)).collect())),
            "network.info" => Ok(self.network_info()),
            "models.info" => Ok(self.models_info()),
            "text.copy" => {
                let text = cmd.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
                match typer::set_clipboard_text(&text) {
                    Some(()) => Ok(V::obj().set("copied", true)),
                    None => Err("the clipboard was busy".into()),
                }
            }
            "last_text" => Ok(V::obj().set("text", self.last_text.clone())),
            "shutdown" => {
                self.stopping.store(true, std::sync::atomic::Ordering::Relaxed);
                Ok(V::obj())
            }
            other => Err(format!("unknown action `{other}`")),
        }
    }

    fn apply_settings(&mut self) {
        let s = self.store.snapshot();
        let want = hotkeys::parse_combo(&s.hotkey);
        let ptt = s.dictation_mode == settings::Mode::PushToTalk;
        let needs_reinstall = match (&self.hotkeys, &want) {
            (Some(m), Some(c)) => m.combo != *c || m.push_to_talk != ptt,
            (Some(_), None) | (None, Some(_)) => true,
            (None, None) => false,
        };
        if needs_reinstall {
            self.hotkeys = None;
            if let Err(e) = self.install_hotkeys() {
                self.emit_error(&format!("the shortcut changed but could not be taken: {e}"));
            }
        }
        if let Err(e) = autostart::set(s.start_with_windows) {
            self.emit_error(&e);
        }
    }

    // ---- read-only views

    fn full_state(&self) -> V {
        let s = self.store.snapshot();
        let g = self.supervisor.lock().expect("supervisor");
        V::obj()
            .set("type", "state")
            .set("version", VERSION)
            .set("dictation", if self.recording.is_some() { "recording" } else { "idle" })
            .set("server", self.server_status(&g, &s))
            .set("settings", s.to_json())
            .set("minimized", self.minimized)
    }

    fn server_status(&self, g: &serverctl::Supervisor, s: &Settings) -> V {
        let lan = sysinfo::lan_base_url(&s.server_host, s.server_port);
        V::obj()
            .set("state", g.state().as_str())
            .set("host", s.server_host.clone())
            .set("port", s.server_port as i64)
            .set("local_url", sysinfo::local_base_url(s.server_port))
            .set("lan_url", lan.clone().unwrap_or_default())
            .set("endpoint", "/v1/audio/transcriptions")
            .set("lan", lan.is_some())
            .set("authenticated", !s.api_key.is_empty())
            .set("encrypted", false)
            .set("health", g.health().unwrap_or("").to_string())
            .set("active_requests", g.active_requests().unwrap_or(0))
            .set("requests", g.request_count().unwrap_or(0))
            .set("errors", V::arr(g.errors().iter().cloned().map(V::Str).collect()))
    }

    fn network_info(&self) -> V {
        let s = self.store.snapshot();
        let profiles = sysinfo::firewall_profiles();
        let lan = sysinfo::lan_ipv4();
        let rule = sysinfo::firewall_rule("TinyASR Server LAN 8178");
        V::obj()
            .set("lan_ip", lan.clone().unwrap_or_default())
            .set("bind", s.server_host.clone())
            .set("port", s.server_port as i64)
            .set("lan_url", sysinfo::lan_base_url(&s.server_host, s.server_port).unwrap_or_default())
            .set("profiles", V::arr(profiles.into_iter().map(|p| V::obj().set("name", p.name).set("enabled", p.enabled)).collect()))
            .set("rule", rule.to_json())
            .set("authenticated", !s.api_key.is_empty())
            .set("encrypted", false)
    }

    fn models_info(&self) -> V {
        let s = self.store.snapshot();
        let bank = match self.bank.lock().expect("bank lock").as_ref() {
            Some(b) => b.clone(),
            None => match stream::Bank::open(&s) {
                Ok(b) => Arc::new(b),
                Err(e) => return V::obj().set("error", e),
            },
        };
        V::arr(bank.entries().iter().map(|e| V::obj().set("id", e.id.clone()).set("file", e.asr.clone()).set("description", e.description.clone())).collect())
    }

    fn metrics_snapshot(&mut self) -> V {
        let s = self.store.snapshot();
        let backend_ram = sysinfo::process_memory(std::process::id()).map(|(w, _)| w).unwrap_or(0);
        let backend_cpu = self.backend_cpu.sample();
        let server_pid = self.supervisor.lock().expect("supervisor").owned_pid();
        let (server_ram, server_cpu) = if server_pid != 0 {
            let mem = sysinfo::process_memory(server_pid).map(|(w, _)| w).unwrap_or(0);
            // A new server process means a new sampler, and the first reading of any sampler is zero:
            // there is no earlier sample to divide by. That is reported, not hidden behind a guess.
            let cpu = if server_pid == self.server_cpu_pid {
                self.server_cpu.sample()
            } else {
                self.server_cpu = sysinfo::CpuSampler::new(server_pid);
                self.server_cpu_pid = server_pid;
                0.0
            };
            (mem, cpu)
        } else {
            (0, 0.0)
        };
        V::obj()
            .set("type", "metrics")
            .set("backend_ram", backend_ram as i64)
            .set("backend_cpu", backend_cpu)
            .set("server_ram", server_ram as i64)
            .set("server_cpu", server_cpu)
            .set("combined_ram", backend_ram.saturating_add(server_ram) as i64)
            .set("threads", s.threads)
            .set("recording", self.recording.is_some())
            .set("models", self.models_info())
    }

    fn emit_error(&self, message: &str) {
        self.ch.broadcast(&V::obj().set("type", "error").set("message", message.to_string()));
    }
}

// ----------------------------------------------------------------- selftest

/// Check the machine and the models without opening a window. This is what the test report quotes.
fn selftest() -> Result<(), String> {
    println!("tinyasr-backend {VERSION} self-test");
    let mut failed = 0;
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("  {name:<30} {:<5} {detail}", if ok { "ok" } else { "FAIL" });
        if !ok {
            failed += 1;
        }
    };

    let s = Settings::default();
    check("settings directory", true, Settings::dir().display().to_string());

    // The single-instance marker lives here. A folder that cannot be resolved or written means a second
    // copy would start beside the first, which is worth knowing before it happens rather than after.
    match instance_dir() {
        Some(dir) => {
            let writable = std::fs::create_dir_all(&dir).is_ok() && {
                let probe = dir.join(".ta-instance-probe");
                let ok = std::fs::write(&probe, b"x").is_ok() && {
                    let _ = std::fs::remove_file(&probe);
                    true
                };
                ok
            };
            check("instance marker directory", writable, dir.display().to_string());
        }
        None => check("instance marker directory", false, "the local application data folder could not be found".to_string()),
    }

    let mics = mic::list_devices();
    check("microphones", !mics.is_empty(), format!("{} device(s)", mics.len()));

    match stream::Bank::open(&s) {
        Ok(bank) => {
            check("model configuration", true, format!("{} recognizer(s)", bank.entries().len()));
            let t = Instant::now();
            match bank.load_for("ar") {
                Ok(m) => check("load the Arabic recognizer", true, format!("{} ms, {} languages", t.elapsed().as_millis(), m.langs.len())),
                Err(e) => check("load the Arabic recognizer", false, e),
            }
            check("tinylid", bank.lid_available(), if bank.lid_available() { "language identification is available" } else { "tinylid did not load" }.to_string());
        }
        Err(e) => check("model configuration", false, e),
    }

    let prof = sysinfo::firewall_profiles();
    check("firewall profiles", prof.len() == 3, prof.iter().map(|p| format!("{}={}", p.name, p.enabled)).collect::<Vec<_>>().join(" "));
    check("lan address", true, sysinfo::lan_ipv4().unwrap_or_else(|| "none".into()));

    println!();
    if failed == 0 {
        println!("all checks passed");
        Ok(())
    } else {
        Err(format!("{failed} check(s) failed"))
    }
}