use serde::{Deserialize, Serialize};

/// Risk classification for engineering actions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskAssessment {
    /// Routine coding, reading, searching, testing, or local branch editing.
    Routine,
    /// Requires explicit user approval via WeCom before execution.
    HighRisk {
        category: HighRiskCategory,
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HighRiskCategory {
    GitPush,
    DeleteBranchOrTag,
    DeleteFiles,
    MergeBranchOrPr,
    DestructiveGitReset,
}

impl HighRiskCategory {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::GitPush => "推送远端 (git push)",
            Self::DeleteBranchOrTag => "删除分支/标签",
            Self::DeleteFiles => "删除文件/目录",
            Self::MergeBranchOrPr => "合并分支 / PR",
            Self::DestructiveGitReset => "破坏性 Git 重置/清理",
        }
    }
}

/// Inspect a shell or git command and determine whether it must be gated by WeCom approval.
pub fn assess_command(command: &str) -> RiskAssessment {
    let lower = command.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return RiskAssessment::Routine;
    }

    // 1. Remote push (including force push / delete remote branch)
    if contains_token_pair(&lower, "git", "push") {
        let reason = if lower.contains("--force") || lower.contains(" -f") {
            "强制推送到远端仓库可能覆盖他人提交"
        } else if lower.contains("--delete") || lower.contains(" :") {
            "推送将删除远端分支或标签"
        } else {
            "将本地提交推送到远端仓库"
        };
        return RiskAssessment::HighRisk {
            category: HighRiskCategory::GitPush,
            reason: reason.into(),
        };
    }

    // 2. Merge branch / rebase / gh pr merge
    if contains_token_pair(&lower, "git", "merge")
        || contains_token_pair(&lower, "git", "rebase")
        || (lower.contains("gh ") && lower.contains("pr ") && lower.contains("merge"))
    {
        return RiskAssessment::HighRisk {
            category: HighRiskCategory::MergeBranchOrPr,
            reason: "合并分支或 Pull Request 会变更目标分支历史".into(),
        };
    }

    // 3. Delete local branch or tag
    if (contains_token_pair(&lower, "git", "branch")
        && (lower.contains(" -d") || lower.contains(" --delete")))
        || (contains_token_pair(&lower, "git", "tag") && lower.contains(" -d"))
    {
        return RiskAssessment::HighRisk {
            category: HighRiskCategory::DeleteBranchOrTag,
            reason: "删除 Git 分支或标签".into(),
        };
    }

    // 4. Destructive git reset / clean / checkout discard
    if (contains_token_pair(&lower, "git", "reset") && lower.contains("--hard"))
        || (contains_token_pair(&lower, "git", "clean") && lower.contains("-f"))
        || (contains_token_pair(&lower, "git", "checkout") && lower.contains(" -- "))
    {
        return RiskAssessment::HighRisk {
            category: HighRiskCategory::DestructiveGitReset,
            reason: "该 Git 操作会丢弃未提交改动或删除未跟踪文件".into(),
        };
    }

    // 5. File / directory deletions (Unix + Windows PowerShell/CMD + git rm)
    if contains_token_pair(&lower, "git", "rm")
        || has_leading_or_chained_cmd(&lower, &["rm", "del", "erase", "rmdir", "rd", "remove-item"])
    {
        return RiskAssessment::HighRisk {
            category: HighRiskCategory::DeleteFiles,
            reason: "删除工作区中的文件或目录".into(),
        };
    }

    RiskAssessment::Routine
}

fn contains_token_pair(lower: &str, first: &str, second: &str) -> bool {
    let tokens: Vec<&str> = lower
        .split(|c: char| c.is_whitespace() || matches!(c, '&' | '|' | ';' | '(' | ')'))
        .filter(|s| !s.is_empty())
        .collect();
    for (i, tok) in tokens.iter().enumerate() {
        let base = tok
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(tok)
            .trim_end_matches(".exe");
        if base == first {
            // Allow global git flags like `git -C path push`
            if tokens[i + 1..].iter().take(5).any(|t| *t == second) {
                return true;
            }
        }
    }
    false
}

fn has_leading_or_chained_cmd(lower: &str, names: &[&str]) -> bool {
    for segment in lower.split([';', '|', '&']) {
        let first = segment
            .trim()
            .split_whitespace()
            .next()
            .unwrap_or("")
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .trim_end_matches(".exe");
        if names.contains(&first) {
            return true;
        }
    }
    false
}

/// Format a concise, high-signal Chinese approval message for WeCom.
pub fn format_approval_prompt(
    action_label: &str,
    repo_or_dir: &str,
    command: &str,
    reason: &str,
) -> String {
    format!(
        "⚠️ **高风险操作审批**\n\
         - **操作类型**：{action_label}\n\
         - **作用目录**：`{repo_or_dir}`\n\
         - **拟执行命令**：`{command}`\n\
         - **风险说明**：{reason}\n\n\
         请直接回复 **同意**（放行）或 **拒绝**（拦截）。"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_high_risk_vs_routine() {
        assert!(matches!(
            assess_command("git push origin feature/x"),
            RiskAssessment::HighRisk {
                category: HighRiskCategory::GitPush,
                ..
            }
        ));
        assert!(matches!(
            assess_command("git -C C:\\repo branch -D old-branch"),
            RiskAssessment::HighRisk {
                category: HighRiskCategory::DeleteBranchOrTag,
                ..
            }
        ));
        assert!(matches!(
            assess_command("gh pr merge 42 --squash"),
            RiskAssessment::HighRisk {
                category: HighRiskCategory::MergeBranchOrPr,
                ..
            }
        ));
        assert!(matches!(
            assess_command("Remove-Item -Recurse -Force ./build"),
            RiskAssessment::HighRisk {
                category: HighRiskCategory::DeleteFiles,
                ..
            }
        ));
        assert_eq!(assess_command("cargo test --workspace"), RiskAssessment::Routine);
        assert_eq!(assess_command("git status && git diff --stat"), RiskAssessment::Routine);
    }
}
