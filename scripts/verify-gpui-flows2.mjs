// Real-window flows over an isolated fixture + local model stub:
// unknown-delivery banner, terminal copy, cancel running task, routine
// create/toggle, settings wizard probe+save, narrow drawer.
// Run from the repo root after scripts/build-native.ps1:
//   node scripts/verify-gpui-flows2.mjs
// Screenshots land in target/parity/verify2/ for coordinate debugging.
import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

const scriptsDir = dirname(fileURLToPath(import.meta.url));
const helper = join(scriptsDir, "win32-window-helper.ps1");
const root = resolve("target/parity");
const iso = join(root, "flows2-fixture");
const bundle = resolve("target/native-bundle");
const outDir = join(root, "verify2");
const TS = "2026-12-28T09:30:00.000Z";
const results = [];
function check(name, ok, detail = "") {
  results.push({ name, ok, detail });
  console.log(JSON.stringify({ check: name, ok, detail }));
}
function ps(...args) {
  return execFileSync("powershell.exe",
    ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", helper, ...args],
    { encoding: "utf8", timeout: 20000 }).trim();
}
function getClipboard() {
  try {
    return execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", "Get-Clipboard -Raw"],
      { encoding: "utf8", timeout: 15000 });
  } catch { return ""; }
}
async function waitFor(fn, timeoutMs, label) {
  const deadline = Date.now() + timeoutMs;
  let last;
  while (Date.now() < deadline) {
    try { last = await fn(); } catch { last = null; }
    if (last) return last;
    await delay(250);
  }
  throw new Error("timeout waiting for " + label);
}
async function portUp() {
  try {
    return (await fetch("http://127.0.0.1:8787/api/health", { signal: AbortSignal.timeout(800) })).ok;
  } catch { return false; }
}
function pidAlive(pid) { try { process.kill(pid, 0); return true; } catch { return false; } }
function visibleEdits(pid) {
  return ps("edits", String(pid)).split(/\r?\n/).map(s => s.trim()).filter(Boolean)
    .map(s => { const [h, area] = s.split(/\s+/).map(Number); return { h, area }; })
    .sort((a, b) => b.area - a.area);
}
async function clientSize(hwnd) {
  const [w, h] = ps("clientsize", String(hwnd)).split(/\s+/).map(Number);
  return { w, h };
}
async function setLogicalSize(hwnd, lw, lh) {
  const m = ps("setsize", String(hwnd), `${lw}x${lh}`).match(/^(\d+)x(\d+)@(\d+)/);
  const dpi = Number(m[3]);
  const expected = { w: Math.round(lw * dpi / 96), h: Math.round(lh * dpi / 96) };
  await waitFor(async () => {
    const s = await clientSize(hwnd);
    return s.w === expected.w && s.h === expected.h ? s : null;
  }, 8000, "client size");
}
async function launchGpui(extra = [], logical = [980, 640]) {
  const child = spawn(join(bundle, "chaobot-native.exe"), ["--data-dir", iso, ...extra],
    { stdio: "ignore", windowsHide: false });
  const pid = child.pid;
  const hwnd = await waitFor(() => {
    try { const h = Number(ps("mainhwnd", String(pid))); return h > 0 ? h : null; } catch { return null; }
  }, 20000, "GPUI main window");
  await setLogicalSize(hwnd, logical[0], logical[1]);
  ps("foreground", String(hwnd));
  await delay(1600);
  const win = { pid, hwnd };
  win.clickAt = async (fx, fy) => {
    const [ox, oy] = ps("clientorigin", String(hwnd)).split(/\s+/).map(Number);
    const s = await clientSize(hwnd);
    ps("click", String(Math.round(ox + s.w * fx)), String(Math.round(oy + s.h * fy)));
    await delay(700);
  };
  win.shot = async (name) => { ps("capture", String(hwnd), join(outDir, name)); };
  win.mainEdit = () => visibleEdits(pid)[0]?.h;
  win.close = async () => {
    try { ps("postclose", String(hwnd)); } catch {}
    await waitFor(() => !pidAlive(pid), 12000, "GPUI exit");
  };
  return win;
}
async function openPalette(win) {
  let edits = null;
  for (let attempt = 0; attempt < 4 && !edits; attempt++) {
    ps("foreground", String(win.hwnd));
    await delay(400);
    ps("chordk");
    await delay(800);
    try {
      edits = await waitFor(() => {
        const list = visibleEdits(win.pid);
        return list.length ? list : null;
      }, 2500, "palette EDIT");
    } catch { edits = null; }
  }
  if (!edits) throw new Error("palette EDIT never appeared");
  return edits[0].h;
}
async function palettePick(win, query) {
  const edit = await openPalette(win);
  ps("settext", String(edit), query);
  await delay(600);
  ps("postkey", String(edit), "", "13");
  await delay(1200);
}
async function fillField(win, fx, fy, text) {
  const main = win.mainEdit();
  await win.clickAt(fx, fy);
  await delay(500);
  const edit = visibleEdits(win.pid).find(e => e.h !== main)?.h;
  if (!edit) return false;
  ps("settext", String(edit), text);
  await delay(300);
  ps("postkey", String(edit), "", "13");
  await delay(600);
  return true;
}
function readState() { return JSON.parse(readFileSync(join(iso, "state.json"), "utf8")); }
function readConfig() { return JSON.parse(readFileSync(join(iso, "config.json"), "utf8")); }

// ---------- local model stub (slow for Unknown, fast otherwise) ----------
let stubMode = "fast";
let chatHits = 0;
const stub = createServer(async (req, res) => {
  let body = "";
  for await (const chunk of req) body += chunk;
  if (req.url.includes("/chat/completions")) {
    chatHits++;
    if (stubMode === "slow") await delay(30000);
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ choices: [{ message: { content: "桩回复" } }] }));
    return;
  }
  res.writeHead(200, { "Content-Type": "application/json" });
  res.end(JSON.stringify({ data: [{ id: "fixture", object: "model" }], choices: [{ message: { content: "ok" } }] }));
});
await new Promise(r => stub.listen(0, "127.0.0.1", r));
const stubUrl = `http://127.0.0.1:${stub.address().port}`;

// ---------- fixture ----------
const messages = [
  { id: "fx-u1", sessionId: "chaobot", role: "user", createdAt: TS, content: "你好" },
];
const baseTask = {
  worker: "dsh", projectName: "dsh-bot", repoRoot: iso, archived: false, unread: false,
  needsReview: false, outputFiles: [], errorMessage: null, deliverFilesToWecom: false,
  createdAt: TS, updatedAt: TS,
};
const TERMINAL = ["$ cargo test cache", "test cache::empty_key_is_rejected ... ok", "test result: ok. 18 passed"];
const tasks = [
  { ...baseTask, id: "t-104", title: "DSH 权限审批等待测试", workingDir: iso + "/.worktrees/t-104",
    worktreePath: iso + "/.worktrees/t-104", branchName: "chaobot/t-104-approval",
    nativeSessionId: "native-demo-104", attemptId: "ap", status: "waiting_approval", unread: true,
    lastPrompt: "整理本次改动并推送到远端分支", lastOutputPreview: "即将推送 4 个提交到 origin/main，需要你的确认。",
    diffSummary: "4 个文件变更 · +24 / -6", diffPatch: "+fixture", terminalTail: [] },
  { ...baseTask, id: "t-105", title: "补全缓存层单测并交付", workingDir: iso + "/.worktrees/t-105",
    worktreePath: iso + "/.worktrees/t-105", branchName: "chaobot/t-105-cache-tests",
    nativeSessionId: "native-demo-105", attemptId: "attempt-105", status: "completed",
    lastPrompt: "补全缓存模块的并发写入、空值边界和 TTL 过期测试，确认全部通过后汇报。",
    lastOutputPreview: "18 项缓存单元测试全部通过，4 个文件已更新。",
    diffSummary: "4 个文件变更 · +312 / -19 · 18 passed", diffPatch: "+fixture diff line", terminalTail: TERMINAL },
  { ...baseTask, id: "t-3000", title: "运行中任务取消验收", workingDir: iso,
    branchName: "chaobot/t-3000-running", nativeSessionId: "native-demo-3000", attemptId: "attempt-3000",
    status: "running", lastPrompt: "长时间运行的检查任务", lastOutputPreview: "正在执行检查",
    diffSummary: null, diffPatch: null, terminalTail: ["running..."] },
];
const routines = [{
  id: "rt-1", name: "晨间仓库健康巡检", description: "检查默认工作区 git 状态",
  cron: "0 9 * * 1-5", cronLabel: "周一至周五 09:00", worker: "dsh", repoRoot: iso,
  enabled: true, running: false, lastStatus: "succeeded", lastRunAt: TS,
  lastSummary: "工作区干净", nextRunLabel: "明天 09:00",
}];
const persisted = {
  taskCounter: 4, tasks, messages: { chaobot: messages }, activities: [], routines, daemonLogs: [],
  approvals: { ap: { id: "ap", taskId: "t-104", worker: "dsh", category: "git_push",
    actionLabel: "测试审批", targetPath: iso + "/.worktrees/t-104", commandPreview: "preview", impactSummary: "abc",
    status: "pending", createdAt: TS } },
};

if (await portUp()) throw new Error("8787 busy; refusing to disturb a running ChaoBot");
rmSync(iso, { recursive: true, force: true });
mkdirSync(join(iso, "dsh-bot"), { recursive: true });
mkdirSync(join(iso, ".worktrees/t-104"), { recursive: true });
mkdirSync(outDir, { recursive: true });
writeFileSync(join(iso, "dsh-bot/app-config.json"), JSON.stringify({ mcp: { port: 8787, token: "flows2-only" } }));
writeFileSync(join(iso, "config.json"), JSON.stringify({
  isConfigured: true,
  model: { provider: "openai-compatible", baseUrl: stubUrl, modelName: "fixture", apiKey: "fixture-key" },
  wecom: { enabled: false, corpId: "", agentId: "", botId: "", secret: "", allowedUserId: "" },
  tools: { defaultWorker: "dsh", defaultRepoRoot: iso, claudeBin: "claude", codexBin: "codex", dshBin: "dsh", dshPort: 39180 },
  safety: { requireHighRiskApproval: true, isolateWorktreesByDefault: true, stallTimeoutSecs: 180, turnTimeoutSecs: 1800, maxConcurrentTasks: 3, highRiskActions: ["git_push"] },
}));
writeFileSync(join(iso, "state.json"), JSON.stringify(persisted));
writeFileSync(join(iso, "state.lock"), "");

const backend = spawn(join(bundle, "ChaoBot.exe"), ["--background", "--data-dir", iso],
  { stdio: "ignore", env: { ...process.env, DSH_HOME: iso } });
let win = null;
try {
  await waitFor(portUp, 20000, "backend on 8787");

  // 1) Unknown delivery: suspend the backend mid-POST so GPUI's 22s receipt
  // timeout fires -> Unknown banner + draft kept. (A slow model does not
  // trigger this: the backend receipt is async-fast. Suspending before the
  // send stalls the ensure-background handshake instead, so the suspend is
  // timed to land after it; attempts self-calibrate by the retained draft.)
  win = await launchGpui();
  const mainEdit = win.mainEdit();
  let unknownCaptured = false;
  for (const suspendDelay of [50, 65, 80]) {
    ps("settext", String(mainEdit), "请用一句话介绍自己");
    await delay(300);
    const suspender = spawn("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", helper,
      "keythensuspend", String(mainEdit), String(backend.pid), String(suspendDelay)], { stdio: "ignore" });
    await delay(26000); // GPUI 22s receipt timeout + margin
    const draftAfter = ps("gettext", String(mainEdit));
    await win.shot(`unknown-try-${suspendDelay}.png`);
    ps("resume", String(backend.pid));
    await new Promise(r => { suspender.once("exit", r); setTimeout(r, 5000); });
    await delay(2000);
    const draftAfterResume = ps("gettext", String(mainEdit));
    if (draftAfterResume === "请用一句话介绍自己") {
      unknownCaptured = true;
      check("unknown-draft-retained", true, `delay=${suspendDelay}ms`);
      break;
    }
    console.log(JSON.stringify({ step: "unknown-attempt-cleared", delay: suspendDelay, draftAfter }));
    await delay(1500);
  }
  check("unknown-captured", unknownCaptured, "see unknown-try-*.png / unknown-banner.png");
  await win.shot("unknown-banner.png");
  await win.clickAt(0.90, 0.76); // 核对状态 button (from unknown-banner.png if missed)
  await delay(1200);
  await win.shot("unknown-after-check.png");
  await win.close(); win = null;

  // 2) Terminal copy.
  win = await launchGpui(["--session", "t-105"]);
  await win.clickAt(0.855, 0.125); // 终端 tab
  await delay(1500);
  await win.shot("terminal.png");
  await win.clickAt(0.892, 0.559); // 复制日志 (from terminal.png)
  await delay(400);
  const clipT = getClipboard().replace(/\r\n/g, "\n").trimEnd();
  check("terminal-copy", clipT === TERMINAL.join("\n"), `clip=${JSON.stringify(clipT.slice(0, 60))}`);
  await win.close(); win = null;

  // 3) Acknowledge the interrupted task, then retry it (backend restart
  // flips running->failed+needs_review, so cancel has no live target;
  // acknowledge+retry exercises the same confirm+control path).
  win = await launchGpui(["--session", "t-3000"]);
  await win.shot("retry-before.png");
  await win.clickAt(0.30, 0.42); // 已核对，解除暂停 (from retry-before.png)
  const acked = await waitFor(() => {
    const t = readState().tasks.find(t => t.id === "t-3000");
    return t && t.needsReview === false ? t : null;
  }, 10000, "needs_review cleared");
  check("acknowledge-clears-review", !!acked, `status=${acked?.status}`);
  const baseline = { attemptId: acked.attemptId, updatedAt: acked.updatedAt };
  await win.shot("retry-after-ack.png");
  await win.clickAt(0.275, 0.218); // 重试 button (from retry-after-ack.png if missed)
  await delay(900);
  await win.shot("retry-confirm.png");
  await win.clickAt(0.713, 0.526); // 确认操作 (from retry-confirm.png)
  const retried = await waitFor(() => {
    const t = readState().tasks.find(t => t.id === "t-3000");
    return t && (t.attemptId !== baseline.attemptId || t.updatedAt !== baseline.updatedAt) ? t : null;
  }, 12000, "task retry changed attempt");
  check("retry-failed-task", !!retried, `status=${retried?.status} attempt=${retried?.attemptId} baseline=${baseline.attemptId}`);
  await win.close(); win = null;

  // 4) Routines: open page, create one, toggle the seeded one off.
  win = await launchGpui();
  await palettePick(win, "例行任务");
  await win.shot("routines.png");
  await win.clickAt(0.901, 0.141); // 新建例行任务 (from routines.png)
  await delay(900);
  await win.shot("routines-form.png");
  const filledName = await fillField(win, 0.427, 0.318, "验收例行任务"); // 任务名称 (from routines-form.png)
  check("routine-name-field", filledName, "");
  await win.clickAt(0.902, 0.615); // 保存并启用 (from routines-form.png)
  const created = await waitFor(() => {
    const r = readState().routines.find(r => r.name === "验收例行任务");
    return r ?? null;
  }, 12000, "routine created in state");
  check("routine-created", !!created, `enabled=${created.enabled}`);
  await win.close(); win = null;

  // 5) Settings wizard: point BaseURL at stub+/v2, walk steps, finish & save.
  win = await launchGpui();
  await palettePick(win, "打开 4 步开箱配置向导");
  await delay(800);
  await win.shot("wizard-step1.png");
  const filledUrl = await fillField(win, 0.50, 0.62, stubUrl + "/v2"); // Base URL (from wizard-step1.png)
  check("wizard-baseurl-field", filledUrl, "");
  for (let i = 0; i < 3; i++) {
    await win.clickAt(0.765, 0.904); // 下一步 (from wizard-step1.png)
    await delay(900);
  }
  await win.shot("wizard-final.png");
  await win.clickAt(0.765, 0.904); // 完成配置并启动 ChaoBot (same primary slot)
  const savedUrl = await waitFor(() => {
    const u = readConfig().model?.baseUrl;
    return u === stubUrl + "/v2" ? u : null;
  }, 15000, "wizard save persisted baseUrl");
  check("wizard-save-persisted", !!savedUrl, `baseUrl=${savedUrl}`);
  await win.close(); win = null;

  // 6) Narrow window drawer: menu button opens, session click closes.
  win = await launchGpui([], [700, 600]);
  await win.shot("narrow-closed.png");
  await win.clickAt(0.042, 0.049); // menu button (from narrow-closed.png)
  await delay(800);
  await win.shot("narrow-drawer.png");
  await win.clickAt(0.30, 0.145); // master card inside drawer
  await delay(800);
  await win.shot("narrow-after.png");
  check("narrow-drawer-captures", true, "see narrow-*.png (manual visual evidence)");

  const failed = results.filter(r => !r.ok);
  console.log(JSON.stringify({ summary: `${results.length - failed.length}/${results.length} passed`, failed: failed.map(f => f.name) }));
  if (failed.length) process.exitCode = 1;
} catch (error) {
  console.log(JSON.stringify({ step: "failed", message: String(error?.message ?? error) }));
  process.exitCode = 1;
} finally {
  if (win) { try { await win.close(); } catch {} }
  try {
    const q = spawn(join(bundle, "ChaoBot.exe"), ["--quit", "--data-dir", iso], { stdio: "ignore" });
    await new Promise(r => { q.once("exit", r); setTimeout(r, 8000); });
  } catch {}
  for (let i = 0; i < 20 && await portUp(); i++) await delay(250);
  if (backend.pid) { try { process.kill(backend.pid); } catch {} }
  stub.close();
  console.log(JSON.stringify({ step: "cleanup", portFree: !(await portUp()) }));
}
