use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const TEST_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("capy-uninstall-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn data(&self) -> PathBuf {
        self.0.join(".local/share/capy")
    }

    fn config(&self) -> PathBuf {
        self.0.join(".config/capy/config.toml")
    }

    fn write(&self, rel: &str, body: &str) -> PathBuf {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, body).unwrap();
        path
    }

    /// A data dir that looks like Capy's, plus a config file.
    fn seed_capy(&self) {
        self.write(".local/share/capy/capy.db", "x");
        self.write(".local/share/capy/chunks/2026-12-14/a.bin", "x");
        self.write(".config/capy/config.toml", "retention_days = 7\n");
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_capy"))
            .env("HOME", &self.0)
            .env("CAPY_DB_KEY", TEST_KEY)
            .env_remove("CAPY_CONFIG_PATH")
            .env_remove("CAPY_DATA_DIR")
            .args(args)
            .output()
            .unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn json(out: &Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn mcp_entry_present(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|raw| raw.contains("\"capy\""))
}

#[test]
fn dry_run_changes_nothing() {
    let home = Home::new("dry");
    home.seed_capy();
    let claude = home.write(
        ".claude.json",
        r#"{"mcpServers":{"capy":{"command":"/x/capyd","args":["mcp"]}}}"#,
    );

    let before = fs::read_to_string(&claude).unwrap();
    let report = json(&home.run(&["uninstall", "--purge", "--dry-run", "--json"]));
    assert_eq!(report["dry_run"], true);
    assert_eq!(report["data_removed"], false);
    assert_eq!(report["config_removed"], false);
    assert!(report["revoked_clients"].as_array().unwrap().is_empty());
    assert!(home.data().join("capy.db").exists());
    assert!(home.config().exists());
    assert_eq!(fs::read_to_string(claude).unwrap(), before);
}

#[test]
fn default_uninstall_keeps_history_and_config() {
    let home = Home::new("keep");
    home.seed_capy();
    let report = json(&home.run(&["uninstall", "--yes", "--json"]));
    assert_eq!(report["purge"], false);
    assert_eq!(report["data_removed"], false);
    assert_eq!(report["keychain_key"], "kept");
    assert!(home.data().join("capy.db").exists());
    assert!(home.config().exists());
    let steps = report["manual_steps"].to_string();
    assert!(steps.contains("--purge") && steps.contains("Screen Recording"));
}

#[test]
fn purge_deletes_data_and_config_but_skips_keychain_when_env_key_is_used() {
    let home = Home::new("purge");
    home.seed_capy();
    let report = json(&home.run(&["uninstall", "--purge", "--yes", "--json"]));
    assert_eq!(report["data_removed"], true);
    assert_eq!(report["config_removed"], true);
    assert_eq!(report["keychain_key"], "skipped_env_key");
    assert!(!home.data().exists());
    assert!(!home.config().exists());
    assert!(
        !home.0.join(".config/capy").exists(),
        "empty config dir is removed"
    );
}

#[test]
fn removes_only_the_capy_entry_from_ai_client_configs() {
    let home = Home::new("clients");
    let cursor = home.write(
        ".cursor/mcp.json",
        r#"{"mcpServers":{"capy":{"command":"/x/capyd","args":["mcp"]},"other":{"command":"keep-me"}}}"#,
    );
    assert!(mcp_entry_present(&cursor));
    let report = json(&home.run(&["uninstall", "--yes", "--json"]));
    assert!(report["revoked_clients"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n.as_str().unwrap().contains("Cursor")));
    let after = fs::read_to_string(&cursor).unwrap();
    assert!(!after.contains("\"capy\""), "{after}");
    assert!(after.contains("keep-me"), "{after}");
}

#[test]
fn refuses_to_delete_a_directory_that_is_not_a_capy_data_dir() {
    let home = Home::new("guard");
    let stray = home.write("Documents/important.txt", "precious");
    let out = home.run(&[
        "--data-dir",
        home.0.join("Documents").to_str().unwrap(),
        "uninstall",
        "--purge",
        "--yes",
    ]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("does not look like a Capy data directory")
    );
    assert!(stray.exists());
}

#[test]
fn non_interactive_runs_need_yes() {
    let home = Home::new("yes");
    home.seed_capy();
    for args in [
        &["uninstall"][..],
        &["uninstall", "--purge"],
        &["uninstall", "--json"],
    ] {
        let out = home.run(args);
        assert!(!out.status.success(), "{args:?}");
    }
    assert!(home.data().join("capy.db").exists());
}

#[test]
fn removes_installed_agent_skills_and_respects_dry_run() {
    let home = Home::new("skills");
    let skill = home.write(".codex/skills/capy/SKILL.md", capy::init::CAPY_SKILL_MD);
    assert!(skill.exists());

    let dry = json(&home.run(&["uninstall", "--dry-run", "--json"]));
    assert!(dry["removed_skills"].as_array().unwrap().is_empty());
    assert!(skill.exists());

    let report = json(&home.run(&["uninstall", "--yes", "--json"]));
    assert_eq!(report["removed_skills"].as_array().unwrap().len(), 1);
    assert!(!skill.exists());
    assert!(!skill.parent().unwrap().exists());
}

#[test]
fn keychain_delete_of_an_unknown_account_is_a_harmless_no_op() {
    // Exercises the Security.framework FFI without touching any real Capy key.
    // Sandboxed runners without Keychain access report errSecParam (-50) instead.
    let account = format!("capy-test-nonexistent-{}", std::process::id());
    match capy::db::delete_db_key(&account) {
        Ok(deleted) => assert!(!deleted),
        Err(err) => assert!(err.to_string().contains("-50"), "{err:#}"),
    }
}
