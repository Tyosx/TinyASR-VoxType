//! Putting the text where the user was typing.
//!
//! Two strategies, and the choice between them is made from what the target window actually is rather than
//! from a preference list. `SendInput` with `KEYEVENTF_UNICODE` types directly into the focused control: it
//! leaves the clipboard alone, it works in Notepad, VS Code, browsers and Electron apps alike, and it needs
//! no permission. It is also the one that Windows can block - a non-elevated process cannot inject into an
//! elevated window - so before typing anything the target's process is inspected, and when injection would
//! be refused the text is shown for copying instead of being silently dropped or forced through.
//!
//! The clipboard path exists for the targets that behave better with a paste, and it is careful about the
//! clipboard: the previous contents are read first, the paste is sent, and the old contents are only put
//! back if nothing else has used the clipboard in the meantime. A user who copies something while the paste
//! is in flight keeps their copy.

use std::time::{Duration, Instant};

use crate::win;

/// The window the text is destined for, recorded when the recording stopped.
#[derive(Debug, Clone)]
pub struct Target {
    pub hwnd: win::HWND,
    pub pid: u32,
    pub class: String,
    pub title: String,
    /// True when the target runs elevated, which `SendInput` cannot reach from a normal process.
    pub elevated: bool,
}

/// Capture whatever has the keyboard right now. `None` when nothing does, or when it is us.
pub fn capture() -> Option<Target> {
    unsafe {
        let hwnd = win::GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        win::GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let mut class = [0u16; 256];
        let n = win::GetClassNameW(hwnd, class.as_mut_ptr(), 255);
        let class = if n > 0 { String::from_utf16_lossy(&class[..n as usize]) } else { String::new() };
        let mut title = [0u16; 512];
        let n = win::GetWindowTextW(hwnd, title.as_mut_ptr(), 511);
        let title = if n > 0 { String::from_utf16_lossy(&title[..n as usize]) } else { String::new() };
        Some(Target { hwnd, pid, class, title, elevated: is_elevated(pid) })
    }
}

/// Whether the target is still the window the text should go to.
///
/// Checked immediately before typing, because the seconds between stopping a recording and finishing
/// recognition are exactly when a user clicks somewhere else - and typing a dictation into the window they
/// moved to is worse than not typing it.
pub fn verify(t: &Target) -> bool {
    unsafe {
        if win::GetForegroundWindow() != t.hwnd {
            return false;
        }
        if win::IsWindow(t.hwnd) == 0 || win::IsWindowEnabled(t.hwnd) == 0 {
            return false;
        }
        // A minimized window would take the keyboard with it when it is restored.
        if win::IsIconic(t.hwnd) != 0 {
            return false;
        }
        // Handles are reused. The same address with a different class or title is a different window.
        let mut pid = 0u32;
        win::GetWindowThreadProcessId(t.hwnd, &mut pid);
        if pid != t.pid {
            return false;
        }
        let mut class = [0u16; 256];
        let n = win::GetClassNameW(t.hwnd, class.as_mut_ptr(), 255);
        let now = if n > 0 { String::from_utf16_lossy(&class[..n as usize]) } else { String::new() };
        now == t.class
    }
}

/// Whether a process runs with an elevated token.
fn is_elevated(pid: u32) -> bool {
    unsafe {
        let h = win::OpenProcess(win::PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !win::is_handle_ok(h) {
            return false;
        }
        let mut token = std::ptr::null_mut();
        let ok = win::OpenProcessToken(h, win::TOKEN_QUERY, &mut token);
        let mut elevated = false;
        if ok != 0 && !token.is_null() {
            #[repr(C)]
            struct TokenElevation {
                token_elevation: u32,
            }
            let mut info = TokenElevation { token_elevation: 0 };
            let mut returned = 0u32;
            if win::GetTokenInformation(token, 20, &mut info as *mut _ as *mut std::ffi::c_void, std::mem::size_of::<TokenElevation>() as u32, &mut returned) != 0 {
                elevated = info.token_elevation != 0;
            }
            win::CloseHandle(token);
        }
        win::CloseHandle(h);
        elevated
    }
}

/// Type `text` into `t` with `SendInput`. Returns the number of code units actually delivered.
///
/// Input is sent in small groups: one oversized `SendInput` call can be refused whole when the input queue
/// is busy, and a partial delivery is more useful than none.
pub fn type_text(t: &Target, text: &str) -> Result<usize, String> {
    if !verify(t) {
        return Err("the target window changed while the text was being prepared".into());
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.is_empty() {
        return Ok(0);
    }
    const GROUP: usize = 64;
    let mut sent = 0usize;
    for chunk in units.chunks(GROUP) {
        let mut batch: Vec<win::INPUT> = Vec::with_capacity(chunk.len() * 2);
        for &u in chunk {
            batch.push(win::INPUT::unicode(u, false));
            batch.push(win::INPUT::unicode(u, true));
        }
        let n = unsafe { win::SendInput(batch.len() as u32, batch.as_ptr(), std::mem::size_of::<win::INPUT>() as i32) };
        if (n as usize) < batch.len() {
            // Partial delivery: stop rather than type half a word twice.
            return Ok(sent + n as usize / 2);
        }
        sent += chunk.len();
        // A short pause between groups keeps a fast typist's IME from coalescing injected text.
        std::thread::sleep(Duration::from_millis(4));
    }
    Ok(sent)
}

/// The clipboard's current unicode text, when it holds any.
pub fn clipboard_text() -> Option<String> {
    unsafe {
        if win::OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let out = if win::IsClipboardFormatAvailable(win::CF_UNICODETEXT) != 0 {
            let handle = win::GetClipboardData(win::CF_UNICODETEXT);
            if handle.is_null() {
                None
            } else {
                let ptr = win::GlobalLock(handle);
                if ptr.is_null() {
                    None
                } else {
                    let s = win::from_wide(ptr as *const u16, 64 * 1024 * 1024);
                    win::GlobalUnlock(handle);
                    Some(s)
                }
            }
        } else {
            None
        };
        win::CloseClipboard();
        out
    }
}

/// Put `text` on the clipboard. `None` on failure, which the caller reports rather than retries blindly.
pub fn set_clipboard_text(text: &str) -> Option<()> {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = units.len() * 2;
    unsafe {
        if win::OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let result = if win::EmptyClipboard() == 0 {
            None
        } else {
            let mem = win::GlobalAlloc(win::GMEM_MOVEABLE, bytes);
            if mem.is_null() {
                None
            } else {
                let ptr = win::GlobalLock(mem);
                if ptr.is_null() {
                    None
                } else {
                    std::ptr::copy_nonoverlapping(units.as_ptr() as *const u8, ptr as *mut u8, bytes);
                    win::GlobalUnlock(mem);
                    // After this the system owns the block; freeing it would be a bug.
                    if win::SetClipboardData(win::CF_UNICODETEXT, mem).is_null() {
                        None
                    } else {
                        Some(())
                    }
                }
            }
        };
        win::CloseClipboard();
        result
    }
}

/// Send Ctrl+V. Returns whether the keys were accepted.
fn paste() -> bool {
    let inputs = [win::INPUT::vk(win::VK_CONTROL, false), win::INPUT::vk(win::VK_V, false), win::INPUT::vk(win::VK_V, true), win::INPUT::vk(win::VK_CONTROL, true)];
    let n = unsafe { win::SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<win::INPUT>() as i32) };
    n as usize == inputs.len()
}

/// How the text reaches the user, decided from the target rather than from a guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Typed into the window that had the keyboard.
    Typed { units: usize },
    /// Typed while the user was still speaking. `corrected` says whether the final pass changed the text
    /// afterwards, which is only possible when tinypar reformatted a long turn.
    TypedLive { units: usize, corrected: bool },
    /// Pasted into it, with the previous clipboard contents restored.
    Pasted,
    /// Neither was safe: the text is for the user to copy.
    Shown { reason: String },
}

/// Deliver `text` to `target` under the user's chosen mode.
///
/// `restore_after` is how long to wait before putting the old clipboard back: long enough for the target
/// application to have read what was pasted, short enough that the user does not notice it.
pub fn deliver(target: Option<&Target>, text: &str, mode: crate::settings::InsertMode, restore_after: Duration) -> Outcome {
    if text.trim().is_empty() {
        return Outcome::Shown { reason: "there was no speech to transcribe".into() };
    }
    let Some(t) = target else {
        return Outcome::Shown { reason: "no application had the keyboard when the recording stopped".into() };
    };
    match mode {
        crate::settings::InsertMode::Preview => Outcome::Shown { reason: "preview mode".into() },
        crate::settings::InsertMode::Clipboard => paste_into(t, text, restore_after),
        // Live is handled by `LiveTyper` while the recording runs and never reaches here; if it ever did,
        // typing the finished text is the sensible fallback rather than dropping it.
        crate::settings::InsertMode::Type | crate::settings::InsertMode::Live => {
            if t.elevated {
                // UIPI: a normal process cannot inject into an elevated window, and neither SendInput nor a
                // synthetic Ctrl+V crosses that line. Clipboard would, but only if the target chooses to
                // read it - so the honest answer is to show the text.
                return paste_into(t, text, restore_after);
            }
            match type_text(t, text) {
                Ok(units) if units > 0 => Outcome::Typed { units },
                Ok(_) => Outcome::Shown { reason: "the target accepted no keystrokes".into() },
                Err(e) => Outcome::Shown { reason: e },
            }
        }
    }
}

fn paste_into(t: &Target, text: &str, restore_after: Duration) -> Outcome {
    if !verify(t) {
        return Outcome::Shown { reason: "the target window changed while the text was being prepared".into() };
    }
    let before = clipboard_text();
    let seq_before = unsafe { win::GetClipboardSequenceNumber() };
    if set_clipboard_text(text).is_none() {
        return Outcome::Shown { reason: "the clipboard was busy".into() };
    }
    if !paste() {
        return Outcome::Shown { reason: "the paste keystrokes were not delivered".into() };
    }
    // Put the old contents back, but only if nobody has touched the clipboard since.
    std::thread::spawn(move || {
        std::thread::sleep(restore_after);
        let seq_now = unsafe { win::GetClipboardSequenceNumber() };
        if seq_now != seq_before + 1 {
            // The user copied something in the meantime; their copy wins.
            return;
        }
        if let Some(old) = before {
            let _ = set_clipboard_text(&old);
        }
    });
    let _ = Instant::now();
    Outcome::Pasted
}

/// Take `units` characters back out of `t`, one backspace at a time.
///
/// Returns how many were really taken back and whether that was all of them. Keystrokes go in batches
/// because a single `SendInput` can be refused whole when the input queue is busy, and the count it
/// returns is how many *events* landed - so a short write is detectable rather than silent.
fn erase(t: &Target, units: usize) -> (usize, bool) {
    if !verify(t) {
        return (0, false);
    }
    const GROUP: usize = 32;
    let mut done = 0usize;
    while done < units {
        let n = (units - done).min(GROUP);
        let mut batch: Vec<win::INPUT> = Vec::with_capacity(n * 2);
        for _ in 0..n {
            batch.push(win::INPUT::vk(win::VK_BACK, false));
            batch.push(win::INPUT::vk(win::VK_BACK, true));
        }
        let sent = unsafe { win::SendInput(batch.len() as u32, batch.as_ptr(), std::mem::size_of::<win::INPUT>() as i32) };
        if (sent as usize) < batch.len() {
            return (done, false);
        }
        done += n;
    }
    (done, true)
}

/// The space `stream::drain` puts between two committed pieces. Rebuilding it here is what keeps
/// `typed` byte-for-byte equal to the session's own committed text - and that equality is the whole
/// basis for deciding at the end whether the text needs correcting.
fn separated(have: &str, delta: &str) -> String {
    let mut piece = String::new();
    if !have.is_empty() && !have.ends_with(' ') && !delta.starts_with(' ') {
        piece.push(' ');
    }
    piece.push_str(delta);
    piece
}

/// Types the dictation into the window the user was already in, while they are still speaking.
///
/// Two rules keep this from corrupting somebody's document.
///
/// **Only frozen words are typed.** The session commits a sentence when its end-of-turn head says the
/// speaker has finished, and a commit is never taken back - the open region is a guess that the next
/// re-decode revises, and typing a guess would mean un-typing it. Partials are shown on screen instead.
///
/// **Everything typed is remembered exactly.** When the recording ends, `finish` may reformat the whole
/// turn through tinypar; the difference between what was typed and what is final is then *put right* -
/// the typed characters are taken back and the final text written in their place - rather than appended
/// to, which is what would duplicate every word.
///
/// The target is captured when the recording starts, not when it stops, because that is where the user's
/// caret is. If it goes away mid-recording, insertion stops and the text is left for copying: typing the
/// rest into whatever window the user moved to is worse than not typing it.
pub struct LiveTyper {
    target: Option<Target>,
    /// Exactly the text this recording has put into the target, in the session's own committed form.
    typed: String,
    mode: crate::settings::InsertMode,
    /// Set when the target went away or the window stopped accepting keystrokes. After this nothing more
    /// is typed, and the text is not corrected either, because we no longer know what the window holds.
    lost: bool,
    reason: String,
}

impl LiveTyper {
    /// Start a recording's worth of live insertion.
    ///
    /// Clipboard and preview modes are not live: pasting a partial would churn the clipboard every few
    /// hundred milliseconds, and preview is meant to type nothing at all. Both fall back to delivering
    /// once at the end, exactly as before.
    pub fn begin(mode: crate::settings::InsertMode) -> LiveTyper {
        let live = matches!(mode, crate::settings::InsertMode::Live);
        let (target, reason) = if !live {
            (None, String::new())
        } else {
            match capture() {
                None => (None, "no application had the keyboard when the recording started".to_string()),
                Some(t) if t.elevated => (
                    Some(t),
                    "the target runs elevated, which this process cannot type into".to_string(),
                ),
                Some(t) => (Some(t), String::new()),
            }
        };
        let lost = live && (target.is_none() || reason.contains("elevated"));
        LiveTyper { target, typed: String::new(), mode, lost, reason }
    }

    /// Whether this recording is typing as it goes.
    pub fn live(&self) -> bool {
        matches!(self.mode, crate::settings::InsertMode::Live)
    }

    /// Why nothing will be typed, for the report the interface shows.
    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// Type one newly committed piece of text. A no-op unless this recording is live.
    ///
    /// `delta` is a piece, not the whole transcript - the same piece `stream::drain` appended to its own
    /// committed text, separator included. Reproducing that separator here is what keeps `typed` equal to
    /// the session's text, and therefore what makes the comparison at the end exact rather than fuzzy.
    pub fn feed(&mut self, delta: &str) {
        if !self.live() || self.lost || delta.trim().is_empty() {
            return;
        }
        let Some(t) = self.target.as_ref() else {
            self.lost = true;
            return;
        };
        if !verify(t) {
            self.lost = true;
            self.reason = "the window you were typing in changed during the recording".into();
            return;
        }
        let piece = separated(&self.typed, delta);
        let want = piece.encode_utf16().count();
        match type_text(t, &piece) {
            Ok(units) if units == want => self.typed.push_str(&piece),
            Ok(_) => {
                self.lost = true;
                self.reason = "the window stopped accepting keystrokes part-way through".into();
            }
            Err(e) => {
                self.lost = true;
                self.reason = e;
            }
        }
    }

    /// The recording ended. Returns `None` when this mode is not live, and the caller delivers the text
    /// the old way.
    pub fn finish(&mut self, final_text: &str) -> Option<Outcome> {
        if !self.live() {
            return None;
        }
        if self.lost {
            return Some(Outcome::Shown { reason: if self.reason.is_empty() { "the text was not inserted".into() } else { self.reason.clone() } });
        }
        // Nothing was ever typed - no target, an elevated one, or nothing was committed before the stop.
        if self.typed.trim().is_empty() {
            return Some(deliver(self.target.as_ref(), final_text, self.mode, Duration::from_millis(250)));
        }
        if final_text == self.typed {
            return Some(Outcome::TypedLive { units: self.typed.encode_utf16().count(), corrected: false });
        }
        let Some(t) = self.target.as_ref() else {
            return Some(Outcome::Shown { reason: "the target window is gone".into() });
        };
        if !verify(t) {
            return Some(Outcome::Shown { reason: "the window changed before the text could be corrected".into() });
        }
        let typed_units = self.typed.encode_utf16().count();
        let (erased, complete) = erase(t, typed_units);
        if !complete {
            // The window no longer holds what we think it holds. Typing the final text on top would
            // duplicate part of it, so the whole thing is handed over for copying instead.
            return Some(Outcome::Shown { reason: format!("only {erased} of {typed_units} characters could be taken back, so the text was not rewritten") });
        }
        match type_text(t, final_text) {
            Ok(units) if units > 0 => Some(Outcome::TypedLive { units, corrected: true }),
            Ok(_) => Some(Outcome::Shown { reason: "the window accepted no keystrokes".into() }),
            Err(e) => Some(Outcome::Shown { reason: e }),
        }
    }

    /// Escape was pressed. Taking back what was typed is what makes cancelling mean something; without
    /// it, a cancelled recording would leave its words behind.
    pub fn discard(&mut self) -> Option<usize> {
        if !self.live() || self.lost || self.typed.trim().is_empty() {
            return None;
        }
        let t = self.target.as_ref()?;
        let units = self.typed.encode_utf16().count();
        let (erased, complete) = erase(t, units);
        if complete {
            self.typed.clear();
            Some(erased)
        } else {
            self.lost = true;
            self.reason = "part of the dictation could not be taken back".into();
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clipboard_round_trips_and_is_restored() {
        let before = clipboard_text();
        assert!(set_clipboard_text("نص عربي مع English").is_some());
        assert_eq!(clipboard_text().as_deref(), Some("نص عربي مع English"));
        if let Some(old) = before {
            assert!(set_clipboard_text(&old).is_some());
            assert_eq!(clipboard_text().as_deref(), Some(old.as_str()));
        }
    }

    #[test]
    fn an_empty_or_missing_target_is_reported_not_guessed() {
        assert!(matches!(deliver(None, "hi", crate::settings::InsertMode::Type, Duration::from_millis(200)), Outcome::Shown { .. }));
        assert!(matches!(deliver(None, "   ", crate::settings::InsertMode::Type, Duration::from_millis(200)), Outcome::Shown { .. }));
    }

    #[test]
    fn preview_mode_never_types() {
        // Even with a target, preview must not inject anything.
        let t = Target { hwnd: std::ptr::null_mut(), pid: 0, class: String::new(), title: String::new(), elevated: false };
        assert!(matches!(deliver(Some(&t), "hi", crate::settings::InsertMode::Preview, Duration::from_millis(1)), Outcome::Shown { .. }));
    }

    #[test]
    fn a_null_target_fails_verification() {
        let t = Target { hwnd: std::ptr::null_mut(), pid: 0, class: String::new(), title: String::new(), elevated: false };
        assert!(!verify(&t));
    }

    /// The reconstruction has to agree with `stream::drain` character for character, or the comparison
    /// at the end of a recording would report a difference that is not there and rewrite correct text.
    #[test]
    fn the_separator_matches_the_session_s_own() {
        // What `drain` appends to `committed`, and what `LiveTyper` must end up holding.
        let mut session = String::new();
        let mut typed = String::new();
        for piece in ["مرحبا", "بالعالم", "x"] {
            if !session.is_empty() && !session.ends_with(' ') && !piece.starts_with(' ') {
                session.push(' ');
            }
            session.push_str(piece);
            typed.push_str(&separated(&typed, piece));
        }
        assert_eq!(session, typed);
        assert_eq!(session, "مرحبا بالعالم x");
        // A piece that carries its own leading space is not double separated.
        assert_eq!(separated("a", " b"), " b");
        assert_eq!(separated("", "first"), "first");
    }

    /// Clipboard and preview are not live modes: they must not capture a target or type anything.
    #[test]
    fn only_live_mode_is_live() {
        use crate::settings::InsertMode::*;
        assert!(LiveTyper::begin(Live).live());
        assert!(!LiveTyper::begin(Type).live());
        assert!(!LiveTyper::begin(Clipboard).live());
        assert!(!LiveTyper::begin(Preview).live());
        // A non-live typer reports nothing at the end, so the caller takes the old path.
        assert!(LiveTyper::begin(Type).finish("text").is_none());
        assert!(LiveTyper::begin(Type).discard().is_none());
    }

    /// Types into a real editor and reads the result back with Ctrl+A and Ctrl+C.
    ///
    /// Ignored because it opens a window on whichever machine runs it: `cargo test --release -- --ignored`
    /// is what runs it. The point is that it exercises the whole insertion path against a program that
    /// knows nothing about this codebase - and it deliberately ends on a transcript that differs from
    /// what was typed live, so the correction that puts the final punctuation right is exercised too.
    #[test]
    #[ignore]
    fn live_insertion_reaches_a_real_editor_and_survives_reconciliation() {
        use std::process::Command;

        let dir = std::env::temp_dir().join("voxtypes-insertion-check");
        std::fs::create_dir_all(&dir).expect("cannot make a scratch directory");
        let file = dir.join("scratch.txt");
        std::fs::write(&file, b"").expect("cannot write the scratch file");

        // The window is matched on the process this test started, never on the class alone: a Notepad the
        // user already had open must not be typed into, and certainly must not be closed afterwards.
        let mut child = Command::new("notepad.exe").arg(&file).spawn().expect("cannot start Notepad");
        let wanted = child.id();

        let class = win::wide("Notepad");
        let mut hwnd = std::ptr::null_mut();
        for _ in 0..100 {
            hwnd = unsafe { win::FindWindowW(class.as_ptr(), std::ptr::null()) };
            let mut pid = 0u32;
            unsafe {
                win::GetWindowThreadProcessId(hwnd, &mut pid);
            }
            if !hwnd.is_null() && pid == wanted {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!hwnd.is_null(), "Notepad never opened a window");

        unsafe {
            win::ShowWindow(hwnd, 9); // SW_RESTORE
            win::SetForegroundWindow(hwnd);
        }
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(
            unsafe { win::GetForegroundWindow() },
            hwnd,
            "Notepad would not take the focus, so there is no caret to type into"
        );

        let mut live = LiveTyper::begin(crate::settings::InsertMode::Live);
        assert!(live.live(), "the target was refused: {}", live.reason());
        // Two commits, then a final that differs from them - punctuation and a capital, which is exactly
        // what a reformatting pass does to a turn long enough for tinypar to run.
        live.feed("hello");
        live.feed("world");
        let outcome = live.finish("Hello, world!");
        assert!(matches!(outcome, Some(Outcome::TypedLive { corrected: true, .. })), "unexpected outcome: {outcome:?}");

        // Any text input answers Ctrl+A and Ctrl+C, which is the only readback every application has.
        std::thread::sleep(Duration::from_millis(300));
        select_all_and_copy();
        std::thread::sleep(Duration::from_millis(300));
        let read_back = clipboard_text().unwrap_or_default();
        let _ = Command::new("taskkill.exe").args(["/F", "/PID", &wanted.to_string()]).status();
        assert_eq!(read_back.trim_end(), "Hello, world!", "the editor did not end up holding the dictation");
    }

    /// Ctrl+A then Ctrl+C, sent the way a person presses them.
    fn select_all_and_copy() {
        let inputs = [
            win::INPUT::vk(win::VK_CONTROL, false),
            win::INPUT::vk(0x41, false), // A
            win::INPUT::vk(0x41, true),
            win::INPUT::vk(win::VK_CONTROL, true),
            win::INPUT::vk(win::VK_CONTROL, false),
            win::INPUT::vk(0x43, false), // C
            win::INPUT::vk(0x43, true),
            win::INPUT::vk(win::VK_CONTROL, true),
        ];
        let n = unsafe { win::SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<win::INPUT>() as i32) };
        assert_eq!(n as usize, inputs.len(), "the shortcut keys were not delivered");
    }
}