//! Small, replace-only menu snapshot. Never publish window text, paths or error details.
use super::TickOutcome;
use crate::bridge::PermissionStatus;
use anyhow::Result;
use chrono::Local;
use serde::Serialize;
use std::fs::{self, File};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "permissions", rename_all = "snake_case")]
pub(super) enum State {
    Starting,
    Recording,
    Idle,
    Locked,
    OutsideSchedule,
    Privacy,
    WaitingForWindow,
    WaitingForText,
    NoText,
    Video,
    PermissionDenied(Option<PermissionStatus>),
    CaptureFailed,
    SaveFailed,
    StartupFailed,
    Stopped,
}

impl State {
    pub fn from_tick(tick: &Result<TickOutcome>) -> Self {
        use TickOutcome::*;
        match tick {
            Ok(Captured { .. } | SkippedStaticDiff) => Self::Recording,
            Ok(NoText) => Self::NoText,
            Ok(SkippedIdle) => Self::Idle,
            Ok(PausedPrivacy(reason) | SkippedPrivacy(reason)) => match *reason {
                "outside_work_hours" => Self::OutsideSchedule,
                "screen_locked" => Self::Locked,
                "window_unavailable" | "window_changed" => Self::WaitingForWindow,
                "ax_unavailable" => Self::WaitingForText,
                _ => Self::Privacy,
            },
            Ok(SkippedFullscreenVideo | SkippedHighMotionBackoff) => Self::Video,
            Ok(PermissionDenied) => Self::PermissionDenied(None),
            Err(_) => Self::CaptureFailed,
        }
    }

    pub fn start(prompt: bool, request: impl FnOnce() -> PermissionStatus) -> Self {
        if prompt {
            let permissions = request();
            if !permissions.all_granted() {
                return Self::PermissionDenied(Some(permissions));
            }
        }
        Self::Starting
    }

    pub fn waiting_for_permission(self) -> bool {
        matches!(self, Self::PermissionDenied(_))
    }

    // Only the capture process can diagnose its own authorization. A skipped
    // frame does not prove access was restored. Never prompt during retries.
    pub fn observe(self, tick: Self, check: impl FnOnce() -> Result<PermissionStatus>) -> Self {
        if self.waiting_for_permission() || tick.waiting_for_permission() {
            match check() {
                Ok(p) if !p.all_granted() => return Self::PermissionDenied(Some(p)),
                Err(_) => return Self::PermissionDenied(None),
                _ => {}
            }
        }
        tick
    }
}

/// Aggregate, non-sensitive summary matching `capy status` for the menu bar.
#[derive(Clone, Debug, Default, PartialEq, Serialize, serde::Deserialize)]
pub struct StatusOverview {
    pub capture_mode: String,
    pub schedule_enabled: bool,
    pub schedule_weekdays_only: bool,
    pub schedule_start: String,
    pub schedule_end: String,
    pub today_sessions: i64,
    pub today_chars: i64,
    pub today_tokens: i64,
    pub total_sessions: i64,
    pub db_total_bytes: u64,
    pub visual_cache_bytes: u64,
    pub total_storage_bytes: u64,
    pub phys_footprint_bytes: Option<u64>,
    pub rss_bytes: Option<u64>,
    pub cpu_percent_avg: Option<f64>,
    pub uptime_secs: Option<u64>,
}

#[derive(Default)]
pub(super) struct Heartbeat {
    last: Option<(State, Instant)>,
    commits: u64,
    saved_at: Option<i64>,
}

impl Heartbeat {
    pub fn publish(
        &mut self,
        dir: &Path,
        state: State,
        commits: u64,
        overview: Option<&StatusOverview>,
    ) {
        if self.commits != commits {
            self.saved_at = Some(Local::now().timestamp());
            self.commits = commits;
        }
        if let Some((old, at)) = self.last {
            if old == state && at.elapsed() < Duration::from_secs(10) {
                return;
            }
        }
        // A failed status write must not interrupt capture. A stale timestamp
        // is detected by the reader even when the daemon still holds its lock.
        self.last = Some((state, Instant::now()));
        let pid = std::process::id();
        let tmp = dir.join(format!(".capyd-status-{pid}.tmp"));
        let write = || -> Result<()> {
            let mut file = File::options()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&tmp)?;
            let mut data = serde_json::to_value(state)?;
            data["pid"] = pid.into();
            data["version"] = env!("CARGO_PKG_VERSION").into();
            data["updated_at"] = Local::now().timestamp().into();
            data["last_saved_at"] = self.saved_at.into();
            if let Some(ov) = overview {
                data["overview"] = serde_json::to_value(ov)?;
            }
            serde_json::to_writer(&mut file, &data)?;
            fs::rename(&tmp, dir.join("capyd-status.json"))?;
            Ok(())
        };
        if let Err(err) = write() {
            let _ = fs::remove_file(tmp);
            eprintln!("[capyd] cannot update capture status: {err}");
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct DaemonStatusSnapshot {
    pub pid: i32,
    pub version: Option<String>,
    pub state: String,
    pub permissions: Option<PermissionStatus>,
    pub updated_at: i64,
}

impl DaemonStatusSnapshot {
    pub fn read(data_dir: &Path) -> Option<Self> {
        let raw = fs::read(data_dir.join("capyd-status.json")).ok()?;
        serde_json::from_slice(&raw).ok()
    }
}

/// Read the capture daemon's own TCC permission state from `capyd-status.json`.
/// Returns `None` when the daemon is not running or has not yet reported its state.
pub fn read_daemon_permissions(data_dir: &Path, pid_file: &Path) -> Option<PermissionStatus> {
    let pid = super::read_running_pid(pid_file)?;
    let snapshot = DaemonStatusSnapshot::read(data_dir)?;
    if snapshot.pid != pid {
        return None;
    }
    match snapshot.state.as_str() {
        "permission_denied" => snapshot.permissions,
        "starting" | "startup_failed" | "stopped" => None,
        _ => Some(PermissionStatus {
            screen_capture: true,
            accessibility: true,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_missing_permissions_and_recovers_without_reprompting() {
        let both = PermissionStatus {
            screen_capture: false,
            accessibility: false,
        };
        let ax = PermissionStatus {
            screen_capture: true,
            ..both
        };
        let screen = PermissionStatus {
            accessibility: true,
            ..both
        };
        let granted = PermissionStatus {
            screen_capture: true,
            accessibility: true,
        };
        assert_eq!(State::start(false, || panic!()), State::Starting);
        assert_eq!(State::start(true, || granted), State::Starting);
        let denied = State::start(true, || both);
        assert_eq!(denied, State::PermissionDenied(Some(both)));
        for state in [State::Idle, State::Privacy, State::WaitingForWindow] {
            assert_eq!(
                denied.observe(state, || Ok(ax)),
                State::PermissionDenied(Some(ax))
            );
        }
        assert_eq!(
            denied.observe(State::Recording, || Ok(granted)),
            State::Recording
        );
        let failed = State::PermissionDenied(None);
        assert_eq!(
            State::Recording.observe(failed, || Ok(screen)),
            State::PermissionDenied(Some(screen))
        );
        assert_eq!(
            denied.observe(State::Idle, || anyhow::bail!("unknown")),
            failed
        );
        assert_eq!(
            State::Recording.observe(State::Idle, || panic!()),
            State::Idle
        );
    }

    #[test]
    fn heartbeat_updates_immediately_on_partial_grant() {
        let dir = std::env::temp_dir().join(format!("capy_status_{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut heartbeat = Heartbeat::default();
        for screen_capture in [false, true] {
            let p = PermissionStatus {
                screen_capture,
                accessibility: false,
            };
            heartbeat.publish(&dir, State::PermissionDenied(Some(p)), 0, None);
            let bytes = fs::read(dir.join("capyd-status.json")).unwrap();
            let snapshot: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(snapshot["state"], "permission_denied");
            assert_eq!(snapshot["permissions"], serde_json::json!(p));
        }
        let overview = StatusOverview {
            capture_mode: "Full".into(),
            today_sessions: 3,
            today_tokens: 420,
            total_sessions: 10,
            db_total_bytes: 2048,
            visual_cache_bytes: 4096,
            total_storage_bytes: 8192,
            ..Default::default()
        };
        heartbeat.publish(&dir, State::Recording, 0, Some(&overview));
        let bytes = fs::read(dir.join("capyd-status.json")).unwrap();
        let snapshot: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(snapshot["state"], "recording");
        assert!(snapshot.get("permissions").is_none());
        assert_eq!(snapshot["overview"]["capture_mode"], "Full");
        assert_eq!(snapshot["overview"]["today_sessions"], 3);
        assert_eq!(snapshot["overview"]["total_storage_bytes"], 8192);
        fs::remove_file(dir.join("capyd-status.json")).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn separates_pauses_and_errors_from_unchanged_content() {
        use TickOutcome::*;
        assert_eq!(State::from_tick(&Ok(SkippedStaticDiff)), State::Recording);
        assert_eq!(
            State::from_tick(&Ok(PermissionDenied)),
            State::PermissionDenied(None)
        );
        assert_eq!(
            State::from_tick(&Ok(PausedPrivacy("outside_work_hours"))),
            State::OutsideSchedule
        );
        assert_eq!(
            State::from_tick(&Ok(SkippedPrivacy("sensitive_url"))),
            State::Privacy
        );
        assert_eq!(
            State::from_tick(&Err(anyhow::anyhow!("private"))),
            State::CaptureFailed
        );
    }
}
