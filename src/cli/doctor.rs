//! Read-only diagnostics. Never launch a program from PATH or a client config.
use super::access::{mcp_binary, stable_mcp_path};
use anyhow::{Context, Result};
use capy::{
    bridge::KeychainInteractionRequired,
    config::CapyPaths,
    daemon::{active_daemon_pid, DaemonStatusSnapshot},
    db::{is_plaintext_sqlite_file, CapyDb},
    init::{inspect_mcp_targets, McpTarget},
    mcp::{access_paused, load_mcp_verification},
    ui::{shorten_home, Report},
};
use memchr::memmem;
use serde::Serialize;
use std::{
    collections::HashMap,
    env, fs,
    io::Read,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn resolved(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn development(path: &Path) -> bool {
    path.parent()
        .is_some_and(|p| p.ends_with("target/debug") || p.ends_with("target/release"))
}

fn valid_version(s: &str) -> bool {
    let mut parts = s.split('.');
    (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    }) && parts.next().is_none()
        && s.len() <= 32
}

// Older Capy builds have no explicit marker. Recognize the embedded MCP handshake
// only when both adjacent protocol fields match. Unknown builds stay unknown.
fn embedded_version(bytes: &[u8]) -> Option<String> {
    for (start, end) in [
        ("CAPY_MCP_VERSION=", "\0"),
        ("listChangedserverInfo", "instructions"),
        ("listChangedserverInfoversion", "instructions"),
    ] {
        for offset in memmem::find_iter(bytes, start) {
            let suffix = &bytes[offset + start.len()..];
            let Some(len) = memmem::find(&suffix[..suffix.len().min(48)], end.as_bytes()) else {
                continue;
            };
            if let Ok(value) = std::str::from_utf8(&suffix[..len]) {
                if valid_version(value) {
                    return Some(value.to_owned());
                }
            }
        }
    }
    None
}

fn disk_version(path: &Path) -> Option<String> {
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(64 * 1024 * 1024).read_to_end(&mut bytes).ok()?;
    embedded_version(&bytes).or_else(|| {
        let pkg = path.parent()?.parent()?;
        let version = pkg.file_name()?.to_str()?;
        (pkg.parent()?.ends_with("Cellar/capy") && valid_version(version))
            .then(|| version.to_owned())
    })
}

#[derive(Default)]
struct Versions(HashMap<PathBuf, Option<String>>);

impl Versions {
    fn get(&mut self, path: &Path) -> Option<String> {
        self.0
            .entry(resolved(path))
            .or_insert_with_key(|p| disk_version(p))
            .clone()
    }
}

#[cfg(target_os = "macos")]
fn process_path(pid: i32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: proc_pidpath writes at most buf.len() bytes into this buffer.
    let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (len > 0).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..len as usize])))
}

#[cfg(not(target_os = "macos"))]
fn process_path(pid: i32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/exe")).ok()
}

fn silent_probe(path: &Path) -> &'static str {
    if !path.is_file() {
        return if matches!(path.try_exists(), Ok(false)) {
            "not_initialized"
        } else {
            "unavailable"
        };
    }
    let path = path.to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let status = match CapyDb::open_mcp_reader(&path) {
            Ok(_) if is_plaintext_sqlite_file(&path) => "plaintext",
            Ok(_) if env::var("CAPY_DB_KEY").is_ok_and(|k| !k.trim().is_empty()) => {
                "environment_key"
            }
            Ok(_) => "keychain_ok",
            Err(err) if err.is::<KeychainInteractionRequired>() => "keychain_denied",
            Err(_) => "unavailable",
        };
        let _ = tx.send(status);
    });
    rx.recv_timeout(Duration::from_secs(3)).unwrap_or("timeout")
}

#[derive(Serialize)]
struct Binary {
    path: PathBuf,
    version: Option<String>,
}

#[derive(Serialize)]
struct Client {
    name: &'static str,
    config: PathBuf,
    command: Option<PathBuf>,
    server: Option<Binary>,
    data_dir: Option<PathBuf>,
    issues: Vec<&'static str>,
}

// The signed app and the standalone MCP binary can belong to one installation.
fn install_bin_dir(bin: &Path) -> PathBuf {
    if bin.ends_with("Capy.app/Contents/MacOS/capyd") {
        let root = bin.ancestors().nth(4).expect("bundle suffix");
        if root.ends_with("libexec") {
            return root.parent().unwrap_or(root).join("bin");
        }
        return root.to_owned();
    }
    bin.parent().unwrap_or(bin).to_owned()
}

fn client_check(
    target: McpTarget,
    expected: &Path,
    daemon: Option<&Binary>,
    running_version: Option<&str>,
    data: &Path,
    default_data: &Path,
    versions: &mut Versions,
) -> Client {
    let mut result = Client {
        name: target.name,
        config: target.config,
        command: target.command,
        server: None,
        data_dir: None,
        issues: target.issue.into_iter().collect(),
    };
    let Some(command) = &result.command else {
        return result;
    };
    let dir = target.data_dir.unwrap_or_else(|| default_data.to_owned());
    if !dir.is_absolute() || resolved(&dir) != resolved(data) {
        result
            .issues
            .push("Check --data-dir or CAPY_DATA_DIR against the selected database");
    }
    result.data_dir = Some(dir);
    if !command.is_absolute() {
        result
            .issues
            .push("Relative command depends on the client's PATH or working directory");
        return result;
    }
    let path = resolved(command);
    if development(&path) || development(command) {
        result
            .issues
            .push("Development build may change on rebuild");
    }
    if stable_mcp_path(command).is_some() {
        result
            .issues
            .push("Version-specific Homebrew path will expire on upgrade");
    }
    if !executable(command) {
        result.issues.push("Command is missing or not executable");
        return result;
    }
    // capy mcp delegates to capyd beside the real CLI, including through symlinks.
    let sibling = path.with_file_name("capyd");
    let server = if path.ends_with("capy") && sibling.exists() {
        resolved(&sibling)
    } else {
        path
    };
    if !executable(&server) {
        result.issues.push("Sibling capyd is not executable");
    }
    let version = versions.get(&server);
    if let Some(d) = daemon {
        if install_bin_dir(&server) != install_bin_dir(&d.path) {
            result
                .issues
                .push("MCP and the active daemon use different installations");
        }
    } else if server != resolved(expected) {
        result
            .issues
            .push("MCP server differs from this installation");
    }
    if let Some(v) = &version {
        if let Some(active) = running_version {
            if v != active {
                result.issues.push("MCP version differs from the daemon");
            }
        } else if v != VERSION {
            result.issues.push("MCP version differs from the CLI");
        }
    } else {
        result
            .issues
            .push("Could not identify the MCP version without executing the command");
    }
    result.server = Some(Binary {
        path: server,
        version,
    });
    result
}

#[derive(Serialize)]
struct Diagnosis {
    cli: Binary,
    mcp: Binary,
    data_dir: PathBuf,
    daemon_pid: Option<i32>,
    daemon: Option<Binary>,
    daemon_reported_version: Option<String>,
    daemon_mcp_command: Option<PathBuf>,
    installations: Vec<Binary>,
    access_paused: bool,
    cli_database: &'static str,
    clients: Vec<Client>,
    last_servers: Vec<capy::mcp::McpClientActivity>,
    warnings: Vec<&'static str>,
}

fn inspect(paths: &CapyPaths) -> Result<Diagnosis> {
    let home = dirs::home_dir().context("Cannot resolve home directory")?;
    let cli = env::current_exe()?;
    let mcp = mcp_binary()?;
    let mut versions = Versions::default();
    let mut warnings = Vec::new();
    let mut installations = Vec::new();
    for dir in env::split_paths(&env::var_os("PATH").unwrap_or_default()) {
        let path = dir.join("capy");
        if dir.is_absolute()
            && executable(&path)
            && !installations
                .iter()
                .any(|b: &Binary| resolved(&b.path) == resolved(&path))
        {
            installations.push(Binary {
                version: versions.get(&path),
                path,
            });
        }
    }
    if installations.len() > 1 {
        warnings.push("Multiple Capy installations on PATH. Check which one starts the daemon.");
    }
    let daemon_pid = active_daemon_pid(&paths.pid_file);
    let daemon = daemon_pid.and_then(process_path).map(|path| Binary {
        version: versions.get(&path),
        path,
    });
    let daemon_reported_version = daemon_pid.and_then(|pid| {
        DaemonStatusSnapshot::read(&paths.data_dir)
            .filter(|s| s.pid == pid)?
            .version
            .filter(|v| valid_version(v))
    });
    let daemon_mcp_command = daemon.as_ref().and_then(|d| {
        let path = install_bin_dir(&d.path).join("capyd");
        executable(&path).then(|| stable_mcp_path(&path).unwrap_or(path))
    });
    if let Some(d) = &daemon {
        if install_bin_dir(&d.path) != install_bin_dir(&resolved(&mcp)) {
            warnings.push(
                "CLI and daemon use different installations. Check their paths before restarting.",
            );
        }
    }
    let running_version = daemon_reported_version
        .as_deref()
        .or_else(|| daemon.as_ref()?.version.as_deref());
    if running_version.is_some_and(|v| v != VERSION) {
        warnings
            .push("Daemon version differs from the CLI. Restart from the intended installation.");
    }
    let mcp_version = versions.get(&mcp);
    if !executable(&mcp) || mcp_version.as_deref().is_some_and(|v| v != VERSION) {
        warnings.push("Check that capy and capyd are installed together at the same version.");
    }
    let data_dir = std::path::absolute(&paths.data_dir)?;
    let default_data = CapyPaths::resolve(None, None)?.data_dir;
    let clients = inspect_mcp_targets(&home)
        .into_iter()
        .map(|t| {
            client_check(
                t,
                &mcp,
                daemon.as_ref(),
                running_version,
                &data_dir,
                &default_data,
                &mut versions,
            )
        })
        .collect::<Vec<_>>();
    if clients.iter().any(|c| !c.issues.is_empty()) {
        warnings.push("Review flagged configs. Use capy agents --snippet from the intended install with the same --data-dir, then reconnect the client.");
    }
    let access_paused = access_paused(&paths.db_file);
    let cli_database = if access_paused {
        "skipped_paused"
    } else {
        silent_probe(&paths.db_file)
    };
    let last_servers = load_mcp_verification(&paths.db_file).clients;
    match cli_database {
        "skipped_paused" => {
            warnings.push("MCP access is paused or unavailable. Check capy privacy.")
        }
        "not_initialized" => warnings.push("No database here. Check --data-dir or run capy setup."),
        "timeout" | "unavailable" => {
            warnings.push("Database check failed. Check the data directory and key source.")
        }
        "plaintext" => warnings.push("Database is unencrypted. Keychain was not tested."),
        _ => {}
    }
    if cli_database == "keychain_denied"
        || last_servers.iter().any(|s| s.keychain_denied_at.is_some())
    {
        warnings.push("Silent Keychain access denied. Check the login keychain and align the MCP installation and data directory. If the daemon is stopped, run capy start. Reconnect the client and retry.");
    }
    Ok(Diagnosis {
        cli: Binary {
            path: cli,
            version: Some(VERSION.into()),
        },
        mcp: Binary {
            path: mcp,
            version: mcp_version,
        },
        daemon_pid,
        daemon,
        daemon_reported_version,
        daemon_mcp_command,
        installations,
        data_dir,
        access_paused,
        cli_database,
        clients,
        last_servers,
        warnings,
    })
}

fn label(path: &Path) -> String {
    shorten_home(path)
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

fn binary(b: &Binary) -> String {
    format!(
        "{}  {}",
        b.version.as_deref().unwrap_or("unknown version"),
        label(&b.path)
    )
}

pub(super) fn run(paths: &CapyPaths, json: bool) -> Result<()> {
    let d = inspect(paths)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&d)?);
        return Ok(());
    }
    let mut r = Report::new("Capy Doctor", "Read-only checks");
    r.kv("CLI", &binary(&d.cli));
    r.kv("Local MCP", &binary(&d.mcp));
    r.kv("Data directory", &label(&d.data_dir));
    if let Some(pid) = d.daemon_pid {
        r.kv("Daemon PID", &pid.to_string());
        if let Some(b) = &d.daemon {
            r.kv("Daemon on disk", &binary(b));
        }
        if let Some(v) = &d.daemon_reported_version {
            r.kv("Running version", v);
        }
    } else {
        r.kv("Daemon", "stopped (saved history can still be queried)");
    }
    if d.installations.len() > 1 {
        r.section("Installations on PATH");
        for b in &d.installations {
            r.line(format!("  {}", binary(b)));
        }
    }
    r.section("Database access");
    r.kv(
        "AI queries",
        if d.access_paused {
            "paused or unavailable"
        } else {
            "enabled"
        },
    );
    r.kv("CLI silent read", &d.cli_database.replace('_', " "));
    r.line("  Keychain authorization can differ between the CLI and each MCP server.");
    for s in &d.last_servers {
        let name = s
            .client_name
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>();
        if let Some(v) = s.server_version.as_deref().filter(|v| valid_version(v)) {
            r.kv(&name, &format!("Last observed MCP {v}"));
        }
        if let Some(ts) = s.keychain_denied_at {
            r.kv(
                &name,
                &format!("Keychain denied at {}", super::fmt_local_ts(ts)),
            );
        }
    }
    r.section("MCP client configurations");
    if d.clients.is_empty() {
        r.line("  No enabled Capy entries found.");
    }
    for c in &d.clients {
        r.kv(c.name, &label(&c.config));
        if let Some(path) = &c.command {
            r.kv("  Command", &label(path));
        }
        if let Some(b) = &c.server {
            r.kv("  Server", &binary(b));
        }
        if let Some(dir) = &c.data_dir {
            r.kv("  Data", &label(dir));
        }
        for issue in &c.issues {
            r.line(format!("    ! {issue}"));
        }
    }
    if !d.warnings.is_empty() {
        r.section("Next steps");
        if let Some(command) = &d.daemon_mcp_command {
            r.kv("Daemon's MCP", &label(command));
        }
        for warning in d.warnings {
            r.line(format!("  • {warning}"));
        }
    }
    r.display("Capy Doctor")
}
