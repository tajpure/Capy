use crate::bridge::ContextSnapshot;
use crate::config::{CapyConfig, WorkScheduleConfig};
use chrono::{DateTime, Datelike, Local, Timelike, Weekday};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrivacyDecision {
    Allow,
    /// System locked, asleep, or outside configured work hours -> flush session and sleep
    Pause(&'static str),
    /// Sensitive foreground context (password manager, incognito, bank URL, denied rule) -> skip capture
    Skip(&'static str),
}

/// Evaluate whether current foreground context should be captured, skipped, or paused.
pub fn evaluate_privacy(
    config: &CapyConfig,
    ctx: &ContextSnapshot,
    now: DateTime<Local>,
) -> PrivacyDecision {
    // 1. Lock screen / screen saver / display sleep check
    if ctx.is_locked
        || ctx.app_bundle_id == "com.apple.loginwindow"
        || ctx.app_bundle_id == "com.apple.ScreenSaver.Engine"
    {
        return PrivacyDecision::Pause("screen_locked");
    }

    // 2. Work schedule check
    if !is_within_work_schedule(&config.work_schedule, now) {
        return PrivacyDecision::Pause("outside_work_hours");
    }

    // 3. Browser incognito / private browsing mode check
    if ctx.is_incognito {
        return PrivacyDecision::Skip("incognito_window");
    }

    // 4. Explicit allow_apps whitelist (if configured by user)
    if !config.allow_apps.is_empty() {
        let allowed = config.allow_apps.iter().any(|pat| {
            wildcard_match_ci(pat, &ctx.app_bundle_id) || wildcard_match_ci(pat, &ctx.app_name)
        });
        if !allowed {
            return PrivacyDecision::Skip("not_in_allow_apps");
        }
    }

    // 5. Password managers & security apps blacklist (`deny_apps`)
    for pat in &config.deny_apps {
        if wildcard_match_ci(pat, &ctx.app_bundle_id) || wildcard_match_ci(pat, &ctx.app_name) {
            return PrivacyDecision::Skip("denied_app");
        }
    }

    // 6. Window title wildcard blacklist (`deny_window_titles`)
    if let Some(title) = ctx.window_title.as_deref() {
        for pat in &config.deny_window_titles {
            if wildcard_match_ci(pat, title) {
                return PrivacyDecision::Skip("denied_window_title");
            }
        }
    }

    // 7. Sensitive URL interception (banking, payment, password vaults)
    if let Some(url) = ctx.url.as_deref() {
        let lower_url = url.to_lowercase();
        for kw in &config.deny_url_keywords {
            let clean_kw = kw.trim().to_lowercase();
            if !clean_kw.is_empty() && lower_url.contains(&clean_kw) {
                return PrivacyDecision::Skip("sensitive_url");
            }
        }
    }

    PrivacyDecision::Allow
}

fn is_within_work_schedule(sched: &WorkScheduleConfig, now: DateTime<Local>) -> bool {
    if !sched.enabled {
        return true;
    }
    if sched.weekdays_only {
        match now.weekday() {
            Weekday::Sat | Weekday::Sun => return false,
            _ => {}
        }
    }
    let Some(start_mins) = parse_hhmm(&sched.start_time) else {
        return true;
    };
    let Some(end_mins) = parse_hhmm(&sched.end_time) else {
        return true;
    };
    let cur_mins = (now.hour() * 60 + now.minute()) as i32;

    if start_mins <= end_mins {
        cur_mins >= start_mins && cur_mins <= end_mins
    } else {
        // Overnight schedule (e.g. 20:00 - 04:00)
        cur_mins >= start_mins || cur_mins <= end_mins
    }
}

fn parse_hhmm(s: &str) -> Option<i32> {
    let mut parts = s.trim().split(':');
    let h: i32 = parts.next()?.parse().ok()?;
    let m: i32 = parts.next()?.parse().ok()?;
    if (0..=23).contains(&h) && (0..=59).contains(&m) {
        Some(h * 60 + m)
    } else {
        None
    }
}

/// Case-insensitive wildcard matcher supporting `*` and `?`.
pub fn wildcard_match_ci(pattern: &str, candidate: &str) -> bool {
    let p: Vec<char> = pattern.trim().to_lowercase().chars().collect();
    let s: Vec<char> = candidate.trim().to_lowercase().chars().collect();

    let (mut pi, mut si) = (0_usize, 0_usize);
    let (mut star_pi, mut star_si) = (None::<usize>, 0_usize);

    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_si = si;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_si += 1;
            si = star_si;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}

/// Extract a zero-compute deterministic `context_anchor` for instant rule-based topic grouping:
/// - Git repository or document workspace (`git:<repo>`)
/// - Code editor / IDE project (`project:<workspace>`)
/// - Web URL domain or project path (`url:github.com/org/repo` or `domain:docs.rs`)
/// - IM chat contact or meeting room (`chat:WeChat:<contact>`, `meeting:<title>`)
pub fn extract_context_anchor(ctx: &ContextSnapshot) -> Option<String> {
    // 1. Check local file/document path for an enclosing `.git` repo
    if let Some(doc) = ctx.document_path.as_deref() {
        let local_path = doc.strip_prefix("file://").unwrap_or(doc);
        let decoded = percent_decode_basic(local_path);
        let path = Path::new(&decoded);
        if path.is_absolute() {
            let mut cursor = if path.is_dir() {
                Some(path)
            } else {
                path.parent()
            };
            let mut hops = 0;
            while let Some(dir) = cursor {
                if hops > 10 {
                    break;
                }
                if dir.join(".git").exists() {
                    if let Some(repo_name) = dir.file_name().and_then(|n| n.to_str()) {
                        return Some(format!("git:{}", repo_name));
                    }
                }
                cursor = dir.parent();
                hops += 1;
            }
        }
    }

    // 2. Check URL domain & project path
    if let Some(url) = ctx.url.as_deref() {
        if let Some(anchor) = parse_url_anchor(url) {
            return Some(anchor);
        }
    }

    let bundle_lower = ctx.app_bundle_id.to_lowercase();
    let app_lower = ctx.app_name.to_lowercase();

    // 3. Check IDE / Editor window title (`file.rs — capy` or `capy - Cursor`)
    let is_ide = bundle_lower.contains("vscode")
        || bundle_lower.contains("todesktop")
        || app_lower.contains("cursor")
        || app_lower.contains("visual studio code")
        || bundle_lower.contains("zed")
        || bundle_lower.contains("xcode")
        || bundle_lower.contains("jetbrains");

    if is_ide {
        if let Some(title) = ctx.window_title.as_deref() {
            for sep in [" — ", " - ", " – "] {
                let parts: Vec<&str> = title.split(sep).map(|s| s.trim()).collect();
                if parts.len() >= 2 {
                    // Pick project segment (ignore trailing app name like "Cursor" / "Visual Studio Code")
                    for seg in parts.iter().rev() {
                        let sl = seg.to_lowercase();
                        if !sl.is_empty()
                            && sl != "cursor"
                            && sl != "visual studio code"
                            && sl != "code"
                            && sl != "zed"
                            && sl != "xcode"
                        {
                            return Some(format!("project:{}", seg));
                        }
                    }
                }
            }
        }
    }

    // 4. Meeting & IM apps
    let is_meeting = bundle_lower.contains("zoom")
        || bundle_lower.contains("tencent.meeting")
        || app_lower.contains("zoom")
        || app_lower.contains("腾讯会议");
    if is_meeting {
        if let Some(title) = ctx.window_title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            return Some(format!("meeting:{}", title));
        }
    }

    let is_im = bundle_lower.contains("xinwechat")
        || bundle_lower.contains("lark")
        || bundle_lower.contains("feishu")
        || bundle_lower.contains("slack")
        || bundle_lower.contains("telegram")
        || bundle_lower.contains("discord")
        || app_lower.contains("wechat")
        || app_lower.contains("微信")
        || app_lower.contains("飞书");
    if is_im {
        if let Some(title) = ctx.window_title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            return Some(format!("chat:{}:{}", ctx.app_name, title));
        }
    }

    Some(format!("app:{}", ctx.app_name))
}

fn parse_url_anchor(raw_url: &str) -> Option<String> {
    let without_scheme = raw_url
        .trim()
        .strip_prefix("https://")
        .or_else(|| raw_url.trim().strip_prefix("http://"))?;

    let no_query = without_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(without_scheme);
    let mut segments = no_query.split('/').filter(|s| !s.is_empty());
    let raw_host = segments.next()?.to_lowercase();
    let host = raw_host.strip_prefix("www.").unwrap_or(&raw_host);
    if host.is_empty() {
        return None;
    }

    let project_hosts = [
        "github.com",
        "gitlab.com",
        "bitbucket.org",
        "linear.app",
        "figma.com",
        "notion.so",
    ];
    if project_hosts.iter().any(|h| host == *h || host.ends_with(h)) {
        let s1 = segments.next();
        let s2 = segments.next();
        if let (Some(a), Some(b)) = (s1, s2) {
            return Some(format!("url:{}/{}/{}", host, a, b));
        } else if let Some(a) = s1 {
            return Some(format!("url:{}/{}", host, a));
        }
    }

    Some(format!("domain:{}", host))
}

fn percent_decode_basic(s: &str) -> String {
    s.replace("%20", " ")
}
