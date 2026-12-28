// Compare two complete, trusted local bundles using separate disposable profiles.
// Swap order each batch so both builds experience a similar mix of machine load.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { resolve } from "node:path";

const [before, after, mode = "input"] = process.argv.slice(2);
assert.ok(before && after && ["input", "scroll"].includes(mode),
  "node scripts/compare-native.mjs <before/ChaoBot.exe> <after/ChaoBot.exe> [input|scroll]");
const runner = fileURLToPath(new URL("./verify-core.mjs", import.meta.url));
const env = { ...process.env };
for (const name of Object.keys(env)) {
  if (name.startsWith("CHAOBOT_") || name === "GPUI_DISABLE_DIRECT_COMPOSITION") delete env[name];
}
const rounds = mode === "input" ? 5 : 1;
Object.assign(env, { CHAOBOT_ACTIVE: "1", CHAOBOT_GPUI_ONLY: "1", CHAOBOT_LONG: "1",
  CHAOBOT_ROUNDS: String(rounds) });
if (mode === "scroll") env.CHAOBOT_SCROLL = "1";

const builds = [["before", resolve(before)], ["after", resolve(after)]];
for (let batch = 0; batch < (mode === "input" ? 6 : 4); batch++) {
  for (const [name, binary] of builds) {
    const log = execFileSync(process.execPath, [runner, binary, "native"],
      { env, encoding: "utf8", windowsHide: true, timeout: 60000 });
    assert.ok(log.includes("PASS measured windows exited"));
    const lines = log.split(/\r?\n/).filter(line => line.startsWith('{"round"'));
    assert.equal(lines.length, rounds);
    for (const line of lines) {
      const row = JSON.parse(line);
      assert.equal(row.kind, "native");
      row.scenario = name + "-" + mode;
      row.batch = batch + 1;
      row.round += batch * rounds;
      console.log(JSON.stringify(row));
    }
  }
  builds.reverse();
}
