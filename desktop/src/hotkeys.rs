//! Global keyboard shortcuts.
//!
//! Two mechanisms, chosen per mode rather than one mechanism used for everything:
//!
//! * `RegisterHotKey` for the chord in toggle mode. The system delivers a single message on press, there is
//!   no hook in the keyboard path at all, and a conflict with another application is reported by the call
//!   failing instead of being guessed at.
//! * a low-level hook only when it is genuinely needed: permanently in push-to-talk mode, because the
//!   release has to be seen, and briefly while a recording is running, to catch the cancel key. Outside
//!   those windows no hook exists, so no other application's typing is ever touched.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{OnceLock, atomic::AtomicBool};

use crate::win;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combo {
    pub modifiers: u32,
    pub vk: u32,
    pub text: String,
}

impl Combo {
    /// Render the way the settings file stores it, so a saved shortcut reloads identically.
    pub fn canonical(&self) -> String {
        self.text.clone()
    }
}

/// Parse `ctrl+alt+space`, `Ctrl+Shift+R`, `alt+f13`. Returns `None` for anything else, including a chord
/// with no key at all - a shortcut that cannot be pressed is not a shortcut.
pub fn parse_combo(s: &str) -> Option<Combo> {
    let mut mods = 0u32;
    let mut vk = 0u32;
    let mut parts = Vec::new();
    for raw in s.to_ascii_lowercase().split('+') {
        let p = raw.trim();
        if p.is_empty() {
            return None;
        }
        parts.push(p.to_string());
        match p {
            "ctrl" | "control" => mods |= win::MOD_CONTROL,
            "alt" | "menu" => mods |= win::MOD_ALT,
            "shift" => mods |= win::MOD_SHIFT,
            "win" | "meta" | "windows" => mods |= win::MOD_WIN,
            other => {
                if vk != 0 {
                    return None; // two keys in one chord
                }
                vk = key_code(other)?;
            }
        }
    }
    if vk == 0 {
        return None;
    }
    let text = parts.join("+");
    Some(Combo { modifiers: mods, vk, text })
}

/// A key name to its virtual-key code. Only the names a user would type are accepted.
fn key_code(name: &str) -> Option<u32> {
    let mut chars = name.chars();
    if let (Some(first), None) = (chars.next(), chars.next()) {
        match first {
            'a'..='z' => return Some(first as u32 - 'a' as u32 + 0x41),
            '0'..='9' => return Some(first as u32 - '0' as u32 + 0x30),
            _ => {}
        }
    }
    named_key(name).or_else(|| function_key(name))
}

fn named_key(name: &str) -> Option<u32> {
    Some(match name {
        "space" => win::VK_SPACE,
        "escape" | "esc" => win::VK_ESCAPE,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "backspace" => 0x08,
        "delete" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "up" => 0x26,
        "down" => 0x28,
        "left" => 0x25,
        "right" => 0x27,
        "comma" => 0xBC,
        "period" => 0xBE,
        "minus" | "hyphen" => 0xBD,
        "equals" => 0xBB,
        _ => return None,
    })
}

/// F1..F24, which is the whole range Windows defines.
fn function_key(name: &str) -> Option<u32> {
    let n: u32 = name.strip_prefix('f')?.parse().ok()?;
    (1..=24).contains(&n).then_some(0x70 + n - 1)
}

// ---------------------------------------------------------- captured keys

/// Every name `key_code` accepts that is not a single letter or digit. The reverse mapping asks
/// `key_code` about each of these rather than keeping a table of its own, so the two directions cannot
/// drift apart and a name the parser would not read back cannot exist.
const KEY_NAMES: &[&str] = &[
    "space", "escape", "enter", "tab", "backspace", "delete", "insert", "home", "end", "pageup",
    "pagedown", "up", "down", "left", "right", "comma", "period", "minus", "equals",
];

/// A virtual-key code to the name that means it, or `None` for a code that has no name here.
///
/// The modifier codes fall out of that last line rather than needing a list of their own: Shift, Control,
/// Alt and the Windows keys are none of them a letter, a digit, an F-key, or any name above, so a press of
/// one produces no chord. That is the right answer — a chord of modifiers alone is not a shortcut, and
/// `RegisterHotKey` needs a key to attach it to.
fn key_name(vk: u32) -> Option<String> {
    if (0x41..=0x5A).contains(&vk) {
        return Some(((vk - 0x41 + 0x61) as u8 as char).to_string());
    }
    if (0x30..=0x39).contains(&vk) {
        // The digit's code *is* its character, unlike the letters above, which arrive as 'A'..'Z'.
        return Some((vk as u8 as char).to_string());
    }
    if (0x70..=0x87).contains(&vk) {
        return Some(format!("f{}", vk - 0x6F));
    }
    KEY_NAMES.iter().copied().find(|n| key_code(n) == Some(vk)).map(str::to_string)
}

/// Turn the key press the interface saw into the chord the settings store holds.
///
/// The modifiers arrive as four separate facts rather than as Qt's flag integer, and that is deliberate.
/// The first version of this took the integer and hard-coded `Qt::ControlModifier` as `0x02`; Qt 6.8.3
/// numbers it `0x04000000`, so no mask ever matched and Ctrl and Alt vanished from every captured chord
/// without an error anywhere. Asking Qt its own symbols on the far side, and sending plain booleans over
/// the wire, leaves no number here to be wrong - and the chord itself is still named here, so a captured
/// shortcut and a typed one go through the same parser and are the same string by construction.
pub fn chord_from_keys(vk: u32, ctrl: bool, alt: bool, shift: bool, win: bool) -> Option<Combo> {
    let mut parts: Vec<String> = Vec::new();
    if ctrl {
        parts.push("ctrl".to_string());
    }
    if alt {
        parts.push("alt".to_string());
    }
    if shift {
        parts.push("shift".to_string());
    }
    if win {
        parts.push("win".to_string());
    }
    parts.push(key_name(vk)?);
    parse_combo(&parts.join("+"))
}

// ------------------------------------------------------------------ events

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    /// The configured chord went down.
    ChordDown,
    /// The configured chord came up (push-to-talk only).
    ChordUp,
    /// The cancel key, while a recording is running.
    Cancel,
}

static EVENTS: OnceLock<Sender<HotkeyEvent>> = OnceLock::new();
/// Set while a recording runs, so the hook knows whether the cancel key means anything.
static RECORDING: AtomicBool = AtomicBool::new(false);

fn emit(e: HotkeyEvent) {
    if let Some(tx) = EVENTS.get() {
        let _ = tx.send(e);
    }
}

pub fn set_recording(active: bool) {
    RECORDING.store(active, std::sync::atomic::Ordering::Relaxed);
}

// ------------------------------------------------------------------ manager

const CHORD_ID: i32 = 0x7A51;
const CLASS_NAME: &str = "TinyASR.Desktop.Hotkey";
/// `RegisterClassExW` fails with this when the class is already in the process's table, which is the
/// normal state of affairs after the first registration rather than an error.
const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;

pub struct HotkeyManager {
    rx: Receiver<HotkeyEvent>,
    hwnd: win::HWND,
    /// The chord currently registered, so a settings change can tell whether anything must move.
    pub combo: Combo,
    hook: win::HMODULE,
    /// Whether the release of the chord has to be observed, which only push-to-talk does.
    pub push_to_talk: bool,
}

impl HotkeyManager {
    /// Create the hidden message window and register `combo`.
    ///
    /// The window is message-only (`HWND_MESSAGE` parent): it receives `WM_HOTKEY`, never appears in the
    /// taskbar or the alt-tab list, and lives on the calling thread, which must then pump messages.
    pub fn new(combo: Combo, push_to_talk: bool) -> Result<HotkeyManager, String> {
        let (tx, rx) = channel::<HotkeyEvent>();
        let _ = EVENTS.set(tx);

        unsafe {
            let class = win::wide(CLASS_NAME);
            let mut wc = win::WNDCLASSEXW {
                cb_size: std::mem::size_of::<win::WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: wnd_proc,
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: window_instance(),
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            let rc = win::RegisterClassExW(&mut wc);
            if rc == 0 {
                let err = win::last_error();
                // Registering a class that is already registered is not a failure. Changing the shortcut
                // rebuilds this manager, and the second registration would otherwise be the one that
                // fails - the class is the same class, with the same window procedure, either way.
                if err != ERROR_CLASS_ALREADY_EXISTS {
                    return Err(format!("cannot register the hotkey window class: {}", win::error_text(err)));
                }
            }
            let title = win::wide("tinyasr-hotkey");
            let hwnd = win::CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, message_parent(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            if !win::is_handle_ok(hwnd) {
                return Err(format!("cannot create the hotkey window: {}", win::error_text(win::last_error())));
            }

            let mut m = HotkeyManager { rx, hwnd, combo, hook: std::ptr::null_mut(), push_to_talk };
            if !push_to_talk {
                m.register_chord()?;
            } else {
                m.install_hook()?;
            }
            Ok(m)
        }
    }

    fn register_chord(&mut self) -> Result<(), String> {
        let r = unsafe {
            win::RegisterHotKey(self.hwnd, CHORD_ID, self.combo.modifiers | win::MOD_NOREPEAT, self.combo.vk)
        };
        if r == 0 {
            let code = win::last_error();
            // 1409 is ERROR_HOTKEY_ALREADY_REGISTERED: another application owns the chord.
            return Err(format!("hotkey {} is not available ({})", self.combo.canonical(), win::error_text(code)));
        }
        Ok(())
    }

    /// Install the low-level hook. Only ever called when a release or a cancel key must be observed.
    fn install_hook(&mut self) -> Result<(), String> {
        unsafe {
            if !self.hook.is_null() {
                return Ok(());
            }
            let h = win::SetWindowsHookExW(win::WH_KEYBOARD_LL, ll_proc, window_instance(), 0);
            if h.is_null() {
                return Err(format!("cannot install the keyboard hook: {}", win::error_text(win::last_error())));
            }
            self.hook = h;
            Ok(())
        }
    }

    pub fn uninstall_hook(&mut self) {
        unsafe {
            if !self.hook.is_null() {
                win::UnhookWindowsHookEx(self.hook);
                self.hook = std::ptr::null_mut();
            }
        }
    }

    /// Swap the active chord, used when the user changes it in settings.
    pub fn set_combo(&mut self, combo: Combo, push_to_talk: bool) -> Result<(), String> {
        self.combo = combo;
        self.push_to_talk = push_to_talk;
        unsafe {
            win::UnregisterHotKey(self.hwnd, CHORD_ID);
        }
        self.uninstall_hook();
        if push_to_talk {
            self.install_hook()?;
        } else {
            self.register_chord()?;
        }
        Ok(())
    }

    /// Next shortcut event, waiting up to `ms`. `None` means nothing happened.
    pub fn next(&self, ms: u64) -> Option<HotkeyEvent> {
        match self.rx.recv_timeout(std::time::Duration::from_millis(ms)) {
            Ok(e) => Some(e),
            Err(_) => None,
        }
    }

    /// Drain every event that has already arrived, so a slow UI cannot fall behind.
    pub fn drain(&self, out: &mut Vec<HotkeyEvent>) {
        while let Ok(e) = self.rx.try_recv() {
            out.push(e);
        }
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        unsafe {
            if !self.hook.is_null() {
                win::UnhookWindowsHookEx(self.hook);
            }
            win::UnregisterHotKey(self.hwnd, CHORD_ID);
            win::DestroyWindow(self.hwnd);
        }
    }
}

/// A parent that keeps the window out of every shell view. `HWND_MESSAGE` is the documented value.
fn message_parent() -> win::HWND {
    // HWND_MESSAGE is (-3), passed as a parent makes a message-only window.
    (-3isize) as win::HWND
}

fn window_instance() -> win::HINSTANCE {
    unsafe {
        // The module handle of the running executable; needed by both RegisterClassEx and SetWindowsHookEx.
        win::GetModuleHandleW(std::ptr::null())
    }
}

unsafe extern "system" fn wnd_proc(hwnd: win::HWND, msg: win::UINT, wp: win::WPARAM, lp: win::LPARAM) -> win::LRESULT {
    if msg == win::WM_HOTKEY && wp == CHORD_ID as win::WPARAM {
        emit(HotkeyEvent::ChordDown);
        return 0;
    }
    unsafe { win::DefWindowProcW(hwnd, msg, wp, lp) }
}

/// The hook procedure. It looks only at the two keys this application asked about and passes everything
/// else straight through, and it never blocks: a low-level hook that is slow gets removed by the system.
unsafe extern "system" fn ll_proc(code: i32, wp: win::WPARAM, lp: win::LPARAM) -> win::LRESULT {
    if code != win::HC_ACTION || wp != 0 {
        return unsafe { win::CallNextHookEx(std::ptr::null_mut(), code, wp, lp) };
    }
    let info = unsafe { *(lp as *const win::KBDLLHOOKSTRUCT) };
    let up = info.flags & win::LLKHF_UP != 0;

    if RECORDING.load(std::sync::atomic::Ordering::Relaxed) && info.vk_code == cancel_vk() {
        if !up {
            emit(HotkeyEvent::Cancel);
        }
        return unsafe { win::CallNextHookEx(std::ptr::null_mut(), code, wp, lp) };
    }

    if info.vk_code == chord_vk() && chord_mods_match() {
        emit(if up { HotkeyEvent::ChordUp } else { HotkeyEvent::ChordDown });
    }
    unsafe { win::CallNextHookEx(std::ptr::null_mut(), code, wp, lp) }
}

/// The values the hook needs without owning a `HotkeyManager`: published when one is created.
static CHORD_VK_CODE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static CHORD_MODS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static CANCEL_VK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(win::VK_ESCAPE);

fn chord_vk() -> u32 {
    CHORD_VK_CODE.load(std::sync::atomic::Ordering::Relaxed)
}
fn chord_mods() -> u32 {
    CHORD_MODS.load(std::sync::atomic::Ordering::Relaxed)
}
fn cancel_vk() -> u32 {
    CANCEL_VK.load(std::sync::atomic::Ordering::Relaxed)
}
fn chord_mods_match() -> bool {
    let want = chord_mods();
    let mut have = 0u32;
    unsafe {
        if (win::GetKeyState(win::VK_CONTROL as i32) & 0x8000u16 as i16) != 0 {
            have |= win::MOD_CONTROL;
        }
        if (win::GetKeyState(win::VK_MENU as i32) & 0x8000u16 as i16) != 0 {
            have |= win::MOD_ALT;
        }
        if (win::GetKeyState(win::VK_SHIFT as i32) & 0x8000u16 as i16) != 0 {
            have |= win::MOD_SHIFT;
        }
    }
    have & want == want
}

/// Publish the chord and cancel key the hook should watch. Called whenever the settings change.
pub fn publish(combo: &Combo, cancel: &Combo) {
    CHORD_VK_CODE.store(combo.vk, std::sync::atomic::Ordering::Relaxed);
    CHORD_MODS.store(combo.modifiers & !win::MOD_NOREPEAT, std::sync::atomic::Ordering::Relaxed);
    CANCEL_VK.store(cancel.vk, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_default_and_rejects_nonsense() {
        let c = parse_combo("ctrl+alt+space").unwrap();
        assert_eq!(c.modifiers, win::MOD_CONTROL | win::MOD_ALT);
        assert_eq!(c.vk, win::VK_SPACE);
        assert_eq!(parse_combo("Ctrl+Shift+r").unwrap().vk, 0x52);
        assert_eq!(parse_combo("alt+f13").unwrap().vk, 0x7C);
        assert!(parse_combo("ctrl+alt").is_none(), "a chord with no key");
        assert!(parse_combo("ctrl++shift").is_none(), "an empty part");
        assert!(parse_combo("a+b").is_none(), "two keys");
        assert!(parse_combo("ctrl+nowhere").is_none());
    }

    #[test]
    fn function_keys_span_the_documented_range() {
        assert_eq!(parse_combo("f1").unwrap().vk, 0x70);
        assert_eq!(parse_combo("f24").unwrap().vk, 0x87);
        assert!(parse_combo("f25").is_none());
    }

    #[test]
    fn every_capturable_key_comes_back_as_a_chord() {
        let mut codes: Vec<u32> = (0x41..=0x5A).chain(0x30..=0x39).chain(0x70..=0x87).collect();
        codes.extend(KEY_NAMES.iter().filter_map(|n| key_code(n)));
        for vk in codes {
            let chord = chord_from_keys(vk, true, true, false, false)
                .unwrap_or_else(|| panic!("{vk:#04x} cannot be captured"));
            assert_eq!(chord.vk, vk, "{vk:#04x} did not survive the round trip");
            assert_eq!(chord.modifiers, win::MOD_CONTROL | win::MOD_ALT, "{vk:#04x} lost its modifiers");
            // Whatever comes out has to be a chord the settings parser will read back.
            assert!(parse_combo(&chord.canonical()).is_some(), "{} does not parse", chord.canonical());
        }
    }

    #[test]
    fn a_modifier_on_its_own_is_not_a_shortcut() {
        for vk in [0x10u32, 0x11, 0x12, 0x5B, 0x5C] {
            assert!(chord_from_keys(vk, true, true, true, true).is_none(), "{vk:#04x} was accepted");
        }
        assert!(chord_from_keys(0x00, true, false, false, false).is_none(), "an unmapped key was accepted");
    }

    #[test]
    fn a_captured_chord_is_the_string_a_typed_one_produces() {
        let captured = chord_from_keys(win::VK_SPACE, true, true, false, false).unwrap();
        let typed = parse_combo("ctrl+alt+space").unwrap();
        assert_eq!(captured.text, typed.text);
        assert_eq!(captured.vk, typed.vk);
        assert_eq!(captured.modifiers, typed.modifiers);

        let shift = chord_from_keys(0x52, true, false, true, false).unwrap();
        assert_eq!(shift.text, parse_combo("ctrl+shift+r").unwrap().text);

        // Every modifier on its own has to reach the chord. The bug this replaced dropped all four, so a
        // case that only ever exercises one would not have caught it.
        for (ctrl, alt, sh, wn, want) in [
            (true, false, false, false, "ctrl+r"),
            (false, true, false, false, "alt+r"),
            (false, false, true, false, "shift+r"),
            (false, false, false, true, "win+r"),
            (true, true, true, true, "ctrl+alt+shift+win+r"),
        ] {
            assert_eq!(chord_from_keys(0x52, ctrl, alt, sh, wn).unwrap().text, want);
        }
    }
}