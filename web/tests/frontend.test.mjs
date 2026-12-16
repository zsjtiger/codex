import assert from "node:assert/strict";
import test from "node:test";
import { isAdminPath, readRoute, routeUrl } from "../src/app/routes.ts";
import { mergeToolUses } from "../src/features/chat/state/toolUses.ts";
import { splitDocumentEdits } from "../src/features/chat/state/documentEdits.ts";
import { appendCommandOutput, forgetCommandOutput } from "../src/features/code/state/commandOutput.ts";
import { quotaMaximum, fields, accountLabels } from "../src/admin/users/quotas.ts";

test("navigation round trips without rewriting the desktop base or unrelated parameters", () => {
  const base = new URL("https://tauri.localhost/index.html?lang=zh#heading");
  for (const view of ["chat", "projects", "scheduled", "code", "customize", "artifacts"]) {
    const url = routeUrl(base, view, "code");
    assert.equal(url.pathname, "/index.html");
    assert.equal(url.searchParams.get("lang"), "zh");
    assert.equal(url.hash, "");
    assert.deepEqual(readRoute(url), { view, mode: "code" });
  }
  assert.equal(base.hash, "#heading");
  assert.equal(routeUrl(base, "chat", "chat").search, "?lang=zh");
});

test("only the dedicated admin pathname selects the console", () => {
  for (const path of ["/admin", "/admin/"]) assert.ok(isAdminPath(path));
  for (const path of ["/", "/admin/settings", "/administrator"]) assert.ok(!isAdminPath(path));
  assert.equal(readRoute(new URL("https://example.org/?view=admin")).view, "chat");
});

test("GitHub callback takes priority over an older page selection", () => {
  assert.deepEqual(readRoute(new URL("https://example.org/?github=connected&view=projects")), {
    view: "code",
    mode: "code",
  });
});

test("stored and live tool events merge once per item", () => {
  const saved = { id: "a", label: "saved", kind: "Command" };
  const live = { ...saved, id: "b" };
  assert.deepEqual(mergeToolUses([saved], [{ ...saved, label: "older" }, live, live]), [saved, live]);
});

test("only closed document blocks are removed from replies", () => {
  const block = "```document-create\nexample";
  assert.equal(splitDocumentEdits(block).text, block);
  assert.deepEqual(splitDocumentEdits("Done\n" + block + "\n```"), {
    text: "Done", created: 1, edited: 0,
  });
});

test("simultaneous command streams preserve split UTF-8 characters", () => {
  const bytes = Buffer.from("好");
  const append = (state, stream, chunk) =>
    appendCommandOutput(state, { processId: "one", stream, deltaBase64: chunk.toString("base64") });
  let state = append({}, "stdout", bytes.subarray(0, 1));
  state = append(state, "stderr", Buffer.from("warning"));
  state = append(state, "stdout", bytes.subarray(1));
  assert.deepEqual(state.one, { stdout: "好", stderr: "warning" });
  forgetCommandOutput("one");
});

test("plan and user quota forms share bounds and translated labels", () => {
  for (const zh of [true, false]) {
    assert.deepEqual(Object.keys(accountLabels(zh).quotaLabels).sort(), [...fields].sort());
  }
  assert.equal(quotaMaximum("turns_per_minute"), 10000);
  assert.equal(quotaMaximum("max_sandboxes"), 10000);
  assert.equal(quotaMaximum("storage_mib"), 2147483647);
  assert.equal(quotaMaximum("daily_sandbox_seconds"), 2147483647);
  assert.equal(quotaMaximum("monthly_tokens"), Number.MAX_SAFE_INTEGER);
});

import { warnings } from "../src/admin/cluster/health.ts";

test("cluster flags stale metrics and resource thresholds", () => {
  assert.deepEqual(warnings(null), ["missing"]);
  const sample = {cores: 4, load: 4, total: 1000, available: 100, disk: 1024};
  assert.deepEqual(warnings(sample), []);
  assert.deepEqual(warnings({...sample, load: 5, available: 99, disk: 1023}), ["load", "memory", "disk"]);
});
