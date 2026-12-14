//! Read small, app-specific regions of an already authorized OCR frame.
//! A label is a hint, never proof of repository identity or a filesystem path.
use crate::bridge::{ContextSnapshot, OcrBox};
use crate::config::{AnchorRulesConfig, ChatLayout, OcrProfile};
use crate::privacy::extract_context_anchor_with_rules;

fn profile(bundle: &str, app: &str, rules: &AnchorRulesConfig) -> OcrProfile {
    use OcrProfile::*;
    for key in [bundle, app] {
        if let Some(p) = rules.ocr_profiles.get(key) {
            return *p;
        }
    }
    if chat_layout(bundle, app, rules).is_some() {
        return Chat;
    }
    for key in [bundle, app] {
        return match key.to_ascii_lowercase().as_str() {
            "com.openai.codex"
            | "codex"
            | "claude"
            | "com.anthropic.claudefordesktop"
            | "chatgpt"
            | "com.openai.chat" => Assistant,
            "cursor"
            | "com.todesktop.230313mzl4w4u92"
            | "code"
            | "visual studio code"
            | "com.microsoft.vscode"
            | "vscode" => Editor,
            "terminal"
            | "终端"
            | "com.apple.terminal"
            | "iterm"
            | "iterm2"
            | "com.googlecode.iterm2"
            | "warp"
            | "ghostty"
            | "wezterm"
            | "kitty" => Terminal,
            "slack"
            | "com.tinyspeck.slackmacgap"
            | "feishu"
            | "飞书"
            | "lark"
            | "com.electron.lark"
            | "com.bytedance.feishu"
            | "dingtalk"
            | "钉钉"
            | "com.alibaba.dingtalkmac"
            | "com.laiwang.dingtalk"
            | "wecom"
            | "企业微信"
            | "com.tencent.weworkmac" => Chat,
            "safari" | "com.apple.safari" | "google chrome" | "com.google.chrome" | "arc"
            | "firefox" | "microsoft edge" | "brave browser" => Browser,
            _ => continue,
        };
    }
    Off
}

/// Strip trailing group member count like ` (18)` or `（23）` from IM chat headers.
fn strip_member_count_suffix(raw: &str) -> &str {
    let s = raw.trim();
    for (open, close) in [('(', ')'), ('（', '）')] {
        if let Some(body) = s.strip_suffix(close) {
            if let Some(idx) = body.rfind(open) {
                let num = body[idx + open.len_utf8()..].trim();
                if !num.is_empty() && num.len() <= 5 && num.chars().all(|c| c.is_ascii_digit()) {
                    let prefix = body[..idx].trim();
                    if !prefix.is_empty() {
                        return prefix;
                    }
                }
            }
        }
    }
    s
}

fn is_plausible_im_peer_name(name: &str, app_name: &str) -> bool {
    let trimmed = name.trim();
    let count = trimmed.chars().count();
    if !(2..=48).contains(&count) {
        return false;
    }
    if trimmed.eq_ignore_ascii_case(app_name) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "搜索"
            | "消息"
            | "通讯录"
            | "工作台"
            | "日历"
            | "文档"
            | "云盘"
            | "会议"
            | "设置"
            | "钉钉"
            | "飞书"
            | "企业微信"
            | "dingtalk"
            | "feishu"
            | "lark"
            | "wecom"
            | "search"
            | "messages"
            | "contacts"
            | "settings"
    )
}

fn reliable(b: &OcrBox) -> bool {
    // Vision frequently reports 0.5 for a correctly recognized complete line.
    (0.5..=1.).contains(&b.confidence)
        && b.x >= 0.
        && b.y >= 0.
        && b.w > 0.
        && b.h > 0.
        && b.x + b.w <= 1.001
        && b.y + b.h <= 1.001
        && b.text.len() <= 512
        && !b.text.contains(char::is_control)
}

fn label(s: &str) -> Option<&str> {
    let s = s.trim();
    if !(2..=64).contains(&s.chars().count())
        || !s.starts_with(char::is_alphanumeric)
        || !s
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        || matches!(
            s.to_ascii_lowercase().as_str(),
            "src"
                | "home"
                | "users"
                | "desktop"
                | "documents"
                | "downloads"
                | "projects"
                | "workspace"
                | "main"
                | "master"
                | "root"
                | "tmp"
                | "default"
                | "untitled"
                | "local"
                | "new"
                | "none"
                | "新建项目"
        )
    {
        return None;
    }
    Some(s)
}

fn project_label<'a>(b: &'a OcrBox, boxes: &'a [OcrBox]) -> Option<&'a str> {
    let (kind, name) = b.text.split_once([':', '：'])?;
    if !matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "project" | "workspace" | "repository" | "项目" | "工作区" | "仓库"
    ) {
        return None;
    }
    if !name.trim().is_empty() {
        return label(name);
    }
    // Vision can split a label at the colon. Only accept a single, aligned,
    // high-confidence value immediately to the right, never the next row.
    // Bound secondary scans on dense pages.
    if boxes.len() > 256 {
        return None;
    }
    let mut adjacent = boxes.iter().filter(|other| {
        other.x > b.x
            && (-0.008..=0.035).contains(&(other.x - b.x - b.w))
            && (other.y + other.h / 2. - b.y - b.h / 2.).abs() < b.h / 2.
    });
    let value = adjacent.next()?;
    if adjacent.next().is_some() || !reliable(value) || value.confidence < 0.85 {
        return None;
    }
    label(&value.text)
}

fn editor(text: &str) -> Option<&str> {
    for sep in [" — ", " - ", " – "] {
        if let Some((left, app)) = text.rsplit_once(sep) {
            if matches!(app, "Cursor" | "Visual Studio Code" | "Code") {
                let name = left.rsplit_once(sep.trim_start()).map_or(left, |(_, n)| n);
                if !name.contains('.') {
                    return label(name);
                }
            }
        }
    }
    None
}

// Only a prompt displaying an explicit directory counts. Never resolve OCR paths on disk.
fn prompt(text: &str) -> Option<&str> {
    let mut tokens = text.split_whitespace();
    let first = tokens.next()?;
    let path = if first.contains('@') {
        first
            .split_once(':')
            .map_or_else(|| tokens.next(), |(_, p)| Some(p))?
    } else {
        first
    };
    let dir = if let Some(dir) = path.strip_suffix(['$', '%', '❯']) {
        dir
    } else {
        if !matches!(tokens.next()?, "$" | "%" | "❯") {
            return None;
        }
        path
    };
    if !dir.starts_with('/') && !dir.starts_with("~/") {
        // macOS zsh default prompt displays only the current folder.
        return first.contains('@').then(|| label(dir)).flatten();
    }
    directory_label(dir)
}

fn directory_label(dir: &str) -> Option<&str> {
    let dir = dir.trim_end_matches('/');
    let dir = dir.strip_prefix("~/").or_else(|| dir.strip_prefix('/'))?;
    if dir
        .split('/')
        .any(|s| s.is_empty() || matches!(s, "." | ".."))
    {
        return None;
    }
    if dir.starts_with("Users/") && dir.matches('/').count() < 2 {
        return None;
    }
    label(dir.rsplit('/').next()?)
}

// Long output pushes a command above the usual prompt region. Only allow
// a recognizable test invocation or an explicit test runner root there.
fn runner_root(text: &str) -> Option<&str> {
    if let Some(path) = text.strip_prefix("rootdir:") {
        let path = path.trim();
        return (!path.contains(char::is_whitespace))
            .then(|| directory_label(path))
            .flatten();
    }
    let mut words = text.split_whitespace();
    let path = match words.next()? {
        "RUN" | "DEV" => {
            let version = words.next()?.strip_prefix('v')?;
            let mut parts = version.split('.');
            for _ in 0..3 {
                parts.next()?.parse::<u32>().ok()?;
            }
            if parts.next().is_some() {
                return None;
            }
            words.next()? // Vitest
        }
        _ => return None,
    };
    if words.next().is_some() {
        return None;
    }
    directory_label(path)
}

fn test_invocation(text: &str) -> bool {
    let mut words = text.split_whitespace();
    if !words.by_ref().take(3).any(|w| w.ends_with(['$', '%', '❯'])) {
        return false;
    }
    match words.next() {
        Some("pytest" | "vitest" | "jest") => true,
        Some("cargo" | "swift" | "go" | "npm" | "pnpm" | "yarn" | "bun") => {
            words.next() == Some("test")
        }
        _ => false,
    }
}

fn unique<'a>(mut names: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let first = names.next()?;
    names
        .all(|n| first.eq_ignore_ascii_case(n))
        .then_some(first)
}

fn chat_layout<'a>(
    bundle: &str,
    app: &str,
    rules: &'a AnchorRulesConfig,
) -> Option<&'a ChatLayout> {
    [bundle, app].into_iter().find_map(|key| {
        [&rules.wechat, &rules.dingtalk].into_iter().find(|layout| {
            layout
                .apps
                .iter()
                .any(|name| name.trim().eq_ignore_ascii_case(key))
        })
    })
}

pub(crate) fn active_layout<'a>(
    bundle: &str,
    app: &str,
    rules: &'a AnchorRulesConfig,
) -> Option<&'a ChatLayout> {
    let layout = chat_layout(bundle, app, rules)?;
    (layout.enabled && profile(bundle, app, rules) == OcrProfile::Chat).then_some(layout)
}

pub(crate) struct ChatPane<'a> {
    pub title: &'a str,
    pub original_title: &'a str,
    pub lines: Vec<String>,
    named: bool,
}

pub(crate) fn chat_pane<'a>(boxes: &'a [OcrBox], layout: &ChatLayout) -> Option<ChatPane<'a>> {
    if boxes.is_empty() || boxes.len() > 4096 {
        return None;
    }
    let (header, title) = crate::db::pane_header(boxes, Some(layout))?;
    if !reliable(header)
        || title.chars().count() > 64
        || header.x + header.w > layout.body_right as f32 + 0.001
    {
        return None;
    }
    let below = header.y + header.h;
    let mut body: Vec<_> = boxes
        .iter()
        .filter(|b| {
            b.x + 0.01 >= header.x
                && b.y >= below
                && b.x + b.w <= layout.body_right as f32 + 0.001
                && !b.text.trim().is_empty()
                && !layout
                    .ignore_lines
                    .iter()
                    .any(|t| b.text.trim().eq_ignore_ascii_case(t.trim()))
        })
        .collect();
    // Require evidence of a message. Keep lower-confidence lines alongside it
    // (short replies and numbers often score below 0.5).
    if !body.iter().any(|b| reliable(b) && b.y >= below + 0.02) {
        return None;
    }
    body.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let mut lines = Vec::new();
    for b in body {
        // WeChat may repeat the room name immediately below the member count.
        if b.y < below + header.h
            && (b.x - header.x).abs() < 0.01
            && b.text
                .chars()
                .filter(|c| c.is_alphanumeric())
                .eq(title.chars().filter(|c| c.is_alphanumeric()))
        {
            continue;
        }
        lines.push(b.text.trim().to_owned());
    }
    let named = title.starts_with('#')
        || title.ends_with(['群', '组'])
        || title != header.text.trim()
        || boxes
            .iter()
            .any(|b| b.y >= below && b.x + b.w < header.x && reliable(b) && b.text.trim() == title);
    Some(ChatPane {
        title,
        original_title: &header.text,
        lines,
        named,
    })
}

/// Return the anchor and optional pane text from the same layout decision.
/// The original OCR boxes remain available for frame replay.
pub(crate) fn parse(
    ctx: &ContextSnapshot,
    boxes: &[OcrBox],
    rules: &AnchorRulesConfig,
) -> (Option<String>, Option<String>) {
    let base = extract_context_anchor_with_rules(ctx, rules);
    if boxes.is_empty() || boxes.len() > 4096 {
        return (base, None);
    }
    let p = profile(&ctx.app_bundle_id, &ctx.app_name, rules);
    let fallback = base.as_deref().unwrap_or("");
    if p == OcrProfile::Chat {
        let generic = ctx
            .window_title
            .as_deref()
            .is_none_or(|t| t.trim().is_empty() || t.trim().eq_ignore_ascii_case(&ctx.app_name));
        let infer = generic && (fallback.starts_with("chat:") || fallback.starts_with("app:"));
        if let Some(layout) = chat_layout(&ctx.app_bundle_id, &ctx.app_name, rules) {
            if layout.enabled {
                if let Some(pane) = chat_pane(boxes, layout) {
                    let anchor = if infer && pane.named {
                        Some(format!("chat:{}:{}", ctx.app_name, pane.title))
                    } else {
                        base
                    };
                    return (
                        anchor,
                        Some(format!("{}\n{}", pane.title, pane.lines.join("\n"))),
                    );
                }
            }
        } else if infer {
            if let Some((header, title)) = crate::db::pane_header(boxes, None) {
                let clean_title = strip_member_count_suffix(title);
                let has_member_count = clean_title.len() < title.trim().len();
                let is_group_or_channel = clean_title.starts_with('#')
                    || clean_title.ends_with(['群', '组'])
                    || clean_title.ends_with("频道")
                    || clean_title.ends_with("团队")
                    || has_member_count;
                if reliable(header)
                    && is_group_or_channel
                    && is_plausible_im_peer_name(clean_title, &ctx.app_name)
                    && clean_title.chars().count() <= 64
                    && boxes.iter().any(|b| {
                        reliable(b) && b.x + 0.01 >= header.x && b.y >= header.y + header.h
                    })
                {
                    return (Some(format!("chat:{}:{clean_title}", ctx.app_name)), None);
                }
            }
        }
        return (base, None);
    }
    // Browser chrome is ambiguous. Require the actual URL and never trust a URL in page text.
    let assistant_web = p == OcrProfile::Browser
        && matches!(fallback, "domain:chatgpt.com" | "domain:claude.ai")
        && ctx
            .url
            .as_deref()
            .is_some_and(|u| u.starts_with("https://"));
    if !assistant_web && (!fallback.starts_with("app:") || ctx.url.is_some()) {
        return (base, None);
    }
    let candidates = boxes.iter().filter(|b| reliable(b));
    let name = match p {
        OcrProfile::Browser if !assistant_web => None,
        OcrProfile::Assistant | OcrProfile::Browser => {
            let (top, bottom) = if assistant_web {
                (0.08, 0.22)
            } else {
                (0., 0.12)
            };
            unique(
                candidates
                    .filter(|b| b.x >= 0.20 && (top..=bottom).contains(&b.y))
                    .filter_map(|b| project_label(b, boxes)),
            )
        }
        OcrProfile::Editor => unique(
            candidates
                .filter(|b| b.y <= 0.10)
                .filter_map(|b| editor(b.text.trim()).or_else(|| project_label(b, boxes))),
        ),
        OcrProfile::Terminal => unique(candidates.filter(|b| b.x < 0.18).filter_map(|b| {
            let text = b.text.trim();
            runner_root(text).or_else(|| {
                let name = prompt(text)?;
                (b.y >= 0.55 || test_invocation(text)).then_some(name)
            })
        })),
        _ => None,
    };
    (
        name.map(|n| format!("ocr-project:{}", n.to_lowercase()))
            .or(base),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn window(app: &str) -> ContextSnapshot {
        ContextSnapshot {
            is_locked: false,
            idle_seconds: 0.,
            app_bundle_id: format!("test.{app}"),
            app_name: app.to_owned(),
            window_title: Some(app.to_owned()),
            url: None,
            document_path: None,
            is_incognito: false,
            is_fullscreen: false,
            window_bounds: None,
        }
    }
    fn block(text: &str, x: f32, y: f32) -> OcrBox {
        OcrBox {
            text: text.into(),
            x,
            y,
            w: 0.08,
            h: 0.025,
            confidence: 1.,
        }
    }
    fn anchor(
        ctx: &ContextSnapshot,
        boxes: &[OcrBox],
        rules: &AnchorRulesConfig,
    ) -> Option<String> {
        parse(ctx, boxes, rules).0
    }
    fn read(ctx: &ContextSnapshot, boxes: &[OcrBox]) -> String {
        anchor(ctx, boxes, &AnchorRulesConfig::default()).unwrap()
    }

    #[test]
    fn assistant_headers_ignore_history_body_and_ambiguous_values() {
        for app in ["Claude", "Codex", "ChatGPT"] {
            let ctx = window(app);
            let mut boxes = vec![
                block("Project: sidebar", 0.02, 0.04),
                block("项目：订单系统", 0.33, 0.05),
                block("Project: other", 0.33, 0.25),
            ];
            assert_eq!(read(&ctx, &boxes), "ocr-project:订单系统");
            boxes.push(block("Workspace: unrelated", 0.52, 0.05));
            assert_eq!(read(&ctx, &boxes), format!("app:{app}"));
        }
        let ctx = window("Codex");
        let mut boxes = vec![block("Project：", 0.32, 0.04), block("Aurora", 0.40, 0.045)];
        assert_eq!(read(&ctx, &boxes), "ocr-project:aurora");
        boxes[1].confidence = 0.5;
        assert_eq!(read(&ctx, &boxes), "app:Codex");
        boxes[1].confidence = 1.;
        boxes[1].y = 0.08;
        assert_eq!(read(&ctx, &boxes), "app:Codex");
    }

    #[test]
    fn editor_and_terminal_use_distinct_regions_and_respect_overrides() {
        for app in ["Cursor", "Visual Studio Code"] {
            let mut ctx = window(app);
            let title = block(&format!("main.rs- aurora - {app}"), 0.31, 0.03);
            assert_eq!(
                read(&ctx, std::slice::from_ref(&title)),
                "ocr-project:aurora"
            );
            ctx.window_title = Some(format!("main.rs — other — {app}"));
            assert_eq!(read(&ctx, &[title]), "project:other");
        }
        for text in [
            "~/work/aurora % cargo test",
            "me@mac aurora % ls",
            "me@host:/opt/aurora$ ls",
        ] {
            let b = block(text, 0.01, 0.8);
            assert_eq!(
                read(&window("终端"), std::slice::from_ref(&b)),
                "ocr-project:aurora"
            );
            assert_eq!(read(&window("Other"), &[b]), "app:Other");
        }
        let rules: AnchorRulesConfig = toml::from_str(
            r#"[ocr_profiles]
"test.Custom"="terminal"
Custom="off"
Terminal="off""#,
        )
        .unwrap();
        let boxes = [block("~/work/aurora % ls", 0.02, 0.8)];
        assert_eq!(
            anchor(&window("Custom"), &boxes, &rules).unwrap(),
            "ocr-project:aurora"
        );
        assert_eq!(
            anchor(&window("Terminal"), &boxes, &rules).unwrap(),
            "app:Terminal"
        );
        assert!(toml::from_str::<AnchorRulesConfig>("[ocr_profiles]\nCustom='typo'").is_err());
        for bad in [
            "~/work/aurora a npm test",
            "cat /opt/aurora",
            "/Users/alice/ % ls",
            "~/work/src % ls",
        ] {
            assert_eq!(
                read(&window("Terminal"), &[block(bad, 0.01, 0.8)]),
                "app:Terminal"
            );
        }
    }

    #[test]
    fn scrolled_test_output_requires_a_consistent_explicit_directory() {
        let ctx = window("Terminal");
        for line in [
            "rootdir:/work/luna",
            "rootdir: /work/luna",
            "RUN v3.0.0 /work/luna",
            "~/work/luna % cargo test",
        ] {
            let frame = block(line, 0.02, 0.1);
            assert_eq!(read(&ctx, std::slice::from_ref(&frame)), "ocr-project:luna");
            assert_eq!(
                read(&ctx, &[frame, block("~/work/solar % ls", 0.02, 0.7)]),
                "app:Terminal"
            );
            assert_eq!(read(&ctx, &[block(line, 0.45, 0.1)]), "app:Terminal");
        }
        for line in [
            "~/work/luna % ls",
            "RUN v1 /work/luna",
            "rootdir: /Users/alice",
            "rootdir: ./luna",
            "rootdir: /work/../luna",
            "rootdir: /work/luna failed",
            "see rootdir: /work/luna",
        ] {
            assert_eq!(read(&ctx, &[block(line, 0.02, 0.1)]), "app:Terminal");
        }
    }

    #[test]
    fn browser_uses_real_origin_and_preserves_repository() {
        let mut ctx = window("Safari");
        let boxes = [block("Workspace: aurora", 0.25, 0.15)];
        for domain in ["chatgpt.com", "claude.ai"] {
            ctx.url = Some(format!("https://{domain}/chat/42"));
            assert_eq!(read(&ctx, &boxes), "ocr-project:aurora");
        }
        ctx.url = Some("https://claude.ai.example.org/".into());
        assert_eq!(read(&ctx, &boxes), "domain:claude.ai.example.org");
        ctx.url = Some("https://github.com/owner/other/issues/42".into());
        assert_eq!(read(&ctx, &boxes), "url:github.com/owner/other");
        ctx.url = None;
        assert_eq!(read(&ctx, &boxes), "app:Safari");
    }

    #[test]
    fn chats_require_a_separate_active_pane_and_never_become_projects() {
        for (app, title, room) in [
            ("微信", "订单研发群(12)", "订单研发群"),
            ("飞书", "项目组", "项目组"),
            ("Slack", "#release", "#release"),
        ] {
            let ctx = window(app);
            let mut boxes = vec![
                block("Search", 0.01, 0.04),
                block(title, 0.34, 0.04),
                block("家庭群", 0.01, 0.2),
                block("私人群", 0.01, 0.3),
                block("Project: other", 0.337, 0.3),
            ];
            assert_eq!(read(&ctx, &boxes), format!("chat:{app}:{room}"));
            boxes[1].text = "Alice".into();
            assert_eq!(read(&ctx, &boxes), format!("chat:{app}:{app}"));
            boxes[1].text = title.into();
            boxes[2].w = 0.6;
            assert_eq!(read(&ctx, &boxes), format!("chat:{app}:{app}"));
        }
    }

    #[test]
    fn chat_rules_follow_overrides_and_abstain_on_unconfirmed_layouts() {
        let ctx = window("Custom");
        let mut rules: AnchorRulesConfig = toml::from_str(
            r#"
            [dingtalk]
            apps = ["test.Custom"]
            header_x = [0.3, 0.6]
            body_right = 0.8
        "#,
        )
        .unwrap();
        let mut boxes = vec![
            block("消息", 0.03, 0.02),
            block("小明", 0.42, 0.07),
            block("小明", 0.10, 0.15),
            block("侧栏摘要", 0.15, 0.3),
            block("已读", 0.7, 0.4),
            block("资料面板", 0.88, 0.3),
            block("今天几点开会", 0.50, 0.3),
        ];
        assert_eq!(
            parse(&ctx, &boxes, &rules),
            (
                Some("chat:Custom:小明".into()),
                Some("小明\n今天几点开会".into())
            )
        );
        rules
            .ocr_profiles
            .insert("test.Custom".into(), OcrProfile::Off);
        assert!(parse(&ctx, &boxes, &rules).1.is_none());
        rules.ocr_profiles.clear();
        rules.dingtalk.enabled = false;
        assert!(parse(&ctx, &boxes, &rules).1.is_none());
        rules.dingtalk.enabled = true;
        assert!(parse(&ctx, &boxes[1..], &rules).1.is_none());
        boxes[3].w = 0.55;
        assert!(parse(&ctx, &boxes, &rules).1.is_none());
        boxes[3].w = 0.08;
        boxes[1].confidence = 0.3;
        assert!(parse(&ctx, &boxes, &rules).1.is_none());
        boxes[1].confidence = 1.;
        boxes.push(block("Keychain", 0.5, 0.3));
        boxes.push(block("Always Allow", 0.5, 0.4));
        assert!(parse(&ctx, &boxes, &rules).1.is_none());
    }

    // macOS Vision on synthetic 1600x1000 light and dark windows. The light
    // prompt lost its '%' and a split dark header read 'aurord'. Abstain on both.
    #[test]
    fn synthetic_vision_frames() {
        #[derive(serde::Deserialize)]
        struct Sample {
            app: String,
            url: Option<String>,
            dark: bool,
            boxes: Vec<OcrBox>,
            expected: String,
        }
        let cases: Vec<Sample> =
            serde_json::from_str(include_str!("../tests/fixtures/app_ocr_vision.json")).unwrap();
        assert_eq!(cases.len(), 10);
        for case in cases {
            let mut ctx = window(&case.app);
            ctx.url = case.url;
            assert_eq!(
                read(&ctx, &case.boxes),
                case.expected,
                "{} dark={}",
                case.app,
                case.dark
            );
        }
    }
}
