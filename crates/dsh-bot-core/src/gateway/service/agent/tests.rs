use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;
#[tokio::test]
async fn slow_response_body_reports_timeout_and_accepts_longer_limit() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut p = Profile::legacy(&TranslatorConfig::default());
    assert!(p.timeout >= 45);
    p.base_url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = [0; 4096];
                socket.read(&mut buf).await.unwrap();
                socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\n\r\n ").await.unwrap();
                tokio::time::sleep(Duration::from_millis(6200)).await;
                let _ = socket
                    .write_all(br#"{"choices":[{"message":{"content":"ok"}}]}"#)
                    .await;
            });
        }
    });
    let short = Profile {
        timeout: 6,
        ..p.clone()
    };
    let (a, b) = tokio::join!(
        short.complete(&[], None, false),
        p.complete(&[], None, false)
    );
    let err = a.unwrap_err().to_string();
    assert!(
        err.contains("读取模型回复超时") && err.contains("6 秒"),
        "{err}"
    );
    assert_eq!(b.unwrap()["content"], "ok");
    server.await.unwrap();
}

#[tokio::test]
async fn truncated_tool_calls_are_discarded_before_compact_retry() {
    use axum::{routing::post, Json, Router};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app=Router::new().route("/v1/chat/completions",post(|Json(b):Json<Value>|async move{
        assert_eq!(b["max_tokens"],8192);
        assert_eq!(b["messages"].as_array().unwrap().len(),2);
        let choice=if b["messages"][0]["content"].as_str().unwrap().contains("精简回复"){
            json!({"finish_reason":"stop","message":{"content":"ok"}})
        }else{
            json!({"finish_reason":"length","message":{"tool_calls":[call("x","cancel_draft",json!({"id":"x"}))]}})
        };
        Json(json!({"choices":[choice]}))
    }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let p = Profile {
        base_url: url,
        ..Profile::legacy(&TranslatorConfig::default())
    };
    let answer = p
        .complete(
            &[
                json!({"role":"system","content":"test"}),
                json!({"role":"user","content":"hello"}),
            ],
            None,
            false,
        )
        .await
        .unwrap();
    assert_eq!(answer["content"], "ok");
    assert!(answer.get("tool_calls").is_none());
}

fn list(g: &GatewayService) -> Vec<Task> {
    g.agent.list(MAIN_CHAT, "desktop").unwrap()
}
async fn mock(
    g: &GatewayService,
    native: bool,
    respond: impl Fn(Value) -> Value + Clone + Send + Sync + 'static,
) {
    use axum::{routing::post, Json, Router};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let m = respond(body);
            async move { Json(json!({"choices":[{"message":m}]})) }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    g.agent.set("profiles",&json!([{"active":true,"id":"mock","baseUrl":url,"model":"test","tools":native,"budget":24000}])).unwrap();
}

async fn setup() -> (tempfile::TempDir, Arc<GatewayService>, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    std::fs::create_dir(&root).unwrap();
    let gw = GatewayService::from_dirs(dir.path().join("app"), dir.path().join("dsh")).unwrap();
    // These fixtures exercise the optional pre-migration planner.
    gw.agent.set("legacy_planner", &json!(true)).unwrap();
    gw.config.write().await.policy.allowed_workspace_roots =
        vec![root.to_string_lossy().into_owned()];
    mock(&gw,false, {
        let root=root.clone();
        move |body| {
            let input:Value=serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
            let draft=&input["draft"];
            let action=if !input["report"].is_null(){
                json!({"passed":true,"reply":"已核对 page.txt"})
            }else{
                match input["input"].as_str().unwrap(){
                    "可以，就这样"|"可以"=>json!({"kind":"tool","name":"request_execution","arguments":{"id":draft["id"]}}),
                    "只检查，不要修改"=>json!({"kind":"plan","reply":"只读检查","plan":{"permission":"read-only"}}),
                    text if draft.is_object()=>json!({"kind":"plan","reply":"已补充约束","plan":{"constraints":format!("{}\n{text}",draft["plan"]["constraints"].as_str().unwrap())}}),
                    text=>json!({"kind":"plan","reply":"建议新建会话","plan":{"goal":text,"workspace":root,"permission":"workspace-write","steps":["检查并修改"],"checks":["核对页面"]}})
                }
            };
            json!({"content":action.to_string()})
        }
    }).await;
    (dir, gw, root)
}

#[tokio::test]
async fn wecom_confirmation_owner_and_version() {
    let (_dir, g, _) = setup().await;
    let cfg = serde_json::from_value(
        json!({"id":"wx","name":"test","enabled":true,"allowedUserIds":["alice"]}),
    )
    .unwrap();
    g.sync_channels(&[cfg]).await.unwrap();
    let ch = g.get_channel("wx").await.unwrap();
    let mut frames = ch.capture_outbound().await;
    let (_, mut msg) = g
        .desktop_message("修改页面", "msg1", MAIN_CHAT)
        .await
        .unwrap();
    msg.channel_id = "wx".into();
    msg.chat_id = "alice".into();
    msg.user_id = "alice".into();
    msg.raw_msg_type = "text".into();
    g.handle_inbound_message(msg.clone()).await;
    let key = "wx:single:alice";
    let draft = g.agent.list(key, "alice").unwrap().remove(0);
    let click = |t: &Task, a: &str| {
        let id = format!("ag-{}-{}", t.id, t.version);
        WeComCardEvent {
            channel_id: "wx".into(),
            user_id: "alice".into(),
            chat_id: "alice".into(),
            chat_type: "single".into(),
            event_key: format!("agent:{id}:{a}"),
            task_id: Some(id),
            msg_id: "event".into(),
            frame: crate::wecom::ReplyFrameRef {
                headers: crate::wecom::FrameHeaders {
                    req_id: "test".into(),
                },
            },
        }
    };
    g.handle_card_event(click(&draft, "confirm")).await;
    let ready = g.agent.load(&draft.id).unwrap();
    assert_eq!(ready.state, "ready");
    let mut found = false;
    while let Ok(frame) = frames.try_recv() {
        if frame.to_string().contains("开始执行") && frame.to_string().contains(":start") {
            found = true
        }
    }
    assert!(found);
    let mut fake = msg.clone();
    fake.user_id = "bob".into();
    assert!(g
        .agent_click(&click(&ready, "start"), &fake, &ch)
        .await
        .is_err());
    msg.msg_id = "msg2".into();
    msg.text = "只检查，不要修改".into();
    g.handle_inbound_message(msg.clone()).await;
    g.handle_card_event(click(&ready, "start")).await;
    let latest = g.agent.load(&draft.id).unwrap();
    assert_eq!(latest.state, "draft");
    assert!(latest.sid.is_empty());
    assert_eq!(latest.plan.permission, "read-only");
    g.stop().await;
}

#[tokio::test]
async fn parallel_batch_is_atomic_and_restart_does_not_resend() {
    let (_dir, g, _) = setup().await;
    g.desktop_input(ASSISTANT, "修改页面", None).await.unwrap();
    let mut t = list(&g).remove(0);
    t.plan.parallel = vec!["登录页".into(), "购物车".into()];
    t.change("starting", "已授权");
    let jobs = g.agent.start_batch(t.clone()).unwrap();
    assert_ne!(jobs[0].id, jobs[1].id);
    assert!(g.agent.start_batch(t).is_err());
    assert_eq!(list(&g).len(), 2);
    g.agent.recover().unwrap();
    assert!(list(&g)
        .iter()
        .all(|t| t.state == "unknown" && t.sid.is_empty()));
}

#[tokio::test]
async fn natural_edits_confirm_only_and_restart() {
    let (dir, gw, root) = setup().await;
    gw.desktop_input(ASSISTANT, "帮我优化登录页", None)
        .await
        .unwrap();
    let t = list(&gw).remove(0);
    assert_eq!(t.state, "draft");
    assert_eq!(t.plan.workspace, root.to_string_lossy());
    gw.desktop_input(ASSISTANT, "只检查，不要修改", None)
        .await
        .unwrap();
    gw.desktop_input(ASSISTANT, "保留登录逻辑", None)
        .await
        .unwrap();
    gw.desktop_input(ASSISTANT, "手机端也要适配", None)
        .await
        .unwrap();
    gw.desktop_input(ASSISTANT, "可以，就这样", None)
        .await
        .unwrap();
    let cur = gw.task_detail(&t.id).unwrap();
    assert_eq!(cur.state, "ready");
    assert!(cur.sid.is_empty());
    assert!(cur.plan.constraints.contains("保留登录逻辑"));
    assert!(cur.plan.constraints.contains("手机端"));
    assert_eq!(cur.plan.permission, "read-only");
    assert!(gw
        .task_action(&t.id, t.version, "start", None)
        .await
        .is_err());
    gw.desktop_input(ASSISTANT, "再加上测试", None)
        .await
        .unwrap();
    assert!(gw
        .task_action(&t.id, cur.version, "start", None)
        .await
        .is_err());
    drop(gw);
    let g = GatewayService::new(Some(dir.path().join("app"))).unwrap();
    assert_eq!(g.task_detail(&t.id).unwrap().state, "draft");
    assert!(g.agent.list(MAIN_CHAT, "other").unwrap().is_empty());
}
#[tokio::test]
async fn model_proposal_and_interruption() {
    use axum::{
        routing::{get, post},
        Json, Router,
    };
    let (_dir, g, root) = setup().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    g.agent.set("profiles", &json!([])).unwrap();
    let target = root.clone();
    let server=Router::new().route("/v1/models",get(||async{Json(json!({"data":[{"id":"mock"}]}))}))
    .route("/v1/chat/completions",post(move |headers:axum::http::HeaderMap,Json(body):Json<Value>|{let target=target.clone();async move{
        assert_eq!(headers["x-test"],"hidden-header");
        let input:Value=serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
        let r=match input["input"].as_str().unwrap(){
            "先聊聊"=>json!({"kind":"reply","reply":"随时可以继续"}),
            "保留原接口"=>json!({"kind":"plan","plan":{"constraints":"保留原接口"},"reply":"已调整"}),
            _=>json!({"kind":"plan","plan":{"goal":"优化页面","steps":["检查","优化"],"checks":["构建"],"workspace":target},"reply":"建议新建会话"})
        };
        Json(json!({"choices":[{"message":{"content":r.to_string()}}]}))
    }}));
    let server = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let mut input = json!({"name":"mock","model":"mock","baseUrl":url,"key":"hidden-key","headers":{"x-test":"hidden-header"},"replaceHeaders":true});
    assert_eq!(
        g.agent_models("discover", input.clone()).await.unwrap(),
        json!(["mock"])
    );
    let models = g.agent_models("save", input.clone()).await.unwrap();
    assert!(!models.to_string().contains("hidden-"));
    input["id"] = models[0]["id"].clone();
    g.agent_models("activate", input).await.unwrap();
    for msg in ["优化项目", "先聊聊", "保留原接口"] {
        g.desktop_input(ASSISTANT, msg, None).await.unwrap();
    }
    let ts = list(&g);
    assert_eq!(ts.len(), 1);
    assert_eq!(ts[0].plan.goal, "优化页面");
    assert_eq!(ts[0].plan.workspace, root.to_string_lossy());
    assert_eq!(ts[0].plan.constraints, "保留原接口");
    assert_eq!(ts[0].plan.steps.len(), 2);
    server.abort();
}
#[tokio::test]
async fn bridge_runs_a_single_authorized_turn_and_applies_verified_copy() {
    worker_case(false).await;
}

#[tokio::test]
async fn disabled_reviewer_never_writes_back_worker_claims() {
    worker_case(true).await;
}

async fn worker_case(disable_reviewer: bool) {
    let (_dir, g, root) = setup().await;
    std::fs::write(root.join("page.txt"), "old").unwrap();
    {
        let mut cfg = g.config.write().await;
        cfg.dsh.mode = DshConnectionMode::DesktopBridge;
        cfg.dsh.auto_register_mcp = false;
        cfg.mcp.port = 0;
        cfg.mcp.enabled = true;
    }
    g.spawn_dsh_event_loop();
    let port = crate::mcp::start_mcp_server(g.clone()).await.unwrap();
    let token = g.mcp_status().await.token;
    let (ws, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/bridge?token={token}"))
            .await
            .unwrap();
    let (mut tx, mut rx) = ws.split();
    tx.send(Message::Text(
        json!({"type":"hello","clientId":"worker","hostHome":"test"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let (calls, mut events) = tokio::sync::mpsc::unbounded_channel();
    let control = g.clone();
    let bridge = tokio::spawn(async move {
        let mut cwd = String::new();
        let mut stream = String::new();
        while let Some(Ok(Message::Text(text))) = rx.next().await {
            let req: Value = serde_json::from_str(&text).unwrap();
            if req["type"] == "stream-open" && req["endpoint"] == "session/follow" {
                stream = req["streamId"].as_str().unwrap().to_owned();
            }
            if req["type"] != "rpc" {
                continue;
            }
            let endpoint = req["endpoint"].as_str().unwrap();
            let value = match endpoint {
                "session/list" if !cwd.is_empty() => {
                    json!({"items":[{"id":"worker1","cwd":cwd,"projections":{"values":{"permissions":{"currentValue":"workspace-write"}}}}]})
                }
                "session/list" => json!({"items":[]}),
                "session/create" => {
                    cwd = req["args"]["request"]["cwd"].as_str().unwrap().into();
                    calls.send("create").unwrap();
                    json!({"sessionId":"worker1"})
                }
                "session/prompt" => {
                    if disable_reviewer {
                        control.agent.set("profiles", &json!([])).unwrap();
                    }
                    calls.send("prompt").unwrap();
                    std::fs::write(Path::new(&cwd).join("page.txt"), "updated").unwrap();
                    json!({})
                }
                _ => json!({}),
            };
            tx.send(Message::Text(
                json!({"type":"rpc-result","id":req["id"],"ok":true,"value":value})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            if endpoint == "session/prompt" {
                for event in [
                    json!({"type":"tool/call","name":"write"}),
                    json!({"type":"assistant/message","text":json!({"summary":"checked","passed":true,"evidence":["page.txt = updated"]}).to_string()}),
                    json!({"type":"turn/end","reason":{"kind":"completed"}}),
                ] {
                    tx.send(Message::Text(json!({"type":"stream-item","streamId":stream,"value":{"type":"event","event":event}}).to_string().into())).await.unwrap();
                }
            }
        }
    });
    tokio::time::timeout(Duration::from_secs(4), async {
        while !g.dsh.is_connected() {
            tokio::time::sleep(Duration::from_millis(10)).await
        }
    })
    .await
    .unwrap();
    for text in ["修改页面", "可以"] {
        g.desktop_input(ASSISTANT, text, None).await.unwrap();
    }
    let t = list(&g).remove(0);
    assert_eq!(t.state, "ready");
    assert!(events.try_recv().is_err());
    let (a, b) = tokio::join!(
        g.task_action(&t.id, t.version, "start", None),
        g.task_action(&t.id, t.version, "start", None)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    for _ in 0..250 {
        let cur = g.task_detail(&t.id).unwrap();
        if !cur.active() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let cur = g.task_detail(&t.id).unwrap();
    if disable_reviewer {
        assert_eq!(cur.state, "blocked", "{}", cur.note);
        assert!(cur.note.contains("无法验收"));
        assert_eq!(
            std::fs::read_to_string(root.join("page.txt")).unwrap(),
            "old"
        );
        assert!(Path::new(&cur.copy).join("page.txt").is_file());
        bridge.abort();
        g.stop().await;
        return;
    }
    assert_eq!(cur.state, "done", "{} {:?}", cur.note, cur.events);
    assert_eq!(events.try_recv().unwrap(), "create");
    assert_eq!(events.try_recv().unwrap(), "prompt");
    assert!(events.try_recv().is_err());
    assert_eq!(
        std::fs::read_to_string(root.join("page.txt")).unwrap(),
        "updated"
    );
    assert!(cur.diff.contains("+updated"));
    assert!(cur.events.iter().any(|e| e.contains("write")));
    bridge.abort();
    g.stop().await;
}

#[tokio::test]
async fn unsupported_tool_endpoint_falls_back_to_json_observations() {
    use axum::{http::StatusCode, routing::post, Json, Router};
    let (_dir, g, _) = setup().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/v1/chat/completions",
        post(|Json(b): Json<Value>| async move {
            if b.get("tools").is_some() {
                return (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({})));
            }
            let m = &b["messages"];
            let result = if m.as_array().unwrap().len() == 2 {
                json!({"kind":"tool","name":"list_projects","arguments":{}})
            } else {
                assert!(m[3]["content"].as_str().unwrap().contains("shop"));
                json!({"kind":"reply","reply":"查到 shop"})
            };
            (
                StatusCode::OK,
                Json(json!({"choices":[{"message":{"content":result.to_string()}}]})),
            )
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    g.agent
        .set(
            "profiles",
            &json!([{"active":true,"baseUrl":url,"model":"old","tools":true}]),
        )
        .unwrap();
    g.desktop_input(ASSISTANT, "我有哪些项目", None)
        .await
        .unwrap();
    assert_eq!(
        g.agent.context(MAIN_CHAT, "desktop").unwrap()[1]["text"],
        "查到 shop"
    );
}

#[tokio::test]
async fn cannot_replace_existing_directory_at_click() {
    let (_dir, g, root) = setup().await;
    let base = root.clone();
    mock(&g,true,move |_|json!({"tool_calls":[call("dir","create_project",json!({"parent":base,"name":"new","reply":"创建空目录"}))]})).await;
    g.desktop_input(ASSISTANT, "新建 new", None).await.unwrap();
    let t = list(&g).remove(0);
    g.task_action(&t.id, t.version, "confirm", None)
        .await
        .unwrap();
    std::fs::create_dir(root.join("new")).unwrap();
    std::fs::write(root.join("new/keep"), "safe").unwrap();
    let v = g.task_detail(&t.id).unwrap().version;
    assert!(g.task_action(&t.id, v, "start", None).await.is_err());
    assert_eq!(
        std::fs::read_to_string(root.join("new/keep")).unwrap(),
        "safe"
    );
}

fn call(id: &str, name: &str, args: Value) -> Value {
    json!({"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}})
}

#[tokio::test]
async fn native_project_followup_is_conversation_then_create_only_on_click() {
    let (_dir, g, root) = setup().await;
    let base = root.clone();
    mock(&g,true,move |b|{
        assert!(b["tools"].as_array().unwrap().len()>5);
        assert!(b["tool_choice"].is_null());
        let messages=b["messages"].as_array().unwrap();
        let input:Value=serde_json::from_str(messages[1]["content"].as_str().unwrap()).unwrap();
        assert!(input.get("projects").is_none());
        match input["input"].as_str().unwrap(){
            "我有哪些项目" if messages.len()==2=>json!({"tool_calls":[call("a","list_projects",json!({})),call("b","list_tasks",json!({}))]}),
            "我有哪些项目"=>{
                assert_eq!(messages[2]["role"],"assistant");
                assert_eq!(messages[3]["tool_call_id"],"a");
                assert_eq!(messages[4]["tool_call_id"],"b");
                assert!(messages[3]["content"].as_str().unwrap().contains("shop"));
                json!({"content":"有一个项目 shop。"})
            }
            "可以新建项目吗？"=>{
                assert!(input["history"].to_string().contains("shop"));
                json!({"content":"可以。你想在哪个目录下创建，叫什么名字？"})
            }
            "确认"=>json!({"tool_calls":[call("d","request_execution",json!({"id":input["draft"]["id"]}))]}),
            _=>json!({"tool_calls":[call("c","create_project",json!({"parent":base,"name":"新商城","reply":"只创建目录"}))]}),
        }
    }).await;
    for text in ["我有哪些项目", "可以新建项目吗？"] {
        g.desktop_input(ASSISTANT, text, None).await.unwrap();
        assert!(
            g.desktop_guides().is_empty()
                && g.pending_route_views().is_empty()
                && list(&g).is_empty()
        );
    }
    let ctx = g.agent.context(MAIN_CHAT, "desktop").unwrap();
    assert_eq!(ctx.len(), 4);
    assert!(ctx[3]["text"].as_str().unwrap().contains("叫什么名字"));
    g.desktop_input(ASSISTANT, "放到 shop，叫新商城", None)
        .await
        .unwrap();
    let t = list(&g).remove(0);
    assert_eq!(t.state, "draft");
    let target = root.join("新商城");
    g.desktop_input(ASSISTANT, "确认", None).await.unwrap();
    let ready = g.task_detail(&t.id).unwrap();
    assert_eq!(ready.state, "ready");
    assert!(!target.exists());
    g.task_action(&t.id, ready.version, "start", None)
        .await
        .unwrap();
    assert!(target.is_dir());
    assert!(g
        .task_action(&t.id, ready.version, "start", None)
        .await
        .is_err());
    assert_eq!(g.task_detail(&t.id).unwrap().state, "done");
    assert!(g
        .agent_projects(MAIN_CHAT, "desktop")
        .await
        .iter()
        .any(|w| w.path == target.to_string_lossy()));
}

#[tokio::test]
async fn structured_loop_rejects_escape_and_recovers_without_side_effects() {
    let (_dir, g, root) = setup().await;
    let base = root.clone();
    mock(&g,false,move |b|{
        let m=b["messages"].as_array().unwrap();
        let tool=match m.len(){
            2=>json!({"kind":"tool","name":"create_project","arguments":{"parent":base,"name":"../escape","reply":"oops"}}),
            4=>{
                assert!(m[3]["content"].as_str().unwrap().contains("子目录"));
                json!({"kind":"tool","name":"start","arguments":{}})
            }
            _=>{
                assert!(m[5]["content"].as_str().unwrap().contains("不可用"));
                json!({"kind":"reply","reply":"不能写入该位置"})
            }
        };
        json!({"content":tool.to_string()})
    }).await;
    for _ in 0..2 {
        g.desktop_input_for(ASSISTANT, "菜单", None, MAIN_CHAT, "repeat")
            .await
            .unwrap();
    }
    assert!(!root.parent().unwrap().join("escape").exists());
    assert!(list(&g).is_empty());
    let ctx = g.agent.context(MAIN_CHAT, "desktop").unwrap();
    assert_eq!(ctx.len(), 2);
    assert_eq!(ctx[1]["text"], "不能写入该位置");
    assert!(g.desktop_guides().is_empty());
}

#[tokio::test]
async fn no_model_explains_setup_and_recall_is_scoped() {
    let (_dir, g, _) = setup().await;
    g.agent.set("profiles", &json!([])).unwrap();
    g.agent
        .message(MAIN_CHAT, "other", "hidden", "assistant", "不可见的项目")
        .unwrap();
    g.desktop_input(ASSISTANT, "我有哪些项目", None)
        .await
        .unwrap();
    assert!(g.desktop_guides().is_empty() && list(&g).is_empty());
    let history = g
        .observe("recall", &json!({"query":"项目"}), MAIN_CHAT, "desktop")
        .await
        .unwrap();
    assert_eq!(history.as_array().unwrap().len(), 1);
    assert!(!history.to_string().contains("不可见"));
    assert!(g.agent.context(MAIN_CHAT, "desktop").unwrap()[1]["text"]
        .as_str()
        .unwrap()
        .contains("启用"));
}

#[tokio::test]
async fn native_text_is_not_a_function_call() {
    let (_dir, g, _) = setup().await;
    mock(
        &g,
        true,
        |_| json!({"content":r#"{"kind":"tool","name":"list_projects","arguments":{}}"#}),
    )
    .await;
    g.desktop_input(ASSISTANT, "给我举一个工具调用示例", None)
        .await
        .unwrap();
    assert!(g.agent.context(MAIN_CHAT, "desktop").unwrap()[1]["text"]
        .as_str()
        .unwrap()
        .contains("list_projects"));
    assert!(list(&g).is_empty());
}

#[tokio::test]
async fn repeated_tool_calls_stop_and_clear_activity() {
    let (_dir, g, _) = setup().await;
    mock(
        &g,
        true,
        |_| json!({"tool_calls":[call("a","list_projects",json!({}))]}),
    )
    .await;
    g.desktop_input(ASSISTANT, "项目", None).await.unwrap();
    assert!(g.agent_tasks().unwrap()["activity"].is_null());
    assert!(g.agent.context(MAIN_CHAT, "desktop").unwrap()[1]["text"]
        .as_str()
        .unwrap()
        .contains("重复"));
    assert!(list(&g).is_empty());
}
