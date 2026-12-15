use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const BUNDLED_ZH_CN_LOCALE: &str = include_str!("../assets/locales/zh-CN.toml");
pub const DEFAULT_RETENTION_DAYS: u32 = 7;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LocaleOverlay {
    pub deny_apps: Vec<String>,
    pub deny_window_titles: Vec<String>,
    pub deny_url_keywords: Vec<String>,
    pub ide_apps: Vec<String>,
    pub meeting_apps: Vec<String>,
    pub im_apps: Vec<String>,
    pub synonym_groups: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OcrProfile {
    Assistant,
    Editor,
    Terminal,
    Browser,
    Chat,
    Off,
}

/// Normalized Vision coordinates, relative to the captured window.
#[derive(Debug, Clone, Serialize)]
pub struct ChatLayout {
    pub apps: Vec<String>,
    pub enabled: bool,
    pub header_x: [f64; 2],
    pub header_max_y: f64,
    pub body_right: f64,
    pub sidebar_labels: Vec<String>,
    pub ignore_lines: Vec<String>,
}

// Apply a partial table to the correct app's defaults. An explicit empty
// ignore_lines list clears that app's built-in receipt filters.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayoutOverrides {
    apps: Option<Vec<String>>,
    enabled: Option<bool>,
    header_x: Option<[f64; 2]>,
    header_max_y: Option<f64>,
    body_right: Option<f64>,
    sidebar_labels: Option<Vec<String>>,
    ignore_lines: Option<Vec<String>>,
}

impl ChatLayout {
    fn wechat() -> Self {
        Self {
            apps: vec![
                "com.tencent.xinWeChat".into(),
                "微信".into(),
                "WeChat".into(),
            ],
            enabled: true,
            header_x: [0.18, 0.58],
            header_max_y: 0.12,
            body_right: 1.0,
            sidebar_labels: vec!["搜索".into(), "Search".into()],
            ignore_lines: Vec::new(),
        }
    }

    fn dingtalk() -> Self {
        Self {
            apps: vec![
                "com.alibaba.DingTalkMac".into(),
                "com.alibaba.DingTalk".into(),
                "com.laiwang.DingTalk".into(),
                "钉钉".into(),
                "DingTalk".into(),
            ],
            sidebar_labels: vec![
                "搜索".into(),
                "Search".into(),
                "消息".into(),
                "Messages".into(),
            ],
            ignore_lines: vec!["已读".into(), "未读".into(), "全部已读".into()],
            ..Self::wechat()
        }
    }

    fn with_overrides(self, o: LayoutOverrides) -> Self {
        Self {
            apps: o.apps.unwrap_or(self.apps),
            enabled: o.enabled.unwrap_or(self.enabled),
            header_x: o.header_x.unwrap_or(self.header_x),
            header_max_y: o.header_max_y.unwrap_or(self.header_max_y),
            body_right: o.body_right.unwrap_or(self.body_right),
            sidebar_labels: o.sidebar_labels.unwrap_or(self.sidebar_labels),
            ignore_lines: o.ignore_lines.unwrap_or(self.ignore_lines),
        }
    }

    fn read_wechat<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self::wechat().with_overrides(LayoutOverrides::deserialize(d)?))
    }

    fn read_dingtalk<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self::dingtalk().with_overrides(LayoutOverrides::deserialize(d)?))
    }

    fn validate(&self, app: &str) -> Result<()> {
        let [left, right] = self.header_x;
        anyhow::ensure!(
            0. < left && left < right && right < self.body_right && self.body_right <= 1.
                && 0. < self.header_max_y && self.header_max_y <= 0.5,
            "anchors.{app}: expected 0 < header_x[0] < header_x[1] < body_right <= 1 and 0 < header_max_y <= 0.5"
        );
        anyhow::ensure!(
            !self.apps.is_empty()
                && !self.sidebar_labels.is_empty()
                && self
                    .apps
                    .iter()
                    .chain(&self.sidebar_labels)
                    .chain(&self.ignore_lines)
                    .all(|s| !s.trim().is_empty()),
            "anchors.{app}: provide apps and sidebar_labels and avoid blank labels"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AnchorRulesConfig {
    #[serde(deserialize_with = "ChatLayout::read_wechat")]
    pub wechat: ChatLayout,
    #[serde(deserialize_with = "ChatLayout::read_dingtalk")]
    pub dingtalk: ChatLayout,
    /// Exact bundle ID or application name. Overrides the built-in OCR profile.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub ocr_profiles: std::collections::BTreeMap<String, OcrProfile>,
    /// Substring patterns (app name or bundle ID) classified as IDE / code editor
    pub ide_apps: Vec<String>,
    /// Substring patterns (app name or bundle ID) classified as meeting apps
    pub meeting_apps: Vec<String>,
    /// Substring patterns (app name or bundle ID) classified as IM / chat apps
    pub im_apps: Vec<String>,
}

impl Default for AnchorRulesConfig {
    fn default() -> Self {
        let mut cfg = Self {
            wechat: ChatLayout::wechat(),
            dingtalk: ChatLayout::dingtalk(),
            ocr_profiles: Default::default(),
            ide_apps: vec![
                "vscode".to_string(),
                "todesktop".to_string(),
                "cursor".to_string(),
                "visual studio code".to_string(),
                "zed".to_string(),
                "xcode".to_string(),
                "jetbrains".to_string(),
            ],
            meeting_apps: vec!["zoom".to_string(), "tencent.meeting".to_string()],
            im_apps: vec![
                "xinwechat".to_string(),
                "lark".to_string(),
                "feishu".to_string(),
                "飞书".to_string(),
                "slack".to_string(),
                "telegram".to_string(),
                "discord".to_string(),
                "wechat".to_string(),
                "dingtalk".to_string(),
                "钉钉".to_string(),
                "wecom".to_string(),
                "wework".to_string(),
                "企业微信".to_string(),
            ],
        };
        let overlay = bundled_default_locale_overlay();
        extend_unique_ci(&mut cfg.ide_apps, &overlay.ide_apps);
        extend_unique_ci(&mut cfg.meeting_apps, &overlay.meeting_apps);
        extend_unique_ci(&mut cfg.im_apps, &overlay.im_apps);
        cfg
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchConfig {
    /// Work-domain & multilingual synonym groups used for zero-compute query expansion
    pub synonym_groups: Vec<Vec<String>>,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            synonym_groups: default_synonym_groups(),
        }
    }
}

pub fn bundled_default_locale_overlay() -> LocaleOverlay {
    toml::from_str(BUNDLED_ZH_CN_LOCALE).unwrap_or_default()
}

pub fn default_synonym_groups() -> Vec<Vec<String>> {
    let overlay = bundled_default_locale_overlay();
    if !overlay.synonym_groups.is_empty() {
        return overlay.synonym_groups;
    }
    vec![
        vec!["timeout".into(), "504".into(), "deadline".into()],
        vec![
            "error".into(),
            "exception".into(),
            "panic".into(),
            "crash".into(),
            "500".into(),
            "bug".into(),
        ],
        vec![
            "pricing".into(),
            "quote".into(),
            "cost".into(),
            "budget".into(),
        ],
        vec!["contract".into(), "agreement".into()],
        vec![
            "schedule".into(),
            "timeline".into(),
            "deadline".into(),
            "milestone".into(),
        ],
        vec!["refactor".into(), "architecture".into(), "migration".into()],
        vec![
            "gateway".into(),
            "nginx".into(),
            "envoy".into(),
            "proxy".into(),
        ],
        vec![
            "requirement".into(),
            "spec".into(),
            "prd".into(),
            "review".into(),
            "feature".into(),
        ],
        vec!["meeting".into(), "sync".into(), "notes".into()],
        vec![
            "latency".into(),
            "oom".into(),
            "memory".into(),
            "profile".into(),
            "leak".into(),
        ],
        vec!["export".into(), "pdf".into(), "report".into()],
        vec!["watermark".into()],
    ]
}

fn extend_unique_ci(target: &mut Vec<String>, items: &[String]) {
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !target
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            target.push(trimmed.to_string());
        }
    }
}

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
pub struct McpConfig {
    /// Include associated screenshots as MCP image content blocks in `read_session_detail` (default: false)
    pub include_screenshots: bool,
    /// Maximum number of screenshots to attach per `read_session_detail` response (default: 3, max: 10)
    pub max_screenshots: usize,
    /// Maximum width/height in pixels when resizing screenshots for MCP transfer (default: 1280; 0 = original size)
    pub screenshot_max_dimension: u32,
    /// JPEG quality (1..=100) used when transcoding screenshots for MCP transfer (default: 75)
    pub screenshot_jpeg_quality: u8,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            include_screenshots: false,
            max_screenshots: 3,
            screenshot_max_dimension: 1280,
            screenshot_jpeg_quality: 75,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Retention {
    /// Zero preserves text indefinitely. Missing media overrides inherit retention_days.
    pub text_days: u32,
    pub image_days: Option<u32>,
    pub max_storage_gb: u32,
    /// Age limit for the rotated daemon log. Zero keeps size-based rotation only.
    pub log_days: u32,
    /// Sessions older than this many days enter the cold tier (compact summary + drop fragments/OCR blobs).
    /// Zero disables cold-tier compaction (default: 14).
    #[serde(default = "default_cold_after_days")]
    pub cold_after_days: u32,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            text_days: 0,
            image_days: None,
            max_storage_gb: 0,
            log_days: 0,
            cold_after_days: default_cold_after_days(),
        }
    }
}

fn default_cold_after_days() -> u32 {
    14
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupSchedule {
    pub directory: Option<PathBuf>,
    /// Zero disables automatic backups.
    pub interval_hours: u32,
}

/// Existing installations keep their original OCR and retention settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum CaptureMode {
    Legacy,
    Lite,
    Balanced,
    #[default]
    Full,
}

impl CaptureMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Legacy => "legacy",
            Self::Lite => "lite",
            Self::Balanced => "balanced",
            Self::Full => "full",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default = "CapyConfig::legacy_defaults")]
pub struct CapyConfig {
    pub capture_mode: CaptureMode,
    pub event_capture: bool,
    pub checkpoint_secs: u64,
    pub capture_diagnostics: bool,
    /// Opt in to image sampling for mixed TextEdit documents, without saving images.
    pub balanced_region_ocr: bool,
    pub retention: Retention,
    pub backup: BackupSchedule,
    /// Default media retention in days, unless overridden in [retention].
    pub retention_days: u32,
    /// Periodic sampling interval in milliseconds (default 3000ms; floored at 2000ms per L1 rate cap)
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
    /// Dynamic app classifiers for context anchor extraction
    pub anchors: AnchorRulesConfig,
    /// Dynamic search settings including multilingual synonym expansion groups
    pub search: SearchConfig,
    /// MCP server settings (e.g. attaching screenshots in `read_session_detail`)
    pub mcp: McpConfig,
}

impl Default for CapyConfig {
    fn default() -> Self {
        let mut cfg = Self {
            capture_mode: CaptureMode::default(),
            event_capture: false,
            checkpoint_secs: 5,
            capture_diagnostics: false,
            balanced_region_ocr: false,
            retention_days: DEFAULT_RETENTION_DAYS,
            retention: Retention::default(),
            backup: BackupSchedule::default(),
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
                "com.apple.keychainaccess".to_string(),
                "Keychain Access".to_string(),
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
                "*Incognito*".to_string(),
                "*Private Browsing*".to_string(),
                "*[InPrivate]*".to_string(),
                "*InPrivate*".to_string(),
                "*无痕*".to_string(),
                "*隐私浏览*".to_string(),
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
            anchors: AnchorRulesConfig::default(),
            search: SearchConfig::default(),
            mcp: McpConfig::default(),
        };
        let overlay = bundled_default_locale_overlay();
        cfg.merge_locale_overlay(&overlay);
        cfg
    }
}

#[derive(Debug, Clone)]
pub struct CapyPaths {
    pub config_file: PathBuf,
    pub data_dir: PathBuf,
    pub db_file: PathBuf,
    pub chunks_dir: PathBuf,
    pub pid_file: PathBuf,
    pub log_file: PathBuf,
}

/// Lock a stable sibling, not the inode replaced by atomic publication.
/// All writers of the same config share it, even across different data dirs.
pub struct ConfigWrite<'a> {
    path: &'a Path,
    _lock: fs::File,
}

impl<'a> ConfigWrite<'a> {
    pub fn acquire(path: &'a Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let lock = fs::File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path.with_added_extension("lock"))
            .with_context(|| format!("Cannot open config lock for {}", path.display()))?;
        lock.lock().context("Cannot lock Capy configuration")?;
        Ok(Self { path, _lock: lock })
    }

    pub fn save(self, config: &CapyConfig) -> Result<()> {
        self.publish(config.render()?.as_bytes())
    }

    pub fn publish(self, bytes: &[u8]) -> Result<()> {
        let path = self.path;
        let temp = path.with_added_extension(format!(
            "{}.{}.tmp",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let mut file = fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .context("Cannot stage configuration")?;
        let result = file
            .write_all(bytes)
            .and_then(|_| file.sync_all())
            .and_then(|_| fs::rename(&temp, path));
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result.with_context(|| format!("Failed to replace config file {}", path.display()))
    }
}

impl CapyPaths {
    pub fn edit_preferences(&self) -> Result<(ConfigWrite<'_>, CapyConfig)> {
        let guard = ConfigWrite::acquire(&self.config_file)?;
        Ok((guard, self.preferences()?))
    }

    /// Never hold a process lock while waiting for interactive input.
    pub fn confirm_preferences(&self, original: &CapyConfig) -> Result<ConfigWrite<'_>> {
        let (guard, current) = self.edit_preferences()?;
        anyhow::ensure!(
            current.render()? == original.render()?,
            "Settings changed while editing. Reopen settings and try again."
        );
        Ok(guard)
    }

    /// A database without a config may predate capture modes.
    pub fn preferences(&self) -> Result<CapyConfig> {
        if self.config_file.try_exists()? {
            CapyConfig::read(&self.config_file)
        } else if self.db_file.try_exists()? {
            Ok(CapyConfig::legacy_defaults())
        } else {
            Ok(CapyConfig::new_install())
        }
    }

    pub fn effective_config(&self) -> Result<CapyConfig> {
        Ok(self.preferences()?.with_overlays(&self.config_file))
    }

    pub fn initialize_config(&self) -> Result<CapyConfig> {
        if self.config_file.try_exists()? {
            return self.effective_config();
        }
        let (guard, config) = self.edit_preferences()?;
        if !self.config_file.try_exists()? {
            guard.save(&config)?;
        }
        Ok(config.with_overlays(&self.config_file))
    }

    pub fn resolve(custom_config: Option<&Path>, custom_data_dir: Option<&Path>) -> Result<Self> {
        let home =
            dirs::home_dir().ok_or_else(|| anyhow!("Unable to determine user home directory"))?;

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
            pid_file: data_dir.join("capyd.pid"),
            log_file: data_dir.join("capyd.log"),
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
        set_private_dir_perms(&self.data_dir);
        anyhow::ensure!(
            !self.chunks_dir.is_symlink(),
            "Media directories cannot be symlinks"
        );
        fs::create_dir_all(&self.chunks_dir).with_context(|| {
            format!("Failed to create chunks dir {}", self.chunks_dir.display())
        })?;
        set_private_dir_perms(&self.chunks_dir);
        Ok(())
    }
}

impl CapyConfig {
    // Switching capture mode never silently purges a user's existing images.
    pub fn save_images(&self) -> bool {
        matches!(self.capture_mode, CaptureMode::Legacy | CaptureMode::Full)
            && self.image_days() > 0
    }

    pub fn image_days(&self) -> u32 {
        self.retention.image_days.unwrap_or(self.retention_days)
    }

    // Older TOML may omit capture_mode and specify zero image retention.
    fn legacy_defaults() -> Self {
        Self {
            capture_mode: CaptureMode::Legacy,
            ..Self::default()
        }
    }

    fn new_install() -> Self {
        Self {
            event_capture: true,
            checkpoint_secs: 2,
            ..Self::default()
        }
    }

    pub fn set_retention_days(&mut self, days: u32) -> Result<()> {
        if days == 0 {
            anyhow::ensure!(
                self.retention.image_days.unwrap_or(0) == 0,
                "retention.image_days overrides the default. Set it to 0 or remove it in capy config edit first."
            );
        }
        self.retention_days = days;
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        self.anchors.wechat.validate("wechat")?;
        self.anchors.dingtalk.validate("dingtalk")?;
        anyhow::ensure!(
            self.checkpoint_secs <= 300,
            "checkpoint_secs must be 0..300"
        );
        anyhow::ensure!(
            self.capture_mode != CaptureMode::Full || self.image_days() > 0,
            "Full capture requires a positive image retention period. Use `capy config set --mode balanced` to stop saving new screenshots."
        );
        if self.work_schedule.enabled
            && (!is_valid_hhmm(&self.work_schedule.start_time)
                || !is_valid_hhmm(&self.work_schedule.end_time))
        {
            eprintln!(
                "Warning: invalid work_schedule time '{}' .. '{}' (expected 24-hour HH:MM); capture will remain paused (fail-closed)",
                self.work_schedule.start_time,
                self.work_schedule.end_time
            );
        }
        Ok(())
    }

    pub fn read(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("Failed to read config file {}", path.display()))?;
        Self::parse(&raw, path)
    }

    pub fn parse(raw: &str, path: &Path) -> Result<Self> {
        let unknown = find_unknown_top_level_keys(raw)?;
        for key in &unknown {
            let lower = key.to_ascii_lowercase();
            if lower.contains("allow")
                || lower.contains("deny")
                || lower.contains("privacy")
                || lower.contains("schedule")
            {
                return Err(anyhow!(
                    "Unknown privacy/schedule key '{}' in {}. Check for typos so capture rules are not silently bypassed.",
                    key,
                    path.display()
                ));
            }
            eprintln!(
                "Warning: unknown key '{}' in {} (ignored)",
                key,
                path.display()
            );
        }
        let mut parsed: Self = toml::from_str(raw)
            .with_context(|| format!("Failed to parse TOML in {}", path.display()))?;
        parsed.capture_interval_ms = parsed.capture_interval_ms.max(2000);
        parsed.validate()?;
        Ok(parsed)
    }

    pub fn load_or_create(path: &Path) -> Result<Self> {
        if !path.try_exists()? {
            let guard = ConfigWrite::acquire(path)?;
            if !path.try_exists()? {
                guard.save(&Self::new_install())?;
            }
        }
        Self::load_or_default(path)
    }

    pub fn load_or_default(path: &Path) -> Result<Self> {
        let cfg = if path.try_exists()? {
            Self::read(path)?
        } else {
            Self::new_install()
        };
        Ok(cfg.with_overlays(path))
    }

    fn with_overlays(mut self, path: &Path) -> Self {
        if let Some(parent) = path.parent() {
            self.apply_locale_dir(&parent.join("locales"));
        }
        self
    }

    pub fn merge_locale_overlay(&mut self, overlay: &LocaleOverlay) {
        extend_unique_ci(&mut self.deny_apps, &overlay.deny_apps);
        extend_unique_ci(&mut self.deny_window_titles, &overlay.deny_window_titles);
        extend_unique_ci(&mut self.deny_url_keywords, &overlay.deny_url_keywords);
        extend_unique_ci(&mut self.anchors.ide_apps, &overlay.ide_apps);
        extend_unique_ci(&mut self.anchors.meeting_apps, &overlay.meeting_apps);
        extend_unique_ci(&mut self.anchors.im_apps, &overlay.im_apps);
        for group in &overlay.synonym_groups {
            let cleaned: Vec<String> = group
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !cleaned.is_empty() && !self.search.synonym_groups.contains(&cleaned) {
                self.search.synonym_groups.push(cleaned);
            }
        }
    }

    pub fn apply_locale_dir(&mut self, locales_dir: &Path) {
        let Ok(entries) = fs::read_dir(locales_dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("toml"))
            .collect();
        files.sort();
        for file in files {
            if let Ok(raw) = fs::read_to_string(&file) {
                if let Ok(overlay) = toml::from_str::<LocaleOverlay>(&raw) {
                    self.merge_locale_overlay(&overlay);
                }
            }
        }
    }

    pub fn save_with_comments(&self, path: &Path) -> Result<()> {
        ConfigWrite::acquire(path)?.save(self)
    }

    pub fn render(&self) -> Result<String> {
        self.validate()?;
        let body = toml::to_string_pretty(self).context("Failed to serialize config")?;
        let header = "# Capy — Local cross-window context sharing tool for macOS (~/.config/capy/config.toml)\n\
                      # Zero-cloud, configurable visual auto-wipe, ready for any AI.\n\
                      # capture_mode: full (AX + OCR + replay), balanced (text only), lite (TextEdit only).\n\
                      # Full requires positive image retention. Legacy follows the original OCR policy.\n\n";
        Ok(format!("{header}{body}"))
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

    let mult: i64 = match unit.trim() {
        "s" | "sec" | "secs" => 1,
        "m" | "min" | "mins" => 60,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
        "d" | "day" | "days" => 86_400,
        "w" | "week" | "weeks" => 7 * 86_400,
        other => {
            return Err(anyhow!(
                "Unsupported duration unit '{}' in '{}'",
                other,
                spec
            ))
        }
    };

    const MAX_DURATION_SECS: i64 = 100 * 365 * 86_400;
    let secs = value
        .checked_mul(mult)
        .ok_or_else(|| anyhow!("Duration overflow in '{}'", spec))?;
    if secs > MAX_DURATION_SECS {
        return Err(anyhow!(
            "Duration exceeds maximum supported range in '{}'",
            spec
        ));
    }
    Ok(secs)
}

fn is_valid_hhmm(s: &str) -> bool {
    let mut parts = s.trim().split(':');
    let Some(h) = parts.next().and_then(|p| p.parse::<u32>().ok()) else {
        return false;
    };
    let Some(m) = parts.next().and_then(|p| p.parse::<u32>().ok()) else {
        return false;
    };
    parts.next().is_none() && h <= 23 && m <= 59
}

fn find_unknown_top_level_keys(raw: &str) -> Result<Vec<String>> {
    let table: toml::Table = toml::from_str(raw)?;
    let known = toml::Value::try_from(CapyConfig::default())?;
    let Some(known_table) = known.as_table() else {
        return Ok(Vec::new());
    };
    Ok(table
        .keys()
        .filter(|k| !known_table.contains_key(k.as_str()))
        .cloned()
        .collect())
}

/// Restrict directory permissions to owner-only (`0700`) on Unix systems.
pub fn set_private_dir_perms(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Restrict file permissions to owner-only (`0600`) on Unix systems.
pub fn set_private_file_perms(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_layout_config_round_trips_and_rejects_bad_bounds() {
        let parse = |raw: &str| CapyConfig::parse(raw, Path::new("config.toml"));
        let cfg =
            parse("[anchors.dingtalk]\nbody_right = 0.8\n[anchors.wechat]\nenabled=false").unwrap();
        let saved = cfg.render().unwrap();
        let loaded = parse(&saved).unwrap();
        assert!(!loaded.anchors.wechat.enabled);
        assert_eq!(loaded.anchors.dingtalk.body_right, 0.8);
        assert!(loaded
            .anchors
            .dingtalk
            .ignore_lines
            .iter()
            .any(|s| s == "未读"));
        for bad in [
            "header_x=[0.4,0.3]",
            "body_right=1.5",
            "header_max_y=nan",
            "sidebar_labels=['']",
            "appss=['测试']",
        ] {
            assert!(parse(&format!("[anchors.wechat]\n{bad}")).is_err());
        }
    }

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

        let mut cfg = CapyConfig {
            retention_days: 3,
            ..Default::default()
        };
        cfg.work_schedule.enabled = true;
        cfg.work_schedule.weekdays_only = false;
        cfg.work_schedule.start_time = "08:30".to_string();
        cfg.work_schedule.end_time = "21:45".to_string();
        cfg.mcp.include_screenshots = false;
        cfg.mcp.max_screenshots = 5;
        cfg.mcp.screenshot_max_dimension = 1024;
        cfg.mcp.screenshot_jpeg_quality = 80;
        cfg.save_with_comments(&cfg_path).unwrap();

        let reloaded = CapyConfig::load_or_create(&cfg_path).unwrap();
        assert_eq!(reloaded.retention_days, 3);
        assert!(reloaded.work_schedule.enabled);
        assert!(!reloaded.work_schedule.weekdays_only);
        assert_eq!(reloaded.work_schedule.start_time, "08:30");
        assert_eq!(reloaded.work_schedule.end_time, "21:45");
        assert!(!reloaded.mcp.include_screenshots);
        assert_eq!(reloaded.mcp.max_screenshots, 5);
        assert_eq!(reloaded.mcp.screenshot_max_dimension, 1024);
        assert_eq!(reloaded.mcp.screenshot_jpeg_quality, 80);

        let _ = fs::remove_dir_all(&dir);
    }
}
