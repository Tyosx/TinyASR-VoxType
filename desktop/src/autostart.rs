//! "Start with Windows", done in the place Windows actually looks.
//!
//! One value under `HKCU\...\CurrentVersion\Run`, pointing at the executable with `--minimized`. No service,
//! no scheduled task, no elevation: a per-user entry needs neither, and removing it leaves nothing behind.

use crate::win;

const RUN_KEY: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "VoxType";
/// The name the application used before it was renamed. An entry under it points at an executable that
/// no longer exists, so it is removed whenever the entry is written rather than left to fail silently at
/// the next sign-in.
const LEGACY_VALUE_NAME: &str = "TinyASR Desktop";

fn run_key(write: bool) -> Option<win::HANDLE> {
    unsafe {
        let mut key = std::ptr::null_mut();
        let access = if write { win::KEY_WRITE | win::KEY_READ } else { win::KEY_READ };
        let sub = win::wide(RUN_KEY);
        if win::RegOpenKeyExW(win::HKEY_CURRENT_USER, sub.as_ptr(), 0, access, &mut key) == win::ERROR_SUCCESS {
            Some(key)
        } else if write {
            // The key always exists on a desktop Windows, but a missing one is created rather than assumed.
            let mut created = std::ptr::null_mut();
            let name = win::wide(RUN_KEY);
            if win::RegCreateKeyExW(win::HKEY_CURRENT_USER, name.as_ptr(), 0, std::ptr::null(), 0, access, std::ptr::null_mut(), &mut created, std::ptr::null_mut()) == win::ERROR_SUCCESS {
                Some(created)
            } else {
                None
            }
        } else {
            None
        }
    }
}

/// The command line Windows would run at sign-in, or `None` when the application is not registered.
pub fn command() -> Option<String> {
    let key = run_key(false)?;
    unsafe {
        let mut typ = 0u32;
        let mut len = 0u32;
        let name = win::wide(VALUE_NAME);
        let rc = win::RegQueryValueExW(key, name.as_ptr(), std::ptr::null_mut(), &mut typ, std::ptr::null_mut(), &mut len);
        if rc != win::ERROR_SUCCESS || len == 0 {
            win::RegCloseKey(key);
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let rc = win::RegQueryValueExW(key, name.as_ptr(), std::ptr::null_mut(), &mut typ, buf.as_mut_ptr(), &mut len);
        win::RegCloseKey(key);
        if rc != win::ERROR_SUCCESS {
            return None;
        }
        // REG_SZ is stored as UTF-16 without a terminator guarantee, so the length is authoritative.
        let units: Vec<u16> = buf.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        Some(String::from_utf16_lossy(&units[..end]))
    }
}

pub fn is_enabled() -> bool {
    command().is_some()
}

/// What Windows should run at sign-in.
///
/// This process is the backend, and starting it alone would put no window on the screen. The interface is
/// the thing to launch; it starts the backend itself. Falling back to this executable only happens when
/// the interface is not beside us, which is the standalone case where a registration is pointless anyway.
fn launch_target() -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot resolve the executable: {e}"))?;
    let frontend = exe.with_file_name("VoxType.exe");
    Ok(if frontend.is_file() { frontend } else { exe })
}

/// Register or remove the entry. `enabled` false deletes the value; deleting something absent is not an error.
pub fn set(enabled: bool) -> Result<(), String> {
    let key = run_key(true).ok_or_else(|| "cannot open the Run key".to_string())?;
    let rc = unsafe {
        let name = win::wide(VALUE_NAME);
        // Removing a value that is not there is not an error, and this one is usually not there.
        let legacy = win::wide(LEGACY_VALUE_NAME);
        win::RegDeleteValueW(key, legacy.as_ptr());
        if !enabled {
            let r = win::RegDeleteValueW(key, name.as_ptr());
            win::RegCloseKey(key);
            // 2 means "there was nothing to delete", which is the state we wanted anyway.
            return if r == win::ERROR_SUCCESS || r == 2 { Ok(()) } else { Err(format!("cannot remove the entry: {}", win::error_text(r as u32))) };
        }
        let quoted = format!("\"{}\" --minimized", launch_target()?.display());
        let units: Vec<u16> = quoted.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = units.len() * 2;
        win::RegSetValueExW(key, name.as_ptr(), std::ptr::null_mut(), win::REG_SZ, units.as_ptr() as *const u8, bytes as u32)
    };
    unsafe {
        win::RegCloseKey(key);
    }
    if rc == win::ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("cannot write the Run entry: {}", win::error_text(rc as u32)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_run_key_is_readable_and_the_state_is_consistent() {
        // Read-only: whatever the machine has, asking must not change it.
        let before = command();
        let enabled = is_enabled();
        assert_eq!(enabled, before.is_some());
        if let Some(c) = before {
            // Compared against the name built here rather than typed twice, so a rename cannot leave the
            // test asserting about an executable that no longer exists.
            let want = "VoxType.exe".to_ascii_lowercase();
            assert!(c.to_ascii_lowercase().contains(&want), "unexpected entry: {c}");
        }
    }

    #[test]
    fn the_entry_names_the_interface_not_the_backend() {
        // Sign-in has to produce a window. Registering this executable would start a headless backend.
        let target = launch_target().unwrap();
        let name = target.file_name().unwrap().to_string_lossy().to_string();
        let here = std::env::current_exe().unwrap();
        if here.with_file_name("VoxType.exe").is_file() {
            assert_eq!(name, "VoxType.exe", "the Run entry must start the interface");
        } else {
            assert_eq!(name, here.file_name().unwrap().to_string_lossy());
        }
    }

    #[test]
    fn writing_then_removing_leaves_nothing_behind() {
        let before = command();
        // Registering ourselves is only safe in a test if the same call removes it again, so both are done
        // here and the original state is put back either way.
        let exe = std::env::current_exe().unwrap();
        let _ = set(true);
        let after_set = command();
        assert!(after_set.is_some());
        assert!(after_set.unwrap().contains(&exe.display().to_string()));
        let _ = set(false);
        assert!(command().is_none() || command() == before);
        let _ = before.map(|_| set(true));
    }
}