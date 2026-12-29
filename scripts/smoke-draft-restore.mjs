// E2E: GPUI draft survives a window close/reopen via the resident snapshot.
// Run from the repo root after scripts/build-native.ps1:
//   node scripts/smoke-draft-restore.mjs
// Uses an isolated --data-dir; requires 8787 free and no GPUI already running.
import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

const scriptsDir = dirname(fileURLToPath(import.meta.url));
const helper = join(scriptsDir, "win32-window-helper.ps1");
const root = resolve("target/parity");
const iso = join(root, "draft-smoke");
const bundle = resolve("target/native-bundle");
const DRAFT = "跨进程草稿验收 abc123";

function ps(...args) {
  return execFileSync("powershell.exe",
    ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", helper, ...args],
    { encoding: "utf8", timeout: 20000 }).trim();
}
function spawnExe(exe, args) {
  return spawn(exe, args, { stdio: "ignore", windowsHide: false });
}
async function waitFor(fn, timeoutMs, label) {
  const deadline = Date.now() + timeoutMs;
  let last;
  while (Date.now() < deadline) {
    last = await fn();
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
function pidAlive(pid) {
  try { process.kill(pid, 0); return true; } catch { return false; }
}
async function launchGpui(fromTray = false) {
  let pid;
  if (fromTray) {
    execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass",
      "-File", join(scriptsDir, "verify-resident-tray.ps1"), "-ServicePid", String(backend.pid), "-Activate"],
      { timeout: 10000 });
    pid = await waitFor(() => Number(execFileSync("powershell.exe", ["-NoProfile", "-Command",
      "Get-Process -Name chaobot-native -ErrorAction SilentlyContinue | Where-Object Path -eq $env:TEST_GPUI_EXE | Select-Object -First 1 -ExpandProperty Id; exit 0"],
      { env: { ...process.env, TEST_GPUI_EXE: join(bundle, "chaobot-native.exe") }, encoding: "utf8", timeout: 5000 }).trim()),
    12000, "tray callback opened GPUI");
  } else {
    pid = spawnExe(join(bundle, "chaobot-native.exe"), ["--data-dir", iso]).pid;
  }
  const hwnd = await waitFor(() => {
    try {
      const h = Number(ps("mainhwnd", String(pid)));
      return h > 0 ? h : null;
    } catch { return null; }
  }, 15000, "GPUI main window");
  const edit = await waitFor(() => {
    try {
      const lines = ps("edits", String(pid)).split(/\r?\n/).map(s => s.trim()).filter(Boolean)
        .map(s => { const [h, area] = s.split(/\s+/).map(Number); return { h, area }; })
        .sort((a, b) => b.area - a.area);
      return lines.length ? lines[0].h : null;
    } catch { return null; }
  }, 15000, "visible EDIT window");
  return { pid, hwnd, edit };
}
async function closeGpui({ pid }) {
  execFileSync(join(bundle, "ChaoBot.exe"), ["--data-dir", iso, "--close-window"], { timeout: 10000 });
  await waitFor(() => !pidAlive(pid), 10000, "GPUI exit after WM_CLOSE");
}

if (await portUp()) throw new Error("8787 busy; refusing to disturb a running ChaoBot");
rmSync(iso, { recursive: true, force: true });
mkdirSync(join(iso, "dsh-bot"), { recursive: true });
writeFileSync(join(iso, "dsh-bot/app-config.json"), JSON.stringify({ mcp: { port: 8787, token: "smoke-only" } }));
writeFileSync(join(iso, "config.json"), JSON.stringify({
  isConfigured: true,
  model: { provider: "openai-compatible", baseUrl: "http://127.0.0.1:1", modelName: "fixture", apiKey: "" },
  wecom: { enabled: false },
  tools: { defaultWorker: "dsh", defaultRepoRoot: iso, claudeBin: "claude", codexBin: "codex", dshBin: "dsh", dshPort: 39180 },
  safety: { requireHighRiskApproval: true, isolateWorktreesByDefault: true, stallTimeoutSecs: 180, turnTimeoutSecs: 1800, maxConcurrentTasks: 3, highRiskActions: ["git_push"] },
}));
writeFileSync(join(iso, "state.lock"), "");

process.env.DSH_HOME = iso;
const backend = spawnExe(join(bundle, "ChaoBot.exe"), ["--background", "--data-dir", iso]);
let first = null, second = null;
try {
  await waitFor(portUp, 20000, "resident backend on 8787");
  console.log(JSON.stringify({ step: "backend-up" }));

  console.log(execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass",
    "-File", join(scriptsDir, "verify-resident-tray.ps1"), "-ServicePid", String(backend.pid)],
    { encoding: "utf8", timeout: 10000 }).trim());
  first = await launchGpui();
  await delay(1500);
  ps("settext", String(first.edit), DRAFT);
  await delay(400);
  const before = ps("gettext", String(first.edit));
  console.log(JSON.stringify({ step: "draft-written", pid: first.pid, text: before }));
  if (before !== DRAFT) throw new Error("EDIT did not accept the draft text");

  await closeGpui(first);
  console.log(JSON.stringify({ step: "first-window-closed" }));
  first = null;

  second = await launchGpui(true);
  const restored = await waitFor(async () => {
    const text = ps("gettext", String(second.edit));
    return text === DRAFT ? text : null;
  }, 15000, "draft restore after reopen");
  console.log(JSON.stringify({ step: "draft-restored", pid: second.pid, text: restored }));
  console.log("PASS GPUI draft restored after --close-window and tray activation");
} catch (error) {
  console.log(JSON.stringify({ step: "failed", message: String(error?.message ?? error) }));
  throw error;
} finally {
  for (const w of [second, first]) {
    if (w) {
      try { ps("postclose", String(w.hwnd)); } catch {}
      try { process.kill(w.pid); } catch {}
    }
  }
  await new Promise(r => setTimeout(r, 800));
  try {
    const q = spawnExe(join(bundle, "ChaoBot.exe"), ["--quit", "--data-dir", iso]);
    await new Promise(res => { q.once("exit", res); setTimeout(res, 8000); });
  } catch {}
  for (let i = 0; i < 20 && await portUp(); i++) await delay(250);
  if (backend.pid) { try { process.kill(backend.pid); } catch {} }
  console.log(JSON.stringify({ step: "cleanup", portFree: !(await portUp()) }));
  try { rmSync(iso, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 }); }
  catch (e) { console.log(JSON.stringify({ step: "cleanup-rm-failed", message: String(e?.message ?? e) })); }
}
