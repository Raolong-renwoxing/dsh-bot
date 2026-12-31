//! Both wire protocols run on loopback. Verify the writes seen on the
//! reverse bridge, not the text the model or supervisor claims it sent.
use super::*;

async fn resume_bridge(
    st: &Arc<BackendState>,
    spaces: Value,
    sessions: Arc<tokio::sync::RwLock<Value>>,
    expected_read: &'static str,
) -> (
    tokio::sync::mpsc::UnboundedReceiver<Value>,
    tokio::task::JoinHandle<()>,
) {
    let addr = serve(
        Router::new()
            .route("/bridge", get(server::ws_dsh_bridge))
            .with_state(st.clone()),
    )
    .await;
    let (mut ws, _) = connect_async(format!("ws://{addr}/bridge")).await.unwrap();
    ws.send(frame(json!({"type":"hello","clientId":"resume-question"})))
        .await
        .unwrap();
    ws.send(frame(
        json!({"type":"stream-item","streamId":"$workspaces","value":{"type":"baseline",
        "value":{"items":spaces}}}),
    ))
    .await
    .unwrap();
    wait_for_workspace(st, spaces.as_array().unwrap().len()).await;
    let (tx, writes) = tokio::sync::mpsc::unbounded_channel();
    let worker = tokio::spawn(async move {
        let mut stream = Value::Null;
        loop {
            let m = receive(&mut ws).await;
            let reply = |value: Value| {
                frame(json!({"type":"rpc-result","id":m["id"],"ok":true,"value":value}))
            };
            match m["endpoint"].as_str().unwrap() {
                "session/list" => {
                    let items = sessions.read().await.clone();
                    ws.send(reply(json!({"items":items}))).await.unwrap();
                }
                "session/events" => {
                    assert_eq!(m["args"]["request"]["address"]["sessionId"], expected_read);
                    ws.send(reply(json!({"records":[],"hasMore":false})))
                        .await
                        .unwrap();
                }
                "session/follow" => stream = m["streamId"].clone(),
                "session/prompt" => {
                    tx.send(m["args"]["request"].clone()).unwrap();
                    ws.send(reply(json!({"ok":true}))).await.unwrap();
                    for event in [
                        json!({"type":"assistant/message","message":{"content":"模拟回执"}}),
                        json!({"type":"turn/end"}),
                    ] {
                        ws.send(frame(json!({"type":"stream-item","streamId":stream,"value":{"type":"event","event":event}}))).await.unwrap();
                    }
                }
                endpoint => panic!("unexpected write or endpoint {endpoint}"),
            }
        }
    });
    (writes, worker)
}

fn desktop_message(
    st: &Arc<BackendState>,
    text: &str,
) -> impl std::future::Future<Output = server::MasterMessageOutcome> {
    server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: text.into(),
            source: "desktop",
            repo_root: None,
            force_dispatch: false,
            dsh_options: None,
            worker: None,
        },
    )
}

#[tokio::test]
async fn quoted_resume_only_accepts_the_next_instruction_for_the_verified_session() {
    const ASK: &str = "续跑 “AI 编码助手能做什么”";
    const BODY: &str = "问问他最擅长什么";
    let st = fixture().await;
    let root = st.data_dir.join("wangzi");
    std::fs::create_dir_all(&root).unwrap();
    let healthy = json!([
        {"sessionId":"s-ai","title":"AI 编码助手能做什么","cwd":root},
        {"sessionId":"s-other","title":"另一个会话","cwd":root}
    ]);
    let catalog = Arc::new(tokio::sync::RwLock::new(healthy.clone()));
    let during_call = catalog.clone();
    let model = serve(Router::new().route(
        "/chat/completions",
        post(move |Json(body): Json<Value>| {
            let during_call = during_call.clone();
            async move {
                let rows = body["messages"].as_array().unwrap();
                let last = rows.last().unwrap();
                if last["role"] == "tool" || last["content"] == "只聊聊天" {
                    // Even the same question in model-generated prose cannot authorize a write.
                    return Json(
                        json!({"choices":[{"message":{"content":"请告诉我这次要让它继续做什么。"}}]}),
                    );
                }
                let text = last["content"].as_str().unwrap();
                if matches!(text, ASK | "看看他的聊天记录" | "续跑 「另一个会话」") {
                    return native_call(
                        "dsh_read_session",
                        json!({"session":"s-ai","workspace":"ws-w"}),
                    );
                }
                let mut args = json!({"mode":"resume","workspace":"ws-w","session":"s-ai",
                    "confidence":0.98,"prompt":text});
                match text {
                    "问问他的特长" => args["prompt"] = json!("他的特长"),
                    "再问一遍" => args["session"] = json!("s-other"),
                    "换个说法问他" => args["workspace"] = json!("wangzi"),
                    "再提一个问题" => {
                        args["mode"] = json!("new");
                        args.as_object_mut().unwrap().remove("session");
                    }
                    "让他总结" => args["permission"] = json!("auto"),
                    "转告他检查项目" => args["confidence"] = json!(0.6),
                    "让他报告进度" => args["deliver_files_to_wecom"] = json!(true),
                    "问问他的计划" => during_call.write().await[0]["running"] = json!(true),
                    "问问他的爱好" => during_call.write().await[1]["title"] = json!("AI 编码助手能做什么"),
                    _ => {}
                }
                native_call("dsh_dispatch_or_resume", args)
            }
        }),
    ))
    .await;
    {
        let mut cfg = st.config.write().await;
        cfg.model.api_key = "fixture".into();
        cfg.model.base_url = format!("http://{model}");
    }
    let (mut writes, worker) = resume_bridge(
        &st,
        json!([{"workspaceId":"ws-w","title":"wangzi","path":root}]),
        catalog.clone(),
        "s-ai",
    )
    .await;
    let send = |text: &str| desktop_message(&st, text);
    assert!(send(BODY).await.reply.contains("请明确指定"));
    send("/sessions wangzi").await;
    for read in ["看看他的聊天记录", "续跑 「另一个会话」"] {
        send(read).await;
        assert!(st.state.read().await.focus["master/desktop"]
            .session
            .is_none());
        assert!(send(BODY).await.dispatched_task_id().is_none());
    }
    let ask = || async {
        let answer = send(ASK).await;
        assert!(
            answer.reply.contains("AI 编码助手能做什么") && answer.reply.contains("继续做什么"),
            "{}",
            answer.reply
        );
        let state = st.state.read().await;
        assert_eq!(
            state.focus["master/desktop"].session.as_deref(),
            Some("s-ai")
        );
        assert!(state.pending_dispatches.is_empty());
    };
    for invalid in [
        "问问他的特长",
        "再问一遍",
        "换个说法问他",
        "再提一个问题",
        "让他总结",
        "让他报告进度",
        "转告他检查项目",
        "不要问了",
        "他最擅长什么？",
    ] {
        ask().await;
        let reply = send(invalid).await;
        assert!(reply.dispatched_task_id().is_none(), "{invalid}");
        if invalid == "问问他的特长" {
            // Optimized wording may be proposed only as a confirmation card, never executed directly.
            assert!(
                reply.reply.contains("执行方案") && reply.reply.contains("他的特长"),
                "{}",
                reply.reply
            );
            assert!(send("取消").await.dispatched_task_id().is_none());
            send("/sessions wangzi").await;
        }
        assert!(
            st.state.read().await.pending_dispatches.is_empty(),
            "{invalid}"
        );
    }
    for changed in ["问问他的计划", "问问他的爱好"] {
        ask().await;
        let answer = send(changed).await;
        assert!(answer.dispatched_task_id().is_none());
        assert!(answer.reply.contains("会话列表已变化"), "{}", answer.reply);
        *catalog.write().await = healthy.clone();
    }
    for (index, key, value) in [
        (1, "title", json!("AI 编码助手能做什么")),
        (0, "running", json!(true)),
        (0, "archived", json!(true)),
        (0, "title", json!("已经改名")),
    ] {
        ask().await;
        catalog.write().await[index][key] = value;
        assert!(send(BODY).await.dispatched_task_id().is_none(), "{key}");
        assert!(st.state.read().await.pending_dispatches.is_empty(), "{key}");
        send("/sessions wangzi").await;
        let refused = send(ASK).await;
        assert!(!refused.reply.contains("继续做什么"), "{}", refused.reply);
        assert!(
            st.state.read().await.focus["master/desktop"]
                .session
                .is_none(),
            "{key}"
        );
        *catalog.write().await = healthy.clone();
    }
    ask().await;
    send("只聊聊天").await;
    assert!(send(BODY).await.dispatched_task_id().is_none());
    let cancel = send("取消").await;
    assert!(cancel.dispatched_task_id().is_none());
    send("/sessions wangzi").await;
    ask().await;
    let proposal = send(BODY).await;
    assert!(proposal.dispatched_task_id().is_none(), "{}", proposal.reply);
    assert!(
        proposal.reply.contains("执行方案") && proposal.reply.contains("s-ai"),
        "{}",
        proposal.reply
    );
    let code = proposal
        .reply
        .split_once("确认 ")
        .and_then(|(_, rest)| rest.split('」').next())
        .expect("missing confirmation code")
        .to_string();
    let result = send(&format!("确认 {code}")).await;
    assert!(result.dispatched_task_id().is_some(), "{}", result.reply);
    let prompt = timeout(Duration::from_secs(4), writes.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(prompt["sessionId"], "s-ai");
    assert_eq!(prompt["content"][0]["text"], BODY);
    let state = st.state.read().await;
    assert_eq!(state.tasks.len(), 1);
    let step = state.messages["chaobot"]
        .iter()
        .rev()
        .filter_map(|m| m.steps.as_ref())
        .flatten()
        .find(|s| s.tool == "dsh_dispatch_or_resume")
        .unwrap();
    assert_eq!(step.status, "pending");
    assert!(writes.try_recv().is_err() && !worker.is_finished());
    worker.abort();
}

#[tokio::test]
async fn resume_by_visible_title_fragment_after_listing_and_reading() {
    let st = fixture().await;
    let root = st.data_dir.join("ChaoBot");
    let other = st.data_dir.join("other");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let model = serve(Router::new().route(
        "/chat/completions",
        post(|Json(body): Json<Value>| async move {
            let rows = body["messages"].as_array().unwrap();
            let last = rows.last().unwrap();
            let input = rows.iter().rev().find(|m| m["role"] == "user").unwrap()["content"].as_str().unwrap();
            if input == "看下chaobot下的会话" {
                if last["role"] == "tool" {
                    assert!(last["content"].as_str().unwrap().contains("触发远程 GitHub Action"));
                    return Json(json!({"choices":[{"message":{"content":"ChaoBot 下有触发远程 GitHub Action 等会话。"}}]}));
                }
                return native_call("dsh_list_sessions", json!({"workspace":"ws-c"}));
            }
            if last["role"] != "tool" {
                return native_call("dsh_read_session", json!({"session":"native-action","workspace":"ws-c"}));
            }
            let mut call = native_call("dsh_dispatch_or_resume", json!({
                "mode":"resume", "session":"native-action", "workspace":"ws-c",
                "confidence":0.98, "prompt":"让他汇报下仓库最近有哪些改动"
            }));
            call.0["choices"][0]["message"]["tool_calls"][0]["id"] = json!("resume");
            call
        }),
    )).await;
    {
        let mut cfg = st.config.write().await;
        cfg.model.api_key = "fixture".into();
        cfg.model.base_url = format!("http://{model}");
        cfg.tools.default_repo_root = other.display().to_string();
    }
    let spaces = json!([
        {"workspaceId":"ws-c","title":"ChaoBot","path":root},
        {"workspaceId":"ws-other","title":"other","path":other}
    ]);
    let sessions = json!([
        {"sessionId":"native-other","title":"触发远程 GitHub Action","cwd":other},
        {"sessionId":"native-potato","title":"Potato model command","cwd":root},
        {"sessionId":"native-action","title":"触发远程 GitHub Action","cwd":root}
    ]);
    let (mut writes, worker) = resume_bridge(
        &st,
        spaces,
        Arc::new(tokio::sync::RwLock::new(sessions)),
        "native-action",
    ).await;
    let send = |text: &str| desktop_message(&st, text);
    let ask = "把触发远程那个会话续上，让他汇报下仓库最近有哪些改动";
    assert!(
        send(ask).await.dispatched_task_id().is_none(),
        "no workspace focus"
    );
    assert!(send("看下chaobot下的会话").await.reply.contains("触发远程"));
    let proposal = send(ask).await;
    assert!(proposal.dispatched_task_id().is_none(), "{}", proposal.reply);
    assert!(
        proposal.reply.contains("执行方案") && proposal.reply.contains("native-action"),
        "{}",
        proposal.reply
    );
    let code = proposal
        .reply
        .split_once("确认 ")
        .and_then(|(_, rest)| rest.split('」').next())
        .expect("missing confirmation code")
        .to_string();
    let result = send(&format!("确认 {code}")).await;
    assert!(result.dispatched_task_id().is_some(), "{}", result.reply);
    let prompt = timeout(Duration::from_secs(4), writes.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(prompt["sessionId"], "native-action");
    assert_eq!(prompt["content"][0]["text"], "让他汇报下仓库最近有哪些改动");
    timeout(Duration::from_secs(4), async {
        while st.state.read().await.tasks[0].active() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(st.state.read().await.tasks.len(), 1);
    assert!(writes.try_recv().is_err() && !worker.is_finished());
    worker.abort();
}

#[tokio::test]
async fn wecom_master_binds_real_callbacks_to_exact_native_sessions() {
    exercise_wecom(None).await;
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "needs an isolated Windows desktop, CHAOBOT_TEST_EXE and free port 8787"]
async fn installed_exe_wecom_loopback() {
    let exe = std::path::PathBuf::from(std::env::var_os("CHAOBOT_TEST_EXE").unwrap())
        .canonicalize()
        .unwrap();
    // Never start an older executable with a fixture identity.
    let bytes = std::fs::read(&exe).unwrap();
    let marker = b"CHAOBOT_FIXTURE_WECOM_PORT";
    assert!(bytes.windows(marker.len()).any(|s| s == marker));
    drop(TcpListener::bind("127.0.0.1:8787").await.unwrap());
    exercise_wecom(Some(exe)).await;
}

async fn exercise_wecom(exe: Option<std::path::PathBuf>) {
    let dir = std::env::temp_dir().join(format!("chaobot-wire-{}", Uuid::new_v4()));
    let root = dir.join("rods-etl");
    let other = dir.join("other");
    for p in [&root, &other] {
        std::fs::create_dir_all(p).unwrap();
    }
    let provider=serve(Router::new().route("/chat/completions",post(|Json(body):Json<Value>|async move{
        assert!(body["tools"].is_array());
        let history=body["messages"].as_array().unwrap();
        let text=history.last().unwrap()["content"].as_str().unwrap();
        if text.starts_with("介绍") {return Json(json!({"choices":[{"message":{"content":"rods-etl 的目录结构。"}}]}));}
        if text.starts_with("你在") {
            let alice = history.iter().any(|m|m["content"]=="介绍 rods-etl 的目录结构");
            let bob = history.iter().any(|m|m["content"]=="另一个聊天，检查测试结果");
            assert_ne!(alice, bob, "same request must see only its own user's history");
        }
        if text.starts_with("另一个聊天") {assert!(!history.iter().any(|m|m["content"]=="介绍 rods-etl 的目录结构"));}
        if text.starts_with("错误输出") {
            return Json(json!({"choices":[{"finish_reason":"length","message":{"tool_calls":[{
                "id":"bad","type":"function","function":{"name":"dsh_dispatch_or_resume","arguments":"{"}
            }]}}]}));
        }
        // Deliberately misbehave on denials, mismatches, quotations and uncertainty.
        let mut args=json!({"workspace":"ws-rods","confidence":0.99,"mode":"new",
            "prompt":text.split('，').next_back().unwrap()});
        if text.starts_with("继续原会话"){args["mode"]=json!("resume");args["session"]=json!("new-2");}
        if text.contains("不确定"){args["confidence"]=json!(0.4);}
        native_call("dsh_dispatch_or_resume",args)
    }))).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut cfg = crate::backend::models::StoredConfig::default();
    cfg.is_configured = true;
    cfg.model.api_key = "test".into();
    cfg.model.base_url = format!("http://{provider}");
    cfg.tools.default_repo_root = other.display().to_string();
    cfg.tools.dsh_bridge_port = 8787;
    cfg.tools.dsh_bridge_token = "wire-test".into();
    cfg.wecom.enabled = true;
    cfg.wecom.bot_id = "chaobot-loopback-fixture".into();
    cfg.wecom.secret = "loopback-only".into();
    cfg.wecom.allowed_user_id = "*".into();
    let save = |file: &str, data: Value| std::fs::write(dir.join(file), data.to_string()).unwrap();
    std::fs::create_dir_all(dir.join("dsh-bot")).unwrap();
    save(
        "dsh-bot/app-config.json",
        json!({"mcp":{"port":8787,"token":"wire-test"}}),
    );
    save("config.json", json!(cfg));
    save(
        "state.json",
        json!({"taskCounter":1,"tasks":[],"messages":{"chaobot":[]},"activities":[],"routines":[],"daemonLogs":[],"approvals":{}}),
    );
    let mut process = None;
    let mut client = None;
    let (addr, state) = if let Some(path) = exe.as_ref() {
        let child = tokio::process::Command::new(path)
            .arg("--background")
            .arg("--data-dir")
            .arg(&dir)
            .env("DSH_HOME", &dir)
            .env("CHAOBOT_FIXTURE_WECOM_PORT", port.to_string())
            .current_dir(&dir)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        process = Some(child);
        ("127.0.0.1:8787".to_owned(), None)
    } else {
        let st = BackendState::init_at(dir.clone()).await;
        let addr = serve(
            Router::new()
                .route("/bridge", get(server::ws_dsh_bridge))
                .with_state(st.clone()),
        )
        .await;
        let state = st.clone();
        client = Some(tokio::spawn(async move {
            let url = format!("ws://127.0.0.1:{port}");
            let socket = wecom::connect(&url, &cfg.wecom.bot_id, &cfg.wecom.secret)
                .await
                .unwrap();
            wecom::listen(state, socket, &cfg.wecom, &mut Default::default()).await
        }));
        (addr, Some(st))
    };
    let socket = timeout(Duration::from_secs(15), listener.accept())
        .await
        .unwrap()
        .unwrap()
        .0;
    let mut ws = accept_async(socket).await.unwrap();
    let auth = receive(&mut ws).await;
    assert_eq!(auth["body"]["bot_id"], "chaobot-loopback-fixture");
    ws.send(frame(json!({"headers":auth["headers"],"errcode":0})))
        .await
        .unwrap();
    let (mut bridge, _) = connect_async(format!("ws://{addr}/bridge?token=wire-test"))
        .await
        .unwrap();
    bridge
        .send(frame(json!({"type":"hello","clientId":"fixture"})))
        .await
        .unwrap();
    bridge
        .send(frame(
            json!({"type":"stream-item","streamId":"$workspaces","value":{"type":"baseline",
        "value":{"items":[{"workspaceId":"ws-other","title":"other","path":other},
            {"workspaceId":"ws-rods","title":"rods-etl","path":root}]}}}),
        ))
        .await
        .unwrap();
    if let Some(st) = state.as_ref() {
        wait_for_workspace(st, 2).await;
    } else {
        timeout(Duration::from_secs(6), async {
            loop {
                let status: Value = reqwest::get(format!("http://{addr}/api/dsh/status"))
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if status["workspaceCount"] == 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
    }
    let (tx, mut writes) = tokio::sync::mpsc::unbounded_channel();
    let expected = root.clone();
    let dsh = tokio::spawn(async move {
        let mut sessions = Vec::<Value>::new();
        let mut follow = String::new();
        loop {
            let m = receive(&mut bridge).await;
            let request = &m["args"]["request"];
            let rpc = |value: Value| {
                frame(json!({"type":"rpc-result","id":m["id"],"ok":true,"value":value}))
            };
            match m["endpoint"].as_str().unwrap() {
                "session/list" => bridge.send(rpc(json!({"items":sessions}))).await.unwrap(),
                "session/create" => {
                    if state.is_none() {
                        println!("bridge session/create {request}");
                    }
                    tx.send(json!(["create", request])).unwrap();
                    let id = format!("new-{}", sessions.len() + 1);
                    sessions
                        .push(json!({"sessionId":id,"cwd":expected,"title":id,"running":false}));
                    bridge.send(rpc(json!({"sessionId":id}))).await.unwrap();
                }
                "session/follow" => follow = m["streamId"].as_str().unwrap().to_owned(),
                "session/prompt" => {
                    if state.is_none() {
                        println!(
                            "bridge session/prompt {} {}",
                            request["sessionId"], request["content"][0]["text"]
                        );
                    }
                    tx.send(json!([
                        "prompt",
                        request["sessionId"],
                        request["content"][0]["text"]
                    ]))
                    .unwrap();
                    bridge.send(rpc(json!({"ok":true}))).await.unwrap();
                    for event in [
                        json!({"type":"assistant/message","message":{"content":"检查完成"}}),
                        json!({"type":"turn/end"}),
                    ] {
                        bridge.send(frame(json!({"type":"stream-item","streamId":follow,"value":{"type":"event","event":event}}))).await.unwrap();
                    }
                }
                endpoint => panic!("unexpected endpoint {endpoint}"),
            }
        }
    });
    wecom_reply(
        &mut ws,
        "context",
        "alice",
        "single",
        "介绍 rods-etl 的目录结构",
    )
    .await;
    for (n, text) in [
        "你在这个目录 新建一个会话任务，去看看最近代码有没有更新",
        "目录 rods-etl 新建一个会话任务，去看看最近代码有没有更新",
        "继续原会话，检查测试结果",
    ]
    .iter()
    .enumerate()
    {
        let proposal = wecom_reply(&mut ws, &format!("task-{n}"), "alice", "single", text).await;
        assert!(
            proposal.contains("执行方案") && proposal.contains("尚未派单"),
            "{proposal}"
        );
        let code = proposal
            .split_once("确认 ")
            .and_then(|(_, rest)| rest.split('」').next())
            .expect("missing confirmation code")
            .to_string();
        let reply = wecom_reply(
            &mut ws,
            &format!("task-{n}-ok"),
            "alice",
            "single",
            &format!("确认 {code}"),
        )
        .await;
        assert!(
            reply.contains("已登记任务") && reply.contains("正在等待 DSH 确认"),
            "{reply}"
        );
        let done = receive_alice_push(&mut ws).await;
        assert!(done.contains("检查完成"), "{done}");
        if n < 2 {
            assert_eq!(
                writes.try_recv().unwrap(),
                json!(["create",{"workspaceId":"ws-rods"}])
            );
        }
        assert_eq!(
            writes.try_recv().unwrap(),
            json!([
                "prompt",
                if n == 0 { "new-1" } else { "new-2" },
                text.split('，').next_back().unwrap()
            ])
        );
    }
    for (n, text) in [
        "另一个聊天，检查测试结果",
        "你在这个目录 新建一个会话任务，去看看最近代码有没有更新",
        "在 other 新建会话，检查测试结果",
        "在 rods-etl 新建会话，不确定",
        "解释“新建会话”是什么意思",
        "不要在 rods-etl 新建会话，检查测试结果",
        "在 unknown 新建会话，检查测试结果",
        "错误输出",
        "取消",
        "在这个目录新建会话，检查测试结果",
    ]
    .iter()
    .enumerate()
    {
        let reply = wecom_reply(
            &mut ws,
            &format!("invalid-{n}"),
            if n < 2 { "bob" } else { "alice" },
            "single",
            text,
        )
        .await;
        assert!(
            !reply.contains("已登记任务") && !reply.contains("已真实派发"),
            "{reply}"
        );
        if n == 1 {
            assert!(reply.contains("请明确指定工作目录"), "{reply}");
            if exe.is_some() {
                println!("Bob same request without Alice's focus: {reply}");
            }
        }
    }
    let persisted: crate::backend::models::PersistedState =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(persisted.tasks.len(), 3);
    assert!(persisted
        .tasks
        .iter()
        .all(|t| std::path::Path::new(&t.repo_root) == root));
    assert!(writes.try_recv().is_err() && !dsh.is_finished());
    assert!(persisted
        .daemon_logs
        .iter()
        .any(|line| line.contains("zeroclaw_kernel::Agent::turn") && line.contains("tools=1")));
    // Stop the fake bridge before closing its peer. Report a bridge panic
    // even if it happened between the last assertion and cancellation.
    dsh.abort();
    assert!(dsh.await.unwrap_err().is_cancelled());
    if let Some(client) = client {
        client.abort();
    }
    if let Some(mut process) = process {
        println!("PASS EXE WeCom Alice/Bob, two creates + one resume, ten rejected or cancelled, isolated data {}", dir.display());
        tokio::process::Command::new(exe.unwrap())
            .arg("--quit")
            .arg("--data-dir")
            .arg(&dir)
            .env("DSH_HOME", &dir)
            .status()
            .await
            .unwrap();
        timeout(Duration::from_secs(6), process.wait())
            .await
            .unwrap()
            .unwrap();
    }
}
