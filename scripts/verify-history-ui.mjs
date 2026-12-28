// Entry point: node scripts/verify-core.mjs target/release/chaobot-core.exe ui
// The caller owns the temporary synthetic profile, backend and cleanup.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

export async function verifyHistoryUI() {
  const require = createRequire(new URL("../desktop/package.json", import.meta.url));
  const { chromium } = require(process.env.CHAOBOT_PLAYWRIGHT || "playwright");
  const { createServer } = await import(pathToFileURL(resolve("desktop/node_modules/vite/dist/node/index.js")));
  const server = await createServer({
    root: resolve("desktop"),
    server: { host: "127.0.0.1", port: 1420, strictPort: true },
  });
  let browser;
  try {
    await server.listen();
    browser = await chromium.launch({ channel: "msedge", headless: true });
    const page = await browser.newPage({ viewport: { width: 1350, height: 870 } });
    page.setDefaultTimeout(15000);
    let diffs = 0;
    let connections = 0;
    let current;
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    page.on("request", req => { if (req.url().includes("/diff")) diffs++; });
    await page.routeWebSocket("**/ws/events?**", client => {
      current = { client, upstream: client.connectToServer() };
      connections++;
    });
    await page.goto("http://127.0.0.1:1420/", { waitUntil: "domcontentloaded", timeout: 30000 });
    const more = page.getByRole("button", { name: "加载更早的消息" });
    const msg = i => page.getByText("历史消息 " + i, { exact: true });
    await msg(104).waitFor();
    assert.equal(await msg(54).count(), 0);
    await page.route("**/sessions/chaobot/messages?*", route => route.fulfill({ status: 409, body: "{}" }), { times: 1 });
    await more.click();
    await page.getByText("历史已变化，点击刷新会话").click();
    await more.waitFor();
    await page.waitForTimeout(500);
    await more.click();
    await msg(5).waitFor();
    await more.click();
    await msg(0).waitFor();
    assert.equal(await more.count(), 0);
    assert.equal(await msg(55).count(), 1);
    assert.equal(await page.getByText(/本机待审批 · 测试审批/).count(), 1);
    const before = connections;
    await current.client.close({ code: 1012 });
    await current.upstream.close();
    await page.waitForTimeout(1500);
    assert.ok(connections > before);
    assert.equal(await msg(0).count(), 1);
    const beforeSwitch = connections;
    await page.getByText("分页测试任务", { exact: true }).first().click();
    const diff = page.getByRole("button", { name: "变更", exact: true });
    await diff.waitFor();
    assert.equal(diffs, 0);
    await diff.click();
    await page.getByText("+fixture", { exact: true }).waitFor();
    assert.equal(diffs, 1);
    await page.getByText("ChaoBot 主管家", { exact: true }).first().click();
    await msg(104).waitFor();
    assert.equal(beforeSwitch, connections);
    assert.deepEqual(errors, []);
    console.log("PASS Edge pagination, stale cursor, reconnect, session switching and deferred diff");
  } finally {
    await browser?.close();
    await server.close();
  }
}
