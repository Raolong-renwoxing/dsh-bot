// Smoke: the no-argument double-click path must open the GPUI window and a
// --session wake-up must reuse it while --quick opens a separate input. Run from the repo root
// after scripts/build-native.ps1: node scripts/smoke-default-gpui.mjs
import { spawn } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { exe, testWindows } from "./native-fixture.mjs";

const root = resolve("target/parity");
const iso = join(root, "default-smoke");
if (await portUp() || testWindows(iso).length || testWindows(iso, "--quick-window").length) throw new Error("ChaoBot already running");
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

function run(args, timeoutMs = 15000) {
  return new Promise((res, rej) => {
    const child = spawn(exe, args, { stdio: "ignore", windowsHide: true });
    const timer = setTimeout(() => { child.kill(); rej(new Error("timeout " + args.join(" "))); }, timeoutMs);
    child.once("error", e => { clearTimeout(timer); rej(e); });
    child.once("exit", code => { clearTimeout(timer); res(code); });
  });
}
async function portUp() {
  try {
    const r = await fetch("http://127.0.0.1:8787/api/health", { signal: AbortSignal.timeout(800) });
    return r.ok;
  } catch { return false; }
}
async function waitForWindow(role) {
  for (let i = 0; i < 40; i++) {
    await delay(300);
    const list = testWindows(iso, role);
    if (list.length > 1) throw new Error("Duplicate " + role);
    if (list.length) return list[0];
  }
  throw new Error("Missing " + role);
}
try {
  const t0 = Date.now();
  const launchCode = await run(["--data-dir", iso]);
  console.log(JSON.stringify({ step: "default-launch", exit: launchCode, ms: Date.now() - t0 }));
  if (launchCode !== 0) throw new Error("Unexpected launch");
  const firstPid = (await waitForWindow("--chat-window")).Id;
  await delay(1500);
  const info = testWindows(iso).find(p => p.Id === firstPid);
  if (!info) throw new Error("GPUI window exited early");
  console.log(JSON.stringify({ step: "gpui-window", pid: firstPid,
    title: info.MainWindowTitle,
    privateMiB: +(info.PrivateMemorySize64 / 1048576).toFixed(2),
    workingSetMiB: +(info.WorkingSet64 / 1048576).toFixed(2),
    backendUp: await portUp() }));
  if (!(await portUp())) throw new Error("Resident did not start");
  const wakeCode = await run(["--data-dir", iso, "--session", "t-105"]);
  await delay(2000);
  const after = testWindows(iso);
  console.log(JSON.stringify({ step: "session-wake", exit: wakeCode, nativeCount: after.length,
    originalAlive: after.some(p => p.Id === firstPid) }));
  if (wakeCode !== 0 || after.length !== 1 || !after.some(p => p.Id === firstPid)) throw new Error("session wake duplicated or lost the window");
  console.log("PASS default GPUI launch and session wake");
  if (await run(["--quick", "--data-dir", iso]) !== 0) throw new Error("Quick launch failed");
  const quick = await waitForWindow("--quick-window");
  if (!quick.MainWindowTitle.startsWith("ChaoBot ")) throw new Error("Quick input dialog did not open");
  if (quick.Id === firstPid || !testWindows(iso).some(p => p.Id === firstPid)) throw new Error("Quick input displaced the main window");
  console.log("PASS quick input and chat coexist in one build");
} finally {
  await run(["--close-window", "--data-dir", iso], 10000).catch(() => -1);
  await run(["--quick-window", "--data-dir", iso, "--close-window"], 10000).catch(() => -1);
  await delay(500);
  await run(["--quit", "--data-dir", iso], 10000).catch(() => -1);
  for (let i = 0; i < 20 && await portUp(); i++) await delay(250);
  const windows = [...testWindows(iso), ...testWindows(iso, "--quick-window")];
  console.log(JSON.stringify({ step: "cleanup", portFree: !(await portUp()), nativeLeft: windows.length }));
  if (windows.length) throw new Error("Smoke windows still running");
  rmSync(iso, { recursive: true, force: true });
}
