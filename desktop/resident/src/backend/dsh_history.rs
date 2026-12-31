//! Validate only a contiguous suffix ending at the sampled journal cursor.
//! Session-wide deltas, inbox acceptance and message text alone prove nothing.
use super::{Observation, Reader};
use crate::backend::{
    dsh_bridge::{extract_assistant_parts, DshTurnOutcome},
    llm::split_thinking_and_content,
    models::{DshProof, DshReceipt},
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

impl Reader<'_> {
    pub(super) async fn history(&self, cursor: u64, prompt: &str) -> Result<Observation, String> {
        let mut request = json!({
            "address":{"kind":"session","sessionId":self.receipt.session_id},
            "throughSeq":cursor, "maxMessages":64
        });
        let mut events = Vec::new();
        let mut before = cursor + 1;
        let mut matched = false;
        for _ in 0..8 {
            let mut page = self
                .read("session/events", json!({"request": request}))
                .await?;
            let Some(more) = page["hasMore"].as_bool() else {
                return Ok(Observation::Review("DSH 回执分页标记缺失".into()));
            };
            if page["cursor"] != cursor {
                return Ok(Observation::Review("DSH 回执游标不一致".into()));
            }
            let Some(records) = page["records"].as_array_mut() else {
                return Ok(Observation::Review("DSH 回执记录缺失".into()));
            };
            // maxMessages limits messages, not log entries.
            if records.is_empty() || events.len() + records.len() > 4096 {
                return Ok(Observation::Review("DSH 回执为空或超过核对范围".into()));
            }
            for record in records.iter_mut().rev() {
                let Some(event) = record.get_mut("event").map(Value::take) else {
                    return Ok(Observation::Review("DSH 记录缺少事件".into()));
                };
                if record["type"] != "event"
                    || before == 0
                    || event["seq"] != before - 1
                    || event["type"].as_str().is_none()
                {
                    return Ok(Observation::Review("DSH 回执乱序、重复或有缺口".into()));
                }
                before -= 1;
                if event["type"] == "user/message"
                    && event["data"]["source"]["rpcId"] == self.receipt.request_id
                {
                    matched = true;
                }
                let start = matched && event["type"] == "turn/start";
                events.push(event);
                if start {
                    events.reverse();
                    return Ok(match validate(&events, self.receipt, prompt, cursor) {
                        Ok(verdict) => verdict,
                        Err(reason) => Observation::Review(reason),
                    });
                }
            }
            if !more {
                if before != 0 || matched {
                    return Ok(Observation::Review("DSH 缺少完整的起始轮次".into()));
                }
                return Ok(Observation::Incomplete("未找到与原请求匹配的 DSH 执行记录".into()));
            }
            request["beforeSeq"] = json!(before);
        }
        Ok(Observation::Review("DSH 回执超过分页上限".into()))
    }
}

#[derive(PartialEq)]
enum End {
    Completed,
    Interrupted,
}

fn validate(
    events: &[Value],
    receipt: &DshReceipt,
    prompt: &str,
    cursor: u64,
) -> Result<Observation, String> {
    let first = events[0]["data"]["turn"].as_u64().ok_or("DSH 缺少轮次号")?;
    let mut turn = first;
    let mut end = None;
    let mut prior = None;
    let mut admitted = false;
    let mut request_seq = None;
    let mut reply = None;
    let mut end_seq = 0;
    let mut tools = HashMap::new();
    let mut results = 0;
    let mut tool_errors = 0;
    let mut tail = Vec::new();
    let mut children = HashSet::new();
    let mut pending_children = HashSet::new();

    for e in &events[1..] {
        let data = &e["data"];
        let kind = e["type"].as_str().unwrap_or_default();
        if kind == "turn/start" {
            if end.is_none()
                || !admitted
                || turn == u64::MAX
                || Some(turn + 1) != data["turn"].as_u64()
            {
                return Err("DSH 轮次不连续".into());
            }
            turn += 1;
            prior = end.take();
            admitted = false;
            reply = None;
            continue;
        }
        if matches!(
            kind,
            "assistant/message" | "assistant/attempt" | "tool/call" | "tool/result" | "turn/end"
        ) && (end.is_some() || !admitted || data["turn"] != turn)
        {
            return Err("DSH 回执与请求轮次不符".into());
        }
        match kind {
            "user/message" => {
                if e["surfaceOp"] != "append" || end.is_some() {
                    return Err("DSH 消息已改写或不属于当前轮次".into());
                }
                let source = &data["source"];
                let kind = source["kind"]
                    .as_str()
                    .ok_or("DSH 消息缺少来源或已改写")?;
                let has_rpc = !source["rpcId"].is_null();
                match kind {
                    "runtime-context" if !has_rpc => continue,
                    "user"
                        if !admitted
                            && prior.is_none()
                            && source["rpcId"] == receipt.request_id =>
                    {
                        let parts = data["content"].as_array().ok_or("DSH 请求内容格式异常")?;
                        if parts.len() != 1
                            || parts[0]["type"] != "text"
                            || parts[0]["text"] != prompt
                        {
                            return Err("DSH 请求正文与本轮指令不符".into());
                        }
                        request_seq = e["seq"].as_u64();
                    }
                    "session-auto-resume" if !admitted && prior == Some(End::Interrupted) && !has_rpc => {}
                    "subagent-settled" | "agent-message"
                        if request_seq.is_some()
                            && (admitted || prior == Some(End::Completed))
                            && !has_rpc =>
                    {
                        let child = source["senderSessionId"]
                            .as_str()
                            .ok_or("DSH 子任务缺少来源")?;
                        if !children.contains(child) {
                            return Err("无法核对唤醒主任务的子会话".into());
                        }
                        if kind == "subagent-settled" {
                            if source["stopReason"] != "completed" {
                                return Err("DSH 子任务未正常完成".into());
                            }
                            pending_children.remove(child);
                        }
                        reply = None;
                    }
                    "user" => return Err("DSH 存在其他请求或无法归属的续跑".into()),
                    "session-auto-resume" | "subagent-settled" | "agent-message" => {
                        return Err(format!(
                            "DSH 自动续跑来源无法归属（{kind}，seq {}）",
                            e["seq"]
                        ));
                    }
                    // DSH adds harness-owned context and notices inside an open
                    // turn (ptc-mode, time-context, skill catalogs, reminders…).
                    // They carry no user rpcId and are not the request being
                    // receipted. Keep the current reply instead of rejecting a
                    // completed answer just because DSH gained a new notice kind.
                    _ if !has_rpc && admitted => continue,
                    _ => {
                        return Err(format!(
                            "DSH 回执含无法归属的消息来源 {kind}（seq {}）",
                            e["seq"]
                        ));
                    }
                }
                admitted = true;
            }
            "subagent/catalog" if end.is_none() => {
                let id = data["childId"].as_str().ok_or("DSH 子任务缺少标识")?;
                children.insert(id);
                if data["mode"] == "continuable" {
                    pending_children.insert(id);
                }
            }
            "assistant/attempt" => reply = None,
            "assistant/message" => {
                if e["surfaceOp"] != "append" || !tools.is_empty() {
                    return Err("DSH 助手消息已改写或工具尚无回执".into());
                }
                let content = data["message"]["content"]
                    .as_array()
                    .ok_or("DSH 消息正文格式异常")?;
                for block in content.iter().filter(|b| b["type"] == "tool-call") {
                    let id = block["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("DSH 工具请求缺少标识")?;
                    let step = data["step"].as_u64().ok_or("DSH 工具请求缺少步骤")?;
                    if tools.insert(id, (step, None)).is_some() {
                        return Err("DSH 工具请求重复".into());
                    }
                }
                reply = if data["interrupted"].as_bool() == Some(true) || !tools.is_empty() {
                    None
                } else {
                    Some(e)
                };
            }
            "tool/call" => {
                let id = data["callId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("DSH 工具调用缺少标识")?;
                let (step, seq) = tools.get_mut(id).ok_or("DSH 工具调用未匹配到请求")?;
                if data["step"] != *step || seq.replace(&e["seq"]).is_some() {
                    return Err("DSH 工具调用重复或跨步骤".into());
                }
                let name: String = data["name"]
                    .as_str()
                    .unwrap_or("tool")
                    .chars()
                    .take(80)
                    .collect();
                tail.push(format!(
                    "DSH 第 {turn} 轮 · 工具 {name} · 调用序号 {}",
                    e["seq"]
                ));
                reply = None;
            }
            "tool/result" => {
                let message = &data["message"];
                let id = message["toolCallId"]
                    .as_str()
                    .ok_or("DSH 工具结果缺少调用标识")?;
                let Some((step, Some(seq))) = tools.remove(id) else {
                    return Err("DSH 工具结果无法配对".into());
                };
                if data["error"]["code"] == "TOOL_OUTCOME_UNKNOWN" {
                    return Err("DSH 工具已启动但结果未知".into());
                }
                let Some(is_error) = message["isError"].as_bool() else {
                    return Err("DSH 工具执行报错或回执不一致".into());
                };
                if data["step"] != step
                    || message["source"]["callId"] != id
                    || e["surfaceOp"] != "append"
                    || e["sourceEventSeqs"] != json!([seq])
                    || (!data["error"].is_null() && !is_error)
                {
                    return Err("DSH 工具执行报错或回执不一致".into());
                }
                if is_error {
                    tool_errors += 1;
                    let code = data["error"]["code"]
                        .as_str()
                        .or_else(|| data["error"]["name"].as_str())
                        .filter(|s| !s.is_empty());
                    if let Some(code) = code {
                        tail.push(format!(
                            "DSH 第 {turn} 轮 · 工具调用 {id} 返回错误（{code}）后继续"
                        ));
                    } else {
                        tail.push(format!("DSH 第 {turn} 轮 · 工具调用 {id} 返回错误后继续"));
                    }
                }
                results += 1;
            }
            "turn/end" => {
                if !tools.is_empty() {
                    return Err("DSH 有工具调用缺少执行回执".into());
                }
                let reason = &data["reason"];
                end = Some(match reason["kind"].as_str() {
                    Some("completed") => End::Completed,
                    Some("interrupted") => End::Interrupted,
                    Some("aborted") if reason["reason"]["kind"] == "disposed" => End::Interrupted,
                    _ => return Err("DSH 轮次未正常完成".into()),
                });
                end_seq = e["seq"].as_u64().ok_or("DSH 缺少结束序号")?;
            }
            _ => {}
        }
    }
    if end == Some(End::Interrupted) {
        return Ok(Observation::Interrupted(cursor));
    }
    if end != Some(End::Completed) || !pending_children.is_empty() {
        return Ok(Observation::Incomplete("DSH 原任务或子任务尚无完整终态".into()));
    }
    let (text, thinking) = extract_assistant_parts(reply.ok_or("DSH 没有最终正文")?);
    let (reply, thinking) = split_thinking_and_content(&text, thinking.as_deref());
    if reply.trim().is_empty() {
        return Err("DSH 最终正文为空".into());
    }
    let proof = DshProof {
        request_seq: request_seq.ok_or("缺少 DSH 请求序号")?,
        first_turn: first,
        final_turn: turn,
        end_seq,
        tool_results: results,
    };
    let error_note = if tool_errors > 0 {
        format!("（含已恢复报错 {tool_errors} 条）")
    } else {
        String::new()
    };
    tail.push(format!(
        "DSH 已核对轮次 {first}–{turn}，工具回执 {results} 条{error_note}，结束序号 {end_seq}"
    ));
    let outcome = DshTurnOutcome {
        session_id: receipt.session_id.clone(),
        reply,
        thinking,
        terminal_tail: tail,
    };
    Ok(Observation::Done(outcome, proof))
}
