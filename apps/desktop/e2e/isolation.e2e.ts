/** A test run must be safe on a Mac where Memoprism is really used. */
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BINARY, TestMac } from "./app.ts";

const refusal = (env: Record<string, string>) => {
  const { status, stderr } = spawnSync(BINARY, { env, encoding: "utf8", timeout: 10_000 });
  assert.notEqual(status, 0);
  return stderr;
};

test("the test copy refuses to start on real folders", (context) => {
  const mac = new TestMac("refusals");
  context.after(() => mac.remove());
  // One real folder at a time, so the other still protects this Mac if this ever breaks.
  assert.match(refusal({ HOME: mac.home }), /refusing to start the test copy.*MEMOPRISM_DATA_DIR is not set/);
  assert.match(refusal({ HOME: homedir(), MEMOPRISM_DATA_DIR: mac.data }), /refusing to start the test copy.*real home folder/);
  assert.match(
    refusal({ HOME: mac.home, MEMOPRISM_DATA_DIR: join(homedir(), "Library/Application Support/memoprism-e2e-never-created") }),
    /refusing to start the test copy.*not a throwaway folder/,
  );
});

test("the running test copy has no file of this account open", async (context) => {
  const mac = new TestMac("open-files");
  context.after(() => mac.remove());
  const app = await mac.launch({ model: true });
  context.after(() => app.quit());
  await app.see("Memoprism gets to know you. You decide what it shares.");
  const children = spawnSync("/usr/bin/pgrep", ["-P", String(app.pid)], { encoding: "utf8" }).stdout.split("\n").filter(Boolean);
  const open = execFileSync("/usr/sbin/lsof", ["-Fn", "-p", [app.pid, ...children].join(",")], { encoding: "utf8" })
    .split("\n").filter((line) => line.startsWith("n/")).map((line) => line.slice(1));
  assert.ok(open.some((path) => path.startsWith(mac.data)), "lsof sees the throwaway database");
  const own = join(homedir(), "Library");
  assert.deepEqual(open.filter((path) => path.startsWith(`${own}/`)), [], "nothing in this account's Library is open");
});
