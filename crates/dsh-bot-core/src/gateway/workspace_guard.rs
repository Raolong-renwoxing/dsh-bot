use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::bots::types::{BotProfile, ChatBinding, PermissionPresetId};
use crate::fs_util::{canonical_compare_string, is_path_inside_root, normalize_path};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceCandidate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub path: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSwitchCheck {
    pub resolved_path: String,
    pub allowed_without_confirm: bool,
    pub reason: String,
}

pub fn same_directory(a: &str, b: &str) -> bool {
    canonical_compare_string(Path::new(a)) == canonical_compare_string(Path::new(b))
}

pub fn resolve_effective_cwd(binding: Option<&ChatBinding>, bot: &BotProfile) -> String {
    binding
        .and_then(|b| b.override_cwd.as_deref())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| bot.default_cwd.as_deref().filter(|s| !s.trim().is_empty()))
        .map(str::to_string)
        .unwrap_or_else(|| {
            std::env::current_dir()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| ".".to_string())
        })
}

pub fn match_workspace_candidate<'a>(
    query: &str,
    candidates: &'a [WorkspaceCandidate],
) -> Option<&'a WorkspaceCandidate> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    candidates
        .iter()
        .find(|c| {
            c.name.to_lowercase() == q
                || c.id.as_deref().map(|i| i.to_lowercase() == q).unwrap_or(false)
                || same_directory(&c.path, query)
        })
        .or_else(|| {
            candidates
                .iter()
                .find(|c| c.name.to_lowercase().contains(&q) || c.path.to_lowercase().contains(&q))
        })
}

pub fn evaluate_workspace_switch(
    target_path: &str,
    registered_paths: &[String],
    allowed_roots: &[String],
) -> WorkspaceSwitchCheck {
    let norm = normalize_path(Path::new(target_path));
    let resolved_path = norm.to_string_lossy().to_string();

    if registered_paths.iter().any(|r| same_directory(r, &resolved_path)) {
        return WorkspaceSwitchCheck {
            resolved_path,
            allowed_without_confirm: true,
            reason: "已注册的 DSH 工作区".into(),
        };
    }
    for root in allowed_roots {
        if !root.trim().is_empty() && is_path_inside_root(&norm, Path::new(root)) {
            return WorkspaceSwitchCheck {
                resolved_path,
                allowed_without_confirm: true,
                reason: format!("位于白名单根目录 {root} 内"),
            };
        }
    }
    WorkspaceSwitchCheck {
        resolved_path,
        allowed_without_confirm: false,
        reason: "目标目录不在 DSH 已注册工作区或 allowedWorkspaceRoots 白名单内，需要用户确认".into(),
    }
}

pub fn is_permission_escalation(current: PermissionPresetId, next: PermissionPresetId) -> bool {
    next.rank() > current.rank()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_allowlist_and_escalation() {
        let roots = vec![if cfg!(windows) {
            r"E:\projects".to_string()
        } else {
            "/projects".to_string()
        }];
        let inside = if cfg!(windows) {
            r"e:\projects\demo"
        } else {
            "/projects/demo"
        };
        let outside = if cfg!(windows) {
            r"C:\Windows\System32"
        } else {
            "/etc"
        };
        assert!(evaluate_workspace_switch(inside, &[], &roots).allowed_without_confirm);
        assert!(!evaluate_workspace_switch(outside, &[], &roots).allowed_without_confirm);
        assert!(is_permission_escalation(
            PermissionPresetId::WorkspaceWrite,
            PermissionPresetId::DangerFullAccess
        ));
        assert!(!is_permission_escalation(
            PermissionPresetId::WorkspaceWrite,
            PermissionPresetId::ReadOnly
        ));
    }
}
