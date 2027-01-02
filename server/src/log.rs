//! Leveled logging to stderr and, optionally, a file. No dependencies, no spans.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error = 0,
    Warn = 1,
    Info = 2,
    Debug = 3,
    Trace = 4,
}

impl Level {
    pub fn parse(s: &str) -> Level {
        match s.trim().to_ascii_lowercase().as_str() {
            "error" => Level::Error,
            "warn" | "warning" => Level::Warn,
            "info" => Level::Info,
            "debug" => Level::Debug,
            "trace" => Level::Trace,
            _ => Level::Info,
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN ",
            Level::Info => "INFO ",
            Level::Debug => "DEBUG",
            Level::Trace => "TRACE",
        }
    }
}

pub struct Logger {
    level: Level,
    file: Mutex<Option<File>>,
    start: std::time::Instant,
}

static LOGGER: Mutex<Option<Logger>> = Mutex::new(None);

pub fn init(level: Level, file: &str) {
    let f = if file.is_empty() {
        None
    } else {
        // A log path such as `logs/server.log` should not require the folder to exist first.
        if let Some(dir) = std::path::Path::new(file).parent() {
            if !dir.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(dir);
            }
        }
        OpenOptions::new().create(true).append(true).open(file).ok()
    };
    let mut g = LOGGER.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some(Logger { level, file: Mutex::new(f), start: std::time::Instant::now() });
}

pub fn set_level(level: Level) {
    if let Some(mut g) = LOGGER.lock().ok() {
        if let Some(l) = g.as_mut() {
            l.level = level;
        }
    }
}

pub fn level() -> Level {
    LOGGER.lock().ok().and_then(|g| g.as_ref().map(|l| l.level)).unwrap_or(Level::Info)
}

/// Log one line. `args` is a format string in the `format!` style.
pub fn log(level: Level, args: std::fmt::Arguments<'_>) {
    let mut g = LOGGER.lock().unwrap_or_else(|e| e.into_inner());
    let Some(l) = g.as_mut() else {
        eprintln!("{args}");
        return;
    };
    if level > l.level {
        return;
    }
    let now = l.start.elapsed();
    let mut line = String::new();
    let _ = write!(
        line,
        "{:>5}.{:03} {} {}",
        now.as_secs(),
        now.subsec_millis(),
        level.tag(),
        args
    );
    let mut err = std::io::stderr();
    let _ = err.write_all(line.as_bytes());
    let _ = err.write_all(b"\n");
    if let Ok(mut f) = l.file.lock() {
        if let Some(file) = f.as_mut() {
            let _ = file.write_all(line.as_bytes());
            let _ = file.write_all(b"\n");
        }
    }
}

#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => { $crate::log::log($crate::log::Level::Info, format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => { $crate::log::log($crate::log::Level::Warn, format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => { $crate::log::log($crate::log::Level::Error, format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_debug {
    ($($arg:tt)*) => { $crate::log::log($crate::log::Level::Debug, format_args!($($arg)*)) };
}

/// Write a line to a file handle created for a benchmark report.
pub fn line_to(file: &mut File, s: &str) {
    let _ = file.write_all(s.as_bytes());
    let _ = file.write_all(b"\n");
}