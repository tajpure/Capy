//! Embedded Capy Agent Skill installation and removal for supported AI clients.
use super::clients::CLIENTS;
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The canonical Capy Agent Skill embedded directly in the binary so setup works
/// offline without requiring `npx` or network access.
pub const CAPY_SKILL_MD: &str = include_str!("../../skills/capy/SKILL.md");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillTarget {
    pub client_id: &'static str,
    pub agent_name: &'static str,
    pub path: PathBuf,
    pub installed: bool,
    pub up_to_date: bool,
}

/// Relative path under `$HOME` for a client's global Capy `SKILL.md`, for clients
/// with a well-defined user-level Agent Skills directory.
fn relative_skill_path(client_id: &str) -> Option<&'static str> {
    match client_id {
        "claude-code" => Some(".claude/skills/capy/SKILL.md"),
        "codex" => Some(".codex/skills/capy/SKILL.md"),
        "cursor" => Some(".cursor/skills/capy/SKILL.md"),
        "antigravity" => Some(".agents/skills/capy/SKILL.md"),
        "gemini-cli" => Some(".gemini/skills/capy/SKILL.md"),
        "opencode" => Some(".config/opencode/skills/capy/SKILL.md"),
        "copilot-cli" => Some(".copilot/skills/capy/SKILL.md"),
        "windsurf" => Some(".codeium/windsurf/skills/capy/SKILL.md"),
        "cline" | "cline-cli" => Some(".cline/skills/capy/SKILL.md"),
        "roo-code" => Some(".roo/skills/capy/SKILL.md"),
        "kiro" => Some(".kiro/skills/capy/SKILL.md"),
        "goose" => Some(".config/goose/skills/capy/SKILL.md"),
        "qwen-code" => Some(".qwen/skills/capy/SKILL.md"),
        "kimi-cli" => Some(".kimi/skills/capy/SKILL.md"),
        "openclaw" => Some(".openclaw/skills/capy/SKILL.md"),
        "hermes" => Some(".hermes/skills/capy/SKILL.md"),
        "droid" => Some(".factory/skills/capy/SKILL.md"),
        "trae" | "trae-cn" | "trae-solo" | "trae-solo-cn" => Some(".trae/skills/capy/SKILL.md"),
        _ => None,
    }
}

pub fn skill_path_for_client(home: &Path, client_id: &str) -> Option<PathBuf> {
    relative_skill_path(client_id).map(|rel| home.join(rel))
}

fn inspect_target(client_id: &'static str, agent_name: &'static str, path: PathBuf) -> SkillTarget {
    let dir_is_symlink = path
        .parent()
        .and_then(|p| fs::symlink_metadata(p).ok())
        .is_some_and(|m| m.file_type().is_symlink());
    let file_exists = path.exists();
    let installed = file_exists || dir_is_symlink;
    let up_to_date = file_exists
        && fs::read_to_string(&path)
            .ok()
            .is_some_and(|body| body == CAPY_SKILL_MD);
    SkillTarget {
        client_id,
        agent_name,
        path,
        installed,
        up_to_date,
    }
}

/// Resolve deduplicated Agent Skill targets for the given client IDs.
pub fn skill_targets_for_clients(home: &Path, client_ids: &[String]) -> Vec<SkillTarget> {
    let mut seen_paths = BTreeSet::new();
    let mut out = Vec::new();
    for id in client_ids {
        let Some(client) = CLIENTS.iter().find(|c| c.id == id.as_str()) else {
            continue;
        };
        let Some(path) = skill_path_for_client(home, client.id) else {
            continue;
        };
        if seen_paths.insert(path.clone()) {
            out.push(inspect_target(client.id, client.name, path));
        }
    }
    out
}

/// Discover all installed Capy Agent Skill files across known client locations.
pub fn discover_installed_skills(home: &Path) -> Vec<SkillTarget> {
    let mut seen_paths = BTreeSet::new();
    let mut out = Vec::new();
    for client in CLIENTS {
        let Some(path) = skill_path_for_client(home, client.id) else {
            continue;
        };
        if !seen_paths.insert(path.clone()) {
            continue;
        }
        let target = inspect_target(client.id, client.name, path);
        if target.installed {
            out.push(target);
        }
    }
    out
}

/// Write the embedded Capy `SKILL.md` to `path`, creating parent directories as needed.
pub fn install_skill(path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .with_context(|| format!("Invalid skill path {}", path.display()))?;
    fs::create_dir_all(parent)
        .with_context(|| format!("Failed to create directory {}", parent.display()))?;
    fs::write(path, CAPY_SKILL_MD)
        .with_context(|| format!("Failed to write {}", path.display()))?;
    Ok(())
}

/// Remove an installed Capy Agent Skill cleanly.
///
/// If the `capy` skill folder is a symlink (for example, created by `npx skills`),
/// only the symlink is removed. Otherwise `SKILL.md` is deleted and the `capy`
/// directory is removed only if empty.
pub fn remove_skill(path: &Path) -> Result<bool> {
    let Some(capy_dir) = path.parent() else {
        return Ok(false);
    };
    if fs::symlink_metadata(capy_dir).is_ok_and(|m| m.file_type().is_symlink()) {
        fs::remove_file(capy_dir)
            .with_context(|| format!("Failed to remove skill symlink {}", capy_dir.display()))?;
        return Ok(true);
    }
    if !path.exists() {
        return Ok(false);
    }
    fs::remove_file(path).with_context(|| format!("Failed to remove {}", path.display()))?;
    let _ = fs::remove_dir(capy_dir);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("capy-skill-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn install_discover_and_remove_round_trip() {
        let home = temp_home("roundtrip");
        let ids = vec![
            "codex".to_string(),
            "claude-desktop".to_string(),
            "cline".to_string(),
            "cline-cli".to_string(),
        ];
        let targets = skill_targets_for_clients(&home, &ids);
        // claude-desktop has no skill path; cline and cline-cli deduplicate to one path.
        assert_eq!(targets.len(), 2);
        assert!(targets.iter().all(|t| !t.installed && !t.up_to_date));

        for t in &targets {
            install_skill(&t.path).unwrap();
        }
        let refreshed = skill_targets_for_clients(&home, &ids);
        assert!(refreshed.iter().all(|t| t.installed && t.up_to_date));
        assert_eq!(discover_installed_skills(&home).len(), 2);

        for t in &refreshed {
            assert!(remove_skill(&t.path).unwrap());
            assert!(!t.path.exists());
            assert!(!t.path.parent().unwrap().exists());
        }
        assert!(discover_installed_skills(&home).is_empty());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn remove_skill_keeps_non_empty_dir_and_unlinks_symlinks() {
        let home = temp_home("safe-remove");
        let codex = skill_path_for_client(&home, "codex").unwrap();
        install_skill(&codex).unwrap();
        let extra = codex.parent().unwrap().join("notes.txt");
        fs::write(&extra, "keep").unwrap();

        assert!(remove_skill(&codex).unwrap());
        assert!(!codex.exists());
        assert!(extra.exists());

        #[cfg(unix)]
        {
            let target_dir = home.join("external/capy");
            fs::create_dir_all(&target_dir).unwrap();
            fs::write(target_dir.join("SKILL.md"), CAPY_SKILL_MD).unwrap();
            let claude = skill_path_for_client(&home, "claude-code").unwrap();
            fs::create_dir_all(claude.parent().unwrap().parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&target_dir, claude.parent().unwrap()).unwrap();

            assert!(discover_installed_skills(&home)
                .iter()
                .any(|t| t.client_id == "claude-code"));
            assert!(remove_skill(&claude).unwrap());
            assert!(fs::symlink_metadata(claude.parent().unwrap()).is_err());
            assert!(target_dir.join("SKILL.md").exists());
        }

        let _ = fs::remove_dir_all(&home);
    }
}
