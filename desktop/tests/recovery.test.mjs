import { strict as assert } from "node:assert";
import test from "node:test";
import { buildWorkspaceWorkers } from "../src/lib/workspaceWorkers.ts";

const interrupted = {
  id: "t-1", worker: "dsh", title: "Review", projectName: "demo", repoRoot: "D:/demo",
  nativeSessionId: "s1", status: "failed", needsReview: true, updatedAt: "2026-01-01T00:00:00Z",
};

function sessions(tasks, live = [], archived = []) {
  return buildWorkspaceWorkers([], live, tasks, "D:/demo", archived, {
    dshConnected: true, dshSessionsLoaded: true,
  }).flatMap((workspace) => workspace.sessions);
}

test("an incomplete DSH list does not hide the review action", () => {
  assert.deepEqual(sessions([interrupted]).map((s) => s.id), ["t-1"]);
  assert.deepEqual(sessions([{ ...interrupted, needsReview: false }]), []);
  assert.deepEqual(sessions([interrupted], [], ["s1"]), []);
});

test("a completed local card cannot mask a pending review for the same native session", () => {
  const completed = {
    ...interrupted, id: "t-2", status: "completed", needsReview: false, updatedAt: "2026-01-02T00:00:00Z",
  };
  const live = [{ id: "s1", title: "demo", cwd: "D:/demo", active: false }];
  assert.deepEqual(sessions([completed, interrupted], live).map((s) => s.id), ["t-1"]);
});

test("reconciling attempts remain reachable while the DSH list is incomplete", () => {
  const pending = { ...interrupted, needsReview: false, dshReceipt: { reconciling: true } };
  for (const status of ["running", "waiting_input", "waiting_approval"]) {
    const items = sessions([{ ...pending, status }]);
    assert.equal(items.length, 1);
    assert.equal(items[0].status, status);
    assert.equal(items[0].task.dshReceipt.reconciling, true);
  }
});

test("needsReview tasks sort ahead of active sessions in the workspace list", () => {
  const running = {
    ...interrupted, id: "t-2", nativeSessionId: "s2", status: "running",
    needsReview: false, updatedAt: "2026-01-02T00:00:00Z",
  };
  const live = [
    { id: "s1", title: "needs review", cwd: "D:/demo", active: false },
    { id: "s2", title: "running", cwd: "D:/demo", active: true },
  ];
  assert.deepEqual(sessions([running, interrupted], live).map((s) => s.id), ["t-1", "t-2"]);
});
