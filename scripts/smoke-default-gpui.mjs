// Smoke: the no-argument double-click path must open the GPUI window and a
// --session wake-up must not open a second window. Run from the repo root
// after scripts/build-native.ps1: node scripts/smoke-default-gpui.mjs
import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const root = resolve("target/parity");
const iso = join(root, "default-smoke");
const bundle = resolve("target/native-bundle");
const exe = join(bundle, "ChaoBot.exe");
if (await portUp() || nativeInfo()) throw new Error("ChaoBot already running");
process.env.DSH_HOME = iso;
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

function run(args, timeoutMs = 15000) {
  return new Promise((res, rej) => {
    const child = spawn(exe, args, { stdio: "ignore", windowsHide: true });
    const timer = setTimeout(() => { child.kill(); rej(new Error("timeout " + args.join(" "))); }, timeoutMs);
    child.once("error", e => { clearTimeout(timer); rej(e); });
    child.once("exit", code => { clearTimeout(timer); res(code); });
  });
}
function nativeInfo() {
  try {
    const out = execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command",
      "Get-Process chaobot-native -ErrorAction SilentlyContinue | Select-Object Id,MainWindowTitle,PrivateMemorySize64,WorkingSet64 | ConvertTo-Json -Compress"],
      { encoding: "utf8", timeout: 10000 });
    return out.trim() ? JSON.parse(out) : null;
  } catch { return null; }
}
async function portUp() {
  try {
    const r = await fetch("http://127.0.0.1:8787/api/health", { signal: AbortSignal.timeout(800) });
    return r.ok;
  } catch { return false; }
}
const asArray = v => (v == null ? [] : Array.isArray(v) ? v : [v]);

let firstPid = null;
try {
  const t0 = Date.now();
  const launchCode = await run(["--data-dir", iso]);
  console.log(JSON.stringify({ step: "default-launch", exit: launchCode, ms: Date.now() - t0 }));
  let info = null;
  for (let i = 0; i < 40 && !info; i++) {
    await delay(300);
    const list = asArray(nativeInfo());
    if (list.length) info = list[0];
  }
  if (!info) throw new Error("GPUI process never appeared");
  if (launchCode !== 0 || Array.isArray(info)) throw new Error("Unexpected launch");
  firstPid = info.Id;
  await delay(1500);
  info = asArray(nativeInfo()).find(p => p.Id === firstPid) ?? info;
  console.log(JSON.stringify({ step: "gpui-window", pid: firstPid,
    title: info.MainWindowTitle,
    privateMiB: +(info.PrivateMemorySize64 / 1048576).toFixed(2),
    workingSetMiB: +(info.WorkingSet64 / 1048576).toFixed(2),
    backendUp: await portUp() }));
  if (!(await portUp())) throw new Error("Resident did not start");
  const wakeCode = await run(["--data-dir", iso, "--session", "t-105"]);
  await delay(2000);
  const after = asArray(nativeInfo());
  console.log(JSON.stringify({ step: "session-wake", exit: wakeCode, nativeCount: after.length,
    originalAlive: after.some(p => p.Id === firstPid) }));
  if (wakeCode !== 0 || after.length !== 1 || !after.some(p => p.Id === firstPid)) throw new Error("session wake duplicated or lost the window");
  console.log("PASS default GPUI launch and session wake");
} finally {
  if (firstPid) { try { process.kill(firstPid); } catch {} }
  await delay(500);
  await run(["--quit", "--data-dir", iso], 10000).catch(() => -1);
  for (let i = 0; i < 20 && await portUp(); i++) await delay(250);
  console.log(JSON.stringify({ step: "cleanup", portFree: !(await portUp()), nativeLeft: asArray(nativeInfo()).length }));
  rmSync(iso, { recursive: true, force: true });
}
