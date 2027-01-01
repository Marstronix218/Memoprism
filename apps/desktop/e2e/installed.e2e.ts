/**
 * The app people download, not the test copy, before its beta is activated: it
 * opens, stays locked, survives a test run beside it, closes and opens again.
 * It has no signed license, so the activated app is not covered here. It uses
 * the real home folder, exactly as it would after an install, so it runs only
 * on a Mac that is thrown away afterwards (GitHub's), never on someone's own.
 */
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { DatabaseSync } from "node:sqlite";
import { after, test } from "node:test";
import { BINARY, REAL_DATA, RESULTS, TestMac, until } from "./app.ts";

const INSTALLED = process.env.MEMOPRISM_INSTALLED_APP;
const skip = !INSTALLED && "runs on GitHub's Mac only";
if (INSTALLED) {
  assert.equal(process.env.GITHUB_ACTIONS, "true", "this test writes to the real home folder, so it only runs on GitHub's Mac");
  assert.ok(!existsSync(REAL_DATA), "Memoprism was used on this Mac before");
}
const inside = (path: string) => join(INSTALLED!, "Contents", path);
const run = (command: string, ...args: string[]) => {
  try {
    return execFileSync(command, args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  } catch (cause) {
    // pgrep and lsof exit with 1 when they find nothing.
    if ((cause as { status?: number }).status === 1) return "";
    throw cause;
  }
};
const processes = () => run("/usr/bin/pgrep", "-f", inside("MacOS/memoprism-desktop")).split("\n").filter(Boolean).map(Number);
const query = (sql: string) => {
  const db = new DatabaseSync(join(REAL_DATA, "memoprism.sqlite3"), { readOnly: true });
  try {
    return db.prepare(sql).all().map((row) => ({ ...row }));
  } finally {
    db.close();
  }
};
/** On-screen windows of a process. The Mac tells anyone this much; titles would need a permission. */
const windows = (pid: number): { width: number; height: number }[] => JSON.parse(run("/usr/bin/osascript", "-l", "JavaScript", "-e", `
  ObjC.import("CoreGraphics");
  const all = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)));
  JSON.stringify(all.filter((w) => w.kCGWindowOwnerPID === ${pid} && w.kCGWindowLayer === 0).map((w) => ({ width: w.kCGWindowBounds.Width, height: w.kCGWindowBounds.Height })));`));

async function open(): Promise<number> {
  run("/usr/bin/open", INSTALLED!);
  const [pid] = await until("the installed app to start", () => processes().length === 1 && processes(), 30);
  await until("its window", () => windows(pid).some(({ width, height }) => width >= 920 && height >= 640), 30);
  await until("its database", () => existsSync(join(REAL_DATA, "memoprism.sqlite3")) && query("SELECT 1 FROM settings WHERE key='settings'").length, 30);
  return pid;
}

async function close(pid: number) {
  process.kill(pid, "SIGTERM");
  await until("the installed app to close", () => processes().length === 0, 20);
}

/** Asks for the profile the way an AI app would, through the helper inside the app. */
async function askAsUnknownApp(): Promise<string> {
  const helper = spawn(inside("MacOS/memoprism-mcp"), { stdio: ["pipe", "pipe", "inherit"] });
  const send = (message: object) => helper.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  try {
    send({ id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "release-check", version: "1" } } });
    for await (const line of createInterface(helper.stdout)) {
      const message = JSON.parse(line);
      if (message.id === 1) {
        send({ method: "notifications/initialized" });
        send({ id: 2, method: "tools/call", params: { name: "get_profile", arguments: {} } });
      }
      if (message.id === 2) return JSON.stringify(message);
    }
    throw new Error("the helper closed without an answer");
  } finally {
    helper.kill();
  }
}

/** What is in the account's Library under Memoprism's name, apart from the installed app's own. */
const traces = () => readdirSync(join(homedir(), "Library"), { withFileTypes: true })
  .filter((entry) => entry.isDirectory())
  .flatMap(({ name }) => {
    try {
      return readdirSync(join(homedir(), "Library", name)).filter((child) => /memoprism/i.test(child) && !child.startsWith("com.memoprism.desktop")).map((child) => `${name}/${child}`);
    } catch {
      return []; // macOS keeps some folders to itself.
    }
  })
  .sort();

after(() => {
  for (const pid of INSTALLED ? processes() : []) process.kill(pid, "SIGKILL");
});

test("the app people download has no test server in it", { skip }, () => {
  const marker = "wdio-webdriver";
  assert.ok(readFileSync(BINARY).includes(marker), "the marker is in the test copy, so looking for it means something");
  assert.ok(!readFileSync(inside("MacOS/memoprism-desktop")).includes(marker), "and not in the app people download");
});

test("the app people download opens, stays locked until activated, closes, and is not disturbed by a test run", { skip }, async () => {
  let pid = await open();
  assert.equal(run("/usr/sbin/lsof", "-nP", "-a", "-p", String(pid), "-iTCP", "-sTCP:LISTEN"), "", "it listens on no network port");
  try {
    run("/usr/sbin/screencapture", "-x", join(RESULTS, "installed-app-screen.png"));
  } catch {
    console.log("This Mac does not allow pictures of the whole screen.");
  }

  // Until it is activated it answers no AI app and records nothing.
  const recorded = () => ({ activity: query("SELECT * FROM activity_events"), agents: query("SELECT * FROM mcp_audit") });
  const locked = async () => {
    const answer = await askAsUnknownApp();
    assert.match(answer, /"isError":true/);
    assert.match(answer, /Memoprism isn't running on this Mac/, "nothing in the app answers");
    assert.ok(!existsSync(join(REAL_DATA, "mcp.sock")), "it opened no door for AI apps");
    assert.ok(!existsSync(join(REAL_DATA, "beta.license")), "it is not activated");
    assert.deepEqual(recorded(), { activity: [], agents: [] }, "it recorded nothing");
  };
  await locked();

  // A test copy starts, changes and deletes its own data, and quits beside it.
  const settings = () => query("SELECT value FROM settings WHERE key='settings'");
  // The one thing it saves by itself: that the sign-in screen showed the text about update checks.
  await until("the text about update checks to have been on screen", () => JSON.parse(String(settings()[0].value)).updateChecksDisclosed === true, 30);
  const before = { settings: settings(), traces: traces() };
  const mac = new TestMac("beside-installed");
  try {
    const copy = await mac.launch({ model: true });
    await copy.see("Find what you were working on.");
    assert.equal(processes().length, 1);
    await copy.browser.execute(() => { localStorage.setItem("memoprism.setup-complete", "true"); location.hash = "#/settings"; location.reload(); });
    await copy.press("Delete everything");
    await copy.press("Delete permanently");
    await copy.see("Find what you were working on.");
    await copy.quit();
  } finally {
    mac.remove();
  }
  assert.deepEqual(processes(), [pid], "the installed app keeps running");
  assert.deepEqual({ settings: settings(), traces: traces() }, before, "its settings are untouched, and the test copy left nothing behind");
  await locked();

  await close(pid);
  assert.deepEqual(query("PRAGMA integrity_check"), [{ integrity_check: "ok" }]);
  pid = await open();
  assert.deepEqual(settings(), before.settings, "its settings are still there after opening it again");
  await locked();
  await close(pid);
});
