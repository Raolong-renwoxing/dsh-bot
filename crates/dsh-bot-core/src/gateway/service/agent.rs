use super::*;
use anyhow::{bail, ensure, Context};
use rusqlite::{params, Connection, OptionalExtension};
mod model;
mod native;
mod rig_control;
#[cfg(test)]
mod native_tests;
mod negotiate;
mod runtime;
#[cfg(test)]
mod tests;
mod tools;
mod worker;
mod workspace;
use model::Profile;

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Plan {
    pub goal: String,
    pub workspace: String,
    pub new_project: String,
    pub session: String,
    pub title: String,
    pub model: String,
    pub effort: String,
    pub permission: String,
    pub constraints: String,
    pub steps: Vec<String>,
    pub checks: Vec<String>,
    pub parallel: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub version: i64,
    pub state: String,
    pub plan: Plan,
    pub chat_key: String,
    pub owner: String,
    pub channel: String,
    pub chat: String,
    pub chat_type: String,
    pub created: String,
    pub updated: String,
    pub note: String,
    pub events: Vec<String>,
    pub output: String,
    pub diff: String,
    pub files: Vec<String>,
    pub run: String,
    pub sid: String,
    pub copy: String,
    pub attempts: u8,
    pub attachments: Vec<String>,
    pub history: Vec<Plan>,
    pub origin: String,
    pub project_parent: PathBuf,
    pub review: String,
    pub reports: Vec<String>,
    pub preference: String,
}
impl Task {
    fn editable(&self) -> bool {
        matches!(self.state.as_str(), "draft" | "ready")
    }
    fn active(&self) -> bool {
        matches!(
            self.state.as_str(),
            "starting" | "running" | "review" | "stopping" | "applying"
        )
    }
    fn change(&mut self, state: &str, note: impl Into<String>) {
        self.state = state.into();
        self.note = note.into();
        self.events.push(format!(
            "{}  {}",
            chrono::Local::now().format("%H:%M:%S"),
            self.note
        ));
    }
    fn revise(&mut self, p: Plan, note: &str) {
        if self.plan != p && !self.plan.goal.is_empty() {
            self.history.push(self.plan.clone());
            self.preference.clear();
        }
        self.plan = p;
        self.change("draft", note);
    }
    fn summary(&self) -> String {
        let p = &self.plan;
        if !p.new_project.is_empty() {
            return format!(
                "**{}**\n\n只创建空目录 `{}`，不调用 DSH，不覆盖已有文件。",
                p.goal,
                Path::new(&p.workspace).join(&p.new_project).display()
            );
        }
        format!("**{}**\n\n项目：{}\n会话：{}\nDSH 模型：{} · 强度：{}\n权限：{}\n计划：{}\n验收：{}\n约束：{}\n{}{}",
          p.goal,or(&p.workspace,"待选择"),if p.session.is_empty(){format!("新建 · {}",or(&p.title,&p.goal))}else{format!("续用 · {}",p.title)},
          or(&p.model,"跟随 DSH 默认"),or(&p.effort,"默认"),if p.permission=="read-only"{"只读"}else{"工作区内修改"},
          if p.parallel.is_empty(){p.steps.join(" → ")}else{format!("并行执行 {}；各自按以下步骤处理：{}",p.parallel.join("、"),p.steps.join(" → "))},p.checks.join("、"),or(&p.constraints,"遵守项目约定"),
          if p.permission=="workspace-write"{"独立副本，验证后自动合回。"}else{""},
          if self.attachments.is_empty(){String::new()}else{format!("附带 {} 个文件。",self.attachments.len())})
    }
}
fn or<'a>(v: &'a str, alt: &'a str) -> &'a str {
    if v.is_empty() {
        alt
    } else {
        v
    }
}
fn uid() -> String {
    Uuid::new_v4().simple().to_string()
}
fn now() -> String {
    Utc::now().to_rfc3339()
}

pub(super) struct AgentStore {
    native_turns: Mutex<HashMap<String, native::NativeTurn>>,
    db: Mutex<Connection>,
    activity: Mutex<HashMap<(String, String), String>>,
    pub(super) apply: tokio::sync::Mutex<()>,
    lanes: Mutex<HashMap<(String, String), Arc<tokio::sync::Mutex<()>>>>,
    pub(super) pending: Mutex<HashMap<String, worker::Turn>>,
}
impl AgentStore {
    pub(super) fn open(dir: &Path, cfg: &TranslatorConfig) -> Result<Self> {
        let db = Connection::open(dir.join("agent.sqlite3"))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
          CREATE TABLE IF NOT EXISTS tasks(id TEXT PRIMARY KEY,scope TEXT,owner TEXT,version INTEGER,body TEXT);
          CREATE INDEX IF NOT EXISTS task_scope ON tasks(scope,owner);
          CREATE TABLE IF NOT EXISTS messages(n INTEGER PRIMARY KEY,scope TEXT,owner TEXT,mid TEXT,role TEXT,text TEXT,ts TEXT, UNIQUE(scope,owner,mid));
          CREATE TABLE IF NOT EXISTS settings(k TEXT PRIMARY KEY,v TEXT);")?;
        db.execute_batch(native::SCHEMA)?;
        let s = Self {
            native_turns: Default::default(),
            db: Mutex::new(db),
            activity: Default::default(),
            apply: Default::default(),
            lanes: Default::default(),
            pending: Default::default(),
        };
        if s.get("profiles")?.is_none() && !cfg.base_url.is_empty() {
            s.set("profiles", &json!([Profile::legacy(cfg)]))?;
        }
        Ok(s)
    }
    pub(super) fn recover(&self) -> Result<()> {
        for mut t in self.all()? {
            if t.active() {
                t.change("unknown", "程序重启，原执行状态待核对。未自动重发或写回。");
                self.save(&mut t)?;
            }
        }
        Ok(())
    }
    fn get(&self, key: &str) -> Result<Option<Value>> {
        let v: Option<String> = self
            .db
            .lock()
            .unwrap()
            .query_row("SELECT v FROM settings WHERE k=?", [key], |r| r.get(0))
            .optional()?;
        Ok(v.map(|s| serde_json::from_str(&s)).transpose()?)
    }
    fn set(&self, key: &str, v: &Value) -> Result<()> {
        self.db.lock().unwrap().execute(
            "INSERT OR REPLACE INTO settings VALUES(?,?)",
            params![key, v.to_string()],
        )?;
        Ok(())
    }
    fn list(&self, key: &str, user: &str) -> Result<Vec<Task>> {
        let db = self.db.lock().unwrap();
        let mut st = db.prepare(
            "SELECT body FROM tasks WHERE (?1='' OR (scope=?1 AND owner=?2)) ORDER BY rowid DESC",
        )?;
        let rows = st.query_map(params![key, user], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    fn all(&self) -> Result<Vec<Task>> {
        self.list("", "")
    }
    fn load(&self, id: &str) -> Result<Task> {
        let body: String = self
            .db
            .lock()
            .unwrap()
            .query_row("SELECT body FROM tasks WHERE id=?", [id], |r| r.get(0))
            .context("任务不存在")?;
        Ok(serde_json::from_str(&body)?)
    }
    // Every state transition consumes one version, including stop and approval.
    fn save(&self, t: &mut Task) -> Result<()> {
        let mut next = t.clone();
        next.version += 1;
        next.updated = now();
        let data = serde_json::to_string(&next)?;
        let db = self.db.lock().unwrap();
        let n = if t.version == 0 {
            db.execute(
                "INSERT OR IGNORE INTO tasks VALUES(?,?,?,?,?)",
                params![t.id, t.chat_key, t.owner, next.version, data],
            )?
        } else {
            db.execute(
                "UPDATE tasks SET body=?,version=? WHERE id=? AND version=?",
                params![data, next.version, t.id, t.version],
            )?
        };
        ensure!(n == 1, "方案已经更新或处理，请使用最新卡片");
        *t = next;
        Ok(())
    }
    // Atomically consume the authorized version and reserve one session per independent goal.
    fn start_batch(&self, mut t: Task) -> Result<Vec<Task>> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        let mut jobs = Vec::new();
        let goals = std::mem::take(&mut t.plan.parallel);
        let parent = t.id.clone();
        let parallel = !goals.is_empty();
        let goals = if parallel {
            goals
        } else {
            vec![t.plan.goal.clone()]
        };
        for (i, goal) in goals.into_iter().enumerate() {
            let mut job = t.clone();
            if parallel {
                job.history.push(t.plan.clone());
                job.plan.title = summarize_task(&goal);
                job.plan.goal = goal;
            }
            if i == 0 {
                job.version += 1;
                job.updated = now();
                ensure!(
                    tx.execute(
                        "UPDATE tasks SET version=?,body=? WHERE id=? AND version=?",
                        params![job.version, serde_json::to_string(&job)?, parent, t.version]
                    )? == 1,
                    "卡片已使用"
                );
            } else {
                job.id = uid();
                job.origin = parent.clone();
                job.created = now();
                job.updated = now();
                job.version = 1;
                tx.execute(
                    "INSERT INTO tasks VALUES(?,?,?,?,?)",
                    params![
                        job.id,
                        job.chat_key,
                        job.owner,
                        job.version,
                        serde_json::to_string(&job)?
                    ],
                )?;
            }
            jobs.push(job);
        }
        tx.commit()?;
        Ok(jobs)
    }
    fn message(&self, key: &str, user: &str, id: &str, role: &str, body: &str) -> Result<bool> {
        Ok(self.db.lock().unwrap().execute(
            "INSERT OR IGNORE INTO messages(scope,owner,mid,role,text,ts) VALUES(?,?,?,?,?,?)",
            params![key, user, id, role, body, now()],
        )? == 1)
    }
    fn context(&self, key: &str, user: &str) -> Result<Vec<Value>> {
        self.history(key,user,false)
    }
    fn history(&self, key: &str, user: &str, include_native:bool) -> Result<Vec<Value>> {
        let db = self.db.lock().unwrap();
        let mut st=db.prepare("SELECT role,text,ts,mid FROM messages WHERE scope=? AND owner=? AND (? OR NOT EXISTS(SELECT 1 FROM main_history h WHERE h.n=messages.n)) ORDER BY n DESC LIMIT 100")?;
        let rows=st.query_map(params![key,user,include_native],|r|Ok(json!({"role":r.get::<_,String>(0)?,"text":r.get::<_,String>(1)?,"ts":r.get::<_,String>(2)?,"id":r.get::<_,String>(3)?})))?;
        let mut v = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        v.reverse();
        Ok(v)
    }
}

impl GatewayService {
    fn store_task(&self, t: &mut Task) -> Result<()> {
        self.agent.save(t)?;
        self.notify_state_changed("task-updated");
        Ok(())
    }
    pub(super) async fn agent_quote(
        self: &Arc<Self>,
        msg: &WeComInboundMessage,
        key: &str,
        ch: &Arc<WeComChannel>,
    ) -> bool {
        let Some(short) = msg
            .quote_text
            .as_deref()
            .and_then(|q| q.strip_prefix("【DSH Bot · "))
            .and_then(|s| s.split_once('】'))
            .map(|x| x.0)
        else {
            return false;
        };
        let tasks = self.agent.list(key, &msg.user_id).unwrap_or_default();
        let matches: Vec<_> = tasks
            .iter()
            .filter(|t| short.len() == 8 && t.id.starts_with(short))
            .collect();
        if matches.len() != 1 || tasks.iter().any(Task::editable) {
            self.reply_control(
                msg,
                key,
                ch,
                "无法唯一确定任务或已有草案，请先处理当前方案。",
            )
            .await;
            return true;
        }
        let t = matches[0];
        if let Err(e) = self
            .act(msg, ch, t.clone(), t.version, "resume", None)
            .await
        {
            self.reply_control(msg, key, ch, &e.to_string()).await;
        } else if !msg.text.trim().is_empty() {
            self.agent_input(msg, key, ch).await;
        }
        true
    }
    pub(super) fn agent_owner(&self, sid: Option<&str>) -> Option<Task> {
        let pending = self.agent.pending.lock().unwrap();
        self.agent.load(&pending.get(sid?)?.id).ok()
    }
    pub(super) fn has_draft(&self, key: &str, user: &str) -> bool {
        self.agent
            .list(key, user)
            .is_ok_and(|ts| ts.iter().any(Task::editable))
    }
    pub(super) fn agent_timeout(&self) -> Option<u64> {
        self.agent.model().map(|p| p.timeout.clamp(5, 180) * 3000)
    }
    pub async fn agent_sessions(&self) -> Value {
        let key = self.desktop_chat_key();
        let (_, sessions, _) = self.route_candidates(&key).await;
        json!(sessions
            .iter()
            .map(|s| json!({"id":s.id,"title":s.title,"cwd":s.cwd}))
            .collect::<Vec<_>>())
    }
    pub fn agent_tasks(&self) -> Result<Value> {
        let (_, _, user) = self.desktop_target();
        let key = self.desktop_chat_key();
        let mut tasks = self.agent.list(&key, &user)?;
        for t in &mut tasks {
            t.history.clear();
            t.reports.clear();
            t.diff.clear();
            t.output.clear();
            t.events.clear();
        }
        let project=self.main_project(&key);
        Ok(
            json!({"chatKey":key,"tasks":tasks,"messages":self.agent.history(&key,&user,true)?,
                "native":self.agent.native_mode(), "rig":self.agent.rig_mode(), "mainBusy":self.agent.main_busy(&key,&user),
                "memories":self.agent.memory_list(&key,&user,&project)?,
                "lastReply":self.agent.latest_reply(&key,&user,&project)?,
                "activity":self.agent.activity.lock().unwrap().get(&(key.clone(),user))}),
        )
    }
    pub fn task_detail(&self, id: &str) -> Result<Task> {
        let t = self.agent.load(id)?;
        ensure!(
            t.chat_key == self.desktop_chat_key() && t.owner == self.desktop_target().2,
            "任务不属于当前聊天"
        );
        Ok(t)
    }
    pub async fn task_action(
        self: &Arc<Self>,
        id: &str,
        version: i64,
        action: &str,
        plan: Option<Plan>,
    ) -> Result<()> {
        let t = self.task_detail(id)?;
        let lane = self
            .agent
            .lanes
            .lock()
            .unwrap()
            .entry((t.chat_key.clone(), t.owner.clone()))
            .or_default()
            .clone();
        let _lock = if action == "stop" {
            None
        } else {
            Some(lane.lock().await)
        };
        let t = self.task_detail(id)?;
        let (ch, msg) = self.desktop_message("", &uid(), &t.chat_key).await?;
        self.act(&msg, &ch, t, version, action, plan).await
    }
    async fn act(
        self: &Arc<Self>,
        msg: &WeComInboundMessage,
        ch: &Arc<WeComChannel>,
        mut t: Task,
        version: i64,
        action: &str,
        plan: Option<Plan>,
    ) -> Result<()> {
        ensure!(
            (t.version == version
                || (action == "stop" && version > 0 && version < t.version && t.active()))
                && t.owner == msg.user_id
                && t.chat_key
                    == BotRegistry::make_chat_key(&msg.channel_id, &msg.chat_type, &msg.chat_id),
            "卡片已失效或不属于你"
        );
        match action {
            "update" if t.editable() => {
                let p = plan.context("缺少方案")?;
                ensure!(
                    p.new_project.is_empty() && t.plan.new_project.is_empty(),
                    "请在对话中调整新建目录方案"
                );
                self.validate_plan(&t, &p, false).await?;
                t.revise(p, "方案已更新，请确认。");
            }
            "edit" if t.editable() => t.change("draft", "请直接告诉我想调整的内容。"),
            "confirm" if t.state == "draft" => {
                self.validate_plan(&t, &t.plan, false).await?;
                ensure!(!t.plan.workspace.is_empty(), "请先选择项目");
                t.change("ready", "方案已确认，可以执行了吗？");
            }
            "cancel" if t.editable() => t.change("cancelled", "已取消，未派发给 DSH。"),
            "start" if t.state == "ready" && self.agent.model().is_none() => {
                bail!("主控连接已停用，请先启用模型")
            }
            "start" if t.state == "ready" && !t.plan.new_project.is_empty() => {
                self.create_project(&mut t).await?;
            }
            "start" if t.state == "ready" => {
                t.preference.clear();
                t.change("starting", "正在核对目录、会话与模型");
                for job in self.agent.start_batch(t)? {
                    let gw = self.clone();
                    tokio::spawn(async move {
                        gw.launch(job).await;
                    });
                }
                self.notify_state_changed("task-updated");
                return Ok(());
            }
            "stop" if matches!(t.state.as_str(), "running" | "starting" | "review") => {
                return self.stop_agent_task(t).await
            }
            "remember" if !t.preference.is_empty() && t.editable() => {
                self.agent.set(
                    &format!("pref:{}:{}", t.chat_key, t.owner),
                    &json!(t.preference),
                )?;
                t.preference.clear();
                t.note = "已记住偏好".into();
            }
            "reconcile" if t.state == "unknown" => {
                ensure!(!t.sid.is_empty(), "没有可核对的会话，请检查任务副本。");
                let all = self.dsh.session_activity().await?;
                let session = all
                    .iter()
                    .find(|s| s.id == t.sid)
                    .context("原会话暂不可用，保留副本与记录")?;
                ensure!(
                    session
                        .cwd
                        .as_deref()
                        .is_some_and(|p| same_directory(p, or(&t.copy, &t.plan.workspace))),
                    "会话目录不符"
                );
                if session.active {
                    t.change("unknown", "DSH 仍在运行，请稍后再核对。");
                } else {
                    t.change(
                        "blocked",
                        "原会话已不活跃，缺少完整验收依据。请先核对结果，不会自动重发。",
                    );
                }
            }
            "resume"
                if matches!(
                    t.state.as_str(),
                    "failed" | "done" | "stopped" | "blocked" | "cancelled"
                ) =>
            {
                ensure!(
                    !self
                        .agent
                        .list(&t.chat_key, &t.owner)?
                        .iter()
                        .any(Task::editable),
                    "请先处理当前草案"
                );
                t = Task {
                    id: uid(),
                    created: now(),
                    plan: t.plan.clone(),
                    owner: t.owner,
                    chat: t.chat,
                    chat_type: t.chat_type,
                    channel: t.channel,
                    chat_key: t.chat_key,
                    origin: t.id,
                    project_parent: t.project_parent,
                    ..Default::default()
                };
                t.change("draft", "已复制原方案，请补充这次的要求。");
            }
            _ => bail!("当前状态无法执行此操作，请使用最新卡片"),
        }
        self.store_task(&mut t)?;
        self.send_task_card(ch, &t).await;
        Ok(())
    }
    async fn send_task_card(&self, ch: &WeComChannel, t: &Task) {
        if t.channel == LOCAL {
            return;
        }
        if !t.plan.new_project.is_empty() && !t.editable() {
            let _ = ch
                .proactive_send_markdown(&t.chat, &format!("{}\n\n{}", t.plan.goal, t.note))
                .await;
            return;
        }
        let mut actions = match t.state.as_str() {
            "draft" => vec![
                ("confirm", "确认方案"),
                ("edit", "调整方案"),
                ("cancel", "取消"),
            ],
            "ready" => vec![
                ("start", "开始执行"),
                ("edit", "调整方案"),
                ("cancel", "取消"),
            ],
            "unknown" => vec![("reconcile", "核对状态")],
            "running" | "review" | "starting" => vec![("stop", "停止任务")],
            "done" | "failed" | "blocked" | "stopped" => vec![("resume", "继续调整")],
            _ => vec![],
        };
        if !t.preference.is_empty() && t.editable() {
            actions.push(("remember", "记住偏好"));
        }
        let id = format!("ag-{}-{}", t.id, t.version);
        let p = &t.plan;
        let fields = if !p.new_project.is_empty() {
            vec![
                ("父目录", p.workspace.as_str()),
                ("新目录", p.new_project.as_str()),
                ("操作", "只创建空目录"),
            ]
        } else {
            vec![
                (
                    "项目",
                    Path::new(&p.workspace)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("待选"),
                ),
                (
                    "会话",
                    if p.session.is_empty() {
                        "新建"
                    } else {
                        &p.title
                    },
                ),
                ("模型", or(&p.model, "默认")),
                ("强度", or(&p.effort, "默认")),
                ("权限", &p.permission),
            ]
        };
        let card = SimpleTemplateCardSpec {
            task_id: id.clone(),
            source_desc: Some("DSH Bot · 主控".into()),
            source_desc_color: Some(1),
            danger: false,
            title: p.goal.clone(),
            subtitle: Some(t.note.clone()),
            body: Some(if t.editable() {
                p.steps.join(" → ")
            } else {
                t.note.clone()
            }),
            fields: fields
                .into_iter()
                .map(|(k, v)| TemplateCardField {
                    key: k.into(),
                    value: v.into(),
                })
                .collect(),
            actions: actions
                .into_iter()
                .enumerate()
                .map(|(i, (a, label))| TemplateCardAction {
                    key: format!("agent:{id}:{a}"),
                    text: label.into(),
                    style: if i == 0 && a != "stop" {
                        "primary"
                    } else {
                        "default"
                    }
                    .into(),
                })
                .collect(),
            selection: vec![],
            links: vec![],
            footer: None,
        };
        if t.state == "ready" {
            if ch
                .proactive_send_markdown(
                    &t.chat,
                    &format!(
                        "{}\n\n方案 v{} · 请核对后点击开始执行。",
                        t.summary(),
                        t.version
                    ),
                )
                .await
                .is_err()
            {
                return;
            }
        }
        let fallback = format!(
            "{}\n{}\n请在桌面端打开任务卡操作，文字不会启动执行。",
            t.summary(),
            t.note
        );
        if let Err(e) = ch
            .send_card_with_fallback(&t.chat, &card, None, Some(&fallback))
            .await
        {
            tracing::warn!("task card: {e}");
        }
    }
    pub(super) async fn agent_click(
        self: &Arc<Self>,
        evt: &WeComCardEvent,
        msg: &WeComInboundMessage,
        ch: &Arc<WeComChannel>,
    ) -> Result<()> {
        let (key, a) = evt
            .event_key
            .strip_prefix("agent:")
            .and_then(|s| s.split_once(':'))
            .context("无效卡片")?;
        ensure!(
            evt.task_id.as_deref().is_none_or(|v| v == key),
            "卡片不匹配"
        );
        let (id, v) = key
            .strip_prefix("ag-")
            .and_then(|x| x.split_once('-'))
            .context("无效任务")?;
        let prior = self.agent.load(id)?;
        let lane = self
            .agent
            .lanes
            .lock()
            .unwrap()
            .entry((prior.chat_key, prior.owner))
            .or_default()
            .clone();
        let _lock = if a == "stop" {
            None
        } else {
            Some(lane.lock().await)
        };
        let t = self.agent.load(id)?;
        self.act(msg, ch, t, v.parse()?, a, None).await
    }
}
