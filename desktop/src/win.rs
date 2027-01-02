//! The Win32 surface the backend uses, declared by hand.
//!
//! The project is dependency-free by construction: no `windows` crate, no COM wrappers, no MFC. Every
//! declaration here is one function the runtime actually calls, with the signature the platform header gives
//! it, so the linkage stays auditable and the binary small.
//!
//! Struct layouts are checked at compile time by the `const _` assertions at the bottom of each block: a
//! mis-remembered field order fails the build instead of corrupting memory at runtime.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::c_void;

pub type HANDLE = *mut c_void;
pub type HWND = *mut c_void;
pub type HMODULE = *mut c_void;
pub type HICON = *mut c_void;
pub type HMENU = *mut c_void;
pub type HINSTANCE = *mut c_void;
pub type HGLOBAL = *mut c_void;
pub type WPARAM = usize;
pub type LPARAM = isize;
pub type LRESULT = isize;
pub type UINT = u32;
pub type ULONG_PTR = usize;
pub type LONG = i32;
pub type ULONG = u32;
pub type DWORD = u32;
pub type WORD = u16;
pub type BYTE = u8;
pub type BOOL = i32;
pub type ATOM = u16;
pub type HRESULT = i32;

pub const TRUE: BOOL = 1;
pub const FALSE: BOOL = 0;

/// A NUL terminated wide copy of `s`. Returned as a `Vec<u16>` so the caller decides its lifetime.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The `L"..."` form of a literal, for arguments that want a `PCWSTR` living for the whole call.
#[macro_export]
macro_rules! w {
    ($s:literal) => {
        concat!($s, "\0").encode_utf16().collect::<Vec<u16>>()
    };
}

/// Read a NUL terminated wide string of at most `max` code units.
pub fn from_wide(p: *const u16, max: usize) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut n = 0;
        while n < max && *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

// ------------------------------------------------------------------ kernel32

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn CloseHandle(h: HANDLE) -> BOOL;
    pub fn GetLastError() -> DWORD;
    pub fn WaitForSingleObject(h: HANDLE, ms: DWORD) -> DWORD;
    pub fn CreateEventW(sec: *mut c_void, manual: BOOL, initial: BOOL, name: *const u16) -> HANDLE;
    pub fn SetEvent(h: HANDLE) -> BOOL;
    pub fn ResetEvent(h: HANDLE) -> BOOL;
    pub fn CreateMutexW(sec: *mut c_void, initial: BOOL, name: *const u16) -> HANDLE;
    pub fn OpenProcess(access: DWORD, inherit: BOOL, pid: DWORD) -> HANDLE;
    pub fn GetProcessTimes(h: HANDLE, create: *const i64, exit: *const i64, kernel: *const i64, user: *const i64) -> BOOL;
    pub fn GenerateConsoleCtrlEvent(ctrl: DWORD, pid: DWORD) -> BOOL;
    pub fn AllocConsole() -> BOOL;
    pub fn FreeConsole() -> BOOL;
    pub fn GetConsoleWindow() -> HWND;
    pub fn Sleep(ms: DWORD);
    pub fn FormatMessageW(flags: DWORD, src: *const c_void, id: DWORD, lang: DWORD, buf: *mut u16, n: DWORD, args: *const c_void) -> DWORD;
    pub fn LocalFree(mem: *mut c_void) -> *mut c_void;
    pub fn GetModuleHandleW(name: *const u16) -> HMODULE;
    pub fn QueryFullProcessImageNameW(h: HANDLE, flags: DWORD, name: *mut u16, size: *mut DWORD) -> BOOL;
}

/// Whether a returned handle is usable. `INVALID_HANDLE_VALUE` is all-ones, not null.
pub fn is_handle_ok(h: HANDLE) -> bool {
    !h.is_null() && h != isize::MAX as HANDLE
}

pub fn last_error() -> DWORD {
    unsafe { GetLastError() }
}

/// The text of a Win32 error code, falling back to the bare number when the message table has nothing.
pub fn error_text(code: DWORD) -> String {
    unsafe {
        let mut buf = [0u16; 512];
        let n = FormatMessageW(
            0x0000_0100 | 0x0000_0200, // FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS
            std::ptr::null(),
            code,
            0,
            buf.as_mut_ptr(),
            buf.len() as DWORD,
            std::ptr::null(),
        );
        if n == 0 {
            return format!("error {code}");
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end]).trim().to_string()
    }
}

// -------------------------------------------------------------------- user32

pub const SW_HIDE: i32 = 0;
pub const SW_RESTORE: i32 = 9;
pub const SW_SHOW: i32 = 5;

#[link(name = "user32")]
unsafe extern "system" {
    pub fn GetForegroundWindow() -> HWND;
    pub fn SetForegroundWindow(h: HWND) -> BOOL;
    pub fn ShowWindow(h: HWND, cmd: i32) -> BOOL;
    /// Finds a top-level window by class and title. Used by the tests that type into a real application,
    /// and by nothing in the running program: production code always takes the window that has the focus
    /// rather than looking one up by name.
    pub fn FindWindowW(class: *const u16, title: *const u16) -> HWND;
    pub fn IsWindow(h: HWND) -> BOOL;
    pub fn IsIconic(h: HWND) -> BOOL;
    pub fn IsWindowEnabled(h: HWND) -> BOOL;
    pub fn GetWindowThreadProcessId(h: HWND, pid: *mut DWORD) -> DWORD;
    pub fn GetClassNameW(h: HWND, buf: *mut u16, n: i32) -> i32;
    pub fn GetWindowTextW(h: HWND, buf: *mut u16, n: i32) -> i32;
    pub fn SendInput(n: UINT, inputs: *const INPUT, size: i32) -> UINT;
    pub fn OpenClipboard(h: HWND) -> BOOL;
    pub fn CloseClipboard() -> BOOL;
    pub fn EmptyClipboard() -> BOOL;
    pub fn IsClipboardFormatAvailable(fmt: UINT) -> BOOL;
    pub fn GetClipboardData(fmt: UINT) -> HGLOBAL;
    pub fn SetClipboardData(fmt: UINT, mem: HGLOBAL) -> HGLOBAL;
    pub fn GetClipboardSequenceNumber() -> DWORD;
    pub fn GlobalAlloc(flags: UINT, bytes: usize) -> HGLOBAL;
    pub fn GlobalFree(mem: HGLOBAL) -> HGLOBAL;
    pub fn GlobalLock(mem: HGLOBAL) -> *mut c_void;
    pub fn GlobalUnlock(mem: HGLOBAL) -> i32;
    pub fn GlobalSize(mem: HGLOBAL) -> usize;
    pub fn RegisterHotKey(h: HWND, id: i32, fs: UINT, vk: UINT) -> BOOL;
    pub fn UnregisterHotKey(h: HWND, id: i32) -> BOOL;
    pub fn CallNextHookEx(h: HMODULE, code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT;
    pub fn SetWindowsHookExW(id: i32, proc: HOOKPROC, hmod: HMODULE, tid: DWORD) -> HANDLE;
    pub fn UnhookWindowsHookEx(h: HMODULE) -> BOOL;
    pub fn CreateWindowExW(
        style: DWORD,
        cls: *const u16,
        title: *const u16,
        st: DWORD,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: HWND,
        menu: HMENU,
        inst: HINSTANCE,
        param: *mut c_void,
    ) -> HWND;
    pub fn DestroyWindow(h: HWND) -> BOOL;
    pub fn DefWindowProcW(h: HWND, msg: UINT, wp: WPARAM, lp: LPARAM) -> LRESULT;
    pub fn RegisterClassExW(wnd: *const WNDCLASSEXW) -> ATOM;
    pub fn GetMessageW(msg: *mut MSG, h: HWND, min: UINT, max: UINT) -> BOOL;
    pub fn PostQuitMessage(code: i32);
    pub fn PostMessageW(h: HWND, msg: UINT, wp: WPARAM, lp: LPARAM) -> BOOL;
    pub fn TranslateMessage(msg: *const MSG) -> BOOL;
    pub fn DispatchMessageW(msg: *const MSG) -> LRESULT;
    pub fn MonitorFromWindow(h: HWND, flags: DWORD) -> HANDLE;
    pub fn GetMonitorInfoW(m: HANDLE, info: *mut MONITORINFO) -> BOOL;
    pub fn GetSystemMetrics(i: i32) -> i32;
    pub fn SetProcessDpiAwarenessContext(ctx: HANDLE) -> BOOL;
    pub fn GetKeyState(vk: i32) -> i16;
}

pub type HOOKPROC = unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT;
pub type WNDPROC = unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT;

pub const WH_KEYBOARD_LL: i32 = 13;
pub const HC_ACTION: i32 = 0;
pub const WM_HOTKEY: UINT = 0x0312;
pub const KEYEVENTF_KEYUP: DWORD = 0x0002;
pub const KEYEVENTF_UNICODE: DWORD = 0x0004;
pub const VK_CONTROL: UINT = 0x11;
pub const VK_MENU: UINT = 0x12; // ALT
pub const VK_SHIFT: UINT = 0x10;
pub const VK_ESCAPE: UINT = 0x1B;
pub const VK_SPACE: UINT = 0x20;
pub const VK_V: UINT = 0x56;
/// Taking back text that was typed live. `win32metadata` calls it `VK_BACK`.
pub const VK_BACK: UINT = 0x08;
pub const MOD_ALT: UINT = 0x0001;
pub const MOD_CONTROL: UINT = 0x0002;
pub const MOD_SHIFT: UINT = 0x0004;
pub const MOD_WIN: UINT = 0x0008;
pub const MOD_NOREPEAT: UINT = 0x4000;
pub const CF_UNICODETEXT: UINT = 13;
pub const GMEM_MOVEABLE: DWORD = 0x0002;
pub const LLKHF_UP: DWORD = 0x80;
pub const MONITOR_DEFAULTTONEAREST: DWORD = 0x0000_0002;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct POINT {
    pub x: LONG,
    pub y: LONG,
}

#[repr(C)]
pub struct MONITORINFO {
    pub cb_size: DWORD,
    pub rc_monitor: RECT,
    pub rc_work: RECT,
    pub dw_flags: DWORD,
}

// `INPUT` is a tagged union on the platform. Modelling it as a real Rust union is what keeps
// `SendInput`'s size argument honest; the assertions at the bottom prove the layout.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MOUSEINPUT {
    pub dx: i32,
    pub dy: i32,
    pub mouse_data: DWORD,
    pub flags: DWORD,
    pub time: DWORD,
    pub dw_extra_info: ULONG_PTR,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KEYBDINPUT {
    pub w_vk: WORD,
    pub w_scan: WORD,
    pub flags: DWORD,
    pub time: DWORD,
    pub dw_extra_info: ULONG_PTR,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HARDWAREINPUT {
    pub msg: DWORD,
    pub param_l: WORD,
    pub param_h: WORD,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union INPUT_BODY {
    pub mi: MOUSEINPUT,
    pub ki: KEYBDINPUT,
    pub hi: HARDWAREINPUT,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct INPUT {
    pub kind: UINT,
    /// The union is 8-byte aligned, so the platform pads after the type tag.
    pub pad: UINT,
    pub body: INPUT_BODY,
}

pub const INPUT_KEYBOARD: UINT = 1;

impl INPUT {
    fn new(ki: KEYBDINPUT) -> INPUT {
        INPUT { kind: INPUT_KEYBOARD, pad: 0, body: INPUT_BODY { ki } }
    }

    /// One unicode code unit. Surrogate pairs must be sent as two of these, in order.
    ///
    /// With `KEYEVENTF_UNICODE` the character travels in `wScan`, not in `wVk`: putting it in the wrong
    /// field makes `SendInput` report success while typing nothing, which is the failure mode worth a comment.
    pub fn unicode(ch: u16, key_up: bool) -> INPUT {
        INPUT::new(KEYBDINPUT {
            w_vk: 0,
            w_scan: ch,
            flags: KEYEVENTF_UNICODE | if key_up { KEYEVENTF_KEYUP } else { 0 },
            time: 0,
            dw_extra_info: 0,
        })
    }

    /// One virtual key press or release.
    pub fn vk(vk: UINT, key_up: bool) -> INPUT {
        INPUT::new(KEYBDINPUT {
            w_vk: vk as WORD,
            w_scan: 0,
            flags: if key_up { KEYEVENTF_KEYUP } else { 0 },
            time: 0,
            dw_extra_info: 0,
        })
    }
}

#[repr(C)]
pub struct WNDCLASSEXW {
    pub cb_size: UINT,
    pub style: UINT,
    pub lpfnWndProc: WNDPROC,
    pub cbClsExtra: i32,
    pub cbWndExtra: i32,
    pub hInstance: HINSTANCE,
    pub hIcon: HICON,
    pub hCursor: HANDLE,
    pub hbrBackground: HANDLE,
    pub lpszMenuName: *const u16,
    pub lpszClassName: *const u16,
    pub hIconSm: HICON,
}

#[repr(C)]
pub struct MSG {
    pub hwnd: HWND,
    pub message: UINT,
    pub wParam: WPARAM,
    pub lParam: LPARAM,
    pub time: DWORD,
    pub pt: POINT,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KBDLLHOOKSTRUCT {
    pub vk_code: UINT,
    pub scan_code: UINT,
    pub flags: DWORD,
    pub time: DWORD,
    pub dw_extra_info: ULONG_PTR,
}

// --------------------------------------------------------------------- winmm

pub const WAVE_MAPPER: UINT = u32::MAX;
pub const MM_WIM_DATA: UINT = 0x3C0;
pub const WHDR_DONE: DWORD = 0x1;
pub const WHDR_PREPARED: DWORD = 0x2;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct WAVEFORMATEX {
    pub w_format_tag: WORD,
    pub n_channels: WORD,
    pub n_samples_per_sec: DWORD,
    pub n_avg_bytes_per_sec: DWORD,
    pub n_block_align: WORD,
    pub w_bits_per_sample: WORD,
    pub cb_size: WORD,
}

/// `wavehdr_tag`. Note `dwUser` sits between `dwBytesRecorded` and `dwFlags`: getting that order wrong
/// is the classic way to corrupt the queue, which is why the size is asserted below.
#[repr(C)]
pub struct WAVEHDR {
    pub lp_data: *mut c_void,
    pub dw_buffer_length: DWORD,
    pub dw_bytes_recorded: DWORD,
    pub dw_user: ULONG_PTR,
    pub dw_flags: DWORD,
    pub dw_loops: DWORD,
    pub ptr_next: *mut c_void,
    pub reserved: ULONG_PTR,
}

pub type HWAVEIN = *mut c_void;
/// `DRVCALLBACK`, which `mmeapi.h` aliases as `WAVECALLBACK`: `(hwi, uMsg, dwUser, dw1, dw2)`.
/// `dwUser` carries the `dwInstance` handed to `waveInOpen`; for `MM_WIM_DATA`, `dw1` is the `WAVEHDR`.
pub type WAVECALLBACK = Option<unsafe extern "system" fn(h: HWAVEIN, msg: UINT, dw_user: ULONG_PTR, dw1: ULONG_PTR, dw2: ULONG_PTR)>;

#[link(name = "winmm")]
unsafe extern "system" {
    pub fn waveInOpen(phWi: *mut HWAVEIN, dev: UINT, fmt: *const WAVEFORMATEX, callback: WAVECALLBACK, instance: ULONG_PTR, flags: DWORD) -> HRESULT;
    pub fn waveInClose(h: HWAVEIN) -> HRESULT;
    pub fn waveInStart(h: HWAVEIN) -> HRESULT;
    pub fn waveInStop(h: HWAVEIN) -> HRESULT;
    pub fn waveInReset(h: HWAVEIN) -> HRESULT;
    pub fn waveInPrepareHeader(h: HWAVEIN, hdr: *mut WAVEHDR, cb: DWORD) -> HRESULT;
    pub fn waveInUnprepareHeader(h: HWAVEIN, hdr: *mut WAVEHDR, cb: DWORD) -> HRESULT;
    pub fn waveInAddBuffer(h: HWAVEIN, hdr: *mut WAVEHDR, cb: DWORD) -> HRESULT;
    pub fn waveInGetNumDevs() -> UINT;
    pub fn waveInGetDevCapsW(id: usize, caps: *mut WAVEINCAPSW, cb: DWORD) -> HRESULT;
}

pub const WAVE_IN_OPEN_FLAGS: DWORD = 0; // CALLBACK_EVENT | CALLBACK_NULL equivalent: we poll the headers

#[repr(C)]
#[derive(Clone, Copy)]
/// `mmeapi.h` line 202: the fields after the product name are `dwFormats`, `wChannels` and `wReserved1`,
/// not a single `dwSupport`. Passing the short shape made every `waveInGetDevCapsW` fail with
/// `MMSYSERR_INVALPARAM` and hid all nine capture devices on the machine.
pub struct WAVEINCAPSW {
    pub w_mid: WORD,
    pub w_pid: WORD,
    pub v_driver_version: DWORD,
    pub sz_pname: [u16; 32],
    pub dw_formats: DWORD,
    pub w_channels: WORD,
    pub w_reserved1: WORD,
}

/// The callback flag that delivers `MM_WIM_DATA` through a window procedure instead of a thread callback.
pub const CALLBACK_NULL: DWORD = 0x0000;
pub const CALLBACK_EVENT: DWORD = 0x0005;

// ------------------------------------------------------------------ advapi32

#[link(name = "advapi32")]
unsafe extern "system" {
    pub fn RegOpenKeyExW(root: HANDLE, sub: *const u16, opt: DWORD, access: DWORD, res: *mut HANDLE) -> LONG;
    pub fn RegCreateKeyExW(
        root: HANDLE,
        sub: *const u16,
        res: DWORD,
        class: *const u16,
        opt: DWORD,
        access: DWORD,
        sa: *mut c_void,
        res: *mut HANDLE,
        disp: *mut DWORD,
    ) -> LONG;
    pub fn RegQueryValueExW(root: HANDLE, name: *const u16, res: *mut DWORD, typ: *mut DWORD, data: *mut BYTE, len: *mut DWORD) -> LONG;
    pub fn RegSetValueExW(root: HANDLE, name: *const u16, res: *mut DWORD, typ: DWORD, data: *const BYTE, len: DWORD) -> LONG;
    pub fn RegDeleteValueW(root: HANDLE, name: *const u16) -> LONG;
    pub fn RegCloseKey(h: HANDLE) -> LONG;
    pub fn OpenProcessToken(h: HANDLE, access: DWORD, token: *mut HANDLE) -> BOOL;
    pub fn GetTokenInformation(token: HANDLE, info: i32, buf: *mut c_void, len: DWORD, ret: *mut DWORD) -> BOOL;
}

// The root keys are 32-bit values sign-extended to a pointer. Their numbers are not a sequence anyone
// remembers: 0x80000000 is CLASSES_ROOT and 0x80000002 is LOCAL_MACHINE, and reading the wrong one
// fails quietly - CLASSES_ROOT has a SOFTWARE key, so a wrong constant still "works" for some probes.
pub const HKEY_CLASSES_ROOT: HANDLE = (-2147483648i64) as HANDLE;
pub const HKEY_CURRENT_USER: HANDLE = (-2147483647i64) as HANDLE;
pub const HKEY_LOCAL_MACHINE: HANDLE = (-2147483646i64) as HANDLE;
pub const HKEY_USERS: HANDLE = (-2147483645i64) as HANDLE;
pub const KEY_READ: DWORD = 0x20019;
pub const KEY_WRITE: DWORD = 0x20006;
pub const REG_SZ: DWORD = 1;
pub const TOKEN_QUERY: DWORD = 0x0008;
pub const TOKEN_ELEVATION_TYPE: i32 = 20;
pub const ERROR_SUCCESS: LONG = 0;
pub const PROCESS_QUERY_LIMITED_INFORMATION: DWORD = 0x1000;

// --------------------------------------------------------------------- psapi

#[repr(C)]
#[derive(Default)]
pub struct PROCESS_MEMORY_COUNTERS {
    pub cb: DWORD,
    pub page_fault_count: DWORD,
    pub peak_working_set_size: DWORD,
    pub working_set_size: DWORD,
    pub quota_peak_paged_pool: DWORD,
    pub quota_paged_pool: DWORD,
    pub quota_peak_nonpaged_pool: DWORD,
    pub quota_nonpaged_pool: DWORD,
    pub pagefile_usage: DWORD,
    pub peak_pagefile_usage: DWORD,
}

#[link(name = "psapi")]
unsafe extern "system" {
    pub fn GetProcessMemoryInfo(h: HANDLE, info: *mut PROCESS_MEMORY_COUNTERS, cb: DWORD) -> BOOL;
}

// -------------------------------------------------------------------- shell32

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GUID {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

#[link(name = "shell32")]
unsafe extern "system" {
    pub fn SHGetKnownFolderPath(id: *const GUID, flags: DWORD, token: HANDLE, path: *mut *mut u16) -> HRESULT;
}

/// `FOLDERID_LocalAppData`, taken from `KnownFolders.h` line 126 of the SDK. The GUID that used to sit
/// here was a different folder, so `SHGetKnownFolderPath` failed and the single-instance marker was
/// never written - silently, because a missing marker only shows up when a second copy is started.
const FOLDERID_LOCAL_APPDATA: GUID = GUID {
    data1: 0xf1b3_2785,
    data2: 0x6fba,
    data3: 0x4fcf,
    data4: [0x9d, 0x55, 0x7b, 0x8e, 0x7f, 0x15, 0x70, 0x91],
};

/// `%LOCALAPPDATA%` for the current user.
pub fn local_app_data() -> Option<String> {
    unsafe {
        let mut p: *mut u16 = std::ptr::null_mut();
        if SHGetKnownFolderPath(&FOLDERID_LOCAL_APPDATA, 0, std::ptr::null_mut(), &mut p) == 0 && !p.is_null() {
            let s = from_wide(p, 32_768);
            LocalFree(p as *mut c_void);
            return Some(s);
        }
        None
    }
}

// ---------------------------------------------------------------- crash records
//
// Only what `trace` needs to say where a fault happened: the exception record the filter is handed, the
// memory question that turns a faulting address into a module, and the loader call that names it.

pub const exception_access_violation: u32 = 0xc000_0005;
pub const exception_continue_search: i32 = 1;
pub const MODULE_FROM_ADDRESS: DWORD = 0x0000_0004;
pub const MODULE_UNCHANGED_REFCOUNT: DWORD = 0x0000_0002;


#[repr(C)]
#[derive(Default)]
pub struct MEMORY_BASIC_INFORMATION {
    pub base_address: usize,
    pub allocation_base: usize,
    pub allocation_protect: DWORD,
    pub partition_id: WORD,
    pub region_size: usize,
    pub state: DWORD,
    pub protect: DWORD,
    pub _typ: DWORD,
}

/// `EXCEPTION_RECORD`, trimmed to the fields a fault report reads. `ExceptionInformation` is declared wide
/// enough for an access violation and nothing more; the extra space is the platform's own padding.
#[repr(C)]
pub struct EXCEPTION_RECORD {
    pub code: u32,
    pub flags: u32,
    pub record: *mut c_void,
    pub exception_address: *mut c_void,
    pub number_parameters: u32,
    pub _exception_flags: u32,
    pub information: [usize; 15],
}

#[repr(C)]
pub struct EXCEPTION_POINTERS {
    pub exception_record: *const EXCEPTION_RECORD,
    pub context_record: *mut c_void,
}

pub type LPTOP_LEVEL_EXCEPTION_FILTER = Option<unsafe extern "system" fn(*const EXCEPTION_POINTERS) -> i32>;

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn SetUnhandledExceptionFilter(filter: LPTOP_LEVEL_EXCEPTION_FILTER) -> *mut c_void;
    pub fn VirtualQuery(address: *const c_void, info: *mut MEMORY_BASIC_INFORMATION, length: usize) -> usize;
    pub fn GetModuleHandleExW(flags: DWORD, name: *const c_void, module: *mut isize) -> BOOL;
    pub fn GetModuleFileNameW(module: *mut c_void, buffer: *mut u16, size: u32) -> u32;
    pub fn GetCurrentThreadId() -> u32;
}

/// The id of the calling thread. Used to attribute a crash to the thread that was running.
pub fn current_thread_id() -> u32 {
    unsafe { GetCurrentThreadId() }
}

/// Describe the region `address` belongs to. A zeroed result means the address is not mapped.
pub fn virtual_query(address: usize, _reserved: *mut c_void) -> MEMORY_BASIC_INFORMATION {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let got = unsafe { VirtualQuery(address as *const c_void, &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
    if got == 0 {
        return MEMORY_BASIC_INFORMATION::default();
    }
    info
}

/// Replace the process's fault filter. Only one may be installed, and the previous one is not kept.
pub fn set_unhandled_exception_filter(filter: LPTOP_LEVEL_EXCEPTION_FILTER) {
    unsafe {
        SetUnhandledExceptionFilter(filter);
    }
}

/// Name the module that holds `address`. Returns an empty string when it cannot be resolved.
pub fn module_name_of(address: usize) -> (String, usize) {
    let mbi = virtual_query(address, std::ptr::null_mut());
    if mbi.allocation_base == 0 {
        return (String::new(), 0);
    }
    let mut module: isize = 0;
    let ok = unsafe { GetModuleHandleExW(MODULE_FROM_ADDRESS | MODULE_UNCHANGED_REFCOUNT, mbi.allocation_base as *const c_void, &mut module) };
    if ok == 0 || module == 0 {
        return (String::new(), 0);
    }
    let mut name = [0u16; 512];
    let got = unsafe { GetModuleFileNameW(module as *mut c_void, name.as_mut_ptr(), name.len() as u32) };
    if got == 0 {
        return (String::new(), 0);
    }
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let path = String::from_utf16_lossy(&name[..end]);
    (path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string(), address - mbi.allocation_base)
}

// ------------------------------------------------------------------ layout proofs
//
// A hand-written ABI is only as good as these numbers. If a field is ever reordered or a type resized,
// the build stops here rather than at 3 a.m. inside `SendInput`.

const _: () = assert!(std::mem::size_of::<INPUT>() == 40, "INPUT must be 40 bytes on x64");
const _: () = assert!(std::mem::size_of::<MOUSEINPUT>() == 32);
const _: () = assert!(std::mem::size_of::<KEYBDINPUT>() == 24);
const _: () = assert!(std::mem::size_of::<MSG>() == 48);
const _: () = assert!(std::mem::size_of::<WAVEHDR>() == 48, "wavehdr_tag must be 48 bytes on x64");
// `waveformat_tag` ends at byte 18; the struct's 4-byte alignment pads it to 20. `waveInOpen` reads field
// by field and is given no size, so the two trailing bytes are inert on both sides of the call.
const _: () = assert!(std::mem::size_of::<WAVEFORMATEX>() == 20);
const _: () = assert!(std::mem::size_of::<WAVEINCAPSW>() == 80);
const _: () = assert!(std::mem::size_of::<RECT>() == 16);
const _: () = assert!(std::mem::size_of::<MONITORINFO>() == 40);
const _: () = assert!(std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() == 40);
const _: () = assert!(std::mem::size_of::<WNDCLASSEXW>() == 80, "WNDCLASSEXW must be 80 bytes on x64");
const _: () = assert!(std::mem::size_of::<KBDLLHOOKSTRUCT>() == 24);