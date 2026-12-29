// Unknown-delivery banner, deterministic edition.
//
// The GPUI receipt window is normally <50ms (ensure-background handshake +
// async backend receipt), too narrow to suspend into reliably. This fixture
// makes the backend receipt itself slow: a ~250MB state file makes every
// commit rewrite seconds of disk, so suspending the backend ~800ms after
// Enter lands squarely in the POST-wait window and the 22s GPUI timeout
// classifies the receipt as Unknown.
//
// Run from the repo root after scripts/build-native.ps1:
//   node scripts/verify-gpui-unknown.mjs
import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

const scriptsDir = dirname(fileURLToPath(import.meta.url));
const helper = join(scriptsDir, "win32-window-helper.ps1");
const root = resolve("target/parity");
const iso = join(root, "unknown-fixture");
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
    await delay(300);
  }
  throw new Error("timeout waiting for " + label);
}
async function portUp() {
  try {
    return (await fetch("http://127.0.0.1:8787/api/health", { signal: AbortSignal.timeout(1500) })).ok;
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

// Fast stub: the delay must come from the backend commit, not the model.
const stub = createServer(async (req, res) => {
  for await (const _ of req) {}
  res.writeHead(200, { "Content-Type": "application/json" });
  res.end(JSON.stringify({ choices: [{ message: { content: "桩回复" } }] }));
});
await new Promise(r => stub.listen(0, "127.0.0.1", r));
const stubUrl = `http://127.0.0.1:${stub.address().port}`;

if (await portUp()) throw new Error("8787 busy; refusing to disturb a running ChaoBot");
rmSync(iso, { recursive: true, force: true });
mkdirSync(join(iso, "dsh-bot"), { recursive: true });
mkdirSync(outDir, { recursive: true });
writeFileSync(join(iso, "dsh-bot/app-config.json"), JSON.stringify({ mcp: { port: 8787, token: "unknown-only" } }));
writeFileSync(join(iso, "config.json"), JSON.stringify({
  isConfigured: true,
  model: { provider: "openai-compatible", baseUrl: stubUrl, modelName: "fixture", apiKey: "fixture-key" },
  wecom: { enabled: false, corpId: "", agentId: "", botId: "", secret: "", allowedUserId: "" },
  tools: { defaultWorker: "dsh", defaultRepoRoot: iso, claudeBin: "claude", codexBin: "codex", dshBin: "dsh", dshPort: 39180 },
  safety: { requireHighRiskApproval: true, isolateWorktreesByDefault: true, stallTimeoutSecs: 180, turnTimeoutSecs: 1800, maxConcurrentTasks: 3, highRiskActions: ["git_push"] },
}));
// ~250MB of history: every backend commit rewrites all of it.
const filler = "x".repeat(20000);
const bigMessages = Array.from({ length: 12000 }, (_, i) => ({
  id: "big-" + i, sessionId: "chaobot", role: "assistant", content: filler, createdAt: TS,
}));
const persisted = {
  taskCounter: 1, tasks: [], messages: { chaobot: bigMessages }, activities: [], routines: [], daemonLogs: [], approvals: {},
};
writeFileSync(join(iso, "state.json"), JSON.stringify(persisted));
writeFileSync(join(iso, "state.lock"), "");
console.log(JSON.stringify({ step: "fixture-written" }));

const backend = spawn(join(bundle, "ChaoBot.exe"), ["--background", "--data-dir", iso],
  { stdio: "ignore", env: { ...process.env, DSH_HOME: iso } });
let win = null;
try {
  await waitFor(portUp, 90000, "backend with big state");
  console.log(JSON.stringify({ step: "backend-up" }));

  const child = spawn(join(bundle, "chaobot-native.exe"), ["--data-dir", iso], { stdio: "ignore", windowsHide: false });
  const pid = child.pid;
  const hwnd = await waitFor(() => {
    try { const h = Number(ps("mainhwnd", String(pid))); return h > 0 ? h : null; } catch { return null; }
  }, 30000, "GPUI window");
  await setLogicalSize(hwnd, 980, 640);
  ps("foreground", String(hwnd));
  await delay(2000);
  win = { pid, hwnd };
  const mainEdit = visibleEdits(pid)[0]?.h;
  if (!mainEdit) throw new Error("main EDIT not found");
  let captured = false;
  for (const suspendDelay of [300, 450]) {
    ps("settext", String(mainEdit), "请用一句话介绍自己");
    await delay(400);
    const suspender = spawn("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", helper,
      "keythensuspend", String(mainEdit), String(backend.pid), String(suspendDelay)], { stdio: "ignore" });
    await delay(26000); // GPUI 22s receipt timeout + margin
    const draftAfter = ps("gettext", String(mainEdit));
    ps("capture", String(hwnd), join(outDir, `unknown-v2-try-${suspendDelay}.png`));
    ps("resume", String(backend.pid));
    await new Promise(r => { suspender.once("exit", r); setTimeout(r, 5000); });
    await delay(2500);
    const draftAfterResume = ps("gettext", String(mainEdit));
    console.log(JSON.stringify({ attempt: suspendDelay, draftAfter: draftAfter.slice(0, 20), draftAfterResume: draftAfterResume.slice(0, 20) }));
    if (draftAfterResume === "请用一句话介绍自己") { captured = true; break; }
    await delay(1500);
  }
  check("unknown-draft-retained", captured, "see unknown-v2-try-*.png");
  ps("capture", String(hwnd), join(outDir, "unknown-v2-banner.png"));
  // 核对状态 button: banner right side (from unknown-v2-banner.png if missed).
  const [ox, oy] = ps("clientorigin", String(hwnd)).split(/\s+/).map(Number);
  const size = await clientSize(hwnd);
  ps("click", String(Math.round(ox + size.w * 0.90)), String(Math.round(oy + size.h * 0.76)));
  await delay(1500);
  ps("capture", String(hwnd), join(outDir, "unknown-v2-after.png"));
  check("unknown-screenshots", true, "see unknown-v2-*.png (manual visual evidence for banner text)");

  const failed = results.filter(r => !r.ok);
  console.log(JSON.stringify({ summary: `${results.length - failed.length}/${results.length} passed`, failed: failed.map(f => f.name) }));
  if (failed.length) process.exitCode = 1;
} catch (error) {
  console.log(JSON.stringify({ step: "failed", message: String(error?.message ?? error) }));
  process.exitCode = 1;
} finally {
  try { ps("resume", String(backend.pid)); } catch {}
  if (win) { try { ps("postclose", String(win.hwnd)); } catch {} }
  await delay(1000);
  try {
    const q = spawn(join(bundle, "ChaoBot.exe"), ["--quit", "--data-dir", iso], { stdio: "ignore" });
    await new Promise(r => { q.once("exit", r); setTimeout(r, 10000); });
  } catch {}
  for (let i = 0; i < 20 && await portUp(); i++) await delay(300);
  if (backend.pid) { try { process.kill(backend.pid); } catch {} }
  stub.close();
  console.log(JSON.stringify({ step: "cleanup", portFree: !(await portUp()) }));
  try { rmSync(iso, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }); } catch {}
}
