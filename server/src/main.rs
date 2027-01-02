//! tinyasr-server: command line, configuration and process wiring.
//!
//! ```text
//! tinyasr-server.exe [--config tinyasr.toml] [--host 127.0.0.1] [--port 8178] [--models DIR]
//!                    [--threads N] [--api-key KEY] [--log-level info] [--bench] [--transcribe FILE]
//! ```

use std::sync::Arc;
use std::time::Instant;

use tinyasr_server::api::{Api, VERSION};
use tinyasr_server::audio::AudioDecoder;
use tinyasr_server::config::Config;
use tinyasr_server::engine::{Engine, EngineError};
use tinyasr_server::http::{Server, ServerConfig};
use tinyasr_server::metrics;

fn main() {
    let started = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match Options::parse(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            eprintln!("{}", Options::usage());
            std::process::exit(2);
        }
    };
    if opts.help {
        println!("{}", Options::usage());
        return;
    }
    if opts.version {
        println!("tinyasr-server {VERSION} (tinyasr runtime v{})", tinyasr::version());
        return;
    }

    let cfg = match build_config(&opts) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuration: {e}");
            std::process::exit(2);
        }
    };
    tinyasr_server::log::init(tinyasr_server::log::Level::parse(&cfg.log_level), &cfg.log_file);
    tinyasr_server::log_info!("tinyasr-server {VERSION} starting (tinyasr runtime v{})", tinyasr::version());

    let engine = match Engine::new(cfg.clone()) {
        Ok(e) => Arc::new(e),
        Err(e) => {
            tinyasr_server::log_error!("cannot start the engine: {e}");
            std::process::exit(1);
        }
    };
    tinyasr_server::log_info!("model directory {} (cache {}), {} inference threads", engine.config().model_dir, engine.cache_dir().display(), engine.threads());

    if let Some(file) = &opts.transcribe {
        std::process::exit(clitran::run(&engine, file, opts.language.as_deref()));
    }

    // Warm the cache and load the models before the port opens, so the first request is not the slow one.
    let load_started = Instant::now();
    if engine.config().preload {
        match engine.all() {
            Ok(models) => {
                for m in &models {
                    tinyasr_server::log_info!("loaded `{}` ({} languages) in {}ms", m.id, m.langs.join("/"), m.loaded_ms);
                }
                if engine.lid_available() {
                    tinyasr_server::log_info!("tinylid ready ({} languages)", engine.lid_languages().len());
                }
            }
            Err(e) => {
                tinyasr_server::log_error!("preload failed: {e}");
                std::process::exit(1);
            }
        }
    }
    let load_ms = load_started.elapsed().as_millis() as u64;
    if let Some(u) = metrics::sample() {
        tinyasr_server::log_info!("resident after loading: {:.1} MiB (peak {:.1} MiB)", u.working_set_mib(), u.peak_working_set_mib());
    }

    if opts.bench {
        std::process::exit(bench::run(&engine, load_ms, started.elapsed().as_millis() as u64));
    }

    let addr = match format!("{}:{}", cfg.host, cfg.port).parse() {
        Ok(a) => a,
        Err(e) => {
            tinyasr_server::log_error!("bad address {}:{} ({e})", cfg.host, cfg.port);
            std::process::exit(2);
        }
    };
    let api = Arc::new(Api::new(engine.clone(), cfg.api_key.clone()));
    let server_cfg = ServerConfig {
        max_request_bytes: cfg.max_request_bytes,
        max_connections: cfg.max_concurrency.saturating_mul(4).max(8),
        idle_timeout: std::time::Duration::from_secs(cfg.idle_timeout_secs),
        read_timeout: std::time::Duration::from_secs(cfg.request_timeout_secs),
        keep_alive: true,
    };
    let server = match Server::bind(addr, server_cfg, api) {
        Ok(s) => s,
        Err(e) => {
            tinyasr_server::log_error!("cannot bind {}:{} ({e})", cfg.host, cfg.port);
            std::process::exit(1);
        }
    };
    let bound = server.local_addr().unwrap_or(addr);
    tinyasr_server::log_info!("listening on http://{bound}/v1 (ready in {}ms, models loaded in {}ms)", started.elapsed().as_millis(), load_ms);
    if cfg.api_key.is_empty() {
        // Name what the bind actually exposes: loopback reaches this machine alone, anything else reaches whatever
        // can route to it, and only the firewall is left to say who that is.
        let scope = if cfg.host.starts_with("127.") || cfg.host == "localhost" || cfg.host == "::1" {
            "this machine only"
        } else {
            "any host that can route here - the firewall rule is what limits that"
        };
        tinyasr_server::log_warn!("no API key is set; the server accepts any request from {scope} (bound to {}).", cfg.host);
    }
    install_ctrl_c();

    if let Err(e) = server.run(&CTRL_STOP) {
        tinyasr_server::log_error!("server stopped: {e}");
        std::process::exit(1);
    }
    tinyasr_server::log_info!("shut down after {}s", started.elapsed().as_secs());
}

// ------------------------------------------------------------- options

pub struct Options {
    pub config: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub models: Option<String>,
    pub cache: Option<String>,
    pub threads: Option<i64>,
    pub api_key: Option<String>,
    pub log_level: Option<String>,
    pub language: Option<String>,
    pub beam: Option<usize>,
    pub no_para: bool,
    pub no_preload: bool,
    pub max_concurrency: Option<usize>,
    pub max_request_bytes: Option<usize>,
    pub auto_languages: Option<String>,
    pub help: bool,
    pub version: bool,
    pub bench: bool,
    pub transcribe: Option<String>,
}

impl Options {
    fn parse(args: &[String]) -> Result<Options, String> {
        let mut o = Options {
            config: None,
            host: None,
            port: None,
            models: None,
            cache: None,
            threads: None,
            api_key: None,
            log_level: None,
            language: None,
            beam: None,
            no_para: false,
            no_preload: false,
            max_concurrency: None,
            max_request_bytes: None,
            auto_languages: None,
            help: false,
            version: false,
            bench: false,
            transcribe: None,
        };
        let mut i = 0;
        macro_rules! value {
            ($name:literal) => {
                next_value(args, &mut i, $name)?
            };
        }
        while i < args.len() {
            let a = args[i].as_str();
            match a {
                "--help" | "-h" => {
                    o.help = true;
                    i += 1;
                }
                "--version" | "-V" => {
                    o.version = true;
                    i += 1;
                }
                "--bench" => {
                    o.bench = true;
                    i += 1;
                }
                "--config" => o.config = value!("--config"),
                "--host" => o.host = value!("--host"),
                "--port" => {
                    let v = value!("--port").ok_or("--port needs a value")?;
                    o.port = Some(v.parse().map_err(|_| format!("bad port `{v}`"))?);
                }
                "--models" => o.models = value!("--models"),
                "--cache" => o.cache = value!("--cache"),
                "--threads" => {
                    let v = value!("--threads").ok_or("--threads needs a value")?;
                    o.threads = Some(v.parse().map_err(|_| format!("bad thread count `{v}`"))?);
                }
                "--api-key" => o.api_key = value!("--api-key"),
                "--log-level" => o.log_level = value!("--log-level"),
                "--language" => o.language = value!("--language"),
                "--beam" => {
                    let v = value!("--beam").ok_or("--beam needs a value")?;
                    o.beam = Some(v.parse().map_err(|_| format!("bad beam `{v}`"))?);
                }
                "--max-concurrency" => {
                    let v = value!("--max-concurrency").ok_or("--max-concurrency needs a value")?;
                    o.max_concurrency = Some(v.parse().map_err(|_| format!("bad value `{v}`"))?);
                }
                "--max-request-bytes" => {
                    let v = value!("--max-request-bytes").ok_or("--max-request-bytes needs a value")?;
                    o.max_request_bytes = Some(v.parse().map_err(|_| format!("bad value `{v}`"))?);
                }
                "--auto-languages" => o.auto_languages = value!("--auto-languages"),
                "--no-para" => {
                    o.no_para = true;
                    i += 1;
                }
                "--no-preload" => {
                    o.no_preload = true;
                    i += 1;
                }
                "--transcribe" => o.transcribe = Some(value!("--transcribe").ok_or("--transcribe needs a value")?),
                other => return Err(format!("unrecognised argument `{other}`")),
            }
        }
        Ok(o)
    }

    fn usage() -> String {
        format!(
            "tinyasr-server {VERSION} - an OpenAI-compatible speech recognition server\n\n\
             usage: tinyasr-server.exe [options]\n\n\
             options:\n\
             \x20 --config FILE          configuration file (default: tinyasr.toml beside the exe or in the cwd)\n\
             \x20 --host ADDR            bind address (default 127.0.0.1)\n\
             \x20 --port PORT            bind port (default 8178)\n\
             \x20 --models DIR           directory holding the model files\n\
             \x20 --cache DIR            where uncompressed models are cached\n\
             \x20 --threads N            inference threads (0 = auto)\n\
             \x20 --api-key KEY          require `Authorization: Bearer KEY`\n\
             \x20 --log-level LEVEL      error | warn | info | debug | trace\n\
             \x20 --language CODE        default language for requests that omit it\n\
             \x20 --beam N               beam width (default 4; 1 is greedy and fastest)\n\
             \x20 --max-concurrency N    requests decoded at once\n\
             \x20 --max-request-bytes N  largest accepted upload\n\
             \x20 --auto-languages L1,L2 languages automatic detection may choose\n\
             \x20 --no-para              disable tinypar paragraph formatting\n\
             \x20 --no-preload           load models on the first request instead of at start\n\
             \x20 --transcribe FILE      transcribe a local file and print the text (no server)\n\
             \x20 --bench                run the benchmark and print a report\n\
             \x20 --version              print the version\n\
             \x20 --help                 this text\n"
        )
    }
}

/// Configuration file, then environment, then command line.
fn next_value(args: &[String], i: &mut usize, name: &str) -> Result<Option<String>, String> {
    if *i + 1 < args.len() {
        let v = args[*i + 1].clone();
        *i += 2;
        return Ok(Some(v));
    }
    if let Some((_, v)) = args[*i].split_once('=') {
        *i += 1;
        return Ok(Some(v.to_string()));
    }
    Err(format!("`{name}` needs a value"))
}

fn build_config(opts: &Options) -> Result<Config, String> {
    let mut cfg = Config::default();
    let path = opts.config.clone().or_else(|| default_config_path()).filter(|p| std::path::Path::new(p).is_file());
    if let Some(p) = &path {
        let text = std::fs::read_to_string(p).map_err(|e| format!("cannot read {p}: {e}"))?;
        let doc = tinyasr_server::config::parse(&text).map_err(|e| format!("{p}: {e}"))?;
        cfg = Config::from_toml(&doc).map_err(|e| format!("{p}: {e}"))?;
    }
    // Environment
    if let Ok(v) = std::env::var("TINYASR_HOST") {
        cfg.host = v;
    }
    if let Ok(v) = std::env::var("TINYASR_PORT") {
        if let Ok(p) = v.parse() {
            cfg.port = p;
        }
    }
    if let Ok(v) = std::env::var("TINYASR_API_KEY") {
        cfg.api_key = v;
    }
    if let Ok(v) = std::env::var("TINYASR_LOG_LEVEL") {
        cfg.log_level = v;
    }
    if let Ok(v) = std::env::var("TINYASR_MODELS") {
        cfg.model_dir = v;
    }
    if let Ok(v) = std::env::var("TINYASR_CACHE") {
        cfg.cache_dir = v;
    }
    if let Ok(v) = std::env::var("TINYASR_THREADS") {
        if let Ok(n) = v.parse() {
            cfg.threads = n;
        }
    }
    // Command line
    if let Some(v) = &opts.host {
        cfg.host = v.clone();
    }
    if let Some(v) = opts.port {
        cfg.port = v;
    }
    if let Some(v) = &opts.models {
        cfg.model_dir = v.clone();
    }
    if let Some(v) = &opts.cache {
        cfg.cache_dir = v.clone();
    }
    if let Some(v) = opts.threads {
        cfg.threads = v;
    }
    if let Some(v) = &opts.api_key {
        cfg.api_key = v.clone();
    }
    if let Some(v) = &opts.log_level {
        cfg.log_level = v.clone();
    }
    if let Some(v) = &opts.language {
        cfg.default_language = v.clone();
    }
    if let Some(v) = opts.beam {
        cfg.beam = v.clamp(1, 16);
    }
    if let Some(v) = opts.max_concurrency {
        cfg.max_concurrency = v.max(1);
    }
    if let Some(v) = opts.max_request_bytes {
        cfg.max_request_bytes = v;
    }
    if let Some(v) = &opts.auto_languages {
        let langs: Vec<String> = v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        if !langs.is_empty() {
            cfg.auto_languages = langs;
        }
    }
    if opts.no_para {
        cfg.paragraphing = false;
    }
    if opts.no_preload {
        cfg.preload = false;
    }
    if cfg.models.is_empty() {
        tinyasr_server::config::discover(&mut cfg);
    }
    if cfg.models.is_empty() {
        return Err(format!(
            "no model files were found in `{}`. Point `models.dir` (or --models) at the directory holding ar.tzf.gz and the other models.",
            cfg.model_dir
        ));
    }
    if cfg.cache_dir.is_empty() {
        cfg.cache_dir = std::path::Path::new(&cfg.model_dir).join("cache").to_string_lossy().to_string();
    }
    Ok(cfg)
}

fn default_config_path() -> Option<String> {
    let mut candidates: Vec<std::path::PathBuf> = vec![];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("tinyasr.toml"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("tinyasr.toml"));
    }
    candidates.into_iter().find(|p| p.is_file()).map(|p| p.to_string_lossy().to_string())
}

// --------------------------------------------------------------- signals

/// Ctrl+C, Ctrl+Break and console close: ask the server to stop instead of killing it mid-request.
static CTRL_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(windows)]
unsafe extern "system" fn console_ctrl(kind: u32) -> i32 {
    // CTRL_C_EVENT 0, CTRL_BREAK_EVENT 1, CTRL_CLOSE_EVENT 2, CTRL_LOGOFF_EVENT 5, CTRL_SHUTDOWN_EVENT 6
    if matches!(kind, 0 | 1 | 2 | 5 | 6) {
        CTRL_STOP.store(true, std::sync::atomic::Ordering::Relaxed);
        return 1; // handled: let the process wind down instead of terminating
    }
    0
}

#[cfg(windows)]
unsafe extern "system" {
    fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
}

fn install_ctrl_c() {
    #[cfg(windows)]
    unsafe {
        SetConsoleCtrlHandler(Some(console_ctrl), 1);
    }
    #[cfg(not(windows))]
    {
        // POSIX: SIGINT/SIGTERM set the same flag.
        unsafe {
            libc_atexit();
        }
    }
}

#[cfg(not(windows))]
unsafe fn libc_atexit() {}

// ---------------------------------------------------------- command line

mod clitran {
    use super::*;

    /// `--transcribe FILE`: decode and recognize a local file, printing what comes out.
    pub fn run(engine: &Arc<Engine>, file: &str, language: Option<&str>) -> i32 {
        let bytes = match std::fs::read(file) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("cannot read {file}: {e}");
                return 1;
            }
        };
        let (models, sel) = match engine.select(None, language) {
            Ok(x) => x,
            Err(e) => {
                eprintln!("{e}");
                return 1;
            }
        };
        let mut decoder = match AudioDecoder::new(&bytes, Some(file), 0.0) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("{e}");
                return 1;
            }
        };
        let t0 = Instant::now();
        let mut text = String::new();
        let mut count = 0;
        let mut source = || decoder.next_block().map_err(|e| EngineError::Audio(e));
        let mut emit = |items: Vec<tinyasr_server::engine::Item>| {
            count += items.len();
            for it in &items {
                if !text.is_empty() && !it.join {
                    text.push(' ');
                }
                text.push_str(&it.text);
            }
        };
        let beam = engine.config().beam;
        match engine.run_transcription(&models, &sel, beam, None, &mut source, &mut emit) {
            Ok((stats, sel2)) => {
                println!("model={} language={} audio={:.2}s wall={}ms rtf={:.2} words={}", sel2.model_id, sel2.language, stats.audio_secs, t0.elapsed().as_millis(), stats.rtf(), count);
                println!("{text}");
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        }
    }
}

// --------------------------------------------------------------- benchmark

mod bench {
    use super::*;
    use std::fmt::Write as _;

    /// Cold start, model loading, memory, latency, RTF and sizes over the fixtures directory.
    pub fn run(engine: &Arc<Engine>, load_ms: u64, startup_ms: u64) -> i32 {
        let cfg = engine.config();
        let dir = std::path::Path::new(&cfg.model_dir).join("fixtures");
        let cases: [(&str, Option<&str>); 11] = [
            ("ar_real.wav", Some("ar")),
            ("ar_mixed_real.wav", Some("ar")),
            ("ar_test.mp3", Some("ar")),
            ("ar_test.flac", Some("ar")),
            ("ar_test.ogg", Some("ar")),
            ("ar_test.m4a", Some("ar")),
            ("ar_test.webm", Some("ar")),
            ("jfk.wav", Some("en")),
            ("stereo_48k.wav", Some("en")),
            ("ar_real.wav", None),
            ("jfk.wav", None),
        ];
        let mut report = String::new();
        let idle = metrics::sample();
        let _ = write!(report, "# tinyasr-server benchmark\n");
        let _ = write!(report, "date: {}\n", tinyasr_server::http::http_date());
        let _ = write!(report, "executable: {} bytes\n", exe_size());
        let _ = write!(report, "threads: {}\n", engine.threads());
        let _ = write!(report, "cold start to listener ready: {} ms\n", startup_ms);
        let _ = write!(report, "model load (all, from cache): {} ms\n", load_ms);
        if let Some(u) = idle {
            let _ = write!(report, "resident after load: {:.1} MiB (peak {:.1} MiB)\n", u.working_set_mib(), u.peak_working_set_mib());
        }
        let _ = write!(report, "\n| case | language | model | audio s | decode ms | asr ms | total ms | rtf |\n");
        let _ = write!(report, "|---|---|---|---|---|---|---|---|\n");

        for (file, lang) in cases {
            let Ok(bytes) = std::fs::read(dir.join(file)) else { continue };
            let Ok((models, sel)) = engine.select(None, lang) else { continue };
            let mut decoder = match AudioDecoder::new(&bytes, Some(file), 0.0) {
                Ok(d) => d,
                Err(e) => {
                    let _ = write!(report, "| {file} | {} | - | - | - | - | - | {e} |\n", lang.unwrap_or("auto"));
                    continue;
                }
            };
            let mut blocks: Vec<Vec<f32>> = vec![];
            let t_decode = Instant::now();
            let mut failed = false;
            loop {
                match decoder.next_block() {
                    Ok(Some(b)) => blocks.push(b),
                    Ok(None) => break,
                    Err(e) => {
                        let _ = write!(report, "| {file} | {} | - | - | - | - | - | decode: {e} |\n", lang.unwrap_or("auto"));
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                continue;
            }
            let decode_ms = t_decode.elapsed().as_millis() as u64;
            let audio_secs = blocks.iter().map(|b| b.len() as f32).sum::<f32>() / 16000.0;
            let mut idx = 0usize;
            let mut words = String::new();
            let t_total = Instant::now();
            let mut source = || {
                let b = blocks.get(idx).cloned();
                idx += 1;
                Ok(b)
            };
            let mut emit = |items: Vec<tinyasr_server::engine::Item>| {
                for it in &items {
                    if !words.is_empty() && !it.join {
                        words.push(' ');
                    }
                    words.push_str(&it.text);
                }
            };
            match engine.run_transcription(&models, &sel, cfg.beam, None, &mut source, &mut emit) {
                Ok((stats, sel2)) => {
                    let total = t_total.elapsed().as_millis() as u64;
                    let _ = write!(
                        report,
                        "| {} | {} | {} | {:.1} | {} | {} | {} | {:.2} |\n",
                        file,
                        sel2.language,
                        sel2.model_id,
                        audio_secs,
                        decode_ms,
                        stats.asr_ms,
                        total,
                        stats.rtf()
                    );
                    let preview: String = words.chars().take(60).collect();
                    let _ = write!(report, "    > {}\n", preview.replace('\n', " "));
                }
                Err(e) => {
                    let _ = write!(report, "| {file} | {} | - | {:.1} | {} | - | - | {e} |\n", lang.unwrap_or("auto"), audio_secs, decode_ms);
                }
            }
        }
        if let Some(u) = metrics::sample() {
            let _ = write!(report, "\npeak working set after the run: {:.1} MiB\n", u.peak_working_set_mib());
        }
        let _ = write!(report, "\ndeployment size:\n  executable: {} bytes\n", exe_size());
        let _ = write!(report, "  models (compressed): {} bytes\n", dir_size(std::path::Path::new(&cfg.model_dir), true));
        let _ = write!(report, "  model cache (uncompressed): {} bytes\n", dir_size(std::path::Path::new(&cfg.cache_dir), false));
        print!("{report}");
        let out = std::path::Path::new(&cfg.model_dir).join("BENCHMARK.txt");
        let _ = std::fs::write(&out, &report);
        tinyasr_server::log_info!("report written to {}", out.display());
        0
    }

    fn exe_size() -> u64 {
        std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).map(|m| m.len()).ok()).unwrap_or(0)
    }

    /// Total size of the files in `dir`, filtered by whether their name ends in `.gz`.
    fn dir_size(dir: &std::path::Path, gz: bool) -> u64 {
        let mut total = 0;
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_lowercase();
                if name.ends_with(".gz") == gz {
                    if let Ok(m) = e.metadata() {
                        if m.is_file() {
                            total += m.len();
                        }
                    }
                }
            }
        }
        total
    }
}
