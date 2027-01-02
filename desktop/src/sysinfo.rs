//! What the machine actually is right now: its LAN address, the firewall as it is configured, and how much
//! memory and CPU the backend and the server are using.
//!
//! Everything here is read-only. Nothing in this module changes a setting, enables a profile or opens a
//! port - the application reports the firewall it finds and leaves the decision to the user.

use std::io;
use std::net::UdpSocket;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::win;

// ------------------------------------------------------------------ LAN address

/// The IPv4 address other machines on this subnet would use to reach us.
///
/// Found by asking the routing table rather than by scanning adapters: a UDP socket is connected to an
/// external address, which only picks a route - no packet is sent - and the local address the socket ends
/// up with is the one the default route uses. That is exactly the address a LAN client would dial.
pub fn lan_ipv4() -> Option<String> {
    let probe = UdpSocket::bind("0.0.0.0:0").ok()?;
    probe.connect("8.8.8.8:9").ok()?;
    let ip = match probe.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(v) => v,
        std::net::IpAddr::V6(_) => return None,
    };
    // Link-local means no DHCP answer arrived; it is not a LAN address anyone can route to.
    if ip.is_link_local() || ip.is_unspecified() || ip.is_loopback() {
        return None;
    }
    Some(ip.to_string())
}

/// The bind address turned into the URL a LAN client would use, or `None` when the server is local-only.
pub fn lan_base_url(host: &str, port: u16) -> Option<String> {
    if host == "127.0.0.1" || host == "localhost" || host == "::1" {
        return None;
    }
    let ip = if host == "0.0.0.0" || host == "::" { lan_ipv4()? } else { host.to_string() };
    let bracketed = if host == "::" { format!("[{ip}]") } else { ip };
    Some(format!("http://{bracketed}:{port}"))
}

pub fn local_base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

// -------------------------------------------------------------------- firewall

/// One Windows Firewall profile as the registry reports it.
#[derive(Debug, Clone)]
pub struct ProfileState {
    pub name: String,
    pub enabled: bool,
}

const FIREWALL_POLICY: &str = "SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy";

/// Whether each of the three profiles filters traffic. Read straight from the registry, so this is instant
/// and needs no elevation. A disabled profile does not filter at all, whatever rules exist under it.
pub fn firewall_profiles() -> Vec<ProfileState> {
    [
        ("DomainProfile", "Domain"),
        ("StandardProfile", "Private"),
        ("PublicProfile", "Public"),
    ]
    .iter()
    .map(|(key, name)| ProfileState { name: (*name).to_string(), enabled: reg_dword(&format!("{FIREWALL_POLICY}\\{key}"), "EnableFirewall").map(|v| v != 0).unwrap_or(false) })
    .collect()
}

/// Read one DWORD value from HKLM. `None` when the key or value is absent.
fn reg_dword(sub: &str, value: &str) -> Option<u32> {
    unsafe {
        let mut key = win::HANDLE::default();
        let subw = win::wide(sub);
        if win::RegOpenKeyExW(win::HKEY_LOCAL_MACHINE, subw.as_ptr(), 0, win::KEY_READ, &mut key) != win::ERROR_SUCCESS {
            return None;
        }
        let mut data = 0u32;
        let mut len = std::mem::size_of_val(&data) as win::DWORD;
        let mut typ = 0u32;
        let vw = win::wide(value);
        let rc = win::RegQueryValueExW(key, vw.as_ptr(), std::ptr::null_mut(), &mut typ, &mut data as *mut u32 as *mut u8, &mut len);
        win::RegCloseKey(key);
        if rc == win::ERROR_SUCCESS {
            Some(data)
        } else {
            None
        }
    }
}

/// What one firewall rule looks like, as reported by the policy store.
#[derive(Debug, Clone, Default)]
pub struct RuleState {
    pub found: bool,
    pub enabled: bool,
    pub direction: String,
    pub action: String,
    pub profiles: String,
    pub remote: String,
    pub protocol: String,
    pub port: String,
}

impl RuleState {
    /// The rule as the interface shows it. `found` false means the query answered, not that it failed.
    pub fn to_json(&self) -> crate::msg::V {
        crate::msg::V::obj()
            .set("found", self.found)
            .set("enabled", self.enabled)
            .set("direction", self.direction.clone())
            .set("action", self.action.clone())
            .set("profiles", self.profiles.clone())
            .set("protocol", self.protocol.clone())
            .set("port", self.port.clone())
            .set("remote", self.remote.clone())
    }
}

/// Ask Windows about one inbound rule. This is the only part that needs a subprocess, because the rule
/// store is not reachable from a simple registry path; it is cached by the caller and never run on a timer.
///
/// Read-only: `Get-NetFirewallRule` neither needs nor takes elevation, and nothing here writes.
pub fn firewall_rule(display_name: &str) -> RuleState {
    // The rule name is quoted for PowerShell's single-quoted string syntax, which does not interpolate;
    // a name containing a single quote would have to be doubled, and a display name with one is a name
    // nobody typed by accident, so it is escaped rather than rejected.
    let quoted = display_name.replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference='SilentlyContinue';\
         $r=Get-NetFirewallRule -DisplayName '{quoted}' | Select-Object -First 1;\
         if(-not $r){{'MISSING'}}else{{\
           $pf=$r | Get-NetFirewallPortFilter; $af=$r | Get-NetFirewallAddressFilter;\
           @($r.Enabled,$r.Direction,$r.Action,$r.Profile,$pf.Protocol,$pf.LocalPort,$af.LocalAddresses,$af.RemoteAddresses) -join [char]1\
         }}"
    );
    let out = run_hidden("powershell.exe", &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script], Duration::from_secs(8));
    let line = out.lines().rev().find(|l| l.contains('\u{1}') || l.trim() == "MISSING").unwrap_or("").trim();
    if line == "MISSING" {
        return RuleState { found: false, ..Default::default() };
    }
    let f: Vec<&str> = line.split('\u{1}').collect();
    if f.len() < 8 {
        return RuleState { found: false, ..Default::default() };
    }
    RuleState {
        found: true,
        enabled: f[1].trim() == "True",
        direction: f[2].trim().to_string(),
        action: f[3].trim().to_string(),
        profiles: f[4].trim().to_string(),
        protocol: f[5].trim().to_string(),
        port: f[6].trim().to_string(),
        remote: f[7].trim().to_string(),
    }
}

/// The category Windows has assigned to the networks this machine is joined to: one entry per interface.
pub fn network_categories() -> Vec<(String, String)> {
    let script = "$ErrorActionPreference='SilentlyContinue';Get-NetConnectionProfile | ForEach-Object { \"$($_.InterfaceAlias)`t$($_.NetworkCategory)`t$($_.IPv4Connectivity)\" }";
    let out = run_hidden("powershell.exe", &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script], Duration::from_secs(8));
    out.lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            let name = p.next()?.trim().to_string();
            let cat = p.next().unwrap_or("").trim().to_string();
            let conn = p.next().unwrap_or("").trim().to_string();
            if name.is_empty() {
                None
            } else {
                Some((name, format!("{cat} / {conn}")))
            }
        })
        .collect()
}

/// Run a program with no console window and return what it wrote. Empty when it could not be started.
pub fn run_hidden(program: &str, args: &[&str], timeout: Duration) -> String {
    use std::process::Stdio;
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let Ok(mut child) = cmd.spawn() else { return String::new() };

    // A child that never exits must not hold the caller. The wait is polled rather than blocking so the
    // backend's own threads stay responsive; the deadline is generous because PowerShell is slow to start.
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(40));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = io::Read::read_to_string(&mut stdout, &mut out);
    }
    let _ = child.wait();
    out
}

// ----------------------------------------------------------------- memory / cpu

/// Memory a process is using, in bytes. `None` when the process is gone or not ours to inspect.
pub fn process_memory(pid: u32) -> Option<(u64, u64)> {
    unsafe {
        let access = if pid == std::process::id() { 0x0400 | 0x0010 } else { win::PROCESS_QUERY_LIMITED_INFORMATION | 0x0010 };
        let h = win::OpenProcess(access, 0, pid);
        if !win::is_handle_ok(h) {
            return None;
        }
        let mut counters = win::PROCESS_MEMORY_COUNTERS::default();
        counters.cb = std::mem::size_of::<win::PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = win::GetProcessMemoryInfo(h, &mut counters, counters.cb);
        win::CloseHandle(h);
        if ok == 0 {
            return None;
        }
        Some((counters.working_set_size as u64, counters.pagefile_usage as u64))
    }
}

pub fn peak_working_set(pid: u32) -> Option<u64> {
    unsafe {
        let h = win::OpenProcess(win::PROCESS_QUERY_LIMITED_INFORMATION | 0x0010, 0, pid);
        if !win::is_handle_ok(h) {
            return None;
        }
        let mut counters = win::PROCESS_MEMORY_COUNTERS::default();
        counters.cb = std::mem::size_of::<win::PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = win::GetProcessMemoryInfo(h, &mut counters, counters.cb);
        win::CloseHandle(h);
        if ok == 0 {
            None
        } else {
            Some(counters.peak_working_set_size as u64)
        }
    }
}

/// CPU time a process has consumed, in 100 ns units.
fn process_times(pid: u32) -> Option<u64> {
    unsafe {
        let h = win::OpenProcess(win::PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !win::is_handle_ok(h) {
            return None;
        }
        let (c, x, k, u) = (0i64, 0i64, 0i64, 0i64);
        let ok = win::GetProcessTimes(h, &c, &x, &k, &u);
        win::CloseHandle(h);
        if ok == 0 {
            None
        } else {
            Some((k as u64).saturating_add(u as u64))
        }
    }
}

/// Two samples of a process's CPU time, far enough apart to be worth dividing.
pub struct CpuSampler {
    pid: u32,
    last: Option<(Instant, u64)>,
}

impl CpuSampler {
    pub fn new(pid: u32) -> CpuSampler {
        CpuSampler { pid, last: None }
    }

    /// Percentage of one core the process used since the previous call. The first call always returns 0
    /// because there is no earlier sample to divide by, which is reported rather than hidden.
    pub fn sample(&mut self) -> f64 {
        let now = Instant::now();
        let Some(t) = process_times(self.pid) else { return 0.0 };
        let out = match self.last {
            None => 0.0,
            Some((then, prev)) => {
                let dt = now.duration_since(then).as_secs_f64();
                let dcpu = t.saturating_sub(prev) as f64 / 10_000_000.0; // 100 ns units -> seconds
                self.last = Some((now, t));
                if dt <= 0.0 {
                    0.0
                } else {
                    (dcpu / dt * 100.0).max(0.0)
                }
            }
        };
        if self.last.is_none() {
            self.last = Some((now, t));
        }
        out
    }
}

/// The directory the running executable lives in, which is where a portable install keeps its files.
pub fn exe_dir() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// Look for `name` beside the executable, then in each parent directory above it.
///
/// A packaged install keeps everything in one folder and finds it immediately; a development checkout runs
/// from deep inside `target/` and has to walk out. Bounded at eight levels so a missing file costs nothing.
pub fn find_upward(name: &str) -> Option<std::path::PathBuf> {
    let mut dir = exe_dir();
    for _ in 0..8 {
        let candidate = dir.join(name);
        if candidate.exists() {
            return Some(candidate);
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

/// The directory a deployment lives in: where `tinyasr.toml` and the models are, or the executable's own.
pub fn deployment_dir() -> std::path::PathBuf {
    find_upward("tinyasr.toml").and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(exe_dir)
}

/// Resolve a path that may be relative against the executable's directory.
pub fn resolve_under_exe(p: &str) -> Option<std::path::PathBuf> {
    if p.trim().is_empty() {
        return None;
    }
    let path = Path::new(p);
    Some(if path.is_absolute() { path.to_path_buf() } else { exe_dir().join(path) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_urls_follow_the_bind_address() {
        assert_eq!(local_base_url(8178), "http://127.0.0.1:8178");
        assert!(lan_base_url("127.0.0.1", 8178).is_none());
        // With no network the address is unknown, and that must read as unknown rather than as a guess.
        let v = lan_base_url("0.0.0.0", 8178);
        match v {
            Some(u) => assert!(u.starts_with("http://") && u.ends_with(":8178")),
            None => assert!(lan_ipv4().is_none()),
        }
    }

    #[test]
    fn the_three_firewall_profiles_are_always_reported() {
        let p = firewall_profiles();
        assert_eq!(p.len(), 3);
        assert!(p.iter().any(|x| x.name == "Public"));
        // The firewall policy key is the one this module depends on, and reading it proves the root key
        // is right: 0x80000000 is CLASSES_ROOT, which has no SYSTEM key at all, and that is how the
        // wrong constant was caught. `reg_dword` reads DWORDs only - a string value comes back as
        // ERROR_MORE_DATA rather than as a wrong number, which is the behaviour worth keeping.
        let policy = r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\PublicProfile";
        assert!(reg_dword(policy, "EnableFirewall").is_some(), "cannot read the firewall policy: {policy}");
    }

    #[test]
    fn a_missing_rule_reads_as_missing_not_as_unknown() {
        let r = firewall_rule("TinyASR Rule That Does Not Exist 8178");
        assert!(!r.found);
    }
}