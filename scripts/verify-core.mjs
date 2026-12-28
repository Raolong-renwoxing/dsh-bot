// Run after building chaobot-core (debug). Requires Node 22.4+ with WebSocket.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const bin = resolve(process.argv[2] ?? "target/debug/chaobot-core" + (process.platform === "win32" ? ".exe" : ""));
const host = "127.0.0.1";
const port = 8787;
const probe = createServer().listen(port, host);
await once(probe, "listening");
await new Promise(resolve => probe.close(resolve));
const native = process.argv[3] === "native";
const desktop = process.argv[3] === "desktop" || native;
if (!desktop) assert.equal(spawnSync(bin, ["--help"], { windowsHide: true }).status, 0);
const dir = mkdtempSync(join(tmpdir(), "chaobot-core-"));
const options = { cwd: dir, windowsHide: true, env: { ...process.env, DSH_HOME: dir } };
const save = (file, value) => writeFileSync(join(dir, file), JSON.stringify(value));
mkdirSync(join(dir, "dsh-bot"));
save("dsh-bot/app-config.json", { mcp: { port, token: "test-only" } });
save("config.json", {
  isConfigured: true,
  model: { provider: "openai-compatible", baseUrl: "http://127.0.0.1:1", modelName: "fixture", apiKey: "" },
  wecom: { enabled: false, corpId: "", agentId: "", botId: "", secret: "", allowedUserId: "" },
  tools: { defaultWorker: "dsh", defaultRepoRoot: dir, claudeBin: "claude", codexBin: "codex", dshBin: "dsh", dshPort: 39180 },
  safety: { requireHighRiskApproval: true, isolateWorktreesByDefault: true, stallTimeoutSecs: 180,
    turnTimeoutSecs: 1800, maxConcurrentTasks: 3, highRiskActions: ["git_push"] },
});
const ui = process.argv[3] === "ui";
const mode = ui || desktop ? undefined : process.argv[3];
const multi = mode === "multi" || mode === "focused";
if (mode) assert.ok(process.platform === "win32" && (multi || ["recent", "full"].includes(mode)));
const nonce = crypto.randomUUID();
const createdAt = new Date().toISOString();
const messages = Array.from({ length: multi ? 100 : mode ? 1000 : 105 }, (_, i) => ({
  id: nonce + i, sessionId: "chaobot", role: "assistant", content: "历史消息 " + i + (mode ? "测试内容".repeat(multi ? 125 : 1400) : ""), createdAt,
  approvalId: i === 1 ? "ap" : undefined,
}));
if (native && process.env.CHAOBOT_LONG === "1") {
  messages.at(-1).content = Array.from({ length: 96 }, (_, i) => [
    "## 第 " + (i + 1) + " 节 · 排版与性能",
    "复核 **原生窗口** 的混合文本，包含中文、Emoji 👩‍💻 和 `ListState`。".repeat(3),
    "- 检查消息切换与输入响应\n- 核对折叠边界和滚动位置",
    "> 引用内容保留上下文。",
    "```rust\nfn render() {\n    let n = " + i + ";\n}\n```",
    i % 8 === 0 ? "x".repeat(2048) : "消息结尾 " + i,
  ].join("\n\n")).join("\n\n");
  console.log("Expanded fixture bytes", Buffer.byteLength(messages.at(-1).content));
}
let tasks = ["dsh", "codex"].map(worker => ({
  id: worker, worker, projectName: "fixture", title: "分页测试任务", repoRoot: dir, workingDir: dir,
  status: "completed", archived: false, unread: false, lastPrompt: "q", lastOutputPreview: "ok",
  diffPatch: "+fixture", createdAt, updatedAt: createdAt,
}));
if (native && process.env.CHAOBOT_UI_FIXTURE === "1") {
  messages.splice(0, messages.length,
    { id: nonce + "u1", sessionId: "chaobot", role: "user", source: "wecom", createdAt,
      content: "让 DSH 补全缓存层单测，验证并发写入与空值边界，全绿后把改动整理好。" },
    { id: nonce + "a1", sessionId: "chaobot", role: "assistant", createdAt,
      thinking: "先检查现有缓存实现和测试缺口，再决定需要补哪些并发与空值用例。",
      steps: [
        { id: "step-1", tool: "read_file", summary: "读取缓存实现与现有测试", durationMs: 184, status: "done", output: null },
        { id: "step-2", tool: "edit_file", summary: "补齐并发写入和空值边界用例", durationMs: 612, status: "done", output: null },
        { id: "step-3", tool: "run_tests", summary: "执行缓存模块测试集", durationMs: 1320, status: "done", output: null },
      ],
      dispatchTaskId: "t-105",
      content: "## 今日进展\n缓存模块的 **边界测试** 已通过。\n- 已覆盖空值和并发写入\n- 仍需确认发布分支\n\n> 建议先核对变更，再决定是否发布。\n\n| 项目 | 结果 | 说明 |\n| --- | ---: | --- |\n| 单元测试 | 18 | 全部通过 |\n| 代码格式 | 1 | `cargo fmt --check` |\n\n```rust\n#[test]\nfn concurrent_inserts_are_visible() {\n    let cache = Cache::default();\n    assert!(cache.insert(\"k\", \"v\"));\n}\n```" },
    { id: nonce + "u2", sessionId: "chaobot", role: "user", createdAt,
      content: "给我看一下具体的改动。" },
    { id: nonce + "a2", sessionId: "chaobot", role: "assistant", createdAt,
      approvalId: "ap",
      content: "改动已经整理完毕。推送前触发了高风险保护，请核对将要执行的 `git push` 命令后决定。" },
    { id: nonce + "a3", sessionId: "chaobot", role: "assistant", createdAt,
      errorCard: { id: "err-demo", title: "模型连接尚未就绪", reason: "当前使用本地回环测试地址，请在设置中核对模型端点与密钥。", fixLabel: "前往模型设置", fixTab: "model" },
      content: "" },
  );
  const diffPatch = [
    "diff --git a/crates/cache/src/lib.rs b/crates/cache/src/lib.rs",
    "index 39a3c18..a1b2c3d 100644",
    "--- a/crates/cache/src/lib.rs",
    "+++ b/crates/cache/src/lib.rs",
    "@@ -42,7 +42,11 @@ impl Cache {",
    " pub fn insert(&self, key: &str, value: &str) -> bool {",
    "-    self.map.lock().unwrap().insert(key.into(), value.into());",
    "+    let mut guard = self.map.lock().unwrap();",
    "+    if key.is_empty() { return false; }",
    "+    guard.insert(key.into(), value.into());",
    "+    self.metrics.writes.fetch_add(1, Ordering::Relaxed);",
    "     true",
    " }",
    "@@ -88,6 +92,14 @@ mod tests {",
    "+#[test]",
    "+fn empty_key_is_rejected() {",
    "+    let cache = Cache::default();",
    "+    assert!(!cache.insert(\"\", \"value\"));",
    "+}",
  ].join("\n");
  tasks = [
    {
      id: "t-104", worker: "dsh", projectName: "dsh-bot",
      title: "DSH 权限审批等待测试", repoRoot: dir, workingDir: dir + "/.worktrees/t-104",
      worktreePath: dir + "/.worktrees/t-104", branchName: "chaobot/t-104-approval",
      nativeSessionId: "native-demo-104", attemptId: "attempt-104", status: "waiting_approval",
      archived: false, unread: true, needsReview: false,
      lastPrompt: "整理本次改动并推送到远端分支",
      lastOutputPreview: "即将推送 4 个提交到 origin/main，需要你的确认。",
      diffSummary: "4 个文件变更 · +24 / -6", diffPatch, terminalTail: ["$ git status --short", " M crates/cache/src/lib.rs"],
      outputFiles: [], errorMessage: null, deliverFilesToWecom: false, createdAt, updatedAt: createdAt,
      dshReceipt: { requestId: "req-104", sessionId: "native-demo-104", hostHome: dir, submittedAtMs: 1798416000000, accepted: true, reconciling: false },
    },
    {
      id: "t-105", worker: "dsh", projectName: "dsh-bot",
      title: "补全缓存层单测并交付", repoRoot: dir, workingDir: dir + "/.worktrees/t-105",
      worktreePath: dir + "/.worktrees/t-105", branchName: "chaobot/t-105-cache-tests",
      nativeSessionId: "native-demo-105", attemptId: "attempt-105", status: "completed",
      archived: false, unread: false, needsReview: false,
      lastPrompt: "补全缓存模块的并发写入、空值边界和 TTL 过期测试，确认全部通过后汇报。",
      lastOutputPreview: "18 项缓存单元测试全部通过，4 个文件已更新。",
      diffSummary: "4 个文件变更 · +312 / -19 · 18 passed", diffPatch,
      terminalTail: [
        "$ cargo test cache -- --nocapture",
        "running 18 tests",
        "test cache::empty_key_is_rejected ... ok",
        "test cache::concurrent_inserts_are_visible ... ok",
        "test result: ok. 18 passed; 0 failed; finished in 1.32s",
        "$ cargo fmt --check",
      ],
      outputFiles: ["docs/cache-report.md", "tests/cache_edge_cases.rs"],
      errorMessage: null, deliverFilesToWecom: true, createdAt, updatedAt: createdAt,
      dshReceipt: { requestId: "req-105", sessionId: "native-demo-105", hostHome: dir, submittedAtMs: 1798416000000, accepted: true, reconciling: false,
        proof: { requestSeq: 420, firstTurn: 7, finalTurn: 7, endSeq: 438, toolResults: 14 } },
    },
    {
      id: "codex", worker: "codex", projectName: "gateway-ops",
      title: "日志分析待补充筛选条件", repoRoot: dir + "/gateway-ops", workingDir: dir + "/gateway-ops",
      worktreePath: null, branchName: null, nativeSessionId: null, attemptId: "attempt-codex", status: "waiting_input",
      archived: false, unread: true, needsReview: false,
      lastPrompt: "分析昨晚网关 502 日志", lastOutputPreview: "请确认要统计的时间范围与上游区域。",
      diffSummary: null, diffPatch: null, terminalTail: null, outputFiles: [], errorMessage: null,
      deliverFilesToWecom: false, createdAt, updatedAt: createdAt,
    },
  ];
}
const sessions = { chaobot: messages };
if (multi) {
  for (let n = 1; n < 100; n++) {
    const sessionId = "session-" + n;
    sessions[sessionId] = messages.map(m => ({ ...m, sessionId, id: sessionId + "-" + m.id, approvalId: undefined }));
  }
}
const activities = native && process.env.CHAOBOT_UI_FIXTURE === "1" ? [
  { id: "act-1", kind: "completed", title: "缓存层单测已交付", detail: "18 项测试全部通过，4 个文件已更新", sessionId: "t-105", worker: "dsh", timestamp: createdAt },
  { id: "act-2", kind: "alert", title: "高风险审批等待处理", detail: "即将推送 4 个提交到 origin/main", sessionId: "t-104", worker: "dsh", timestamp: createdAt },
] : [];
const persisted = { taskCounter: 2, tasks, messages: sessions, activities, routines: [],
  daemonLogs: [], approvals: { ap: { id: "ap", taskId: native && process.env.CHAOBOT_UI_FIXTURE === "1" ? "t-104" : "dsh", worker: "dsh", category: "git_push",
    actionLabel: "测试审批", targetPath: "a", commandPreview: "preview", impactSummary: "abc",
    status: "pending", createdAt } } };
save("state.json", persisted);
// Prepare the writable state directory before launching the headless child.
// Some Windows sandbox profiles deny the child creating its first lock file
// even though it can open and lock an existing empty file.
writeFileSync(join(dir, "state.lock"), "");

if (native) {
  const { verifyNative } = await import("./verify-native.mjs");
  await verifyNative(bin, options, dir, nonce);
} else if (desktop) {
  const { verifyResident } = await import("./verify-resident.mjs");
  await verifyResident(bin, options, dir, nonce);
} else {
  await verifyCore();
}

async function verifyCore() {
  const core = spawn(bin, ["--data-dir", dir], { ...options, stdio: "inherit" });
  const exited = once(core, "exit");
  const get = path => fetch("http://" + host + ":" + port + "/api/" + path, { signal: AbortSignal.timeout(5000) });
  async function json(path) {
    const response = await get(path);
    assert.equal(response.status, 200, path);
    return response.json();
  }
  try {
    for (let i = 0; i < 600 && core.exitCode === null; i++) {
      if (await get("health").then(r => r.ok, () => false)) break;
      await delay(100);
    }
    assert.equal(core.exitCode, null);
    if (mode) {
      await measureReconnects();
    } else {
      await verify();
      if (ui) {
        const { verifyHistoryUI } = await import("./verify-history-ui.mjs");
        await verifyHistoryUI();
      }
    }
  } finally {
    core.kill();
    await exited;
    rmSync(dir, { recursive: true, force: true });
  }

  async function verify() {
    const boot = await json("bootstrap?history=recent");
    assert.equal(boot.messages.chaobot[0].id, messages[55].id);
    assert.equal(boot.config.isConfigured, true);
    const focused = await json("bootstrap?history=recent&sessionId=chaobot");
    assert.equal(focused.historySessionId, "chaobot");
    assert.deepEqual(focused.messages, boot.messages);
    const empty = await json("bootstrap?history=recent&sessionId=dsh");
    assert.deepEqual(empty.messages, { dsh: [] });
    assert.deepEqual(empty.historyCursors, {});
    assert.deepEqual(empty.approvals, boot.approvals);
    assert.deepEqual(empty.tasks, boot.tasks);
    const second = join(dir, "second");
    assert.equal(spawnSync(bin, ["--data-dir", second], { ...options, timeout: 5000 }).status, 1);
    assert.equal(existsSync(second), false);
    const full = await json("bootstrap");
    assert.equal(full.messages.chaobot.length, 105);
    assert.equal(full.tasks[0].diffPatch, "+fixture");
    assert.equal(boot.tasks.length, 1);
    assert.ok(!boot.tasks[0].diffPatch);
    assert.deepEqual(boot.deferredDiffIds, ["dsh"]);
    assert.equal((await json("tasks/dsh/diff")).diffPatch, "+fixture");
    assert.equal((await get("tasks/codex/diff")).status, 404);
    for (let i = 0; i < 2; i++) {
      const ws = new WebSocket("ws://" + host + ":" + port + "/ws/events?history=recent");
      try {
        const [event] = await once(ws, "message", { signal: AbortSignal.timeout(5000) });
        const frame = JSON.parse(event.data);
        assert.equal(frame.type, "execution_snapshot");
        for (const key of ["messages", "historyCursors", "approvals", "tasks", "deferredDiffIds"])
          assert.deepEqual(frame[key], boot[key]);
        assert.equal(frame.approvals.ap.status, "pending");
      } finally { ws.close(); }
    }
    const path = "sessions/chaobot/messages?";
    const earlier = cursor => json(path + new URLSearchParams(cursor));
    const middle = await earlier(boot.historyCursors.chaobot);
    const first = await earlier(middle.cursor);
    assert.equal(first.cursor, null);
    assert.deepEqual([first.messages.length, middle.messages.length, boot.messages.chaobot.length], [5, 50, 50]);
    assert.deepEqual([...first.messages, ...middle.messages, ...boot.messages.chaobot], full.messages.chaobot);
    assert.equal((await get(path + "offset=55&beforeId=missing")).status, 409);
    console.log("PASS core startup, duplicate, full/recent, WS reconnect, history, approvals, diff");
  }

  // Sample only the Rust process. The WebSocket client and sampler are separate.
  async function measureReconnects() {
    const sampler = spawn("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `
      $p = Get-Process -Id ${core.pid}
      while (!$p.HasExited) {
        $p.Refresh()
        [Console]::WriteLine("$($p.PrivateMemorySize64) $($p.WorkingSet64)")
        [Threading.Thread]::Sleep(5)
      }
    `], { ...options, stdio: ["ignore", "pipe", "inherit"] });
    const { createInterface } = await import("node:readline");
    const lines = createInterface({ input: sampler.stdout });
    const samples = [];
    lines.on("line", line => samples.push(line.split(" ").map(Number)));
    try {
      await once(lines, "line", { signal: AbortSignal.timeout(10000) });
      await delay(500);
      const idle = samples.at(-1);
      const start = samples.length;
      let bytes;
      const history = multi ? (mode === "focused" ? "recent&sessionId=chaobot" : "recent") : mode;
      for (let i = 0; i < 30; i++) {
        const ws = new WebSocket("ws://" + host + ":" + port + "/ws/events?history=" + history);
        try {
          const [event] = await once(ws, "message", { signal: AbortSignal.timeout(10000) });
          const frame = JSON.parse(event.data);
          assert.equal(frame.messages.chaobot.length, mode === "full" ? 1000 : 50);
          assert.equal(Object.keys(frame.messages).length, mode === "multi" ? 100 : 1);
          assert.ok(frame.messages.chaobot[0].id.startsWith(nonce));
          bytes = Buffer.byteLength(event.data);
        } finally { ws.close(); }
        await delay(40);
      }
      const active = samples.slice(start);
      await delay(1000);
      const end = samples.at(-1);
      for (const [index, metric] of ["private", "workingSet"].entries()) {
        const peak = Math.max(...active.map(row => row[index]));
        const mib = n => Number((n / 1048576).toFixed(2));
        console.log(JSON.stringify({ mode, metric, bytes, samples: active.length, idleMiB: mib(idle[index]),
          peakMiB: mib(peak), growthMiB: mib(peak - idle[index]), after1sMiB: mib(end[index]) }));
      }
    } finally {
      sampler.kill();
    }
  }
}
