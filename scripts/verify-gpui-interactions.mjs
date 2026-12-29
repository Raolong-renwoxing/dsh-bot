// Real-window interaction checks against an isolated fixture backend:
// code-block clipboard copy, diff 2000-line cap + full copy, approval note
// round-trip (note -> backend state), and task archive + confirm dialog.
// Run from the repo root after scripts/build-native.ps1:
//   node scripts/verify-gpui-interactions.mjs
// Screenshots land in target/parity/verify/ for coordinate debugging.
import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

const scriptsDir = dirname(fileURLToPath(import.meta.url));
const helper = join(scriptsDir, "win32-window-helper.ps1");
const root = resolve("target/parity");
const iso = join(root, "interact-fixture");
const bundle = resolve("target/native-bundle");
const outDir = join(root, "verify");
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
  win.dragAt = async (fx1, fy1, fx2, fy2) => {
    const [ox, oy] = ps("clientorigin", String(hwnd)).split(/\s+/).map(Number);
    const s = await clientSize(hwnd);
    const x1 = Math.round(ox + s.w * fx1), y1 = Math.round(oy + s.h * fy1);
    const x2 = Math.round(ox + s.w * fx2), y2 = Math.round(oy + s.h * fy2);
    execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", helper,
      "drag", String(x1), String(y1), String(x2)],
      { encoding: "utf8", timeout: 20000, env: { ...process.env, SMOKE_Y2: String(y2) } });
    await delay(600);
  };
  win.wheelAt = async (fx, fy, notches) => {
    const [ox, oy] = ps("clientorigin", String(hwnd)).split(/\s+/).map(Number);
    const s = await clientSize(hwnd);
    const x = String(Math.round(ox + s.w * fx)), y = String(Math.round(oy + s.h * fy));
    if (notches >= 0) {
      ps("wheel", x, y, String(notches));
    } else {
      execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", helper,
        "wheel", x, y, "0"], { encoding: "utf8", timeout: 20000, env: { ...process.env, SMOKE_NOTCHES: String(notches) } });
    }
    await delay(500);
  };
  win.wheel = async (notches) => {
    const [ox, oy] = ps("clientorigin", String(hwnd)).split(/\s+/).map(Number);
    const s = await clientSize(hwnd);
    const x = String(Math.round(ox + s.w * 0.62)), y = String(Math.round(oy + s.h * 0.45));
    if (notches >= 0) {
      ps("wheel", x, y, String(notches));
    } else {
      // PowerShell would read "-4" as a parameter name; pass it via env.
      execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", helper,
        "wheel", x, y, "0"], { encoding: "utf8", timeout: 20000, env: { ...process.env, SMOKE_NOTCHES: String(notches) } });
    }
    await delay(500);
  };
  win.close = async () => {
    try { ps("postclose", String(hwnd)); } catch {}
    await waitFor(() => !pidAlive(pid), 12000, "GPUI exit");
  };
  return win;
}
async function scrollTop(win) {
  // Wheel over the transcript proper (y=0.25 fraction): lower points land on
  // the pinned-approvals holder, which swallows the wheel for itself.
  for (let i = 0; i < 20; i++) { await win.wheelAt(0.55, 0.25, 5); await delay(60); }
  await delay(400);
}
function readState() {
  return JSON.parse(readFileSync(join(iso, "state.json"), "utf8"));
}

// ---------- fixture ----------
const messages = [
  { id: "fx-u1", sessionId: "chaobot", role: "user", source: "wecom", createdAt: TS,
    content: "让 DSH 补全缓存层单测，验证并发写入与空值边界，全绿后把改动整理好。" },
  { id: "fx-a1", sessionId: "chaobot", role: "assistant", createdAt: TS,
    steps: [{ id: "step-1", tool: "read_file", summary: "读取缓存实现与现有测试", durationMs: 184, status: "done", output: null }],
    dispatchTaskId: "t-105",
    content: "## 今日进展\n缓存模块的 **边界测试** 已通过。\n\n```rust\n#[test]\nfn concurrent_inserts_are_visible() {\n    let cache = Cache::default();\n    assert!(cache.insert(\"k\", \"v\"));\n}\n```" },
  { id: "fx-a2", sessionId: "chaobot", role: "assistant", createdAt: TS,
    content: "```rust\n#[test]\nfn concurrent_inserts_are_visible() {\n    let cache = Cache::default();\n    assert!(cache.insert(\"k\", \"v\"));\n}\n```" },
];
const CODE_TEXT = "#[test]\nfn concurrent_inserts_are_visible() {\n    let cache = Cache::default();\n    assert!(cache.insert(\"k\", \"v\"));\n}";
const bigDiff = Array.from({ length: 2100 }, (_, i) => `+// 验收行 ${i + 1}`).join("\n");
const baseTask = {
  worker: "dsh", projectName: "dsh-bot", repoRoot: iso, archived: false, unread: false,
  needsReview: false, outputFiles: [], errorMessage: null, deliverFilesToWecom: false,
  createdAt: TS, updatedAt: TS,
};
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
    diffSummary: "4 个文件变更 · +312 / -19 · 18 passed", diffPatch: "+fixture", terminalTail: ["$ cargo test"] },
  { ...baseTask, id: "t-2000", title: "大 diff 上限验收任务", workingDir: iso,
    branchName: "chaobot/t-2000-big-diff", nativeSessionId: "native-demo-2000", attemptId: "attempt-2000",
    status: "completed", lastPrompt: "生成超长 diff", lastOutputPreview: "2100 行 diff",
    diffSummary: "1 个文件变更 · +2100 / -0", diffPatch: bigDiff, terminalTail: [] },
];
const persisted = {
  taskCounter: 4, tasks, messages: { chaobot: messages }, activities: [], routines: [], daemonLogs: [],
  approvals: { ap: { id: "ap", taskId: "t-104", worker: "dsh", category: "git_push",
    actionLabel: "测试审批", targetPath: iso + "/.worktrees/t-104", commandPreview: "preview", impactSummary: "abc",
    status: "pending", createdAt: TS } },
};

if (await portUp()) throw new Error("8787 busy; refusing to disturb a running ChaoBot");
rmSync(iso, { recursive: true, force: true });
mkdirSync(join(iso, "dsh-bot"), { recursive: true });
mkdirSync(join(iso, ".worktrees/t-104"), { recursive: true });
mkdirSync(outDir, { recursive: true });
writeFileSync(join(iso, "dsh-bot/app-config.json"), JSON.stringify({ mcp: { port: 8787, token: "interact-only" } }));
writeFileSync(join(iso, "config.json"), JSON.stringify({
  isConfigured: true,
  model: { provider: "openai-compatible", baseUrl: "http://127.0.0.1:1", modelName: "fixture", apiKey: "" },
  wecom: { enabled: false },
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

  // 1) Code-block clipboard copy. The code-only message is last in the
  // fixture, so at follow-tail bottom on a tall window its header is in
  // view; try the candidate copy-button fractions until the clipboard
  // matches (the screenshot records where it actually landed).
  win = await launchGpui([], [1320, 840]);
  await delay(1200);
  await win.shot("code-visible.png");
  let clip1 = "";
  for (const [fx, fy] of [[0.881, 0.313], [0.881, 0.30], [0.90, 0.32]]) {
    await win.clickAt(fx, fy);
    await delay(350);
    clip1 = getClipboard().replace(/\r\n/g, "\n").trimEnd();
    if (clip1 === CODE_TEXT) break;
  }
  check("code-block-copy", clip1 === CODE_TEXT, `clipboard ${clip1.length} chars starts ${JSON.stringify(clip1.slice(0, 40))}`);
  await win.close(); win = null;

  // 2) Diff 2000-line cap + full-copy clipboard.
  win = await launchGpui(["--session", "t-2000"]);
  await win.clickAt(0.80, 0.125); // 变更 tab
  await delay(1800);
  await win.shot("diff2000.png");
  await win.clickAt(0.85, 0.307); // copy pill (from diff2000.png)
  await delay(400);
  const clip2 = getClipboard().replace(/\r\n/g, "\n");
  const lines = clip2.split("\n").filter(s => s.length > 0).length;
  check("diff-full-copy-lines", lines >= 2100 || clip2.includes("验收行 2100"), `lines=${lines} tail=${JSON.stringify(clip2.slice(-40))}`);
  await win.close(); win = null;

  // 3) Approval note round-trip.
  win = await launchGpui(["--session", "t-104"]);
  await delay(1200);
  await win.shot("approval-before.png");
  const mainEdit = visibleEdits(win.pid)[0]?.h;
  let noteEdit = null;
  for (let attempt = 0; attempt < 3 && !noteEdit; attempt++) {
    await win.clickAt(0.62, 0.502); // note box (from approval-before.png)
    await delay(900);
    noteEdit = visibleEdits(win.pid).find(e => e.h !== mainEdit)?.h ?? null;
    if (!noteEdit) await win.shot(`approval-note-miss-${attempt}.png`);
  }
  check("approval-note-editor-found", !!noteEdit, `edits=${JSON.stringify(visibleEdits(win.pid))}`);
  if (noteEdit) {
    ps("settext", String(noteEdit), "同意推送至远端 main（验收备注）");
    await delay(300);
    const typed = ps("gettext", String(noteEdit));
    check("approval-note-typed", typed === "同意推送至远端 main（验收备注）", `gettext=${JSON.stringify(typed)}`);
    await win.shot("approval-note-editing.png");
    ps("postkey", String(noteEdit), "", "13");
    await delay(700);
    const afterEnter = visibleEdits(win.pid).map(e => e.h);
    check("approval-note-finished", !afterEnter.includes(noteEdit), `visibleEdits=${JSON.stringify(afterEnter)} main=${mainEdit}`);
    await win.clickAt(0.795, 0.565); // 同意执行
    await win.shot("approval-after-click.png");
    const decided = await waitFor(() => {
      const ap = readState().approvals?.ap;
      return ap && ap.note === "同意推送至远端 main（验收备注）" ? ap : null;
    }, 15000, "approval note persisted");
    check("approval-note-persisted", decided.note === "同意推送至远端 main（验收备注）",
      `status=${decided.status} note=${JSON.stringify(decided.note)}`);
  }
  await win.shot("approval-after.png");
  await win.close(); win = null;

  // 4) Archive task with confirm dialog.
  win = await launchGpui(["--session", "t-105"]);
  await win.clickAt(0.275, 0.218); // 归档
  await delay(900);
  await win.shot("archive-confirm.png");
  await win.clickAt(0.665, 0.615); // 确认操作 (iterate from screenshot if missed)
  const archived = await waitFor(() => {
    const t = readState().tasks.find(t => t.id === "t-105");
    return t?.archived === true ? t : null;
  }, 12000, "task archived in state");
  check("archive-task", !!archived, `archived=${archived?.archived}`);
  await win.close(); win = null;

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
  console.log(JSON.stringify({ step: "cleanup", portFree: !(await portUp()) }));
}
