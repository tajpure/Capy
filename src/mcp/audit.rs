use super::*;

/// Local references to evidence actually included in the response. Never
/// serialize the tool request, OCR, titles, URLs or snippets into the log.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReturnedSession {
    pub session_id: i64,
    pub app: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_tag: Option<u64>,
}

#[derive(Default)]
pub(super) struct Receipt {
    pub rows: Vec<ReturnedSession>,
}

/// Correlate a synthetic setup code with a returned slice, without logging
/// the code or fingerprinting arbitrary user content. Not authentication.
pub fn setup_tag(text: &str) -> Option<u64> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    text.split("CapyCheck")
        .skip(1)
        .filter_map(|tail| {
            let digits = tail.split_whitespace().next()?;
            if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let mut h = DefaultHasher::new();
            digits.hash(&mut h);
            Some(h.finish())
        })
        .last()
}

impl Receipt {
    pub fn add_text(&mut self, id: i64, app: &str, kind: &str, text: &str) {
        self.add(id, app, kind);
        self.rows.last_mut().unwrap().setup_tag = setup_tag(text);
    }

    pub fn add(&mut self, id: i64, app: &str, kind: &str) {
        self.rows.push(ReturnedSession {
            session_id: id,
            app: sanitize_label(&redact_secrets(app), 64),
            kind: kind.into(),
            setup_tag: None,
        });
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpAuditEntry {
    pub ts: i64,
    pub client: String,
    pub tool: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    // None indicates a pre-receipt client, distinct from a zero-result call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned: Option<Vec<ReturnedSession>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<usize>,
}

pub fn audit_log_path(db_path: &Path) -> PathBuf {
    db_path.with_extension("mcp-audit.jsonl")
}

pub fn record_mcp_audit(
    db_path: &Path,
    client_name: &str,
    tool_name: &str,
    args: &Value,
    ok: bool,
) {
    write_entry(db_path, client_name, tool_name, args, ok, None);
}

pub(super) fn write_entry(
    db_path: &Path,
    client_name: &str,
    tool_name: &str,
    args: &Value,
    ok: bool,
    output: Option<&ToolOutput>,
) {
    let path = audit_log_path(db_path);
    let Some(parent) = path.parent() else {
        return;
    };
    if !parent.is_dir()
        || matches!(fs::symlink_metadata(&path), Ok(m) if m.file_type().is_symlink())
    {
        return;
    }
    let target = args
        .get("session_id")
        .and_then(Value::as_i64)
        .map(|id| format!("session #{id}"))
        .or_else(|| {
            args.get("session_ids")
                .and_then(Value::as_array)
                .map(|arr| format!("{} sessions", arr.len()))
        })
        .or_else(|| {
            args.get("app")
                .or_else(|| args.get("source_app"))
                .or_else(|| args.get("app_name"))
                .and_then(Value::as_str)
                .map(|s| format!("app={}", sanitize_label(s, 32)))
        })
        .or_else(|| {
            args.get("date")
                .and_then(Value::as_str)
                .map(|s| format!("date={}", sanitize_label(s, 16)))
        });

    let entry = McpAuditEntry {
        ts: Local::now().timestamp(),
        client: sanitize_label(client_name, 64),
        tool: sanitize_label(tool_name, 64),
        ok,
        target,
        returned: output
            .map(|o| o.receipt.rows.clone())
            .or_else(|| (!ok).then(Vec::new)),
        status: if ok {
            output.map(|o| o.status().to_string())
        } else {
            Some("error".into())
        },
        images: output
            .map(|o| o.content.iter().filter(|b| b["type"] == "image").count())
            .or_else(|| (!ok).then_some(0)),
    };
    let Ok(line) = serde_json::to_string(&entry) else {
        return;
    };

    // Serialize rotation and append across clients. Never trim through a
    // separate path lookup or split an entry in the middle of a UTF-8 line.
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(mut file) = fs::OpenOptions::new()
        .read(true)
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
    else {
        return;
    };
    if file.lock().is_err() {
        return;
    }
    if file.metadata().is_ok_and(|m| m.len() > 64 * 1024) {
        let mut old = String::new();
        if file.read_to_string(&mut old).is_err() {
            return;
        }
        let start = old.len().saturating_sub(48 * 1024);
        let keep = old.as_bytes()[start..]
            .iter()
            .position(|b| *b == b'\n')
            .map_or("", |i| &old[start + i + 1..]);
        if file.set_len(0).is_err() || file.write_all(keep.as_bytes()).is_err() {
            return;
        }
    }
    let _ = writeln!(file, "{line}");
}

pub fn read_mcp_audit(db_path: &Path, limit: usize) -> Vec<McpAuditEntry> {
    let path = audit_log_path(db_path);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut entries: Vec<McpAuditEntry> = raw
        .lines()
        .filter_map(|l| serde_json::from_str::<McpAuditEntry>(l).ok())
        .collect();
    entries.reverse();
    entries.truncate(limit.clamp(1, 200));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_entries_and_utf8_rotation_preserve_receipts_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "capy-receipts-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        ));
        fs::create_dir(&dir).unwrap();
        let db = dir.join("history.db");
        let path = audit_log_path(&db);
        let args = json!({"query":"PRIVATE_QUERY","topic":"PRIVATE_TOPIC"});
        let mut out = text_content("PRIVATE_BODY".into());
        out.receipt.add(42, "文本编辑", "snippet");
        out.content
            .push(json!({"type":"image","data":"PRIVATE_IMAGE"}));
        write_entry(&db, "测试", "query_sessions", &args, true, Some(&out));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let row = fs::read_to_string(&path).unwrap();
        fs::write(&path, row.repeat(500)).unwrap();
        write_entry(&db, "测试", "query_sessions", &args, true, Some(&out));
        let compact = fs::read_to_string(&path).unwrap();
        assert!(compact.len() < 64 * 1024 && !compact.contains("PRIVATE"));
        for line in compact.lines() {
            let entry: McpAuditEntry = serde_json::from_str(line).unwrap();
            assert_eq!(entry.images, Some(1));
            assert_eq!(entry.returned.unwrap()[0].session_id, 42);
        }
        let old: McpAuditEntry =
            serde_json::from_value(json!({"ts":0,"client":"old","tool":"read_session","ok":true}))
                .unwrap();
        assert!(old.returned.is_none() && old.images.is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
