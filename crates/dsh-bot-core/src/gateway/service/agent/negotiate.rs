use super::*;

fn project_plan(parent: &str, name: &str) -> Result<Plan> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    ensure!(
        !stem.is_empty()
            && name.len() <= 128
            && name.trim() == name
            && !name.ends_with('.')
            && !name
                .chars()
                .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
            && !matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            && !["COM", "LPT"]
                .iter()
                .any(|p| stem
                    .strip_prefix(p)
                    .is_some_and(|s| s.chars().count() == 1 && s.chars().all(char::is_numeric))),
        "请提供一个有效的子目录名，不包含路径或保留名"
    );
    Ok(Plan {
        goal: format!("新建项目 {name}"),
        workspace: parent.into(),
        new_project: name.into(),
        permission: "workspace-write".into(),
        steps: vec!["只创建空目录，不调用 DSH".into()],
        checks: vec!["确认目录已创建".into()],
        ..Default::default()
    })
}

impl GatewayService {
    pub(super) async fn agent_projects(&self, key: &str, owner: &str) -> Vec<WorkspaceCandidate> {
        let mut all = self.collect_workspace_candidates().await;
        let tasks = self.agent.list(key, owner).unwrap_or_default();
        for t in tasks
            .iter()
            .rev()
            .filter(|t| t.state == "done" && !t.plan.new_project.is_empty())
        {
            let p = &t.plan;
            let child = t.project_parent.join(&p.new_project);
            if all.iter().any(|w| w.path == p.workspace)
                && std::fs::canonicalize(&p.workspace).ok().as_ref() == Some(&t.project_parent)
                && child.is_dir()
                && std::fs::canonicalize(&child).ok().as_ref() == Some(&child)
            {
                let path = Path::new(&p.workspace)
                    .join(&p.new_project)
                    .to_string_lossy()
                    .into_owned();
                if !all.iter().any(|w| same_directory(&w.path, &path)) {
                    all.push(WorkspaceCandidate {
                        id: None,
                        name: p.new_project.clone(),
                        path,
                        source: "agent".into(),
                    });
                }
            }
        }
        all
    }
    pub(super) async fn create_project(&self, t: &mut Task) -> Result<()> {
        let _lock = self.agent.apply.lock().await;
        self.validate_plan(t, &t.plan, true).await?;
        t.change("starting", "正在创建项目目录");
        self.store_task(t)?;
        let path = t.project_parent.join(&t.plan.new_project);
        match std::fs::create_dir(&path) {
            Ok(()) if path.is_dir() => t.change(
                "done",
                format!(
                    "已创建空目录 {}",
                    Path::new(&t.plan.workspace)
                        .join(&t.plan.new_project)
                        .display()
                ),
            ),
            Ok(()) => t.change("unknown", "未能核实新目录状态，请检查磁盘"),
            Err(e) => t.change("failed", format!("新建目录失败，未覆盖已有文件。{e}")),
        }
        Ok(())
    }
}

fn patched(plan: &Plan, patch: &Value) -> Result<Plan> {
    let mut base = json!(plan);
    let map = patch.as_object().context("无效的方案格式")?;
    for (k, v) in map {
        ensure!(base.get(k).is_some(), "方案字段不支持 {k}");
        if !v.is_null() {
            base[k] = v.clone();
        }
    }
    if base["workspace"] != plan.workspace && !map.contains_key("session") {
        base["session"] = json!("");
    }
    if base["model"] != plan.model && !map.contains_key("effort") {
        base["effort"] = json!("");
    }
    Ok(serde_json::from_value(base)?)
}
impl GatewayService {
    pub(super) async fn draft(
        &self,
        msg: &WeComInboundMessage,
        key: &str,
        args: &Value,
        create: bool,
    ) -> Result<Task> {
        let tasks = self.agent.list(key, &msg.user_id)?;
        let mut t = tasks
            .iter()
            .find(|t| t.editable())
            .cloned()
            .unwrap_or_else(|| Task {
                id: uid(),
                owner: msg.user_id.clone(),
                chat_key: key.into(),
                channel: msg.channel_id.clone(),
                chat: msg.chat_id.clone(),
                chat_type: msg.chat_type.clone(),
                created: now(),
                plan: Plan {
                    permission: "read-only".into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        let note = args["reply"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .context("请说明方案和建议")?;
        let plan = if create {
            let parent = args["parent"].as_str().context("缺少父目录")?;
            let name = args["name"].as_str().context("缺少项目名称")?;
            project_plan(parent, name)?
        } else {
            ensure!(
                t.plan.new_project.is_empty(),
                "当前是新建目录方案，请先处理这张卡片"
            );
            ensure!(
                args["plan"].get("newProject").is_none(),
                "创建项目请使用 create_project"
            );
            patched(&t.plan, &args["plan"])?
        };
        ensure!(
            t.version == 0 || create == !t.plan.new_project.is_empty(),
            "请先处理已有方案"
        );
        if create {
            ensure!(msg.attachments.is_empty(), "新目录不能附加文件")
        }
        if plan.workspace != t.plan.workspace {
            t.attachments.clear()
        }
        for a in &msg.attachments {
            let path = a.local_path.clone().context("附件未下载完成")?;
            if !t.attachments.contains(&path) {
                t.attachments.push(path)
            }
        }
        if create {
            ensure!(
                self.agent_projects(key, &msg.user_id)
                    .await
                    .iter()
                    .any(|p| p.path == plan.workspace),
                "仅允许在已知的项目或工作目录下创建"
            );
            t.project_parent = std::fs::canonicalize(&plan.workspace)?;
        }
        ensure!(!plan.workspace.trim().is_empty(), "请先查询并确认工作目录");
        self.validate_plan(&t, &plan, false).await?;
        t.revise(plan, note);
        if !t.plan.model.is_empty()
            && tasks
                .iter()
                .filter(|old| {
                    old.state == "done"
                        && old.plan.workspace == t.plan.workspace
                        && old.plan.model == t.plan.model
                        && old.plan.effort == t.plan.effort
                })
                .count()
                >= 2
        {
            t.preference = format!(
                "{} 优先使用 {} 强度 {}",
                t.plan.workspace,
                t.plan.model,
                or(&t.plan.effort, "默认")
            );
        }
        Ok(t)
    }
    pub(super) async fn validate_plan(&self, t: &Task, p: &Plan, run: bool) -> Result<()> {
        ensure!(
            p.parallel.is_empty()
                || ((2..=4).contains(&p.parallel.len())
                    && p.session.is_empty()
                    && p.parallel.iter().all(|g| !g.trim().is_empty())
                    && p.parallel.iter().collect::<HashSet<_>>().len() == p.parallel.len()),
            "并行任务需 2 至 4 个不同目标和独立新会话"
        );
        ensure!(
            !p.goal.trim().is_empty()
                && !p.steps.is_empty()
                && !p.checks.is_empty()
                && p.steps
                    .iter()
                    .chain(&p.checks)
                    .all(|s| !s.trim().is_empty()),
            "请补充目标、计划和验收条件"
        );
        let bot = self.execution_profile();
        ensure!(
            p.permission == "read-only"
                || (p.permission == "workspace-write"
                    && bot.permission_preset.as_str() != "read-only"),
            "执行权限不允许"
        );
        ensure!(
            matches!(
                p.effort.as_str(),
                "" | "low" | "medium" | "high" | "max" | "minimal" | "xhigh"
            ) && (!p.model.is_empty() || p.effort.is_empty()),
            "模型或强度未确定"
        );
        if !p.new_project.is_empty() {
            ensure!(
                bot.tool_groups.control
                    && *p == project_plan(&p.workspace, &p.new_project)?
                    && t.attachments.is_empty(),
                "新建目录的权限或计划有误"
            );
            ensure!(
                self.agent_projects(&t.chat_key, &t.owner)
                    .await
                    .iter()
                    .any(|w| w.path == p.workspace),
                "请选择已有项目或允许的父目录"
            );
            let parent = Path::new(&p.workspace);
            ensure!(
                std::fs::canonicalize(parent)? == t.project_parent
                    && parent.is_absolute()
                    && parent.is_dir()
                    && !parent.join(&p.new_project).try_exists()?,
                "父目录不可用或目标已存在"
            );
            return Ok(());
        }
        if run {
            ensure!(
                self.dsh.is_connected()
                    && bot.connector_id.as_deref() == Some("dsh")
                    && bot.tool_groups.control,
                "DSH 未连接或会话控制已禁用"
            );
        }
        if !p.workspace.is_empty() || run {
            let ws = self.agent_projects(&t.chat_key, &t.owner).await;
            ensure!(
                ws.iter().any(|w| w.path == p.workspace) && Path::new(&p.workspace).is_dir(),
                "请选择可用的本地工作目录"
            );
        }
        if !p.model.is_empty() && (self.dsh.is_connected() || run) {
            let ms = if run {
                self.dsh.models_catalog().await?
            } else {
                self.cached_models_catalog().await
            };
            ensure!(
                ms.iter()
                    .any(|m| format!("{}/{}", m.provider, m.model) == p.model),
                "模型不可用，请重新选择"
            );
        }
        if !p.session.is_empty() {
            ensure!(p.permission == "read-only", "写任务需要新建独立会话");
            ensure!(
                self.session_available(&t.chat_key, &p.session)
                    && self
                        .dsh
                        .session_activity()
                        .await?
                        .iter()
                        .any(|s| s.id == p.session
                            && !s.is_subagent
                            && !s.active
                            && s.cwd
                                .as_deref()
                                .is_some_and(|d| same_directory(d, &p.workspace))),
                "会话忙碌或与项目不匹配"
            );
        }
        Ok(())
    }
}
