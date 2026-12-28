// Invoke through verify-core.mjs so no existing instance or real profile is used.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { once } from "node:events";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { dirname, join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { memory } from "./verify-resident.mjs";

// Separate idle-memory control. No DevTools, Playwright or injected browser flags.
// This branch intentionally doesn't report a UI-ready time.
async function measureTauri(bin, options, dir, round, service) {
  const flags = ["--data-dir", dir];
  const visible = process.env.CHAOBOT_ACTIVE === "1";
  const env = { ...options.env, CHAOBOT_TEST_HIDDEN: "1" };
  if (visible) delete env.CHAOBOT_TEST_HIDDEN;
  delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS;
  const child = spawn(bin, flags, { ...options, windowsHide: !visible, env, stdio: "inherit" });
  const exited = once(child, "exit");
  try {
    await delay(round === 1 ? 4500 : 1500);
    assert.equal(child.exitCode, null);
    const counters = memory(child.pid);
    assert.ok(counters.webviews > 0);
    const close = spawn(bin, ["--close-window", ...flags], options);
    assert.equal((await once(close, "exit", { signal: AbortSignal.timeout(5000) }))[0], 0);
    assert.equal((await Promise.race([exited, delay(8000, [null], { ref: false })]))[0], 0);
    await delay(600);
    const after = memory(service.pid, counters.processes);
    assert.equal(after.leftover, 0);
    assert.equal(after.webviews, 0);
    console.log(JSON.stringify({ round, kind: "tauri", visible, webviews: counters.webviews,
      privateMiB: counters.privateMiB, workingSetMiB: counters.workingSetMiB, leftover: after.leftover }));
  } finally {
    if (child.exitCode === null) child.kill();
  }
}

// Separate idle run so the CIM query never overlaps a timed typing/scroll run.
function idleCounters(pid, resident) {
  assert.ok(Number.isInteger(pid) && Number.isInteger(resident));
  const script = `
    $ErrorActionPreference = "Stop"
    Start-Sleep -Milliseconds 1000
    $child = Get-Process -Id ${pid}
    $service = Get-Process -Id ${resident}
    $a = $child.CPU
    $b = $service.CPU
    $clock = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Milliseconds 5000
    $child.Refresh()
    $service.Refresh()
    $elapsed = $clock.ElapsedMilliseconds
    $gpu = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory -ErrorAction SilentlyContinue |
      Where-Object Name -Like "pid_${pid}_*")
    [PSCustomObject]@{
      elapsedMs = $elapsed
      windowCpuMs = [math]::Round(1000 * ($child.CPU - $a), 3)
      residentCpuMs = [math]::Round(1000 * ($service.CPU - $b), 3)
      residentBytes = $service.PrivateMemorySize64
      windowBytes = $child.PrivateMemorySize64
      dedicated = ($gpu | Measure-Object DedicatedUsage -Sum).Sum
      shared = ($gpu | Measure-Object SharedUsage -Sum).Sum
      gpuCommitted = ($gpu | Measure-Object TotalCommitted -Sum).Sum
      adapters = $gpu.Count
    } | ConvertTo-Json -Compress
  `;
  return JSON.parse(execFileSync("powershell.exe", ["-NoProfile", "-Command", script],
    { encoding: "utf8", windowsHide: true, timeout: 9500 }));
}

async function measure(path, kind, round, options, dir, resident) {
  const start = performance.now();
  const child = spawn(path, ["--data-dir", dir, "--probe"],
    { ...options, windowsHide: process.env.CHAOBOT_ACTIVE !== "1" });
  let stdout = "", readyMs, paintMs, idle;
  child.stderr.pipe(process.stderr, { end: false });
  child.stdout.on("data", chunk => {
    stdout += chunk;
    if (!paintMs && stdout.includes("PAINT")) paintMs = +(performance.now() - start).toFixed(2);
    if (!readyMs && stdout.includes("READY ")) readyMs = +(performance.now() - start).toFixed(2);
  });
  try {
    const reuse = round === 1 && process.env.CHAOBOT_CHECK_REUSE === "1";
    if (reuse || (kind === "native" && process.env.CHAOBOT_IDLE === "1")) {
      const signal = AbortSignal.timeout(15000);
      while (!readyMs) await once(child.stdout, "data", { signal });
      if (!reuse) {
        while (!paintMs) await once(child.stdout, "data", { signal });
        idle = idleCounters(child.pid, resident);
      }
    }
    if (reuse) {
      assert.match(stdout, /^READY /m);
      const duplicate = spawn(path, ["--data-dir", dir, "--probe"], options);
      let second = "";
      duplicate.stdout.on("data", b => { second += b; });
      const [status] = await once(duplicate, "exit", { signal: AbortSignal.timeout(5000) });
      assert.equal(status, 0);
      assert.equal(second, "", "second process must not render another input");
      assert.equal(child.exitCode, null, "original window must stay open");
      console.log("PASS reuse " + kind);
    }
    // A freshly launched resident may keep inherited pipes alive after the
    // window has exited. Wait for the window process and its records only.
    const cycles = Number(process.env.CHAOBOT_CYCLES || "1");
    const timeout = 20000 + (cycles - 1) * 6000;
    const [code] = await once(child, "exit", { signal: AbortSignal.timeout(timeout) });
    const expected = kind === "native" && process.env.CHAOBOT_SCROLL === "1" ? 2 : 1;
    for (let n = 0; n < 100 && (stdout.match(/^\{.*\}\r?\n/gm)?.length ?? 0) < expected; n++) {
      await delay(5);
    }
    assert.equal(code, 0, kind + " failed " + stdout);
    const records = stdout.trim().split(/\r?\n/);
    const lines = records.filter(line => !line.startsWith("SOFTWARE ") && line !== "PAINT");
    const software = records.find(line => line.startsWith("SOFTWARE "))?.split(" ")[1];
    assert.equal(lines[0], "READY " + (kind === "quick" ? 0 : 50));
    const counters = JSON.parse(lines[1]);
    assert.ok(counters.privateBytes > 0 && counters.editMicros.length >= 20);
    if (counters.sendMicros) {
      assert.equal(counters.sendMicros.length, counters.editMicros.length);
      if (kind === "native" && process.env.CHAOBOT_PACED === "1") {
        assert.equal(counters.keyIntervals.length, counters.editMicros.length - 1);
        assert.ok(counters.keyIntervals.every(n => n >= 45000), "paced typing ran too early");
      }
      if (kind === "native" && process.env.CHAOBOT_ACTIVE === "1") {
        assert.ok(counters.focused && counters.foreground, "missing foreground editor focus");
      }
    }
    if (software !== undefined) {
      assert.ok(paintMs > 0);
      counters.paintMs = paintMs;
      counters.software = software === "true";
      if (idle) counters.idle = idle;
    }
    if (kind === "native" && process.env.CHAOBOT_SCROLL === "1") {
      counters.scroll = JSON.parse(lines[2]);
      const frames = 120 * cycles;
      assert.equal(counters.scroll.intervals.length, frames);
      assert.equal(counters.scroll.paint.length, frames, "expected a fresh paint on every step");
      assert.equal(counters.scroll.moved, frames, "missing viewport step");
      if (process.env.CHAOBOT_ACTIVE === "1") assert.equal(counters.scroll.active, frames);
    }
    console.log(JSON.stringify({ round, kind, readyMs, ...counters }));
  } finally {
    if (child.exitCode === null) child.kill();
  }
}

export async function verifyNative(bin, options, dir, nonce) {
  const rounds = Number(process.env.CHAOBOT_ROUNDS || 3);
  const cycles = Number(process.env.CHAOBOT_CYCLES || "1");
  assert.ok(Number.isInteger(cycles) && cycles >= 1 && cycles <= 30);
  if (process.env.CHAOBOT_SCROLL === "1") {
    assert.equal(process.env.CHAOBOT_LONG, "1", "scroll probe requires CHAOBOT_LONG=1");
  }
  assert.ok(Number.isInteger(rounds) && rounds > 0);
  if (process.env.CHAOBOT_NATIVE_BOOT === "1") {
    // Only the GPUI client is started here. Its launcher must supply the service.
    const bootstrap = () => fetch("http://127.0.0.1:8787/api/bootstrap?history=recent&sessionId=chaobot",
      { signal: AbortSignal.timeout(1500) }).then(r => r.json()).catch(() => null);
    try {
      await measure(join(dirname(bin), "chaobot-native.exe"), "native", 1, options, dir);
      const data = await bootstrap();
      assert.ok(data?.messages.chaobot[0].id.startsWith(nonce), "isolated service did not survive GPUI");
    } finally {
      const quit = spawn(bin, ["--quit", "--data-dir", dir], options);
      await once(quit, "exit", { signal: AbortSignal.timeout(6000) }).catch(() => quit.kill());
      for (let i = 0; i < 60 && await bootstrap(); i++) await delay(100);
      assert.equal(await bootstrap(), null, "fixture is still running");
      rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 250 });
    }
    console.log("PASS GPUI started its backend, left it running and accepted explicit shutdown");
    return;
  }
  const interactive = process.env.CHAOBOT_NATIVE_VISUAL === "1";
  const model = createServer(async (req, res) => {
    let body = "";
    for await (const chunk of req) body += chunk;
    if (process.env.CHAOBOT_UI_FIXTURE === "1" && JSON.parse(body || "{}").stream) {
      res.writeHead(200, { "Content-Type": "text/event-stream" });
      for (const content of ["已收到本地测试消息。", "\n\n## 回环检查", "\n- 流式输出正常", "\n- **已完成** 会话同步"]) {
        res.write("data: " + JSON.stringify({ choices: [{ index:0,delta:{content} }] }) + "\n\n");
        await delay(650);
      }
      res.end('data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n');
      return;
    }
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ choices: [{ message: { content: "已收到本地测试消息，当前会话同步正常。" } }] }));
  });
  if (interactive) {
    model.listen(0, "127.0.0.1");
    await once(model, "listening");
    const file = join(dir, "config.json");
    const config = JSON.parse(readFileSync(file));
    config.model.baseUrl = "http://127.0.0.1:" + model.address().port;
    config.model.apiKey = "fixture-only";
    writeFileSync(file, JSON.stringify(config));
  }
  const service = spawn(bin, ["--background", "--data-dir", dir], { ...options, stdio: "inherit" });
  const stopped = once(service, "exit");
  try {
    let data;
    for (let n = 0; n < 150; n++) {
      assert.equal(service.exitCode, null, "background exited early");
      data = await fetch("http://127.0.0.1:8787/api/bootstrap?history=recent&sessionId=chaobot",
        { signal: AbortSignal.timeout(1000) }).then(r => r.json()).catch(() => null);
      if (data) break;
      await delay(75);
    }
    assert.ok(data?.messages.chaobot[0].id.startsWith(nonce));
    if (interactive) {
      const chat = spawn(process.env.CHAOBOT_REFERENCE === "1" ? bin : join(dirname(bin), "chaobot-native.exe"), ["--data-dir", dir],
        { ...options, windowsHide: false, stdio: "inherit" });
      console.log("Isolated chat PID", chat.pid);
      try {
        const timeoutMs = Number(process.env.CHAOBOT_VISUAL_TIMEOUT || "180") * 1000;
        const [code] = await once(chat, "exit", { signal: AbortSignal.timeout(timeoutMs) });
        assert.equal(code, 0);
      } finally {
        if (chat.exitCode === null) chat.kill();
      }
      return;
    }
    for (let round = 1; round <= rounds; round++) {
      if (process.env.CHAOBOT_TAURI_CONTROL === "1") {
        await measureTauri(bin, options, dir, round, service);
        continue;
      }
      for (const kind of process.env.CHAOBOT_GPUI_ONLY === "1" ? ["native"] : round % 2 ? ["quick", "native"] : ["native", "quick"]) {
        assert.equal(service.exitCode, null);
        await measure(join(dirname(bin), "chaobot-" + kind + ".exe"), kind, round, options, dir, service.pid);
      }
    }
    assert.equal(service.exitCode, null);
    console.log("PASS measured windows exited and shared resident process survived");
  } finally {
    if (interactive) { model.close(); model.closeAllConnections(); }
    if (service.exitCode === null) {
      const quit = spawn(bin, ["--quit", "--data-dir", dir], options);
      await once(quit, "exit", { signal: AbortSignal.timeout(5000) }).catch(() => quit.kill());
      await Promise.race([stopped, delay(2500, null, { ref: false })]);
      if (service.exitCode === null) service.kill();
      await stopped;
    }
    rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 250 });
  }
}
