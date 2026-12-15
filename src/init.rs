use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

mod clients;
mod formats;
mod skills;

use clients::CLIENTS;
pub use clients::{client_next_step, normalize_client_id, SUPPORTED_CLIENT_IDS};
use formats::ConfigFormat;
pub use skills::{
    discover_installed_skills, install_skill, remove_skill, skill_path_for_client,
    skill_targets_for_clients, SkillTarget, CAPY_SKILL_MD,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentClientStatus {
    pub id: String,
    pub agent_name: String,
    pub config_path: PathBuf,
    pub detected: bool,
    pub mcp_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentInitOutcome {
    pub id: String,
    pub agent_name: String,
    pub config_path: PathBuf,
    pub detected: bool,
    /// One of: "configured", "would_configure", "revoked", "would_revoke",
    /// "already_disabled", "unchanged_enabled", "skipped_not_selected", "skipped_not_installed"
    pub action: String,
}

/// Parse a list of client specifiers (supporting comma-separated values) into canonical IDs.
pub fn parse_client_ids(raw_inputs: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in raw_inputs {
        for part in item.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some(canon) = normalize_client_id(trimmed) else {
                return Err(anyhow!(
                    "Unknown AI client '{}'. Supported clients: {}",
                    trimmed,
                    SUPPORTED_CLIENT_IDS.join(", ")
                ));
            };
            if seen.insert(canon) {
                out.push(canon.to_string());
            }
        }
    }
    Ok(out)
}

fn read_config(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(raw) => Ok(Some(raw)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Failed to read {}", path.display())),
    }
}

fn enabled(path: &Path, format: ConfigFormat) -> bool {
    read_config(path)
        .ok()
        .flatten()
        .and_then(|raw| format.entry(&raw).ok().flatten())
        == Some(true)
}

/// Inspect installed AI clients under `home_dir` without modifying any files.
pub fn discover_mcp_clients(home_dir: &Path) -> Vec<AgentClientStatus> {
    CLIENTS
        .iter()
        .map(|client| {
            let (config_path, detected) = client.locate(home_dir);
            AgentClientStatus {
                id: client.id.into(),
                agent_name: client.name.into(),
                mcp_enabled: enabled(&config_path, client.format),
                config_path,
                detected,
            }
        })
        .collect()
}

/// Only expose known Capy launch fields. Configured commands are never executed.
pub struct McpTarget {
    pub name: &'static str,
    pub config: PathBuf,
    pub command: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub issue: Option<&'static str>,
}

pub fn inspect_mcp_targets(home: &Path) -> Vec<McpTarget> {
    CLIENTS
        .iter()
        .filter_map(|client| {
            let (config, _) = client.locate(home);
            let mut target = McpTarget {
                name: client.name,
                config,
                command: None,
                data_dir: None,
                issue: None,
            };
            let entry = read_config(&target.config)
                .and_then(|raw| client.format.inspect(raw.as_deref().unwrap_or_default()));
            let entry = match entry {
                Ok(Some(entry)) if entry.enabled => entry,
                Ok(_) => return None,
                Err(_) => {
                    target.issue = Some("Cannot read or parse client configuration");
                    return Some(target);
                }
            };
            let command = entry.command.as_deref().map(Path::new);
            if !matches!(
                command.and_then(Path::file_name).and_then(|s| s.to_str()),
                Some("capy" | "capyd")
            ) {
                target.issue = Some("Custom or remote MCP command, check manually");
                return Some(target);
            }
            target.command = command.map(Path::to_owned);
            target.data_dir = entry.data_dir.map(PathBuf::from);
            let mut mcp = false;
            let mut args = entry.args.iter().map(String::as_str);
            while let Some(arg) = args.next() {
                match arg {
                    "mcp" => mcp = true,
                    "--data-dir" => target.data_dir = args.next().map(PathBuf::from),
                    "--config" => {
                        args.next();
                    }
                    _ if arg.starts_with("--data-dir=") => {
                        target.data_dir = Some(arg["--data-dir=".len()..].into())
                    }
                    _ => {}
                }
            }
            if !mcp {
                target.issue = Some("Missing mcp subcommand");
            }
            Some(target)
        })
        .collect()
}

struct Launch {
    command: String,
    args: Vec<String>,
}

impl Launch {
    fn new(bin: &Path, config: Option<&Path>, data: Option<&Path>) -> Result<Self> {
        let mut args = Vec::new();
        for (flag, path) in [("--config", config), ("--data-dir", data)] {
            if let Some(path) = path {
                args.push(flag.into());
                args.push(std::path::absolute(path)?.to_string_lossy().into_owned());
            }
        }
        args.push("mcp".into());
        Ok(Self {
            command: bin.to_string_lossy().into_owned(),
            args,
        })
    }
}

/// Generic stdio configuration for clients with an import or manual setup UI.
pub fn mcp_snippet(bin: &Path, config: Option<&Path>, data: Option<&Path>) -> Result<Value> {
    let launch = Launch::new(bin, config, data)?;
    Ok(json!({"mcpServers":{"capy":{"command":launch.command,"args":launch.args}}}))
}

/// Manually grant (`grant_ids`) or revoke (`revoke_ids`) Capy MCP Server access
/// for explicitly selected AI clients. Never modifies unselected clients.
pub fn configure_mcp_clients(
    home_dir: &Path,
    capy_bin: &Path,
    custom_config: Option<&Path>,
    custom_data_dir: Option<&Path>,
    grant_ids: &[String],
    revoke_ids: &[String],
    dry_run: bool,
) -> Result<Vec<AgentInitOutcome>> {
    let grant_set: BTreeSet<String> = parse_client_ids(grant_ids)?.into_iter().collect();
    let revoke_set: BTreeSet<String> = parse_client_ids(revoke_ids)?.into_iter().collect();

    if let Some(id) = grant_set.intersection(&revoke_set).next() {
        return Err(anyhow!(
            "Client '{}' cannot be both granted (--client) and revoked (--revoke) at the same time",
            id
        ));
    }

    let launch = Launch::new(capy_bin, custom_config, custom_data_dir)?;
    let mut outcomes = Vec::with_capacity(CLIENTS.len());
    let mut edits = Vec::new();

    // Validate all selected documents before changing any client.
    for client in CLIENTS {
        let (path, detected) = client.locate(home_dir);
        let grant = grant_set.contains(client.id);
        let action = if grant || revoke_set.contains(client.id) {
            reject_symlink_target(&path)?;
            let original = read_config(&path)?;
            let raw = original.as_deref().unwrap_or_default();
            let format = client.format;
            if !grant
                && format
                    .entry(raw)
                    .with_context(|| format!("Cannot inspect {}", path.display()))?
                    .is_none()
            {
                "already_disabled"
            } else {
                let updated = format
                    .edit(raw, grant.then_some(&launch))
                    .with_context(|| {
                        format!("Cannot update {} at {}", client.name, path.display())
                    })?;
                anyhow::ensure!(
                    format.entry(&updated)? == grant.then_some(true),
                    "Could not verify updated configuration for {}",
                    client.name
                );
                if !dry_run && raw != updated {
                    edits.push((path.clone(), original, updated));
                }
                match (grant, dry_run) {
                    (true, true) => "would_configure",
                    (false, true) => "would_revoke",
                    (true, false) => "configured",
                    (false, false) => "revoked",
                }
            }
        } else if enabled(&path, client.format) {
            "unchanged_enabled"
        } else if detected {
            "skipped_not_selected"
        } else {
            "skipped_not_installed"
        };
        outcomes.push(AgentInitOutcome {
            id: client.id.into(),
            agent_name: client.name.into(),
            config_path: path,
            detected,
            action: action.into(),
        });
    }

    for (path, original, updated) in edits {
        anyhow::ensure!(
            read_config(&path)? == original,
            "Config changed during update: {}",
            path.display()
        );
        if let Some(raw) = original {
            write_private_backup(&path, &raw)?;
        } else if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        write_config_atomic(&path, &updated)?;
    }
    Ok(outcomes)
}

fn reject_symlink_target(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(anyhow!(
            "Refusing to modify symlinked client config {}",
            path.display()
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("Failed to inspect {}", path.display())),
    }
}

fn write_private_backup(config_path: &Path, raw: &str) -> Result<()> {
    use std::io::Write;
    let bak_path = config_path.with_extension("capy.bak");
    reject_symlink_target(&bak_path)?;
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&bak_path)
            .with_context(|| format!("Failed to write backup {}", bak_path.display()))?
    };
    #[cfg(not(unix))]
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&bak_path)
        .with_context(|| format!("Failed to write backup {}", bak_path.display()))?;
    crate::config::set_private_file_perms(&bak_path);
    file.write_all(raw.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn write_config_atomic(config_path: &Path, content: &str) -> Result<()> {
    use std::io::Write;
    reject_symlink_target(config_path)?;
    #[cfg(unix)]
    let target_mode = {
        use std::os::unix::fs::PermissionsExt;
        fs::symlink_metadata(config_path)
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or(0o600)
    };
    let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = parent.join(format!(
        ".{}.capy.{}.{}.tmp",
        file_name,
        std::process::id(),
        nanos
    ));
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(target_mode)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp_path)
            .with_context(|| format!("Failed to create temporary file {}", tmp_path.display()))?
    };
    #[cfg(not(unix))]
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .with_context(|| format!("Failed to create temporary file {}", tmp_path.display()))?;
    if let Err(err) = file
        .write_all(content.as_bytes())
        .and_then(|_| file.sync_all())
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("Failed to write {}", config_path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(target_mode));
    }
    drop(file);
    if let Err(err) = fs::rename(&tmp_path, config_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("Failed to write {}", config_path.display()));
    }
    Ok(())
}
