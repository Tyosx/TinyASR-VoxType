//! Process memory and CPU, read from Windows.
//!
//! The benchmark report and `/health` need real numbers rather than estimates, and the only trustworthy source is
//! the kernel. Three calls cover it; no crate is needed for them.

use std::time::Duration;

#[derive(Debug, Clone, Copy, Default)]
pub struct Usage {
    pub working_set: usize,
    pub peak_working_set: usize,
    pub page_faults: u64,
    pub cpu_time: Duration,
}

impl Usage {
    pub fn working_set_mib(&self) -> f64 {
        self.working_set as f64 / (1024.0 * 1024.0)
    }

    pub fn peak_working_set_mib(&self) -> f64 {
        self.peak_working_set as f64 / (1024.0 * 1024.0)
    }
}


#[cfg(windows)]
mod imp {
    use super::Usage;
    use std::time::Duration;

    #[repr(C)]
    #[derive(Default)]
    #[allow(non_snake_case)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_paged_pool_peak: usize,
        quota_nonpaged_pool_peak: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut ProcessMemoryCounters, size: u32) -> i32;
        fn GetProcessTimes(process: isize, creation: *mut FileTime, exit: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    }

    fn file_time_to_duration(t: FileTime) -> Duration {
        let v = ((t.high as u64) << 32) | (t.low as u64);
        Duration::from_nanos(v.saturating_mul(100))
    }

    /// Working set, peak working set and total CPU time consumed by this process.
    pub fn sample() -> Option<Usage> {
        unsafe {
            let mut c = ProcessMemoryCounters { cb: std::mem::size_of::<ProcessMemoryCounters>() as u32, ..Default::default() };
            if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) == 0 {
                return None;
            }
            let mut creation = FileTime::default();
            let mut exit = FileTime::default();
            let mut kernel = FileTime::default();
            let mut user = FileTime::default();
            let mut cpu = Duration::ZERO;
            if GetProcessTimes(GetCurrentProcess(), &mut creation, &mut exit, &mut kernel, &mut user) != 0 {
                cpu = file_time_to_duration(kernel).saturating_add(file_time_to_duration(user));
            }
            Some(Usage {
                working_set: c.working_set_size,
                peak_working_set: c.peak_working_set_size,
                page_faults: c.page_fault_count as u64,
                cpu_time: cpu,
            })
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Usage;
    use std::time::Duration;

    /// Best effort on other platforms: RSS from `/proc/self/statm` where it exists.
    pub fn sample() -> Option<Usage> {
        let text = std::fs::read_to_string("/proc/self/statm").ok()?;
        let mut it = text.split_whitespace();
        let _size: u64 = it.next()?.parse().ok()?;
        let resident: u64 = it.next()?.parse().ok()?;
        Some(Usage {
            working_set: resident * 4096,
            peak_working_set: 0,
            page_faults: 0,
            cpu_time: Duration::ZERO,
        })
    }
}

pub use imp::sample;

/// A running average of process CPU time over wall time, for "CPU utilization" in the report.
#[derive(Default)]
pub struct CpuMeter {
    last_cpu: Option<std::time::Duration>,
    last_wall: Option<std::time::Instant>,
    busy: std::time::Duration,
    wall: std::time::Duration,
}

impl CpuMeter {
    /// Fold in a new sample; returns the utilization since the previous call (cores, 1.0 = one core busy).
    pub fn tick(&mut self) -> Option<f64> {
        let u = sample()?;
        let now = std::time::Instant::now();
        let mut cores = None;
        if let (Some(c), Some(w)) = (self.last_cpu, self.last_wall) {
            let dcpu = u.cpu_time.saturating_sub(c);
            let dwall = now.duration_since(w);
            if dwall.as_secs_f64() > 0.0 {
                cores = Some(dcpu.as_secs_f64() / dwall.as_secs_f64());
                self.busy = self.busy.saturating_add(dcpu);
                self.wall = self.wall.saturating_add(dwall);
            }
        }
        self.last_cpu = Some(u.cpu_time);
        self.last_wall = Some(now);
        cores
    }

    /// Mean utilization over everything measured so far.
    pub fn mean(&self) -> f64 {
        if self.wall.as_secs_f64() > 0.0 {
            self.busy.as_secs_f64() / self.wall.as_secs_f64()
        } else {
            0.0
        }
    }
}