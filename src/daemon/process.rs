use super::*;
/// Maximum daemon log file size (10 MiB) before rotating to `capyd.log.1`.
pub const MAX_DAEMON_LOG_BYTES: u64 = 10 * 1024 * 1024;

/// Rotate `log_path` to `<log_path>.1` when its size reaches `max_bytes` so 24/7 logs stay bounded.
pub fn rotate_log_if_oversized(log_path: &Path, max_bytes: u64) -> bool {
    let Ok(meta) = fs::metadata(log_path) else {
        return false;
    };
    if meta.len() < max_bytes {
        return false;
    }
    let mut backup = log_path.as_os_str().to_os_string();
    backup.push(".1");
    fs::rename(log_path, PathBuf::from(backup)).is_ok()
}

fn open_regular(path: &Path) -> Option<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}

fn read_pid(file: &fs::File) -> Option<i32> {
    use std::io::Read;
    let mut raw = String::new();
    file.take(32).read_to_string(&mut raw).ok()?;
    raw.trim().parse::<i32>().ok().filter(|pid| *pid > 0)
}

/// Only daemons holding the PID lock support the control FIFO.
pub fn read_running_pid(pid_file: &Path) -> Option<i32> {
    let file = open_regular(pid_file)?;
    if !matches!(file.try_lock_shared(), Err(fs::TryLockError::WouldBlock)) {
        return None;
    }
    read_pid(&file)
}

/// For display and duplicate-start checks only. Older releases held the
/// capture lock but did not lock capyd.pid or provide a control FIFO.
pub fn active_daemon_pid(pid_file: &Path) -> Option<i32> {
    read_running_pid(pid_file).or_else(|| {
        #[cfg(target_os = "macos")]
        {
            let writer = open_regular(&pid_file.with_file_name("capture.lock"))?;
            if !matches!(writer.try_lock_shared(), Err(fs::TryLockError::WouldBlock)) {
                return None;
            }
            let pid = read_pid(&open_regular(pid_file)?)?;
            let mut name = [0u8; 64];
            // SAFETY: proc_name writes at most the supplied buffer length.
            let len = unsafe { libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) };
            (len > 0 && matches!(name.split(|b| *b == 0).next()?, b"capyd" | b"capy"))
                .then_some(pid)
        }
        #[cfg(not(target_os = "macos"))]
        None
    })
}

/// Detailed runtime resource usage snapshot for a running daemon process.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessResourceUsage {
    pub pid: i32,
    pub rss_bytes: u64,
    pub phys_footprint_bytes: Option<u64>,
    pub virtual_bytes: u64,
    pub threads: i32,
    pub uptime_secs: Option<f64>,
    pub cpu_time_secs: f64,
    pub cpu_user_secs: f64,
    pub cpu_system_secs: f64,
    pub cpu_percent_avg: Option<f64>,
    pub cpu_percent_current: Option<f64>,
    pub disk_read_bytes: Option<u64>,
    pub disk_write_bytes: Option<u64>,
    pub idle_wakeups: Option<u64>,
}

/// Query exact resident memory (RSS in bytes) of a running macOS process via `proc_pidinfo`.
pub fn process_rss_bytes(pid: i32) -> Option<u64> {
    process_resource_usage(pid).map(|u| u.rss_bytes)
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct MachTimebaseInfo {
    numer: u32,
    denom: u32,
}

#[cfg(target_os = "macos")]
extern "C" {
    fn mach_timebase_info(info: *mut MachTimebaseInfo) -> libc::c_int;
    fn mach_absolute_time() -> u64;
}

/// Query major runtime resource consumption (CPU, memory footprint/RSS, threads, disk I/O, wakeups)
/// for a running macOS process via `proc_pidinfo` and `proc_pid_rusage`.
pub fn process_resource_usage(pid: i32) -> Option<ProcessResourceUsage> {
    #[cfg(target_os = "macos")]
    {
        let (task_info, rusage_opt, timebase) = unsafe {
            let mut info: libc::proc_taskinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
            let ret = libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTASKINFO,
                0,
                &mut info as *mut _ as *mut libc::c_void,
                size,
            );
            if ret != size {
                return None;
            }

            let mut rusage: libc::rusage_info_v4 = std::mem::zeroed();
            let rusage_ret = libc::proc_pid_rusage(
                pid,
                libc::RUSAGE_INFO_V4,
                &mut rusage as *mut _ as *mut libc::rusage_info_t,
            );
            let rusage_opt = if rusage_ret == 0 { Some(rusage) } else { None };

            let mut tb = MachTimebaseInfo { numer: 1, denom: 1 };
            mach_timebase_info(&mut tb);
            let numer = if tb.numer == 0 { 1 } else { tb.numer };
            let denom = if tb.denom == 0 { 1 } else { tb.denom };
            (info, rusage_opt, (numer as u128, denom as u128))
        };

        let ticks_to_secs = |ticks: u64| -> f64 {
            let nanos = (ticks as u128).saturating_mul(timebase.0) / timebase.1;
            nanos as f64 / 1_000_000_000.0
        };

        let (cpu_user_secs, cpu_system_secs) = if let Some(ref ru) = rusage_opt {
            (
                ticks_to_secs(ru.ri_user_time),
                ticks_to_secs(ru.ri_system_time),
            )
        } else {
            (
                ticks_to_secs(task_info.pti_total_user),
                ticks_to_secs(task_info.pti_total_system),
            )
        };
        let cpu_time_secs = cpu_user_secs + cpu_system_secs;

        let uptime_secs = rusage_opt.as_ref().and_then(|ru| {
            if ru.ri_proc_start_abstime == 0 {
                return None;
            }
            let now_ticks = unsafe { mach_absolute_time() };
            let elapsed_ticks = now_ticks.saturating_sub(ru.ri_proc_start_abstime);
            Some(ticks_to_secs(elapsed_ticks))
        });

        let cpu_percent_avg = uptime_secs.and_then(|up| {
            if up > 0.05 {
                Some(((cpu_time_secs / up) * 100.0 * 100.0).round() / 100.0)
            } else {
                None
            }
        });

        let cpu_percent_current = query_ps_cpu_percent(pid);

        Some(ProcessResourceUsage {
            pid,
            rss_bytes: task_info.pti_resident_size,
            phys_footprint_bytes: rusage_opt.as_ref().map(|ru| ru.ri_phys_footprint),
            virtual_bytes: task_info.pti_virtual_size,
            threads: task_info.pti_threadnum,
            uptime_secs,
            cpu_time_secs,
            cpu_user_secs,
            cpu_system_secs,
            cpu_percent_avg,
            cpu_percent_current,
            disk_read_bytes: rusage_opt.as_ref().map(|ru| ru.ri_diskio_bytesread),
            disk_write_bytes: rusage_opt.as_ref().map(|ru| ru.ri_diskio_byteswritten),
            idle_wakeups: rusage_opt.as_ref().map(|ru| ru.ri_pkg_idle_wkups),
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        None
    }
}

#[cfg(target_os = "macos")]
fn query_ps_cpu_percent(pid: i32) -> Option<f64> {
    let output = Command::new("/bin/ps")
        .args(["-p", &pid.to_string(), "-o", "%cpu="])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim().parse::<f64>().ok()
}
