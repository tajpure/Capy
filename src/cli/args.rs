use super::onboarding;
use capy::config::CaptureMode;
use capy::db::ExportFormat;
use capy::ui::clap_styles;
use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

const GROUPED_HELP_TEMPLATE: &str = "\
{about-with-newline}
{usage-heading} {usage}

Daily:
  status      Check recording status, resource usage and storage
  shuttle     Open saved screenshots in Capy Shuttle (supports --session/--frame)
  pin         Bookmark/pin the current or specified session with an optional note
  mode        Switch capture mode or open the interactive mode picker
  agents      List detected AI clients and their Capy MCP access status

Query:
  resume      Recall your latest focus or continue a task by app/topic
  search      Search saved screen text
  timeline    Browse recent activity or activity for a day
  read        Read a saved session by ID

Privacy & Data:
  privacy     Review capture and sharing, or pause/resume MCP access
  audit       View recent MCP client read audit log
  config      View or update capture mode, retention, schedule and privacy rules
  burn        Burn-after-reading: delete recent text records & visual frames
  clean       Flexible cleanup & deletion by time range, app, keyword or ID
  export      Export structured text backup (JSON / JSONL / Markdown)
  backup      Create or verify a complete single-file backup
  import      Merge a full archive or legacy export into this database

Setup & Daemon:
  doctor      Diagnose MCP paths, versions and silent Keychain access
  setup       Review privacy settings, start capture and connect agents
  start       Start the background `capyd` daemon
  stop        Stop the running background `capyd` daemon cleanly
  update      Check for and install the latest Capy release
  uninstall   Disconnect Capy from AI clients and stop capture
  mcp         Launch standard stdio Model Context Protocol (MCP) Server

{options}
";

#[derive(Parser, Debug)]
#[command(
    name = "capy",
    version,
    styles = clap_styles(),
    help_template = GROUPED_HELP_TEMPLATE,
    about = concat!("Capy — ", env!("CARGO_PKG_DESCRIPTION"))
)]
pub(super) struct Cli {
    /// Custom path to config.toml (defaults to ~/.config/capy/config.toml)
    #[arg(long, global = true)]
    pub(super) config: Option<PathBuf>,

    /// Custom path to Capy local storage directory (defaults to ~/.local/share/capy)
    #[arg(long, global = true)]
    pub(super) data_dir: Option<PathBuf>,

    #[command(subcommand)]
    pub(super) command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub(super) enum Commands {
    /// Diagnose MCP paths, versions and silent Keychain access without changing settings
    Doctor {
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Review privacy settings, then optionally start capture and connect agents
    Setup {
        /// Show the flow without requesting permissions, starting capture or writing settings
        #[arg(long)]
        preview: bool,
    },
    /// Review capture and sharing, or pause/resume MCP access without stopping capture
    Privacy {
        #[arg(value_enum)]
        action: Option<onboarding::PrivacyAction>,
        #[arg(long)]
        json: bool,
    },
    /// Start the background `capyd` daemon
    Start {
        /// Run in foreground instead of detaching
        #[arg(long)]
        foreground: bool,
        /// Retry Screen Recording permission even when capture is already running
        #[arg(long)]
        request_permissions: bool,
    },
    /// Stop the running background `capyd` daemon cleanly (flushes active session)
    Stop,
    /// Upgrade Capy to the latest release (with SHA256 verification and daemon restart)
    #[command(alias = "update")]
    Upgrade {
        /// Only check if a newer release is available without installing
        #[arg(long)]
        check: bool,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Disconnect Capy from AI clients and stop capture; add --purge to delete saved data too
    Uninstall(UninstallArgs),
    /// Check recording status, resource usage and storage
    Status {
        /// Output status as JSON
        #[arg(long)]
        json: bool,
    },
    /// List detected AI clients and their current Capy MCP access status (read-only)
    Agents {
        /// Print a generic local MCP configuration for manual import
        #[arg(long, conflicts_with = "json")]
        snippet: bool,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Search saved screen text
    Search {
        /// Keyword or phrase. Exact matches rank first. Chinese phrases also match adjacent character pairs.
        query: String,
        /// Time window such as `15m`, `1h`, `24h`, `7d`, `30d`, or `all`
        #[arg(long, default_value = "7d")]
        last: String,
        /// Filter by application name or bundle ID (e.g. `WeChat`, `Chrome`, `Cursor`)
        #[arg(long)]
        app: Option<String>,
        /// Maximum results to return
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Browse recent activity or activity for a day
    Timeline {
        /// Date in YYYY-MM-DD (defaults to today when --last is omitted)
        #[arg(long, conflicts_with = "last")]
        date: Option<String>,
        /// Relative time window such as `15m`, `1h`, `24h`, `7d`, or `all`
        #[arg(long)]
        last: Option<String>,
        /// Filter by application name or bundle ID (e.g. `WeChat`, `Chrome`, `Cursor`)
        #[arg(long)]
        app: Option<String>,
        /// Output view: `summary` (adjacent merged blocks) or `sessions` (individual sessions with preview)
        #[arg(long, value_enum, default_value_t = TimelineViewArg::Summary)]
        view: TimelineViewArg,
        /// Sort order: `recent` (newest first) or `chronological` (oldest first)
        #[arg(long, value_enum)]
        sort: Option<TimelineSortArg>,
        /// Maximum items to return (default: 50 for --last, unlimited for --date unless specified)
        #[arg(long)]
        limit: Option<usize>,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Read a saved session by ID
    Read {
        /// Session ID to inspect
        session_id: i64,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Burn-after-reading: delete text records & visual frames in time window
    Burn {
        /// Duration to wipe from now backward (e.g. `15m`, `1h`, `24h`)
        #[arg(long)]
        last: String,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Export structured text backup (JSON / JSONL / Markdown), optionally bundling associated images
    Export(ExportArgs),
    /// Create a complete single-file backup, or verify an existing one
    Backup {
        /// New archive path (default capy-<timestamp>.capybak). Encrypted by default.
        #[arg(short, long, conflicts_with = "verify")]
        output: Option<PathBuf>,
        /// Encrypt with a password supplied interactively or via CAPY_BACKUP_PASSWORD
        #[arg(long)]
        encrypt: bool,
        /// Explicitly create an unencrypted archive, including decrypted screenshots
        #[arg(long, conflicts_with_all = ["encrypt", "verify"])]
        plaintext: bool,
        /// Check manifest, media and SQL integrity without restoring
        #[arg(long, value_name = "FILE")]
        verify: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Merge a full archive or a legacy JSON/JSONL export into this database
    #[command(visible_alias = "restore")]
    Import {
        /// Full archive (.capybak), JSON/JSONL file, or export directory with images
        source: PathBuf,
        /// Merge missing records and media (the default)
        #[arg(long, conflicts_with = "allow_duplicates")]
        merge: bool,
        /// Replace local config.toml with the archived version, including privacy rules
        #[arg(long)]
        restore_config: bool,
        /// Skip restoring bundled screenshots
        #[arg(long)]
        skip_images: bool,
        /// Insert all records without deduplicating against existing sessions
        #[arg(long)]
        allow_duplicates: bool,
        /// Preview the merge against saved records without importing files or changing settings
        #[arg(long)]
        dry_run: bool,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Flexible cleanup & deletion by time range, app, keyword, session ID, media cache, or full reset
    #[command(alias = "delete")]
    Clean(CleanArgs),
    /// Continue a task by topic or source app, or omit arguments for your most recent focus
    Resume {
        /// App name (e.g. WeChat), bundle ID or topic. Omit to recall recent focus.
        query: Option<String>,
        /// Treat the query as a topic even if it names an app
        #[arg(long, conflicts_with = "from")]
        topic: bool,
        /// Pick up the last task from an app, e.g. Claude, Claude Code or Cursor
        #[arg(long, visible_alias = "app")]
        from: Option<String>,
        /// Companion window (default 10m, plus up to 30m back for the same project with --from).
        #[arg(long)]
        window: Option<String>,
        /// Lookback days (default: 14)
        #[arg(long, default_value_t = 14)]
        lookback_days: u32,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Open saved screenshots in Capy Shuttle (optionally jumping to a specific session/frame)
    Shuttle {
        /// Jump directly to a specific session ID (`capy://session/<id>`)
        #[arg(long)]
        session: Option<i64>,
        /// Jump directly to a specific frame ID (with --session)
        #[arg(long)]
        frame: Option<i64>,
    },
    /// Bookmark/pin a note or the latest session so it ranks highest in search and recall
    Pin {
        /// Optional note or reminder to attach to the pinned memory
        note: Option<String>,
        /// Pin a specific session ID (defaults to the most recent session if omitted)
        #[arg(long)]
        session: Option<i64>,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Preview how the declarative parser DSL cleans a saved session (defaults to latest)
    Parse {
        /// Specific session ID to inspect (defaults to the most recent session)
        #[arg(long)]
        session: Option<i64>,
        /// Also print the raw original text before DSL parsing
        #[arg(long)]
        raw: bool,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// View lightweight local audit log of recent MCP client reads
    Audit {
        /// List returned session IDs, source apps and content types without opening history
        #[arg(long)]
        details: bool,
        /// Maximum audit entries to display (default: 30)
        #[arg(long, default_value_t = 30)]
        limit: usize,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Switch capture mode or open the interactive mode picker
    Mode(ModeArgs),
    /// View or update capture mode, retention, schedule and privacy rules
    Config {
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },
    /// Launch standard stdio Model Context Protocol (MCP) Server
    Mcp,
    /// Internal read-only JSON export used by CapyShuttle.app to query the encrypted database
    #[command(hide = true, name = "shuttle-export")]
    ShuttleExport {
        #[command(subcommand)]
        action: ShuttleExportAction,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TimelineViewArg {
    #[default]
    Summary,
    Sessions,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TimelineSortArg {
    Recent,
    Chronological,
}

#[derive(ValueEnum, Clone, Copy, Debug, Default)]
pub(super) enum ExportFormatArg {
    #[default]
    Json,
    Jsonl,
    #[value(alias = "md")]
    Markdown,
}

impl From<ExportFormatArg> for ExportFormat {
    fn from(v: ExportFormatArg) -> Self {
        match v {
            ExportFormatArg::Json => ExportFormat::Json,
            ExportFormatArg::Jsonl => ExportFormat::Jsonl,
            ExportFormatArg::Markdown => ExportFormat::Markdown,
        }
    }
}

#[derive(Subcommand, Debug)]
pub(super) enum ShuttleExportAction {
    /// Read frame IDs from a private pipe. Return big-endian length + image bytes.
    Frames,
    /// List available local dates (`YYYY-MM-DD`)
    Dates {
        #[arg(long, default_value_t = 60)]
        limit: usize,
        #[arg(long)]
        flush: bool,
    },
    /// List sessions and frames for a local date (`YYYY-MM-DD`)
    Sessions {
        #[arg(long)]
        date: String,
        #[arg(long)]
        query: Option<String>,
    },
}

pub(super) const QUICK_MODES: [CaptureMode; 3] =
    [CaptureMode::Full, CaptureMode::Balanced, CaptureMode::Lite];

#[derive(Debug, Default, clap::Args)]
pub(super) struct ModeArgs {
    /// Full saves screenshots (7 days if disabled), balanced saves text, lite reads TextEdit only
    #[arg(value_parser = PossibleValuesParser::new(QUICK_MODES.map(CaptureMode::label))
        .try_map(|name: String| CaptureMode::from_str(&name, false)))]
    pub(super) mode: Option<CaptureMode>,
    /// Output JSON. Without a mode, show the current settings without opening the picker.
    #[arg(long)]
    pub(super) json: bool,
}

#[derive(Subcommand, Debug)]
pub(super) enum ConfigAction {
    /// Switch capture mode or open the interactive mode picker
    Mode(ModeArgs),
    /// Display current Capy configuration (including privacy whitelist & blacklist)
    Show {
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Update Capy settings (retention, schedule, capture interval, OCR, privacy lists) with live daemon hot-reload
    Set(Box<ConfigPatch>),
    /// Open config.toml in $VISUAL / $EDITOR, validate TOML on save, and hot-reload capyd
    Edit,
    /// Manage the app whitelist (`allow_apps`: when non-empty, ONLY listed apps are captured; omit subcommand for interactive picker)
    Allow {
        #[command(subcommand)]
        action: Option<AllowListAction>,
    },
    /// Manage the privacy blacklist (`deny_apps`, `deny_window_titles`, `deny_url_keywords`; omit subcommand for interactive app picker)
    Deny {
        #[command(subcommand)]
        action: Option<DenyListAction>,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DenyKind {
    /// Application names or bundle IDs (`deny_apps`, supports `*` and `?`)
    App,
    /// Window title wildcard patterns (`deny_window_titles`)
    Title,
    /// Sensitive URL keywords or domains (`deny_url_keywords`)
    Url,
}

#[derive(Subcommand, Debug)]
pub(super) enum AllowListAction {
    /// List all whitelisted apps (`allow_apps`)
    List {
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Add one or more app names or bundle IDs (wildcards `*`/`?` supported) to `allow_apps`
    Add {
        /// App names or bundle IDs (e.g. `Cursor`, `com.googlecode.iterm2`, `Xcode*`)
        #[arg(required = true)]
        patterns: Vec<String>,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Remove one or more patterns from `allow_apps`
    Remove {
        /// Patterns to remove (case-insensitive exact match)
        #[arg(required = true)]
        patterns: Vec<String>,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Clear `allow_apps` (returns to default mode: allow all apps except blacklist)
    Clear {
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(super) enum DenyListAction {
    /// List current privacy blacklist rules
    List {
        /// Optional category filter (`app`, `title`, or `url`; shows all if omitted)
        #[arg(long, value_enum)]
        kind: Option<DenyKind>,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Add one or more patterns to the privacy blacklist
    Add {
        /// Target blacklist category (default: `app`)
        #[arg(long, value_enum, default_value_t = DenyKind::App)]
        kind: DenyKind,
        /// Patterns to block (e.g. `WeChat`, `com.tencent.xinWeChat`, `*Secret*`, `bank.com`)
        #[arg(required = true)]
        patterns: Vec<String>,
        /// Also immediately purge all existing saved sessions & frames matching these patterns
        #[arg(long)]
        purge: bool,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Remove one or more patterns from the privacy blacklist
    Remove {
        /// Target blacklist category (default: `app`)
        #[arg(long, value_enum, default_value_t = DenyKind::App)]
        kind: DenyKind,
        /// Patterns to remove (case-insensitive exact match)
        #[arg(required = true)]
        patterns: Vec<String>,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Clear a blacklist category (or all blacklist categories if `--kind` is omitted)
    Clear {
        /// Optional category to clear (`app`, `title`, or `url`)
        #[arg(long, value_enum)]
        kind: Option<DenyKind>,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Restore built-in default privacy blacklist rules (password managers, incognito, banking URLs)
    Reset {
        /// Optional category to reset (`app`, `title`, or `url`; resets all three if omitted)
        #[arg(long, value_enum)]
        kind: Option<DenyKind>,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, clap::Args, Default)]
pub(super) struct UninstallArgs {
    /// Also delete saved history, config and the Keychain encryption key (irreversible)
    #[arg(long)]
    pub(super) purge: bool,
    /// Show what would be changed without changing anything
    #[arg(long)]
    pub(super) dry_run: bool,
    /// Skip the confirmation prompt (required in non-interactive mode)
    #[arg(short = 'y', long)]
    pub(super) yes: bool,
    /// Print the result as JSON (requires --yes unless --dry-run)
    #[arg(long)]
    pub(super) json: bool,
}

#[derive(Debug, clap::Args, Default)]
pub(super) struct ExportArgs {
    /// Output format: json, jsonl, or markdown
    #[arg(short, long, value_enum, default_value_t = ExportFormatArg::Json)]
    pub(super) format: ExportFormatArg,
    /// Target file path (or directory path when --with-images is set); omit for stdout
    #[arg(short, long)]
    pub(super) output: Option<PathBuf>,
    /// Export decrypted images (plaintext) into `<output>/images/YYYY-MM-DD/`
    #[arg(short = 'i', long)]
    pub(super) with_images: bool,
    /// Filter to a single local date (`YYYY-MM-DD`)
    #[arg(long)]
    pub(super) date: Option<String>,
    /// Include sessions on or after local date (`YYYY-MM-DD`)
    #[arg(long)]
    pub(super) since: Option<String>,
    /// Include sessions strictly before local date (`YYYY-MM-DD`)
    #[arg(long)]
    pub(super) until: Option<String>,
    /// Include sessions from the last duration (e.g. `24h`, `7d`, `30d`)
    #[arg(long)]
    pub(super) last: Option<String>,
    /// Filter by application name or bundle ID
    #[arg(long)]
    pub(super) app: Option<String>,
    /// Filter by keyword in content, window title, URL, or context anchor
    #[arg(long)]
    pub(super) query: Option<String>,
    /// Print export summary report as JSON (when writing to disk)
    #[arg(long)]
    pub(super) json: bool,
}

#[derive(Debug, clap::Args, Default)]
pub(super) struct CleanArgs {
    /// Delete data older than a duration (e.g. `30d`, `7d`, `24h`)
    #[arg(long)]
    pub(super) older_than: Option<String>,
    /// Delete data strictly before local date (`YYYY-MM-DD`)
    #[arg(long)]
    pub(super) before: Option<String>,
    /// Delete data recorded on a specific local date (`YYYY-MM-DD`)
    #[arg(long)]
    pub(super) date: Option<String>,
    /// Delete data from the last duration (e.g. `15m`, `1h`, `24h`)
    #[arg(long)]
    pub(super) last: Option<String>,
    /// Filter by application name or bundle ID
    #[arg(long)]
    pub(super) app: Option<String>,
    /// Filter by keyword in content, window title, URL, or context anchor
    #[arg(long)]
    pub(super) query: Option<String>,
    /// Specific session ID(s) to delete (repeatable or comma-separated, e.g. `--id 12,15`)
    #[arg(long = "id", value_name = "SESSION_ID")]
    pub(super) ids: Vec<String>,
    /// Only delete cached visual frames while keeping permanent text sessions
    #[arg(long)]
    pub(super) media_only: bool,
    /// Wipe ALL sessions, topics, and visual frames
    #[arg(long, conflicts_with_all = ["older_than","before","date","last","app","query","ids","media_only"])]
    pub(super) all: bool,
    /// Preview matching records and reclaimed disk space without deleting anything
    #[arg(long)]
    pub(super) dry_run: bool,
    /// Skip interactive confirmation prompt (required in non-interactive mode)
    #[arg(short = 'y', long)]
    pub(super) yes: bool,
    /// Format output as JSON
    #[arg(long)]
    pub(super) json: bool,
}

#[derive(Debug, clap::Args, Default, PartialEq)]
pub(super) struct ConfigPatch {
    /// Capture policy: full (default, AX + OCR with image replay), balanced (AX + OCR, text only), lite (TextEdit AX only), legacy (original OCR policy)
    #[arg(long, value_enum, alias = "capture-mode")]
    pub(super) mode: Option<CaptureMode>,
    /// Enable coalesced app and accessibility change notifications (on/off)
    #[arg(long)]
    pub(super) event_capture: Option<String>,
    /// Commit pending text every 1–300 seconds, or 0 for legacy buffering
    #[arg(long, value_parser = clap::value_parser!(u64).range(0..=300))]
    pub(super) checkpoint_secs: Option<u64>,
    /// Write local aggregate capture timings for status --json (on/off)
    #[arg(long)]
    pub(super) capture_diagnostics: Option<String>,
    /// Experimental Balanced mode: inspect uncovered TextEdit regions with OCR (on/off)
    #[arg(long)]
    pub(super) balanced_region_ocr: Option<String>,
    /// Media retention in days (default 7). Full requires positive image retention. Use --mode balanced for text only.
    #[arg(long)]
    pub(super) retention_days: Option<u32>,
    /// Periodic sampling interval in milliseconds (minimum 2000ms, default 3000ms)
    #[arg(long)]
    pub(super) capture_interval_ms: Option<u64>,
    /// Vision OCR accuracy level (`accurate` for CJK + English, `fast` for English-only low CPU)
    #[arg(long)]
    pub(super) ocr_level: Option<String>,
    /// Seconds of user inactivity before flushing active session and pausing OCR (default 180)
    #[arg(long)]
    pub(super) idle_threshold_secs: Option<f64>,
    /// L1 pixel frame diff threshold (0.0–1.0); frames below this skip Vision OCR (default 0.025)
    #[arg(long)]
    pub(super) min_frame_diff_ratio: Option<f64>,
    /// L1 fullscreen high-motion threshold (0.0–1.0) to skip video playback (default 0.60)
    #[arg(long)]
    pub(super) fullscreen_video_diff_ratio: Option<f64>,
    /// Enable or disable monitoring schedule (`on`/`off` or `true`/`false`)
    #[arg(long)]
    pub(super) schedule: Option<String>,
    /// Monitoring start time in 24-hour HH:MM (e.g. `09:00`)
    #[arg(long)]
    pub(super) start: Option<String>,
    /// Monitoring end time in 24-hour HH:MM (e.g. `18:30`; supports overnight e.g. `22:00`..`06:00`)
    #[arg(long)]
    pub(super) end: Option<String>,
    /// Restrict monitoring schedule to Monday–Friday (`true`/`false`)
    #[arg(long)]
    pub(super) weekdays_only: Option<bool>,
    /// Replace `allow_apps` whitelist using a JSON string array (e.g. `'["Cursor","iTerm2"]'` or `'[]'`)
    #[arg(long)]
    pub(super) allow_apps_json: Option<String>,
    /// Replace `deny_apps` blacklist using a JSON string array
    #[arg(long)]
    pub(super) deny_apps_json: Option<String>,
    /// Replace `deny_window_titles` blacklist using a JSON string array
    #[arg(long)]
    pub(super) deny_titles_json: Option<String>,
    /// Replace `deny_url_keywords` blacklist using a JSON string array
    #[arg(long)]
    pub(super) deny_urls_json: Option<String>,
    /// Include associated screenshots in MCP `read_session_detail` (`on`/`off` or `true`/`false`)
    #[arg(long)]
    pub(super) mcp_screenshots: Option<String>,
    /// Maximum screenshots attached per MCP `read_session_detail` call (0..=10, default 3)
    #[arg(long)]
    pub(super) mcp_max_screenshots: Option<usize>,
    /// Max width/height in pixels for MCP screenshots (default 1280; 0 = original size)
    #[arg(long)]
    pub(super) mcp_screenshot_max_dim: Option<u32>,
    /// JPEG quality (10..=100) for MCP screenshots (default 75)
    #[arg(long)]
    pub(super) mcp_screenshot_quality: Option<u8>,
    /// Format output as JSON
    #[arg(long)]
    pub(super) json: bool,
}
