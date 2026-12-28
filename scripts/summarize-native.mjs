// Accept the recorded JSONL or the mixed logs from verify-core.mjs in native mode.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const files = process.argv.slice(2);
if (!files.length) files.push("docs/NATIVE_MEASUREMENTS.jsonl", "docs/NATIVE_TAURI_CONTROL.jsonl");
const rows = files.flatMap(path => readFileSync(path, "utf8").split(/\r?\n/)
  .filter(s => s.startsWith('{"round"')).map(s => JSON.parse(s)));
const stats = [];
function record(kind, label, samples) {
  const sorted = [...samples].sort((a, b) => a - b);
  assert.ok(sorted.every(Number.isFinite));
  const n = sorted.length;
  if (!n) return;
  const round = value => +value.toFixed(3);
  stats.push({ kind, label, n, min: round(sorted[0]),
    median: round((sorted[Math.floor(n / 2)] + sorted[Math.floor((n - 1) / 2)]) / 2),
    p95: round(sorted[Math.ceil(.95 * n) - 1]), max: round(sorted.at(-1)) });
}
assert.ok(rows.length, "no measured rounds");
const label = row => row.scenario ? row.scenario + "/" + row.kind : row.kind;
for (const kind of new Set(rows.map(label))) {
  const group = rows.filter(row => label(row) === kind);
  group.forEach((row, index) => assert.equal(row.round, index + 1, kind + " missing or duplicate round"));
  record(kind, "private MiB", group.map(row => row.privateMiB ?? row.privateBytes / 1048576));
  record(kind, "working set MiB", group.map(row => row.workingSetMiB ?? row.workingSet / 1048576));
  if (group[0].kind === "tauri") {
    assert.ok(group.every(row => row.webviews > 0 && row.leftover === 0));
    continue;
  }
  record(kind, "ready ms", group.map(row => row.readyMs));
  record(kind, "reopen ms", group.slice(1).map(row => row.readyMs));
  record(kind, "first WM_CHAR us", group.map(row => row.editMicros[0]));
  record(kind, "all WM_CHAR us", group.flatMap(row => row.editMicros));
  record(kind, "repeat WM_CHAR us", group.flatMap(row => row.editMicros.slice(1)));
  if (group.every(r => r.sendMicros)) {
    record(kind, "key interval ms", group.flatMap(r => r.keyIntervals.map(n => n / 1000)));
    record(kind, "repeat send us", group.flatMap(r => r.sendMicros.slice(1)));
    record(kind, "update window us", group.flatMap(r => r.editMicros.map((n, i) => n - r.sendMicros[i])));
  }
  if (group.every(r => r.paintMs)) record(kind, "initial canvas ms", group.map(r => r.paintMs));
  if (group.every(r => r.idle)) {
    record(kind, "idle CPU ms", group.map(r => r.idle.windowCpuMs));
    record(kind, "resident CPU ms", group.map(r => r.idle.residentCpuMs));
    for (const key of ["dedicated", "shared", "gpuCommitted", "residentBytes"]) {
      record(kind, key + " MiB", group.map(r => r.idle[key]).filter(Number.isFinite).map(n => n / 1048576));
    }
  }
  if (group.every(r => r.scroll)) {
    const scroll = group.map(r => r.scroll);
    record(kind, "active frames", scroll.map(s => s.active));
    record(kind, "moved frames", scroll.map(s => s.moved));
    record(kind, "scroll interval ms", scroll.flatMap(s => s.intervals.map(n => n / 1000)));
    record(kind, "to canvas ms", scroll.flatMap(s => s.paint.map(n => n / 1000)));
    record(kind, "scroll CPU ms", scroll.map(s => s.cpuMicros / 1000));
    if (scroll.every(s => s.privateSamples)) {
      record(kind, "scroll sampled max MiB", scroll.map(s => Math.max(...s.privateSamples) / 1048576));
    }
    record(kind, "after private MiB", scroll.map(s => s.privateBytes / 1048576));
    record(kind, "after WS MiB", scroll.map(s => s.workingSet / 1048576));
  }
}
console.table(stats);
