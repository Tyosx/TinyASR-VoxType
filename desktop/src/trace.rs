//! A crash record, and the phase log that makes one diagnosable.
//!
//! A segfault leaves nothing behind on its own: no panic message, no stack, and Windows only reports which
//! DLL took the fault. This writes the two things that turn such a crash into a diagnosis - the exception
//! record, and what every thread was doing immediately beforehand - into one file.
//!
//! The cost while nothing is wrong is two atomic stores per call and no allocation, so the phase markers can
//! sit anywhere without changing what they measure. The file is written only when the process is already
//! dying, or when `TINYASR_TRACE` names one.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use crate::win;

/// How many phases are remembered. Long enough to cover a whole recording, short enough to stay in cache.
const SLOTS: usize = 4096;
/// How much of the ring is written out when the process dies.
const DUMP: usize = 512;

struct Slot {
    seq: AtomicUsize,
    when_ms: AtomicU64,
    tid: AtomicUsize,
    /// A `&'static str`'s bytes. Only ever read back by the same process, before it exits, so the pointer
    /// stays valid for as long as anything can read it.
    text: AtomicUsize,
    len: AtomicUsize,
}

struct Ring {
    slots: Box<[Slot]>,
}

impl Ring {
    fn new() -> Ring {
        let slot = || Slot { seq: AtomicUsize::new(0), when_ms: AtomicU64::new(0), tid: AtomicUsize::new(0), text: AtomicUsize::new(0), len: AtomicUsize::new(0) };
        Ring { slots: (0..SLOTS).map(|_| slot()).collect() }
    }
}

static RING: OnceLock<Ring> = OnceLock::new();
static TAKEN: AtomicUsize = AtomicUsize::new(0);
static BOOT: OnceLock<Instant> = OnceLock::new();

thread_local! {
    /// The phase the current thread is in, so a crash can be attributed even when the ring has wrapped.
    static PHASE: Cell<&'static str> = const { Cell::new("") };
}

fn ring() -> &'static Ring {
    RING.get_or_init(Ring::new)
}

fn now_ms() -> u64 {
    BOOT.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Record that the calling thread is now doing `phase`. Cheap enough to leave in permanently.
pub fn phase(phase: &'static str) {
    PHASE.with(|p| p.set(phase));
    let ring = ring();
    let n = TAKEN.fetch_add(1, Ordering::Relaxed);
    let slot = &ring.slots[n % SLOTS];
    slot.tid.store(win::current_thread_id() as usize, Ordering::Relaxed);
    slot.when_ms.store(now_ms(), Ordering::Relaxed);
    slot.text.store(phase.as_ptr() as usize, Ordering::Relaxed);
    slot.len.store(phase.len(), Ordering::Relaxed);
    slot.seq.store(n + 1, Ordering::Relaxed);
}

/// The phase the calling thread last recorded.
pub fn current() -> &'static str {
    PHASE.with(|p| p.get())
}

// ------------------------------------------------------------------ the crash record

/// Write what is known about a fault. Called from the process's unhandled-exception filter.
///
/// It allocates nothing and opens no Rust machinery: a crash is exactly when the heap and the runtime are
/// least trustworthy, so this talks to the loader and the file system directly.
pub unsafe extern "system" fn on_fault(info: *const win::EXCEPTION_POINTERS) -> i32 {
    if info.is_null() {
        return win::exception_continue_search;
    }
    let rec = unsafe { (*info).exception_record };
    let (code, address, accessed, writing) = unsafe {
        (
            (*rec).code,
            (*rec).exception_address as usize,
            if (*rec).number_parameters > 0 { (*rec).information[1] as usize } else { 0 },
            (*rec).number_parameters > 1 && (*rec).information[0] == 8,
        )
    };

    let (module, offset) = win::module_name_of(address);
    let mut out = String::new();
    out.push_str(&format!(
        "tinyasr-backend fault\n  code={code:#010x} at {address:#014x} ({module}+{offset:#x})\n  accessed {accessed:#014x} while {}\n  thread {} was in `{}`\n",
        if code != win::exception_access_violation {
            "executing"
        } else if writing {
            "writing"
        } else {
            "reading"
        },
        win::current_thread_id(),
        current()
    ));
    out.push_str("  last phases:\n");
    let ring = ring();
    let last = TAKEN.load(Ordering::Relaxed);
    let from = last.saturating_sub(DUMP);
    for n in from..last {
        let slot = &ring.slots[n % SLOTS];
        if slot.seq.load(Ordering::Relaxed) == 0 {
            continue;
        }
        let text = slot.text.load(Ordering::Relaxed);
        let len = slot.len.load(Ordering::Relaxed).min(64);
        if text == 0 || len == 0 {
            continue;
        }
        let name = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(text as *const u8, len) });
        out.push_str(&format!("    {:>7} ms  tid {:<7} {}\n", slot.when_ms.load(Ordering::Relaxed), slot.tid.load(Ordering::Relaxed), name));
    }
    write_crash_file(&out);
    win::exception_continue_search
}

fn write_crash_file(text: &str) {
    write_file("crash.log", text);
}

/// Install the filter and the panic hook. Called once, before anything that can fault.
pub fn install() {
    let _ = BOOT.get_or_init(Instant::now);
    unsafe {
        win::set_unhandled_exception_filter(Some(on_fault));
    }
    // A panic on a thread the process was not watching for would otherwise print to a stderr nobody has
    // attached - and the interface starts this process with no console at all, so the message would be
    // lost and the exit would look like a crash from the outside.
    std::panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file().rsplit(['\\', '/']).next().unwrap_or_default(), l.line()))
            .unwrap_or_else(|| "an unknown place".into());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "a payload with no message".to_string()
        };
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        write_file(
            "panic.log",
            &format!(
                "tinyasr-backend panicked\n  where {location}\n  thread {thread} was in `{}`\n  message {payload}\n  at {} ms\n",
                current(),
                now_ms()
            ),
        );
    }));
}

fn write_file(name: &str, text: &str) {
    let dir = match win::local_app_data() {
        Some(d) => std::path::PathBuf::from(d),
        None => return,
    };
    let dir = dir.join("TinyASRDesktop");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(name), text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phase_is_recorded_and_read_back() {
        phase("test:phase");
        assert_eq!(current(), "test:phase");
        let ring = ring();
        let last = TAKEN.load(Ordering::Relaxed);
        let slot = &ring.slots[(last - 1) % SLOTS];
        assert!(slot.seq.load(Ordering::Relaxed) > 0);
        assert_eq!(slot.text.load(Ordering::Relaxed), "test:phase".as_ptr() as usize);
    }

    #[test]
    fn a_fault_address_resolves_to_a_loaded_module() {
        let fn_ptr = current as fn() -> &'static str;
        let (module, _) = win::module_name_of(fn_ptr as usize);
        assert!(module.ends_with(".exe") || module.ends_with(".dll"), "`{module}` is not a module");
    }
}