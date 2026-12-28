// Run only through verify-core.mjs with a disposable profile and a free backend port.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { rmSync, readFileSync, writeFileSync } from "node:fs";
import { createServer as httpServer } from "node:http";
import { join } from "node:path";
import { createRequire } from "node:module";
import { createServer } from "node:net";
import { setTimeout as wait } from "node:timers/promises";

async function until(fn, label, timeout = 20000) {
  const start = performance.now();
  while (performance.now() - start < timeout) {
    const value = await fn();
    if (value) return value;
    await wait(60);
  }
  throw Error("Timeout waiting for " + label);
}

export function memory(root, previous = []) {
  const command = `
    $rows = Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,Name,PrivatePageCount,WorkingSetSize,CreationDate
    $created = @{}
    foreach ($p in $rows) { $created[[int]$p.ProcessId] = $p.CreationDate.Ticks }
    $ids = @(${root})
    do {
      $more = @($rows | Where-Object { $_.ParentProcessId -in $ids -and $_.ProcessId -notin $ids -and $_.CreationDate.Ticks -ge $created[[int]$_.ParentProcessId] } | Select-Object -ExpandProperty ProcessId)
      $ids += $more
    } while ($more.Count)
    $items = @($rows | Where-Object { $_.ProcessId -in $ids })
    [PSCustomObject]@{
      processes = @($items | ForEach-Object { "$($_.ProcessId)-$($_.CreationDate.Ticks)" })
      leftover = @($rows | Where-Object { "$($_.ProcessId)-$($_.CreationDate.Ticks)" -in @(${previous.map(key => JSON.stringify(key)).join(",")}) }).Count
      count = $items.Count
      webviews = @($items | Where-Object Name -eq 'msedgewebview2.exe').Count
      privateMiB = [math]::Round(($items | Measure-Object PrivatePageCount -Sum).Sum / 1MB,2)
      workingSetMiB = [math]::Round(($items | Measure-Object WorkingSetSize -Sum).Sum / 1MB,2)
    } | ConvertTo-Json -Compress`;
  const result = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", command],
    { windowsHide: true, encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
}

// Opt-in only. These two fixture events can display Windows notifications.
// Check only this run's identifiers. Never approve or execute the sample request.
async function verifyNotifications(api, boot, dir, nonce) {
  const marker = nonce.slice(0, 12);
  const title = "本地通知测试 " + marker;
  const approvalMarker = "approval-" + marker;
  const bridge = new WebSocket("ws://127.0.0.1:8787/bridge?token=test-only");
  const send = value => bridge.send(JSON.stringify(value));
  const post = async (path, payload) => {
    const response = await fetch(api + path, {
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload), signal: AbortSignal.timeout(10000),
    });
    assert.ok(response.ok, path + " " + response.status);
    return response.json();
  };
  try {
    await once(bridge, "open", { signal: AbortSignal.timeout(5000) });
    let follow;
    bridge.onmessage = ({ data }) => {
      const { endpoint, id, streamId } = JSON.parse(data);
      if (endpoint === "session/follow") { follow = streamId; return; }
      if (!id) return;
      const value = endpoint === "session/create" ? { sessionId: marker }
        : endpoint === "session/list" ? { items: [{ sessionId: marker, running: false }] }
          : { ok: true };
      send({ type: "rpc-result", ok: true, id, value });
      if (endpoint === "session/prompt") {
        assert.ok(follow);
        for (const event of [
          { type: "assistant/message", message: { content: [{ type: "text", text: title + " 完成" }] } },
          { type: "turn/end" },
        ]) send({ type: "stream-item", streamId: follow, value: { type: "event", event } });
      }
    };
    send({ type: "stream-item", streamId: "$workspaces", value: { type: "baseline",
      value: { items: [{ workspaceId: "local", path: dir, title: "fixture" }] } } });
    send({ type: "hello", clientId: "fixture" });
    await until(async () => (await fetch(api + "dsh/status").then(r => r.json())).connected, "test DSH bridge");
    const task = await post("tasks", { prompt: title, repoRoot: dir, isolateWorktree: false });
    await until(async () => (await boot()).tasks.some(t => t.id === task.id && t.status === "completed"),
      "fixture task completion");
    await post("sessions/dsh/messages", { content: "git push --help # 本地通知测试 " + approvalMarker });
    await until(async () => Object.values((await boot()).approvals)
      .some(a => a.status === "pending" && a.commandPreview.includes(approvalMarker)), "pending fixture approval");
    console.log("PASS local DSH completion and new pending approval while UI is closed");
    const check = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `
      $ErrorActionPreference = 'Stop'
      $manager = [Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]
      for ($i = 0; $i -lt 20; $i++) {
        Start-Sleep -Milliseconds 500
        $xml = @($manager::History.GetHistory('dev.chaobot.desktop') | ForEach-Object {
          $content = $_.Content
          if ($null -ne $content) { $content.GetXml() }
        } | Where-Object { $_ -and $_.Contains('${marker}') })
        if ($xml.Count -ge 2) { break }
      }
      $approvals = @($xml | Where-Object { $_.Contains('${approvalMarker}') }).Count
      $completions = @($xml | Where-Object { $_.Contains('${title}') }).Count
      Write-Output "Toast history: approvals=$approvals completed=$completions"
      if ($approvals -ne 1 -or $completions -ne 1) { exit 1 }`],
      { windowsHide: true, encoding: "utf8", timeout: 20000 });
    console.log(check.stdout?.trim());
    assert.equal(check.status, 0, check.stderr || "expected both Windows notifications");
  } finally {
    bridge.close();
  }
}

export async function verifyResident(bin, options, dir, nonce) {
  const require = createRequire(new URL("../desktop/package.json", import.meta.url));
  const { chromium } = require(process.env.CHAOBOT_PLAYWRIGHT || "playwright");
  const probe = createServer().listen(0, "127.0.0.1");
  await once(probe, "listening");
  const port = probe.address().port;
  await new Promise(resolve => probe.close(resolve));
  const endpoint = "http://127.0.0.1:" + port;
  const pageForWindow = async (label, child, timeout = 20000) => {
    await until(() => {
      if (child) assert.equal(child.exitCode, null, "window exited");
      return fetch(endpoint + "/json/list").then(r => r.json()).then(rows =>
        rows.some(r => r.type === "page" && r.url.includes("tauri.localhost"))).catch(() => false);
    }, label, timeout);
    const client = await chromium.connectOverCDP(endpoint, { timeout: 8000 });
    return until(() => client.contexts().flatMap(c => c.pages()).find(p => p.url().includes("tauri.localhost")),
      "attached WebView");
  };
  const waitForExit = label => until(async () =>
    !await fetch(endpoint + "/json/list").then(() => true, () => false), label);
  const api = "http://127.0.0.1:8787/api/";
  const env = { ...options.env, CHAOBOT_TEST_HIDDEN: "1",
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-port=" + port };
  const launch = (...args) => spawn(bin, [...args, "--data-dir", dir],
    { ...options, env, stdio: ["ignore", "inherit", "inherit"] });
  const command = async flag => {
    const child = launch(flag);
    const [code] = await once(child, "exit", { signal: AbortSignal.timeout(10000) });
    assert.equal(code, 0, flag);
  };
  const boot = async () => {
    const data = await fetch(api + "bootstrap?history=recent&sessionId=chaobot",
      { signal: AbortSignal.timeout(1500) }).then(r => r.json()).catch(() => null);
    if (data) assert.ok(data.messages.chaobot[0].id.startsWith(nonce));
    return data;
  };
  const pending = [];
  let released = false;
  const model = httpServer((req, res) => {
    req.resume();
    const reply = () => {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ choices: [{ message: { content: "任务完成 " + nonce } }] }));
    };
    if (released) reply();
    else pending.push(reply);
  }).listen(0, "127.0.0.1");
  await once(model, "listening");
  const path = join(dir, "config.json");
  const config = JSON.parse(readFileSync(path));
  config.model.baseUrl = "http://127.0.0.1:" + model.address().port;
  config.model.apiKey = "fixture-only";
  writeFileSync(path, JSON.stringify(config));
  // Optional round-trip between two builds that both support isolated --data-dir.
  const previous = process.env.CHAOBOT_PREVIOUS_DESKTOP;
  const startPrevious = (...args) => spawn(previous, [...args, "--data-dir", dir],
    { ...options, env, stdio: ["ignore", "inherit", "inherit"] });
  const service = launch("--background");
  let ui;
  const runs = [];
  const draft = "未发送草稿 " + nonce;
  try {
    await until(() => {
      assert.equal(service.exitCode, null, "service exited");
      return boot();
    }, "resident service");
    const collision = launch("--background");
    assert.equal((await once(collision, "exit", { signal: AbortSignal.timeout(6000) }))[0], 1);
    if (previous) {
      const foreign = startPrevious("--attach");
      assert.equal((await once(foreign, "exit", { signal: AbortSignal.timeout(6000) }))[0], 1, "foreign path");
    }
    const tray = activate => {
      const checked = spawnSync("pwsh.exe", [
        "-NoProfile", "-NonInteractive", "-File", join(import.meta.dirname, "verify-resident-tray.ps1"),
        "-ServicePid", String(service.pid), ...(activate ? ["-Activate"] : []),
      ], { windowsHide: true, encoding: "utf8" });
      assert.equal(checked.status, 0, checked.stderr);
      console.log(checked.stdout.trim());
      assert.match(checked.stdout, /absent 0x[89A-F]/, "unregistered control ID should fail");
      // Explorer sometimes reports S_FALSE with a non-empty rectangle. Keep
      // the raw response, and don't equate a reported position with visibility.
      const match = /HRESULT 0x0000000[01], rect (-?\d+),(-?\d+),(-?\d+),(-?\d+)/.exec(checked.stdout);
      const registered = Boolean(match && +match[3] > +match[1] && +match[4] > +match[2]);
      if (process.env.CHAOBOT_REQUIRE_TRAY === "1") {
        assert.ok(registered, "Explorer returned no rectangle for the resident icon");
      }
      return registered;
    };
    const iconRegistered = tray(false);
    const idle = memory(service.pid);
    console.log("baseline", idle);
    assert.equal(idle.webviews, 0);
    const rounds = Number(process.env.CHAOBOT_ROUNDS || 3);
    assert.ok(Number.isInteger(rounds) && rounds > 0);
    for (let n = 0; n < rounds; n++) {
      const start = performance.now();
      ui = launch();
      const exited = once(ui, "exit");
      const page = await pageForWindow("WebView2 page", ui);
      const input = page.getByRole("textbox", { name: "消息内容" });
      await input.waitFor({ state: "attached", timeout: 10000 });
      if (n === 0) {
        await input.fill(draft);
        const hint = page.getByText("托盘暂不可用，关窗后后台仍会运行", { exact: true });
        if (!iconRegistered) await hint.waitFor({ state: "attached", timeout: 3000 });
        const fallback = await hint.count();
        console.log("Tray fallback hint present:", fallback === 1);
        assert.equal(fallback, iconRegistered ? 0 : 1);
      }
      await until(async () => await input.inputValue() === draft, "restored draft");
      const readyMs = Math.round(performance.now() - start);
      await wait(500);
      const windowTree = memory(ui.pid);
      assert.ok(windowTree.webviews > 0);
      if (n === 0) console.log("window tree", windowTree);
      if (n === 0) {
        const duplicate = launch();
        assert.equal((await once(duplicate, "exit", { signal: AbortSignal.timeout(6000) }))[0], 0);
        assert.equal(ui.exitCode, null);
        assert.equal(await input.inputValue(), draft);
        const submitted = await fetch(api + "sessions/chaobot/messages", {
          method: "POST", headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ content: "请用一句话解释彩虹的颜色。" }),
        });
        assert.equal((await submitted.json()).ok, true);
        await until(() => pending.length, "local model started");
      }
      if (n % 2 === 0) await command("--close-window");
      else await page.getByRole("button", { name: "关闭窗口，后台继续运行" }).click({ timeout: 5000 }).catch(error => {
        if (!page.isClosed()) throw error;
      });
      const [code] = await Promise.race([exited, wait(8000, [null], { ref: false })]);
      assert.equal(code, 0, "window process must exit");
      await waitForExit("WebView2 shutdown");
      await wait(600);
      assert.equal(service.exitCode, null);
      if (n === 0) {
        released = true;
        for (const reply of pending.splice(0)) reply();
        await until(async () => (await boot()).messages.chaobot.some(m => m.content === "任务完成 " + nonce),
          "model result committed after window exit");
      }
      const data = await boot();
      assert.equal(data.approvals.ap.status, "pending");
      assert.equal(data.tasks[0].status, "completed");
      const remaining = memory(service.pid, windowTree.processes);
      assert.equal(remaining.leftover, 0);
      assert.equal(remaining.count, 1);
      assert.equal(remaining.webviews, 0);
      runs.push({ n, readyMs, windowTree, remaining });
      console.log(JSON.stringify(runs.at(-1)));
    }
    tray(true);
    const woken = await pageForWindow("window opened from simulated tray activation");
    await until(() => woken.getByRole("textbox", { name: "消息内容" }).inputValue({ timeout: 6000 }).then(value => value === draft), "tray draft");
    await command("--close-window");
    await waitForExit("tray UI exit");
    const notices = process.env.CHAOBOT_CHECK_NOTIFICATIONS;
    if (notices === "1" || notices === "click") {
      await verifyNotifications(api, boot, dir, nonce);
      const marker = nonce.slice(0, 12);
      if (notices === "click") {
        console.log("Waiting for activation of test approval notification approval-" + marker);
      } else {
        await command("--open-approvals");
      }
      const page = await pageForWindow("approval activation", null, 30000);
      await page.getByRole("button", { name: "变更", exact: true }).waitFor({ state: "attached", timeout: 8000 });
      await page.getByText("approval-" + marker, { exact: false }).first().waitFor({ state: "attached", timeout: 8000 });
      console.log(notices === "click" ? "PASS real approval activation opened the matching task"
        : "PASS --open-approvals opened the matching task with its notification marker");
      await command("--close-window");
      await waitForExit("notification UI exit");
    }
    await command("--quit");
    await until(() => service.exitCode !== null, "explicit shutdown");
    assert.equal(service.exitCode, 0);
    assert.equal(await boot(), null);
    console.log("PASS separate processes, draft, approvals and explicit shutdown");

    if (previous) {
      const rollback = startPrevious("--background");
      try {
        const data = await until(boot, "older build recovery");
        assert.equal(data.approvals.ap.status, "pending");
        assert.equal(data.tasks[0].status, "completed");
        assert.ok(data.messages.chaobot.some(m => m.content === "任务完成 " + nonce));
        const stop = startPrevious("--quit");
        assert.equal((await once(stop, "exit", { signal: AbortSignal.timeout(6000) }))[0], 0);
        await until(() => rollback.exitCode !== null, "older build quit");
        assert.equal(rollback.exitCode, 0);
        console.log("PASS foreign-path refusal and older build state recovery");
      } finally {
        if (rollback.exitCode === null) rollback.kill();
      }
    }
    // Normal double-click path must launch a new service, not depend on --background.
    const fresh = launch();
    const firstExit = once(fresh, "exit", { signal: AbortSignal.timeout(45000) });
    try {
      await until(boot, "automatic service launch");
      const initial = await pageForWindow("automatic launch", fresh);
      const input = initial.getByRole("textbox", { name: "消息内容" });
      await input.waitFor({ state: "attached", timeout: 10000 });
      await initial.getByText("任务完成 " + nonce, { exact: true }).waitFor({ state: "attached", timeout: 8000 });
      assert.equal(await input.inputValue(), "", "explicit quit discards drafts");
      await command("--close-window");
      assert.equal((await firstExit)[0], 0);
      await waitForExit("WebView2 exit");
      assert.ok(await boot(), "the auto-started backend must outlive the first window");
      await command("--open-approvals");
      const reopened = await pageForWindow("approval target");
      await reopened.getByRole("button", { name: "变更", exact: true }).waitFor({ state: "attached", timeout: 8000 });
      await reopened.keyboard.press("Control+k");
      const quit = reopened.getByText("退出 ChaoBot 和后台", { exact: true });
      reopened.on("dialog", d => d.accept());
      await quit.click({ timeout: 6000 }).catch(error => { if (!reopened.isClosed()) throw error; });
      await until(async () => !await boot(), "palette quit");
      await waitForExit("UI exit on quit");
      console.log("PASS automatic startup, process survival, approval wakeup and palette quit");
    } finally {
      if (await boot()) await command("--quit");
      if (fresh.exitCode === null) fresh.kill();
    }
  } finally {
    if (ui?.exitCode === null) ui.kill();
    if (service.exitCode === null) {
      await command("--quit").catch(() => service.kill());
      if (service.exitCode === null) await once(service, "exit", { signal: AbortSignal.timeout(5000) }).catch(() => service.kill());
    }
    model.close();
    model.closeAllConnections();
    rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
  }
}
