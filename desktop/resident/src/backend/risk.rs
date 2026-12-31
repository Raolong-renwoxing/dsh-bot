use crate::backend::models::HighRiskCategory;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RiskAssessment {
    Routine,
    HighRisk {
        category: HighRiskCategory,
        command_preview: String,
        reason: String,
    },
}

/// Inspect a command or natural-language instruction for high-risk git/file mutations.
pub fn assess_input(input: &str) -> RiskAssessment {
    let trimmed = input.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.is_empty() {
        return RiskAssessment::Routine;
    }

    if contains_token_pair(&lower, "git", "push")
        || lower.contains("推送到远端")
        || lower.contains("推送分支")
        || lower.contains("强推")
    {
        let reason = if lower.contains("--force") || lower.contains(" -f") || lower.contains("强推")
        {
            "强制推送到远端仓库可能覆盖他人提交"
        } else if lower.contains("--delete") {
            "推送将删除远端分支或标签"
        } else {
            "将本地提交推送到远端仓库"
        };
        let cmd = extract_command(trimmed);
        return RiskAssessment::HighRisk {
            category: HighRiskCategory::GitPush,
            command_preview: cmd,
            reason: reason.into(),
        };
    }

    if contains_token_pair(&lower, "git", "merge")
        || contains_token_pair(&lower, "git", "rebase")
        || (lower.contains("gh ") && lower.contains("pr ") && lower.contains("merge"))
        || lower.contains("合并分支")
        || lower.contains("合并 pr")
    {
        return RiskAssessment::HighRisk {
            category: HighRiskCategory::MergeBranchOrPr,
            command_preview: extract_command(trimmed),
            reason: "合并分支或 Pull Request 会变更目标分支历史".into(),
        };
    }

    if (contains_token_pair(&lower, "git", "branch")
        && (lower.contains(" -d") || lower.contains(" --delete")))
        || (contains_token_pair(&lower, "git", "tag") && lower.contains(" -d"))
        || lower.contains("删除分支")
    {
        return RiskAssessment::HighRisk {
            category: HighRiskCategory::DeleteBranchOrTag,
            command_preview: extract_command(trimmed),
            reason: "删除 Git 分支或标签，操作不可逆".into(),
        };
    }

    if (contains_token_pair(&lower, "git", "reset") && lower.contains("--hard"))
        || (contains_token_pair(&lower, "git", "clean") && lower.contains("-f"))
        || (contains_token_pair(&lower, "git", "checkout") && lower.contains(" -- "))
    {
        return RiskAssessment::HighRisk {
            category: HighRiskCategory::DestructiveGitReset,
            command_preview: extract_command(trimmed),
            reason: "该 Git 操作会丢弃未提交改动或删除未跟踪文件".into(),
        };
    }

    let delete = has_leading_or_chained_cmd(
        &lower,
        &["rm", "del", "erase", "rmdir", "rd", "remove-item"],
    );
    if delete || contains_token_pair(&lower, "git", "rm") {
        return RiskAssessment::HighRisk {
            category: HighRiskCategory::DeleteFiles,
            command_preview: if delete {
                trimmed.to_owned()
            } else {
                extract_command(trimmed)
            },
            reason: "删除工作区中的文件或目录，可能造成数据丢失".into(),
        };
    }

    RiskAssessment::Routine
}

// A risk description is not permission to synthesize a shell command.
fn extract_command(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    for (at, _) in lower.match_indices('g') {
        let command = &lower[at..];
        if ["git ", "git.exe ", "gh ", "gh.exe "]
            .iter()
            .any(|p| command.starts_with(p))
            && (at == 0
                || lower[..at]
                    .trim_end()
                    .ends_with(['，', '。', '：', '；', ':'])
                || lower[..at].trim_end().ends_with("执行")
                || lower[..at].trim_end().ends_with("运行"))
        {
            return raw[at..].to_owned();
        }
    }
    String::new()
}

fn contains_token_pair(lower: &str, first: &str, second: &str) -> bool {
    let tokens: Vec<&str> = lower
        // Chinese task descriptions commonly put the command directly after
        // punctuation. Check it before the model can rewrite or omit it.
        .split(|c: char| {
            c.is_whitespace()
                || matches!(c, '&' | '|' | ';' | '(' | ')' | '，' | '：' | '。' | '；' | '（' | '）')
        })
        .filter(|s| !s.is_empty())
        .collect();
    for (i, tok) in tokens.iter().enumerate() {
        let base = tok
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(tok)
            .trim_end_matches(".exe");
        if base == first && tokens[i + 1..].iter().take(5).any(|t| *t == second) {
            return true;
        }
    }
    false
}

#[cfg(test)]
#[test]
fn command_after_chinese_separator_requires_approval() {
    for separator in ["，", "：", "。", "；"] {
        let input = format!("在 rods-etl 新建会话{separator}git push origin fixture-only");
        assert!(matches!(
            assess_input(&input),
            RiskAssessment::HighRisk {
                category: HighRiskCategory::GitPush,
                command_preview,
                ..
            } if command_preview == "git push origin fixture-only"
        ));
    }
    assert_eq!(
        assess_input("比较 mygit push 和 git pushdown"),
        RiskAssessment::Routine
    );
}

fn has_leading_or_chained_cmd(lower: &str, names: &[&str]) -> bool {
    for segment in lower.split([';', '|', '&', '，', '：', '；', '\n']) {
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
