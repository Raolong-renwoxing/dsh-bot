//! DSH protocol fault injection. Only loopback traffic and a temporary data directory.
use super::{
    recovery_tests::{control, disk, legacy_task, reopen},
    *,
};
use crate::backend::models::{TaskStatus, WorkerTask};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;
const SID: &str = "session-t-1";
const HOME: &str = "D:/test-host";

async fn seed(status: &str) -> Arc<BackendState> {
    let st = fixture().await;
    st.commit(|s, _| {
        let mut t = legacy_task("t-1", status, &st.data_dir);
        t.attempt_id = "original".into();
        s.tasks.push(t);
        Ok(())
    })
    .await
    .unwrap();
    st
}

async fn restarted() -> Arc<BackendState> {
    let st = seed("running").await;
    st.prepare_dsh_request(
        "t-1",
        "original",
        SID,
        &crate::backend::dsh_bridge::Connection {
            id: 1,
            home: HOME.into(),
        },
        "chaobot-original",
    )
    .await
    .unwrap();
    st.acknowledge_dsh_request("t-1", "original", true)
        .await
        .unwrap();
    let st = reopen(st).await;
    assert!(disk(&st).tasks[0].reconciling());
    st
}

async fn connect(st: &Arc<BackendState>, home: &str) -> Socket {
    let addr = serve(
        Router::new()
            .route("/bridge", get(server::ws_dsh_bridge))
            .with_state(st.clone()),
    )
    .await;
    let (mut ws, _) = connect_async(format!("ws://{addr}/bridge")).await.unwrap();
    let hello = frame(json!({"type":"hello","clientId":"fixture","hostHome":home}));
    ws.send(hello.clone()).await.unwrap();
    ws.send(hello).await.unwrap();
    timeout(Duration::from_secs(3), async {
        while st.dsh_bridge.connection().await.is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    ws
}

async fn wait(st: &BackendState, predicate: impl Fn(&WorkerTask) -> bool) -> WorkerTask {
    timeout(Duration::from_secs(5), async {
        loop {
            let task = st.state.read().await.tasks[0].clone();
            if predicate(&task) {
                return task;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("task did not reach expected phase")
}

async fn respond(ws: &mut Socket, rpc: &Value, value: Value) {
    ws.send(frame(
        json!({"type":"rpc-result","id":rpc["id"],"ok":true,"value":value}),
    ))
    .await
    .unwrap();
}

async fn rpc(ws: &mut Socket, endpoint: &str, value: Value) -> Value {
    let r = receive(ws).await;
    assert_eq!(r["endpoint"], endpoint, "unexpected RPC: {r}");
    respond(ws, &r, value).await;
    r["args"]["request"].clone()
}

fn sample(cursor: usize) -> Value {
    json!({"cursor":cursor,"active":true,"running":false,"queue":[],"pendingInput":[]})
}

fn sessions(st: &BackendState) -> Value {
    json!({"items":[{"sessionId":SID,"cwd":st.data_dir,"running":false}]})
}

fn history(request: &str, text: &str) -> Vec<Value> {
    let mut events = vec![
        json!({"type":"turn/start","data":{"turn":4}}),
        json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"user","rpcId":request},"content":[{"type":"text","text":text}]}}),
        json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"runtime-context"}}}),
    ];
    for step in [1, 2] {
        let id = format!("call-{step}");
        let seq = events.len() + 1;
        events.extend([
            json!({"type":"assistant/message","surfaceOp":"append","data":{"turn":4,"step":step,"message":{"content":[{"type":"tool-call","id":id}]}}}),
            json!({"type":"tool/call","data":{"turn":4,"step":step,"callId":id}}),
            json!({"type":"tool/result","surfaceOp":"append","sourceEventSeqs":[seq],"data":{"turn":4,"step":step,"message":{"toolCallId":id,"source":{"kind":"tool","callId":id},"isError":false}}}),
        ]);
    }
    events.extend([
        json!({"type":"assistant/message","surfaceOp":"append","data":{"turn":4,"step":3,"message":{"content":[{"type":"text","text":"<think>private</think>verified answer"}]}}}),
        json!({"type":"turn/end","data":{"turn":4,"reason":{"kind":"completed"}}}),
    ]);
    events
}

fn page(events: &[Value], start: usize, end: usize) -> Value {
    let records: Vec<_> = (start..end)
        .map(|seq| {
            let mut e = events[seq].clone();
            e["seq"] = json!(seq);
            json!({"type":"event","event":e})
        })
        .collect();
    json!({"cursor":events.len()-1,"records":records,"hasMore":start>0})
}

async fn verify_pages(ws: &mut Socket, st: &BackendState, events: &[Value]) {
    let n = events.len();
    let idle = sample(n - 1);
    assert_eq!(
        rpc(ws, "session/state", idle.clone()).await["sessionId"],
        SID
    );
    rpc(ws, "session/list", sessions(st)).await;
    let newer = rpc(ws, "session/events", page(events, 6, n)).await;
    assert_eq!(newer["throughSeq"], n - 1);
    assert_eq!(newer["address"], json!({"kind":"session","sessionId":SID}));
    let older = rpc(ws, "session/events", page(events, 0, 6)).await;
    assert_eq!(older["beforeSeq"], 6);
    assert_eq!(older["throughSeq"], n - 1);
    rpc(ws, "session/state", idle).await;
}

async fn dispatch(st: &Arc<BackendState>, ws: &mut Socket) -> (Value, Value) {
    let answer = recovery_tests::resume_card(st, "next instruction").await;
    let (response, _) = tokio::join!(
        server::handle_master_message(st.clone(), answer),
        rpc(ws, "session/list", sessions(st))
    );
    assert!(response.dispatched_task_id().is_some(), "{}", response.reply);
    rpc(ws,"session/list",sessions(st)).await;
    let follow = receive(ws).await;
    assert_eq!(follow["endpoint"], "session/follow");
    let prompt = receive(ws).await;
    assert_eq!(prompt["endpoint"], "session/prompt");
    let t = &disk(st).tasks[0];
    let receipt = t.dsh_receipt.as_ref().unwrap();
    assert_eq!(receipt.request_id, prompt["args"]["request"]["requestId"]);
    assert_eq!(receipt.session_id, SID);
    assert!(!receipt.accepted && receipt.proof.is_none());
    (follow, prompt)
}

async fn assert_done(st: &BackendState, ws: &mut Socket) {
    let task = wait(st, |t| !t.active()).await;
    assert_eq!(
        task.status,
        TaskStatus::Completed,
        "{:?}",
        task.error_message
    );
    let r = task.dsh_receipt.unwrap();
    assert!(r.accepted && !r.reconciling && !task.needs_review);
    assert_eq!(r.proof.unwrap().tool_results, 2);
    let state = disk(st);
    let steps = state.messages[&task.id]
        .last()
        .unwrap()
        .steps
        .as_ref()
        .unwrap();
    assert!(steps[0].summary.contains(&r.request_id));
    for thread in [task.id.as_str(), "chaobot"] {
        let messages = &state.messages[thread];
        assert_eq!(
            messages
                .iter()
                .filter(|m| m.content.contains("verified answer"))
                .count(),
            1
        );
        assert!(!messages.last().unwrap().content.contains("private"));
    }
    assert_eq!(
        state
            .activities
            .iter()
            .filter(|a| a.kind == "completed")
            .count(),
        1
    );
    assert!(timeout(Duration::from_millis(150), ws.next())
        .await
        .is_err());
}

#[tokio::test]
async fn prompt_ack_lost_reconnect_recovers_exact_result_without_redispatch() {
    let st = seed("completed").await;
    let mut ws = connect(&st, HOME).await;
    let (_, prompt) = dispatch(&st, &mut ws).await;
    ws.close(None).await.unwrap();
    let task = wait(&st, |t| t.reconciling()).await;
    assert!(!task.dsh_receipt.as_ref().unwrap().accepted);
    let mut ws = connect(&st, HOME).await;
    let events = history(
        prompt["args"]["request"]["requestId"].as_str().unwrap(),
        &task.last_prompt,
    );
    verify_pages(&mut ws, &st, &events).await;
    assert_done(&st, &mut ws).await;
}

#[tokio::test]
async fn modern_stream_text_and_duplicated_end_cannot_bypass_history() {
    let st = seed("completed").await;
    let mut ws = connect(&st, HOME).await;
    let (follow, prompt) = dispatch(&st, &mut ws).await;
    respond(&mut ws, &prompt, json!({"accepted":true})).await;
    let accepted = wait(&st, |t| t.display_state().code == "accepted").await;
    let live = history(&accepted.dsh_receipt.unwrap().request_id, &accepted.last_prompt);
    for e in &live[..2] {
        ws.send(frame(json!({"type":"stream-item","streamId":follow["streamId"],"value":{"type":"event","event":e}}))).await.unwrap();
    }
    wait(&st, |t| t.display_state().code == "executing").await;
    for e in [
        json!({"type":"assistant/message","message":{"content":"wrong turn"}}),
        json!({"type":"turn/end"}),
        json!({"type":"turn/end"}),
    ] {
        ws.send(frame(json!({"type":"stream-item","streamId":follow["streamId"],"value":{"type":"event","event":e}}))).await.unwrap();
    }
    let task = wait(&st, |t| t.dsh_receipt.as_ref().is_some_and(|r| r.accepted)).await;
    let events = history(&task.dsh_receipt.unwrap().request_id, &task.last_prompt);
    verify_pages(&mut ws, &st, &events).await;
    assert_done(&st, &mut ws).await;
}

#[tokio::test]
async fn restart_waits_for_human_then_follows_dsh_native_auto_resume() {
    let st = restarted().await;
    let mut ws = connect(&st, HOME).await;
    let mut busy = sample(3);
    busy["running"] = json!(true);
    for (kind, status) in [
        ("approval", TaskStatus::WaitingApproval),
        ("question", TaskStatus::WaitingInput),
    ] {
        busy["pendingInput"] = json!([kind]);
        rpc(&mut ws, "session/state", busy.clone()).await;
        wait(&st, |t| t.status == status).await;
        assert!(!control(&st, "t-1", "retry", Some("original"))
            .await
            .status()
            .is_success());
    }
    let mut events = history("chaobot-original", "old work");
    events.truncate(9);
    events.extend([
        json!({"type":"turn/end","data":{"turn":4,"reason":{"kind":"interrupted"}}}),
        json!({"type":"turn/start","data":{"turn":5}}),
        json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"session-auto-resume"}}}),
        json!({"type":"assistant/message","surfaceOp":"append","data":{"turn":5,"message":{"content":[{"type":"text","text":"verified answer"}]}}}),
        json!({"type":"turn/end","data":{"turn":5,"reason":{"kind":"completed"}}}),
    ]);
    // During startup a cold journal may show an interruption before the
    // Host decides to resume it. Never take that as success or start a turn.
    let mut cold = sample(9);
    cold["active"] = json!(false);
    cold["queue"] = Value::Null;
    rpc(&mut ws, "session/state", cold.clone()).await;
    rpc(&mut ws, "session/list", sessions(&st)).await;
    rpc(&mut ws, "session/events", page(&events[..10], 0, 10)).await;
    rpc(&mut ws, "session/state", cold).await;
    wait(&st, |t| {
        t.active() && t.last_output_preview.contains("恢复中断轮次")
    })
    .await;
    verify_pages(&mut ws, &st, &events).await;
    assert_done(&st, &mut ws).await;
    let proof = disk(&st)
        .tasks
        .remove(0)
        .dsh_receipt
        .unwrap()
        .proof
        .unwrap();
    assert_eq!(
        (
            proof.first_turn,
            proof.request_seq,
            proof.final_turn,
            proof.end_seq
        ),
        (4, 1, 5, 13)
    );
}

#[tokio::test]
async fn changing_cursor_and_running_child_require_another_sample() {
    let st = restarted().await;
    let mut ws = connect(&st, HOME).await;
    let events = history("chaobot-original", "old work");
    let idle = sample(events.len() - 1);
    let mut list = sessions(&st);
    list["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"sessionId":"child","parentSessionId":SID,"running":true}));
    rpc(&mut ws, "session/state", idle.clone()).await;
    rpc(&mut ws, "session/list", list).await;
    rpc(&mut ws, "session/state", idle).await;
    rpc(&mut ws, "session/list", sessions(&st)).await;
    rpc(&mut ws, "session/events", page(&events, 0, events.len())).await;
    rpc(&mut ws, "session/state", sample(events.len())).await;
    let mut later = events;
    later.push(json!({"type":"session/title","data":{"title":"updated"}}));
    verify_pages(&mut ws, &st, &later).await;
    assert_done(&st, &mut ws).await;
}

#[tokio::test]
async fn cancel_is_rejected_during_reconciliation_and_does_not_cancel_remote() {
    let st = restarted().await;
    let mut ws = connect(&st, HOME).await;
    let events = history("chaobot-original", "old work");
    let idle = sample(events.len() - 1);
    rpc(&mut ws, "session/state", idle.clone()).await;
    rpc(&mut ws, "session/list", sessions(&st)).await;
    rpc(&mut ws, "session/events", page(&events, 0, events.len())).await;
    let r = receive(&mut ws).await;
    assert_eq!(r["endpoint"], "session/state");
    assert_eq!(
        timeout(
            Duration::from_secs(2),
            control(&st, "t-1", "cancel", Some("original"))
        )
        .await
        .unwrap()
        .status(),
        axum::http::StatusCode::CONFLICT
    );
    respond(&mut ws, &r, idle).await;
    assert_done(&st, &mut ws).await;
}

#[tokio::test]
async fn wrong_host_is_never_queried() {
    let st = restarted().await;
    let mut ws = connect(&st, "D:/another-host").await;
    assert!(wait(&st, |t| !t.active()).await.needs_review);
    assert!(timeout(Duration::from_millis(100), ws.next())
        .await
        .is_err());
}

#[tokio::test]
async fn journal_gap_blocks_success_and_retry() {
    let st = restarted().await;
    let mut ws = connect(&st, HOME).await;
    let events = history("chaobot-original", "old work");
    let idle = sample(events.len() - 1);
    rpc(&mut ws, "session/state", idle.clone()).await;
    rpc(&mut ws, "session/list", sessions(&st)).await;
    let mut p = page(&events, 0, events.len());
    p["records"].as_array_mut().unwrap().remove(5);
    rpc(&mut ws, "session/events", p).await;
    rpc(&mut ws, "session/state", idle).await;
    let task = wait(&st, |t| !t.active()).await;
    assert!(task.needs_review && task.dsh_receipt.unwrap().proof.is_none());
    assert!(!control(&st, "t-1", "retry", Some("original"))
        .await
        .status()
        .is_success());
    assert!(timeout(Duration::from_millis(100), ws.next())
        .await
        .is_err());
}

async fn expect_review(events: Vec<Value>, reason: &str) {
    let st = restarted().await;
    let mut ws = connect(&st, HOME).await;
    verify_pages(&mut ws, &st, &events).await;
    let task = wait(&st, |t| !t.active()).await;
    assert!(
        task.needs_review && task.last_output_preview.contains(reason),
        "{task:?}"
    );
    assert!(task.dsh_receipt.unwrap().proof.is_none());
    assert!(!disk(&st).activities.iter().any(|a| a.kind == "completed"));
    assert!(timeout(Duration::from_millis(100), ws.next())
        .await
        .is_err());
}

#[tokio::test]
async fn synthetic_unknown_tool_result_blocks_a_later_success() {
    let mut events = history("chaobot-original", "old work");
    events[5]["data"]["message"]["isError"] = json!(true);
    events[5]["data"]["error"] =
        json!({"name":"ToolOutcomeUnknownError","code":"TOOL_OUTCOME_UNKNOWN"});
    expect_review(events, "已启动但结果未知").await;
}

#[tokio::test]
async fn tool_result_must_cite_the_exact_call_and_step() {
    let mut events = history("chaobot-original", "old work");
    events[8]["sourceEventSeqs"] = json!([4]);
    expect_review(events, "回执不一致").await;
}

#[tokio::test]
async fn manual_followup_is_not_a_native_resume() {
    let mut events = history("chaobot-original", "old work");
    events[10]["data"]["reason"] = json!({"kind":"interrupted"});
    events.extend([
        json!({"type":"turn/start","data":{"turn":5}}),
        json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"user","rpcId":"another"},"content":[{"type":"text","text":"old work"}]}}),
        json!({"type":"assistant/message","surfaceOp":"append","data":{"turn":5,"message":{"content":[{"type":"text","text":"other answer"}]}}}),
        json!({"type":"turn/end","data":{"turn":5,"reason":{"kind":"completed"}}}),
    ]);
    expect_review(events, "其他请求").await;
}

#[tokio::test]
async fn recheck_recovers_a_review_task_without_sending_another_prompt() {
    let st = reopened_review_task().await;
    let mut ws = connect(&st, HOME).await;
    let events = history("chaobot-original", "old work");
    assert!(control(&st, "t-1", "recheck", Some("original"))
        .await
        .status()
        .is_success());
    verify_pages(&mut ws, &st, &events).await;
    assert_done(&st, &mut ws).await;
    assert!(!disk(&st)
        .messages
        .values()
        .flatten()
        .any(|m| m.error_card.is_some() || m.content.contains("待核对")));
    assert!(!control(&st, "t-1", "recheck", Some("another"))
        .await
        .status()
        .is_success());
}

async fn reopened_review_task() -> Arc<BackendState> {
    let st = restarted().await;
    st.commit(|state, _| {
        let task = &mut state.tasks[0];
        task.status = TaskStatus::Failed;
        task.needs_review = true;
        task.dsh_receipt.as_mut().unwrap().reconciling = false;
        Ok(())
    })
    .await
    .unwrap();
    st
}

#[tokio::test]
async fn dsh_in_turn_context_notices_do_not_hide_a_completed_reply() {
    let st = restarted().await;
    let mut ws = connect(&st, HOME).await;
    let mut events = history("chaobot-original", "old work");
    events.splice(
        3..3,
        [
            json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"ptc-mode"},"content":[{"type":"text","text":"fresh PTC environment"}]}}),
            json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"time-context","form":"snapshot"},"content":[{"type":"text","text":"time"}]}}),
            json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"skill-catalog","form":"catalog"},"content":[{"type":"text","text":"skills"}]}}),
            json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"future-harness-notice"},"content":[{"type":"text","text":"new"}]}}),
        ],
    );
    // Tool receipts cite event sequence numbers; the inserted notices shift them.
    for event in &mut events {
        if let Some(seqs) = event["sourceEventSeqs"].as_array_mut() {
            for seq in seqs {
                if let Some(value) = seq.as_u64() {
                    *seq = json!(value + 4);
                }
            }
        }
    }
    verify_pages(&mut ws, &st, &events).await;
    assert_done(&st, &mut ws).await;
}

#[tokio::test]
async fn unknown_wakeup_after_a_completed_turn_still_needs_review() {
    let mut events = history("chaobot-original", "old work");
    events.extend([
        json!({"type":"turn/start","data":{"turn":5}}),
        json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"goal"},"content":[{"type":"text","text":"next goal"}]}}),
        json!({"type":"assistant/message","surfaceOp":"append","data":{"turn":5,"message":{"content":[{"type":"text","text":"unrelated answer"}]}}}),
        json!({"type":"turn/end","data":{"turn":5,"reason":{"kind":"completed"}}}),
    ]);
    expect_review(events, "无法归属").await;
}

#[tokio::test]
async fn request_content_and_turn_must_both_match() {
    let wrong = history("chaobot-original", "other work");
    let mut mismatch = history("chaobot-original", "old work");
    mismatch[9]["data"]["turn"] = json!(7);
    tokio::join!(
        expect_review(wrong, "正文与本轮指令不符"),
        expect_review(mismatch, "请求轮次不符")
    );
}

#[tokio::test]
async fn aborted_turn_or_partial_assistant_is_not_proof() {
    let mut aborted = history("chaobot-original", "old work");
    let mut partial = aborted.clone();
    aborted[10]["data"]["reason"] = json!({"kind":"aborted","reason":{"kind":"user"}});
    partial[9]["data"]["interrupted"] = json!(true);
    tokio::join!(
        expect_review(aborted, "未正常完成"),
        expect_review(partial, "没有最终正文")
    );
}

#[tokio::test]
async fn transient_read_error_then_queue_and_linked_child_settlement() {
    let st = restarted().await;
    let mut ws = connect(&st, HOME).await;
    let r = receive(&mut ws).await;
    assert_eq!(r["endpoint"], "session/state");
    ws.send(frame(
        json!({"type":"rpc-result","id":r["id"],"ok":false,"error":"temporary"}),
    ))
    .await
    .unwrap();
    let mut queued = sample(0);
    queued["queue"] = json!([{"rpcId":"chaobot-original","placement":"queued"}]);
    rpc(&mut ws, "session/state", queued).await;
    let queued_task = wait(&st, |t| t.status == TaskStatus::Queued).await;
    assert_eq!(queued_task.display_state().code, "dsh_queued");
    assert_eq!(queued_task.display_state().label, "DSH 排队中");
    let mut events = history("chaobot-original", "old work");
    events[9] = json!({"type":"subagent/catalog","data":{"childId":"child","mode":"continuable"}});
    events.extend([
        json!({"type":"turn/start","data":{"turn":5}}),
        json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"subagent-settled","senderSessionId":"child","stopReason":"completed"}}}),
        json!({"type":"assistant/message","surfaceOp":"append","data":{"turn":5,"message":{"content":[{"type":"text","text":"verified answer"}]}}}),
        json!({"type":"turn/end","data":{"turn":5,"reason":{"kind":"completed"}}}),
    ]);
    verify_pages(&mut ws, &st, &events).await;
    assert_done(&st, &mut ws).await;
}

#[tokio::test]
async fn recovery_intent_is_single_use_and_stale_receipts_cannot_claim_another_attempt() {
    let st = seed("running").await;
    let key = crate::backend::dsh_bridge::Connection {
        id: 123,
        home: HOME.into(),
    };
    let first = st.prepare_dsh_request("t-1", "original", SID, &key, "chaobot-original");
    let other = st.prepare_dsh_request("t-1", "original", SID, &key, "chaobot-original");
    let (a, b) = tokio::join!(first, other);
    assert_ne!(a.is_ok(), b.is_ok());
    st.commit(|state, _| {
        state.tasks[0].attempt_id = "new-owner".into();
        Ok(())
    })
    .await
    .unwrap();
    let st = reopen(st).await;
    let task = &disk(&st).tasks[0];
    assert!(task.needs_review && !task.active());
    let mut ws = connect(&st, HOME).await;
    assert!(timeout(Duration::from_millis(200), ws.next())
        .await
        .is_err());
}

#[tokio::test]
async fn missing_final_stream_event_recovers_after_timeout_and_does_not_repeat_on_restart() {
    let st = seed("completed").await;
    st.config.write().await.safety.turn_timeout_secs = 1;
    let mut ws = connect(&st, HOME).await;
    let (_, prompt) = dispatch(&st, &mut ws).await;
    respond(&mut ws, &prompt, json!({"accepted":true})).await;
    let task = wait(&st, |t| t.reconciling()).await;
    let events = history(&task.dsh_receipt.unwrap().request_id, &task.last_prompt);
    verify_pages(&mut ws, &st, &events).await;
    assert_done(&st, &mut ws).await;

    // The test router still owns the original instance. Restore only its
    // committed snapshot in a new directory, as if the process had exited.
    let dir = std::env::temp_dir().join(format!("chaobot-test-{}", Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::copy(st.state_path(), dir.join("state.json")).unwrap();
    let restored = BackendState::init_at(dir).await;
    restored.config.write().await.tools.dsh_bridge_token.clear();
    let mut ws = connect(&restored, HOME).await;
    assert_done(&restored, &mut ws).await;
}

#[tokio::test]
async fn failed_terminal_commit_only_retries_reads_and_publishes_once() {
    let st = restarted().await;
    let mut ws = connect(&st, HOME).await;
    let events = history("chaobot-original", "old work");
    let blocker = st.data_dir.join("state.tmp.json");
    std::fs::create_dir(&blocker).unwrap();
    verify_pages(&mut ws, &st, &events).await;
    timeout(Duration::from_secs(3), async {
        while !st
            .state
            .read()
            .await
            .daemon_logs
            .iter()
            .any(|line| line.contains("未提交本轮回执"))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let state = disk(&st);
    assert!(state.tasks[0].active());
    assert!(!state
        .messages
        .values()
        .flatten()
        .any(|m| m.content.contains("verified answer")));
    std::fs::remove_dir(&blocker).unwrap();
    verify_pages(&mut ws, &st, &events).await;
    assert_done(&st, &mut ws).await;
}

#[tokio::test]
async fn replacing_bridge_between_pages_discards_old_read() {
    let st = restarted().await;
    let mut old = connect(&st, HOME).await;
    let stale = history("chaobot-original", "different input");
    let idle = sample(stale.len() - 1);
    rpc(&mut old, "session/state", idle).await;
    rpc(&mut old, "session/list", sessions(&st)).await;
    rpc(&mut old, "session/events", page(&stale, 6, stale.len())).await;
    assert_eq!(receive(&mut old).await["args"]["request"]["beforeSeq"], 6);
    let mut current = connect(&st, HOME).await;
    verify_pages(&mut current, &st, &history("chaobot-original", "old work")).await;
    assert_done(&st, &mut current).await;
}

#[tokio::test]
async fn cursor_advance_during_pagination_resamples_instead_of_marking_review() {
    let st = restarted().await;
    let mut ws = connect(&st, HOME).await;
    let events = history("chaobot-original", "old work");
    let stale_cursor = events.len() - 2;
    rpc(&mut ws, "session/state", sample(stale_cursor)).await;
    rpc(&mut ws, "session/list", sessions(&st)).await;
    let mut advanced = page(&events, 6, events.len() - 1);
    advanced["cursor"] = json!(events.len() - 1);
    rpc(&mut ws, "session/events", advanced).await;
    rpc(&mut ws, "session/state", sample(events.len() - 1)).await;
    verify_pages(&mut ws, &st, &events).await;
    assert_done(&st, &mut ws).await;
}

#[tokio::test]
async fn watchdog_probes_idle_session_without_waiting_for_turn_timeout() {
    let st = seed("completed").await;
    st.config.write().await.safety.turn_timeout_secs = 60;
    st.dsh_bridge.set_watchdog_ms(40);
    let mut ws = connect(&st, HOME).await;
    let (_, prompt) = dispatch(&st, &mut ws).await;
    respond(&mut ws, &prompt, json!({"accepted":true})).await;
    let events = history(
        prompt["args"]["request"]["requestId"].as_str().unwrap(),
        &disk(&st).tasks[0].last_prompt,
    );
    let idle = sample(events.len() - 1);
    let probe = rpc(&mut ws, "session/state", idle).await;
    assert_eq!(probe["sessionId"], SID);
    let _task = wait(&st, |t| t.reconciling()).await;
    verify_pages(&mut ws, &st, &events).await;
    assert_done(&st, &mut ws).await;
}

#[tokio::test]
async fn nullable_json_fields_and_recovered_tool_error_still_verify() {
    let st = restarted().await;
    let mut ws = connect(&st, HOME).await;
    let mut events = history("chaobot-original", "old work");
    events[2]["data"]["source"]["rpcId"] = Value::Null;
    events[5]["data"]["message"]["isError"] = json!(true);
    events[5]["data"]["error"] = json!({"name":"McpToolError","code":"MCP_SERVER_UNAVAILABLE"});
    events[8]["data"]["error"] = Value::Null;
    events[9]["data"]["interrupted"] = json!(false);
    verify_pages(&mut ws, &st, &events).await;
    assert_done(&st, &mut ws).await;
    let tail = disk(&st).tasks[0]
        .terminal_tail
        .as_deref()
        .unwrap_or_default()
        .join("\n");
    assert!(tail.contains("MCP_SERVER_UNAVAILABLE") && tail.contains("已恢复报错 1 条"), "{tail}");
}

#[tokio::test]
async fn tool_error_object_with_is_error_false_is_rejected_as_inconsistent() {
    let mut events = history("chaobot-original", "old work");
    events[5]["data"]["message"]["isError"] = json!(false);
    events[5]["data"]["error"] = json!({"name":"McpToolError","code":"MCP_SERVER_UNAVAILABLE"});
    expect_review(events, "工具执行报错或回执不一致").await;
}

#[tokio::test]
async fn ready_empty_home_and_windows_path_casing_do_not_break_reconciliation() {
    let st = restarted().await;
    let windows_home = "d:\\TEST-HOST\\";
    let mut ws = connect(&st, windows_home).await;
    ws.send(frame(json!({
        "type": "stream-item",
        "streamId": "$events",
        "value": {"type": "ready", "clientId": "fixture", "host": {"home": ""}}
    })))
    .await
    .unwrap();
    let events = history("chaobot-original", "old work");
    let n = events.len();
    let idle = sample(n - 1);
    rpc(&mut ws, "session/state", idle.clone()).await;
    let verbatim_cwd = format!(r"\\?\{}", st.data_dir.display());
    rpc(
        &mut ws,
        "session/list",
        json!({"sessions":[{"sessionId":SID,"projections":{"values":{"workingDirectory":verbatim_cwd}},"running":false}]}),
    )
    .await;
    rpc(&mut ws, "session/events", page(&events, 6, n)).await;
    rpc(&mut ws, "session/events", page(&events, 0, 6)).await;
    rpc(&mut ws, "session/state", idle).await;
    assert_done(&st, &mut ws).await;
}

#[tokio::test]
async fn prepare_dsh_request_emits_awaiting_ack_and_accepts_real_harness_notices() {
    let st = seed("running").await;
    let mut rx = st.events_tx.subscribe();
    st.prepare_dsh_request(
        "t-1",
        "original",
        SID,
        &crate::backend::dsh_bridge::Connection {
            id: 1,
            home: HOME.into(),
        },
        "chaobot-original",
    )
    .await
    .unwrap();
    let ev = timeout(Duration::from_secs(1), rx.recv())
        .await
        .unwrap()
        .unwrap();
    match ev {
        crate::backend::models::WsServerEvent::TaskUpdated { task } => {
            assert_eq!(task.display_state().code, "awaiting_ack");
            assert_eq!(task.display_state().label, "已提交 · 等待 DSH 确认");
        }
        other => panic!("expected TaskUpdated(awaiting_ack), got {other:?}"),
    }

    // Real event shape captured from DSH Desktop session-ab5a2d8d-e7f1-4696-aef0-256e4560facd.
    let st = reopen(st).await;
    let mut ws = connect(&st, HOME).await;
    let events = vec![
        json!({"type":"turn/start","data":{"turn":1}}),
        json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"user","rpcId":"chaobot-original"},"content":[{"type":"text","text":"old work"}]}}),
        json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"runtime-context","form":"snapshot"},"content":[{"type":"text","text":"<system-reminder>cwd</system-reminder>"}]}}),
        json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"skill-catalog","form":"catalog"},"content":[{"type":"text","text":"<system-reminder>skills</system-reminder>"}]}}),
        json!({"type":"user/message","surfaceOp":"append","data":{"source":{"kind":"time-context","form":"snapshot"},"content":[{"type":"text","text":"<system-reminder>time</system-reminder>"}]}}),
        json!({"type":"assistant/message","surfaceOp":"append","data":{"turn":1,"step":1,"interrupted":false,"message":{"content":[{"type":"reasoning","text":"ok"},{"type":"text","text":"就绪"}]}}}),
        json!({"type":"turn/end","data":{"turn":1,"reason":{"kind":"completed"}}}),
    ];
    verify_pages(&mut ws, &st, &events).await;
    let task = wait(&st, |t| t.status == TaskStatus::Completed).await;
    let proof = task.dsh_receipt.as_ref().unwrap().proof.as_ref().unwrap();
    assert_eq!(proof.first_turn, 1);
    assert_eq!(proof.final_turn, 1);
    assert_eq!(proof.tool_results, 0);
    assert_eq!(disk(&st).messages["t-1"].last().unwrap().content, "就绪");
}
