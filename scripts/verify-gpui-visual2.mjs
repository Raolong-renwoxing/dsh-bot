// Visual-batch real-window checks: titlebar buttons hit-testing, approval
// five-state cards, welcome empty state, DSH options popover (no bridge),
// settings diagnostics expansion, palette bottom fade, stop-backend confirm.
// Run from the repo root after scripts/build-native.ps1:
//   node scripts/verify-gpui-visual2.mjs
// Screenshots land in target/parity/verify2/.
import { spawn, execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

const scriptsDir = dirname(fileURLToPath(import.meta.url));
const helper = join(scriptsDir, "win32-window-helper.ps1");
const root = resolve("target/parity");
const iso = join(root, "visual2-fixture");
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
  win.shot = async (name) => {
    const file = join(outDir, name);
    ps("capture", String(hwnd), file);
    if (!existsSync(file)) throw new Error("capture failed for " + name);
  };
  win.wheelAt = async (fx, fy, notches) => {
    const [ox, oy] = ps("clientorigin", String(hwnd)).split(/\s+/).map(Number);
    const s = await clientSize(hwnd);
    const x = String(Math.round(ox + s.w * fx)), y = String(Math.round(oy + s.h * fy));
    if (notches >= 0) ps("wheel", x, y, String(notches));
    else execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", helper,
      "wheel", x, y, "0"], { encoding: "utf8", timeout: 20000, env: { ...process.env, SMOKE_NOTCHES: String(notches) } });
    await delay(400);
  };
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

// ---------- fixture ----------
function approval(id, status, execution, note) {
  return {
    id, taskId: "t-104", worker: "dsh", category: "git_push", actionLabel: "测试审批",
    targetPath: iso + "/.worktrees/t-104", branchName: "chaobot/t-104-approval",
    commandPreview: "git push origin main", impactSummary: "即将推送 4 个提交到 origin/main，需要你的确认。",
    status, execution, note, createdAt: TS, decidedAt: TS,
  };
}
const approvals = {
  ap: approval("ap", "pending", null, null),
  "ap-run": approval("ap-run", "approved", "running", "同意推送"),
  "ap-ok": approval("ap-ok", "approved", "succeeded", null),
  "ap-fail": approval("ap-fail", "approved", "failed", "请核对后重试"),
  "ap-unk": approval("ap-unk", "approved", "unknown", null),
  "ap-rej": approval("ap-rej", "rejected", null, "暂不推送"),
};
let seq = 0;
const approvalMsg = (approvalId, text) => ({
  id: "fx-" + approvalId, sessionId: "chaobot", role: "assistant", createdAt: TS,
  approvalId, content: text,
});
const messages = [
  { id: "fx-u1", sessionId: "chaobot", role: "user", createdAt: TS, content: "逐个看一下审批状态。" },
  approvalMsg("ap-run", "第一条已同意，正在执行。"),
  approvalMsg("ap-ok", "第二条已同意且执行成功。"),
  approvalMsg("ap-fail", "第三条已同意但执行失败。"),
  approvalMsg("ap-unk", "第四条已同意但执行结果未知。"),
  approvalMsg("ap-rej", "第五条已拒绝。"),
  { id: "fx-a9", sessionId: "chaobot", role: "assistant", createdAt: TS, approvalId: "ap",
    content: "最后一条待你决定。" },
];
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
    diffSummary: "4 个文件变更 · +312 / -19 · 18 passed", diffPatch: "+fixture diff line",
    terminalTail: ["$ cargo test cache", "test result: ok. 18 passed"] },
];
const persisted = {
  taskCounter: 4, tasks, messages: { chaobot: messages }, activities: [], routines: [], daemonLogs: [], approvals,
};

if (await portUp()) throw new Error("8787 busy; refusing to disturb a running ChaoBot");
rmSync(iso, { recursive: true, force: true });
mkdirSync(join(iso, "dsh-bot"), { recursive: true });
mkdirSync(join(iso, ".worktrees/t-104"), { recursive: true });
mkdirSync(outDir, { recursive: true });
for (const f of readdirSync(outDir)) if (f.endsWith(".png")) rmSync(join(outDir, f), { force: true });
writeFileSync(join(iso, "dsh-bot/app-config.json"), JSON.stringify({ mcp: { port: 8787, token: "visual2-only" } }));
writeFileSync(join(iso, "config.json"), JSON.stringify({
  isConfigured: true,
  model: { provider: "openai-compatible", baseUrl: "http://127.0.0.1:1", modelName: "fixture", apiKey: "fixture-key" },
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

  // 1) Titlebar buttons: minimize / restore / zoom toggle (close is last).
  win = await launchGpui();
  await win.clickAt(0.895, 0.044); // minus
  await delay(800);
  const iconic1 = ps("iconic", String(win.hwnd));
  check("titlebar-minimize", iconic1 === "True", `iconic=${iconic1}`);
  ps("restorewin", String(win.hwnd));
  await delay(800);
  ps("foreground", String(win.hwnd));
  const sizeBefore = await clientSize(win.hwnd);
  await win.clickAt(0.929, 0.044); // square (zoom)
  await delay(900);
  const sizeZoom = await clientSize(win.hwnd);
  ps("capture", String(win.hwnd), join(outDir, "titlebar-zoomed.png"));
  check("titlebar-zoom", sizeZoom.w > sizeBefore.w, `${sizeBefore.w}x${sizeBefore.h} -> ${sizeZoom.w}x${sizeZoom.h}`);
  await win.clickAt(0.972, 0.02); // square again (restore down; buttons hug the maximized right edge)
  await delay(900);
  const sizeBack = await clientSize(win.hwnd);
  check("titlebar-unzoom", sizeBack.w === sizeBefore.w && sizeBack.h === sizeBefore.h, `${sizeBack.w}x${sizeBack.h}`);
  await win.shot("titlebar-restored.png");

  // 2) Approval five-state cards (scroll through the seeded messages).
  await win.wheelAt(0.55, 0.30, 5);
  await win.wheelAt(0.55, 0.30, 5);
  await delay(600);
  await win.shot("approval-states-1.png");
  await win.wheelAt(0.55, 0.30, -6);
  await win.wheelAt(0.55, 0.30, -6);
  await delay(600);
  await win.shot("approval-states-2.png");
  check("approval-state-screenshots", true, "see approval-states-*.png (manual visual evidence)");

  // 3) Welcome empty state via palette new-session.
  await palettePick(win, "visual2-fixture");
  await delay(1200);
  await win.shot("welcome-new-session.png");
  check("welcome-capture", true, "see welcome-new-session.png (manual visual evidence)");

  // 4) Palette bottom fade.
  const paletteEdit = await openPalette(win);
  await win.shot("palette-fade.png");
  ps("postkey", String(paletteEdit), "", "27");
  await delay(600);
  await win.close(); win = null;

  // 5) DSH options popover (no bridge -> empty state) on a task session.
  win = await launchGpui(["--session", "t-105"]);
  await win.clickAt(0.39, 0.927); // 参数 button
  await delay(1200);
  await win.shot("dsh-options-empty.png");
  check("dsh-options-capture", true, "see dsh-options-empty.png (manual visual evidence)");
  await win.close(); win = null;

  // 6) Settings diagnostics expansion (tools tab).
  win = await launchGpui();
  await palettePick(win, "打开设置");
  await delay(1000);
  await win.clickAt(0.55, 0.21); // DSH 桌面端 tab (from settings screenshots)
  await delay(1000);
  await win.shot("settings-tools.png");
  await win.clickAt(0.30, 0.55); // 诊断日志 fold (from settings-tools.png if missed)
  await delay(1000);
  await win.shot("settings-diagnostics.png");
  check("diagnostics-capture", true, "see settings-diagnostics.png (manual visual evidence)");
  await win.close(); win = null;

  // 7) Stop-backend confirm dialog (cancel out; backend must survive).
  win = await launchGpui();
  await palettePick(win, "退出 ChaoBot 和后台");
  await delay(1000);
  await win.shot("stop-confirm.png");
  await win.clickAt(0.62, 0.62); // 取消 (from stop-confirm.png if missed)
  await delay(800);
  check("stop-confirm-cancel-keeps-backend", await portUp(), "backend still on 8787 after cancel");
  await win.close(); win = null;

  // 8) Titlebar close exits the GPUI process, backend survives.
  win = await launchGpui();
  const pid = win.pid;
  await win.clickAt(0.963, 0.044); // X
  await waitFor(() => !pidAlive(pid), 12000, "GPUI exit via titlebar X");
  check("titlebar-close", !pidAlive(pid) && await portUp(), "process exited, backend alive");
  win = null;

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
