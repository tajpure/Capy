use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkScheduleConfig {
    /// Enable work-hours-only recording (e.g. weekdays 09:00-18:00)
    pub enabled: bool,
    /// Only record Monday through Friday when enabled
    pub weekdays_only: bool,
    /// Start time in HH:MM (24-hour local time)
    pub start_time: String,
    /// End time in HH:MM (24-hour local time)
    pub end_time: String,
}

impl Default for WorkScheduleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            weekdays_only: true,
            start_time: "09:00".to_string(),
            end_time: "18:00".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CapyConfig {
    /// Visual frame & raw audio retention days (default 7; set to 0 for pure-text mode)
    pub retention_days: u32,
    /// Minimum sampling interval in milliseconds (default 3000ms; floored at 2000ms per L1 rate cap)
    pub capture_interval_ms: u64,
    /// Vision OCR mode: "accurate" (default, required for Chinese/CJK + English) or "fast" (English/Latin only, lowest CPU)
    pub ocr_level: String,
    /// Seconds of user inactivity before flushing active session and pausing OCR
    pub idle_threshold_secs: f64,
    /// L1 pixel frame diff threshold (0.0 - 1.0); frames below this skip Vision OCR
    pub min_frame_diff_ratio: f64,
    /// L1 fullscreen high-motion threshold (0.0 - 1.0) to skip video playback
    pub fullscreen_video_diff_ratio: f64,
    /// Optional whitelist of app names or bundle IDs (wildcard supported). Empty = allow all except deny_apps.
    pub allow_apps: Vec<String>,
    /// Blacklist of app names or bundle IDs (wildcard supported). Auto-suspends capture.
    pub deny_apps: Vec<String>,
    /// Blacklist of window title patterns (wildcard `*` and `?` supported, case-insensitive).
    pub deny_window_titles: Vec<String>,
    /// Sensitive URL keywords / domains (banking, payment, password vaults) to auto-skip.
    pub deny_url_keywords: Vec<String>,
    /// Custom work schedule gating
    pub work_schedule: WorkScheduleConfig,
}

impl Default for CapyConfig {
    fn default() -> Self {
        Self {
            retention_days: 7,
            capture_interval_ms: 3000,
            ocr_level: "accurate".to_string(),
            idle_threshold_secs: 180.0,
            min_frame_diff_ratio: 0.025,
            fullscreen_video_diff_ratio: 0.60,
            allow_apps: Vec::new(),
            deny_apps: vec![
                "com.1password.*".to_string(),
                "com.agilebits.onepassword*".to_string(),
                "1Password*".to_string(),
                "com.bitwarden.*".to_string(),
                "Bitwarden*".to_string(),
                "com.apple.Passwords".to_string(),
                "Passwords".to_string(),
                "密码".to_string(),
                "com.apple.keychainaccess".to_string(),
                "Keychain Access".to_string(),
                "钥匙串访问".to_string(),
                "org.keepassxc.*".to_string(),
                "KeePassXC*".to_string(),
                "com.dashlane.*".to_string(),
                "com.lastpass.*".to_string(),
                "in.sinew.Enpass*".to_string(),
                "com.apple.SecurityAgent".to_string(),
            ],
            deny_window_titles: vec![
                "*1Password*".to_string(),
                "*Bitwarden*".to_string(),
                "*Keychain*".to_string(),
                "*钥匙串*".to_string(),
                "*Incognito*".to_string(),
                "*无痕*".to_string(),
                "*Private Browsing*".to_string(),
                "*隐私浏览*".to_string(),
                "*[InPrivate]*".to_string(),
            ],
            deny_url_keywords: vec![
                "alipay.com".to_string(),
                "pay.weixin.qq.com".to_string(),
                "paypal.com".to_string(),
                "checkout.stripe.com".to_string(),
                "onlinebanking".to_string(),
                "netbank".to_string(),
                "icbc.com.cn".to_string(),
                "cmbchina.com".to_string(),
                "ccb.com".to_string(),
                "abchina.com".to_string(),
                "boc.cn".to_string(),
                "bankcomm.com".to_string(),
                "chase.com".to_string(),
                "bankofamerica.com".to_string(),
                "wellsfargo.com".to_string(),
                "citibank.com".to_string(),
                "hsbc.".to_string(),
                "vault.bitwarden.com".to_string(),
                "my.1password.com".to_string(),
            ],
            work_schedule: WorkScheduleConfig::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CapyPaths {
    pub config_file: PathBuf,
    pub data_dir: PathBuf,
    pub db_file: PathBuf,
    pub chunks_dir: PathBuf,
    pub audio_dir: PathBuf,
    pub pid_file: PathBuf,
    pub log_file: PathBuf,
    pub rec_state_file: PathBuf,
}

impl CapyPaths {
    pub fn resolve(custom_config: Option<&Path>, custom_data_dir: Option<&Path>) -> Result<Self> {
        let home = dirs::home_dir().ok_or_else(|| anyhow!("Unable to determine user home directory"))?;

        let config_file = if let Some(p) = custom_config {
            p.to_path_buf()
        } else if let Ok(env_cfg) = env::var("CAPY_CONFIG_PATH") {
            PathBuf::from(env_cfg)
        } else {
            home.join(".config").join("capy").join("config.toml")
        };

        let data_dir = if let Some(d) = custom_data_dir {
            d.to_path_buf()
        } else if let Ok(env_data) = env::var("CAPY_DATA_DIR") {
            PathBuf::from(env_data)
        } else {
            home.join(".local").join("share").join("capy")
        };

        Ok(Self {
            config_file,
            db_file: data_dir.join("capy.db"),
            chunks_dir: data_dir.join("chunks"),
            audio_dir: data_dir.join("audio"),
            pid_file: data_dir.join("capyd.pid"),
            log_file: data_dir.join("capyd.log"),
            rec_state_file: data_dir.join("rec_state.json"),
            data_dir,
        })
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        if let Some(parent) = self.config_file.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create config dir {}", parent.display()))?;
        }
        fs::create_dir_all(&self.data_dir)
            .with_context(|| format!("Failed to create data dir {}", self.data_dir.display()))?;
        fs::create_dir_all(&self.chunks_dir)
            .with_context(|| format!("Failed to create chunks dir {}", self.chunks_dir.display()))?;
        fs::create_dir_all(&self.audio_dir)
            .with_context(|| format!("Failed to create audio dir {}", self.audio_dir.display()))?;
        Ok(())
    }
}

impl CapyConfig {
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if path.exists() {
            let raw = fs::read_to_string(path)
                .with_context(|| format!("Failed to read config file {}", path.display()))?;
            let mut cfg: CapyConfig = toml::from_str(&raw)
                .with_context(|| format!("Failed to parse TOML in {}", path.display()))?;
            if cfg.capture_interval_ms < 2000 {
                cfg.capture_interval_ms = 2000;
            }
            Ok(cfg)
        } else {
            let cfg = CapyConfig::default();
            cfg.save_default_with_comments(path)?;
            Ok(cfg)
        }
    }

    pub fn save_default_with_comments(&self, path: &Path) -> Result<()> {
        self.save_with_comments(path)
    }

    pub fn save_with_comments(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = toml::to_string_pretty(self).context("Failed to serialize config")?;
        let header = "# Capy — The dashcam for your Mac (~/.config/capy/config.toml)\n\
                      # Zero-cloud, loop-recorded locally, configurable visual auto-wipe, ready for any AI.\n\
                      # Set `retention_days = 0` for pure-text mode (no visual snapshots saved).\n\n";
        let tmp_path = path.with_extension("toml.tmp");
        fs::write(&tmp_path, format!("{}{}", header, body))
            .with_context(|| format!("Failed to write temp config file {}", tmp_path.display()))?;
        fs::rename(&tmp_path, path)
            .with_context(|| format!("Failed to replace config file {}", path.display()))?;
        Ok(())
    }
}

/// Validate a 24-hour `HH:MM` time string and return normalized `HH:MM`.
pub fn normalize_hhmm(raw: &str) -> Result<String> {
    let mut parts = raw.trim().split(':');
    let h_str = parts
        .next()
        .ok_or_else(|| anyhow!("Invalid time '{}': expected HH:MM", raw))?;
    let m_str = parts
        .next()
        .ok_or_else(|| anyhow!("Invalid time '{}': expected HH:MM", raw))?;
    if parts.next().is_some() {
        return Err(anyhow!("Invalid time '{}': expected HH:MM", raw));
    }
    let h: u32 = h_str
        .parse()
        .with_context(|| format!("Invalid hour in '{}'", raw))?;
    let m: u32 = m_str
        .parse()
        .with_context(|| format!("Invalid minute in '{}'", raw))?;
    if h > 23 || m > 59 {
        return Err(anyhow!(
            "Time '{}' out of range: hour must be 00..23 and minute 00..59",
            raw
        ));
    }
    Ok(format!("{:02}:{:02}", h, m))
}

/// Parse human duration strings such as `15m`, `1h`, `7d`, `30s`, `2w` into seconds.
pub fn parse_duration_secs(spec: &str) -> Result<i64> {
    let trimmed = spec.trim().to_lowercase();
    if trimmed.is_empty() {
        return Err(anyhow!("Empty duration string"));
    }

    let (num_str, unit) = if let Some(idx) = trimmed.find(|c: char| !c.is_ascii_digit()) {
        (&trimmed[..idx], &trimmed[idx..])
    } else {
        (trimmed.as_str(), "s")
    };

    let value: i64 = num_str
        .parse()
        .with_context(|| format!("Invalid duration number in '{}'", spec))?;
    if value < 0 {
        return Err(anyhow!("Duration cannot be negative: '{}'", spec));
    }

    let mult = match unit.trim() {
        "s" | "sec" | "secs" => 1,
        "m" | "min" | "mins" => 60,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
        "d" | "day" | "days" => 86_400,
        "w" | "week" | "weeks" => 7 * 86_400,
        other => return Err(anyhow!("Unsupported duration unit '{}' in '{}'", other, spec)),
    };

    Ok(value * mult)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_hhmm() {
        assert_eq!(normalize_hhmm("9:5").unwrap(), "09:05");
        assert_eq!(normalize_hhmm("09:00").unwrap(), "09:00");
        assert_eq!(normalize_hhmm("23:59").unwrap(), "23:59");
        assert_eq!(normalize_hhmm("0:00").unwrap(), "00:00");
        assert!(normalize_hhmm("24:00").is_err());
        assert!(normalize_hhmm("12:60").is_err());
        assert!(normalize_hhmm("invalid").is_err());
    }

    #[test]
    fn test_config_save_and_reload_roundtrip() {
        let dir = std::env::temp_dir().join(format!("capy_cfg_test_{}", std::process::id()));
        let cfg_path = dir.join("config.toml");

        let mut cfg = CapyConfig::default();
        cfg.retention_days = 3;
        cfg.work_schedule.enabled = true;
        cfg.work_schedule.weekdays_only = false;
        cfg.work_schedule.start_time = "08:30".to_string();
        cfg.work_schedule.end_time = "21:45".to_string();
        cfg.save_with_comments(&cfg_path).unwrap();

        let reloaded = CapyConfig::load_or_create(&cfg_path).unwrap();
        assert_eq!(reloaded.retention_days, 3);
        assert!(reloaded.work_schedule.enabled);
        assert!(!reloaded.work_schedule.weekdays_only);
        assert_eq!(reloaded.work_schedule.start_time, "08:30");
        assert_eq!(reloaded.work_schedule.end_time, "21:45");

        let _ = fs::remove_dir_all(&dir);
    }
}
