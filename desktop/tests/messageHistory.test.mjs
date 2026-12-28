import assert from "node:assert/strict";
import test from "node:test";
import { appendLive, resumeHistory, sessionHistory } from "../src/lib/messageHistory.ts";

const message = (n, sessionId = "a") => ({ sessionId, id: "m-" + n });
const tail = (offset, id = "a") => sessionHistory(id, {
  messages: Array.from({ length: 50 }, (_, i) => message(i + offset, id)),
  cursor: offset ? { offset, beforeId: message(offset).id } : null,
});

test("10,000 live additions retain at most 100 messages and an exact paging anchor", () => {
  let view = tail(55);
  for (let n = 105; n < 10105; n++) {
    view = appendLive(view, message(n));
    const items = view.messages.a;
    assert.ok(items.length <= 100);
    assert.equal(items.at(-1).id, "m-" + n);
    assert.equal(view.historyCursors.a.offset, n + 1 - items.length);
    assert.equal(view.historyCursors.a.beforeId, items[0].id);
  }
  assert.equal(appendLive(view, message(10104)), view);
  assert.equal(appendLive(view, message(10105, "other")), view);
});

test("an overlapping reconnect keeps expanded pages and fills a missing delta", () => {
  const view = appendLive(tail(55), message(105));
  const resumed = resumeHistory(view, tail(57));
  assert.equal(resumed.historyCursors.a, view.historyCursors.a);
  assert.deepEqual(resumed.messages.a, Array.from({ length: 52 }, (_, i) => message(i + 55)));
});

test("gaps, changed IDs, different sessions and shortened histories discard stale pages", () => {
  const view = tail(55);
  const changed = tail(56);
  changed.messages.a[2] = message("replacement");
  for (const snapshot of [tail(110), changed, tail(55, "b"), tail(54)]) {
    assert.deepEqual(resumeHistory(view, snapshot), snapshot);
  }
});

test("legacy unscoped snapshots still accept messages across sessions", () => {
  const old = { messages: { a: [message(0)] } };
  const resumed = resumeHistory(tail(55), old);
  assert.deepEqual(appendLive(resumed, message(1, "b")).messages, { a: [message(0)], b: [message(1, "b")] });
});
