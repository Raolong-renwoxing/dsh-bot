use super::*;

pub(super) struct Tool {
    pub name: &'static str,
    pub label: &'static str,
    pub terminal: bool,
    pub schema: Value,
}

pub(super) fn registry() -> Vec<Tool> {
    let s = json!({"type":"string"});
    let lines = json!({"type":"array","items":s});
    let offset = json!({"type":"integer","minimum":0});
    let tool = |name: &'static str,
                label: &'static str,
                terminal: bool,
                description: &str,
                properties: Value,
                required: &[&str]| Tool {
        name,
        label,
        terminal,
        schema: json!({"type":"function","function":{"name":name,"description":description,
          "parameters":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}}),
    };
    vec![
        tool("list_projects","查询项目",false,"列出已知项目名称和路径，包含允许的工作目录。",json!({"offset":offset}),&[]),
        tool("list_sessions","查看 DSH 会话",false,"列出指定项目可续用的空闲 DSH 会话。",json!({"workspace":s,"offset":offset}),&["workspace"]),
        tool("list_models","查询 DSH 模型",false,"获取 Worker 可用模型及默认强度。",json!({"offset":offset}),&[]),
        tool("list_tasks","查看任务进度",false,"查询本对话任务，可按状态过滤。",json!({"state":s,"offset":offset}),&[]),
        tool("task_result","读取任务与验收记录",false,"按完整任务 id 查看方案、进度、输出和验收结果。",json!({"id":s}),&["id"]),
        tool("recall","检索对话记录",false,"按原文片段回查本对话较早的消息。",json!({"query":s}),&["query"]),
        tool("draft_task","拟定 DSH 方案",true,"拟定或增量修改当前方案。新方案至少提供 goal、steps、checks、workspace。permission 默认 read-only。session 空串为新建，写入必须新建。model 使用 provider/model，留空跟随默认。parallel 仅用于并行的 2 至 4 个不同目标。reply 向用户说明建议。",json!({
            "reply":s,"plan":{"type":"object","additionalProperties":false,"properties":{"goal":s,"steps":lines,"checks":lines,"workspace":s,"title":s,"session":s,"model":s,"effort":{"type":"string","enum":["","minimal","low","medium","high","xhigh","max"]},"permission":{"type":"string","enum":["read-only","workspace-write"]},"constraints":s,"parallel":lines}}
        }),&["plan","reply"]),
        tool("create_project","核对新项目目录",true,"用户明确要新建时，提议在 list_projects 中的父目录下创建单个空目录。不初始化代码。须点击卡片才会创建。",json!({"parent":s,"name":s,"reply":s}),&["parent","name","reply"]),
        tool("request_execution","准备执行确认卡",true,"用户认可当前草案后展示最终授权卡。不能执行。",json!({"id":s}),&["id"]),
        tool("cancel_draft","取消草案",true,"用户明确放弃当前草案时取消，不影响运行中的任务。",json!({"id":s}),&["id"]),
        tool("show_task","展示任务卡",true,"向用户展示指定任务卡以便停止、续办或核对。",json!({"id":s}),&["id"]),
    ]
}

pub(super) fn required<'a>(args: &'a Value, k: &str) -> Result<&'a str> {
    args[k]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("缺少参数 {k}"))
}

fn page(rows: Vec<Value>, args: &Value) -> Value {
    let offset = args["offset"].as_u64().unwrap_or(0) as usize;
    let total = rows.len();
    json!({"total":total,"offset":offset,"items":rows.into_iter().skip(offset).take(20).collect::<Vec<_>>()})
}

impl AgentStore {
    pub(super) fn for_chat(&self, key: &str, user: &str, id: &str) -> Result<Task> {
        let t = self
            .load(id)
            .ok()
            .filter(|t| t.chat_key == key && t.owner == user)
            .context("本对话没有此任务")?;
        Ok(t)
    }

    fn recall(&self, key: &str, user: &str, query: &str) -> Result<Value> {
        let db = self.db.lock().unwrap();
        let mut st=db.prepare("SELECT role,substr(text,1,800),ts FROM messages WHERE scope=? AND owner=? AND NOT EXISTS(SELECT 1 FROM main_history h WHERE h.n=messages.n) AND instr(text,?)>0 ORDER BY n DESC LIMIT 6")?;
        let rows=st.query_map(params![key,user,query],|r|Ok(json!({"role":r.get::<_,String>(0)?,"text":r.get::<_,String>(1)?,"ts":r.get::<_,String>(2)?})))?;
        Ok(Value::Array(rows.collect::<rusqlite::Result<_>>()?))
    }
}

impl GatewayService {
    pub(super) async fn observe(
        &self,
        name: &str,
        args: &Value,
        key: &str,
        user: &str,
    ) -> Result<Value> {
        let observation=match name {
            "list_projects"=>page(self.agent_projects(key,user).await.into_iter().map(|p|json!({"name":p.name,"path":p.path,"available":Path::new(&p.path).is_dir()})).collect(),args),
            "list_sessions"=>{
                let path=required(args,"workspace")?;
                ensure!(self.agent_projects(key,user).await.iter().any(|p|p.path==path),"请使用项目列表中的路径");
                ensure!(self.dsh.is_connected(),"DSH 尚未连接，无法查询会话");
                let sessions=self.dsh.session_activity().await.context("查询会话失败")?;
                page(sessions.into_iter().filter(|s|!s.is_subagent && !s.active && self.session_available(key,&s.id)
                    && s.cwd.as_deref().is_some_and(|cwd|same_directory(path,cwd))).map(|s|json!({"id":s.id,"title":s.title})).collect(),args)
            }
            "list_models"=>{
                ensure!(self.dsh.is_connected(),"DSH 尚未连接，无法核对模型");
                let models=self.dsh.models_catalog().await.context("查询模型失败")?;
                let mut v=page(models.into_iter().map(|m|json!({"id":format!("{}/{}",m.provider,m.model),"name":m.name})).collect(),args);
                v["default"]=json!(self.execution_profile().default_model);
                v
            }
            "list_tasks"=>page(self.agent.list(key,user)?.into_iter().filter(|t|args["state"].as_str().is_none_or(|s|s==t.state)).map(|t|json!({"id":t.id,"goal":t.plan.goal,"state":t.state,"updated":t.updated})).collect(),args),
            "task_result"=>{
                let t=self.agent.for_chat(key,user,required(args,"id")?)?;
                json!({"state":t.state,"note":t.note,"plan":t.plan,"files":t.files.iter().take(40).collect::<Vec<_>>(),"review":t.review,"output":t.output.chars().take(2500).collect::<String>()})
            }
            "recall"=>self.agent.recall(key,user,required(args,"query")?)?,
            _=>bail!("未知查询工具"),
        };
        Ok(observation)
    }
}
