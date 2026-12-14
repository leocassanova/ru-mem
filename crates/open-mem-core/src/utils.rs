// =============================================================================
// open-mem (Rust) — Utilities: Retention & Worktree Detection
// Mirrors src/utils/retention.ts + src/utils/worktree.ts
// =============================================================================

use crate::repos::{ObservationRepo, PendingRepo};
use crate::config::OpenMemConfig;
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn enforce_retention(
    config: &OpenMemConfig,
    observations: &ObservationRepo,
    pending: &PendingRepo,
) -> Result<()> {
    if config.retention_days == 0 {
        return Ok(());
    }
    let del_obs = observations.delete_older_than(config.retention_days)?;
    let del_pend = pending.delete_completed_older_than(config.retention_days)?;
    if del_obs > 0 || del_pend > 0 {
        tracing::info!("[open-mem] Retention: deleted {} observations, {} pending messages", del_obs, del_pend);
    }
    Ok(())
}

pub fn resolve_worktree_root(project_dir: &Path) -> Option<PathBuf> {
    let common_res = Command::new("git")
        .args(["rev-parse", "--git-common-dir"])
        .current_dir(project_dir)
        .output();
    let output = match common_res {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => return None,
    };
    if output.is_empty() || output == ".git" {
        return None;
    }
    let git_dir_res = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(project_dir)
        .output();
    let git_dir = match git_dir_res {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => return None,
    };
    let resolved_common = project_dir.join(&output);
    let resolved_git_dir = project_dir.join(&git_dir);
    if resolved_common == resolved_git_dir {
        return None;
    }
    let parent = resolved_common.parent()?;
    if parent == resolved_common || parent.as_os_str() == "/" {
        return None;
    }
    Some(parent.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_worktree_root_non_git() {
        let tmp = std::env::temp_dir();
        assert!(resolve_worktree_root(&tmp).is_none());
    }
}
