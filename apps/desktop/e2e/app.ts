/**
 * Starts the test copy of Memoprism on throwaway folders and drives its window
 * through the WebDriver server inside it (src-tauri/src/e2e.rs).
 */
import { type ChildProcess, spawn } from "node:child_process";
import { chmodSync, createWriteStream, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { DatabaseSync } from "node:sqlite";
import { type Browser, remote } from "webdriverio";

const desktop = join(import.meta.dirname, "..");
export const BINARY = process.env.MEMOPRISM_E2E_APP ?? join(desktop, "src-tauri/target/e2e/debug/memoprism-e2e");
/** Screenshots and the app's own output. Emptied before each run by run.sh. */
export const RESULTS = join(desktop, "e2e/results");
/** Must match `model_manifest` in e2e.rs. */
const STAND_IN_MODEL = "memoprism stand-in test model\n";

/** The app and window the collector sees in front instead of this Mac's own. */
export interface FrontWindow {
  appName: string;
  bundleId?: string;
  title?: string;
  /** What a scriptable browser says about its window. */
  mode?: "normal" | "incognito";
}

export interface Visit {
  url: string;
  title: string;
  at: Date;
  seconds?: number;
}

async function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      server.close(() => (address && typeof address === "object" ? resolve(address.port) : reject(new Error("no port"))));
    });
  });
}

/** Polls until `check` returns something other than false, null or undefined. */
export async function until<T>(what: string, check: () => T | Promise<T>, seconds = 20): Promise<NonNullable<Exclude<T, false>>> {
  const deadline = Date.now() + seconds * 1000;
  let problem: unknown;
  for (;;) {
    try {
      const value = await check();
      if (value !== false && value !== null && value !== undefined) return value as NonNullable<Exclude<T, false>>;
      problem = undefined;
    } catch (cause) {
      problem = cause;
    }
    if (Date.now() > deadline) throw new Error(`Timed out after ${seconds}s waiting for ${what}`, { cause: problem });
    await sleep(200);
  }
}

/** One throwaway Mac account: a home folder and a data folder, reused across launches. */
export class TestMac {
  readonly root: string;
  readonly home: string;
  readonly data: string;
  readonly name: string;
  private readonly frontWindow: string;
  private launches = 0;

  constructor(name: string) {
    this.name = name;
    // Not $TMPDIR: its long path would not leave room for the app's sockets.
    this.root = realpathSync(mkdtempSync(join(process.platform === "darwin" ? "/tmp" : tmpdir(), "memoprism-e2e-")));
    this.home = join(this.root, "home");
    this.data = join(this.root, "data");
    this.frontWindow = join(this.root, "front-window.json");
    mkdirSync(join(this.home, "Library/Application Support"), { recursive: true });
    mkdirSync(this.data);
  }

  get database() {
    return join(this.data, "memoprism.sqlite3");
  }

  /** Reads the app's database, never writing to it. */
  query(sql: string, ...values: (string | number)[]): Record<string, unknown>[] {
    const db = new DatabaseSync(this.database, { readOnly: true });
    try {
      return db.prepare(sql).all(...values);
    } finally {
      db.close();
    }
  }

  showWindow(window?: FrontWindow) {
    if (window) writeFileSync(this.frontWindow, JSON.stringify(window));
    else rmSync(this.frontWindow, { force: true });
  }

  async launch({ model = false }: { model?: boolean } = {}): Promise<RunningApp> {
    this.launches += 1;
    const port = await freePort();
    const env: Record<string, string> = {
      PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
      HOME: this.home,
      CFFIXED_USER_HOME: this.home,
      TMPDIR: this.root,
      MEMOPRISM_DATA_DIR: this.data,
      MEMOPRISM_E2E_FRONT_WINDOW: this.frontWindow,
      TAURI_WEBDRIVER_PORT: String(port),
      RUST_BACKTRACE: "1",
    };
    if (model) env.MEMOPRISM_E2E_MODEL_SERVER = this.installModel();
    mkdirSync(RESULTS, { recursive: true });
    const log = createWriteStream(join(RESULTS, `${this.name}-${this.launches}.log`));
    const child = spawn(BINARY, [], { env, stdio: ["ignore", "pipe", "pipe"], cwd: this.root });
    child.stdout.pipe(log, { end: false });
    child.stderr.pipe(log, { end: false });
    const app = new RunningApp(this, child, port);
    try {
      await app.connect();
    } catch (cause) {
      child.kill("SIGKILL");
      throw cause;
    }
    return app;
  }

  /** Puts past time in front of these windows into the closed app's database, as its collector would have stored it. */
  workedIn(windows: { appName: string; title: string; at: Date; minutes: number }[]) {
    const db = new DatabaseSync(this.database);
    try {
      const event = db.prepare(`INSERT INTO activity_events(occurred_at,ended_at,duration_seconds,app_name,window_title,source,is_bootstrap,fingerprint)
        VALUES(?,?,?,?,?,'app_focus',0,?)`);
      for (const { appName, title, at, minutes } of windows) {
        const start = Math.floor(at.getTime() / 1000);
        event.run(start, start + minutes * 60, minutes * 60, appName, title, `e2e|${start}`);
      }
    } finally {
      db.close();
    }
  }

  /** Gives the throwaway account a Chrome with one profile and these visits, oldest first. */
  browseInChrome(profile: string, visits: Visit[]) {
    const chrome = join(this.home, "Library/Application Support/Google/Chrome");
    mkdirSync(join(chrome, "Default"), { recursive: true });
    writeFileSync(join(chrome, "Local State"), JSON.stringify({ profile: { info_cache: { Default: { name: profile } } } }));
    const history = new DatabaseSync(join(chrome, "Default/History"));
    history.exec(`CREATE TABLE urls(id INTEGER PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL);
      CREATE TABLE visits(id INTEGER PRIMARY KEY, url INTEGER NOT NULL, visit_time INTEGER NOT NULL, visit_duration INTEGER NOT NULL)`);
    const address = history.prepare("INSERT INTO urls(id, url, title) VALUES(?, ?, ?)");
    const visit = history.prepare("INSERT INTO visits(url, visit_time, visit_duration) VALUES(?, ?, ?)");
    for (const [index, { url, title, at, seconds = 90 }] of visits.entries()) {
      address.run(index + 1, url, title);
      // Microseconds since 1601. Too large for a plain number.
      visit.run(index + 1, (BigInt(Math.floor(at.getTime() / 1000)) + 11_644_473_600n) * 1_000_000n, seconds * 1_000_000);
    }
    history.close();
  }

  /** What Memoprism has asked the stand-in model so far. */
  modelRequests(): { system: string; question: string; schema: string[] }[] {
    const path = join(this.root, "model-requests.jsonl");
    if (!existsSync(path)) return [];
    return readFileSync(path, "utf8").trim().split("\n").map((line) => {
      const request = JSON.parse(line);
      return {
        system: request.messages[0].content,
        question: request.messages.at(-1).content,
        schema: Object.keys(request.response_format?.json_schema.schema.properties ?? {}),
      };
    });
  }

  /** A one-line model file, and a script that starts model-server.ts as "llama-server". */
  private installModel(): string {
    const models = join(this.data, "models");
    mkdirSync(models, { recursive: true, mode: 0o700 });
    writeFileSync(join(models, "stand-in.gguf"), STAND_IN_MODEL);
    const server = join(this.root, "llama-server");
    writeFileSync(server, `#!/bin/sh\nexec "${process.execPath}" "${join(import.meta.dirname, "model-server.ts")}" "$@"\n`);
    chmodSync(server, 0o755);
    return server;
  }

  remove() {
    rmSync(this.root, { recursive: true, force: true });
  }
}

export class RunningApp {
  readonly mac: TestMac;
  readonly process: ChildProcess;
  readonly port: number;
  browser!: Browser;

  constructor(mac: TestMac, process: ChildProcess, port: number) {
    this.mac = mac;
    this.process = process;
    this.port = port;
  }

  get pid(): number {
    return this.process.pid!;
  }

  get running(): boolean {
    return this.process.exitCode === null && this.process.signalCode === null;
  }

  async connect() {
    await until("the test copy's WebDriver server", async () => {
      if (!this.running) throw new Error(`Memoprism exited with ${this.process.exitCode ?? this.process.signalCode}; see ${RESULTS}`);
      return (await fetch(`http://127.0.0.1:${this.port}/status`)).ok;
    }, 60);
    this.browser = await remote({
      hostname: "127.0.0.1",
      port: this.port,
      logLevel: "error",
      waitforTimeout: 15_000,
      capabilities: { browserName: "tauri", "wdio:enforceWebDriverClassic": true } as WebdriverIO.Capabilities,
    });
    // On a busy Mac, WebKit can lose the answer to a script sent while the page
    // is still loading. Give up on it early and ask again.
    await this.browser.setTimeout({ script: 5_000 });
    await until("the window to load", () => this.browser.execute(() =>
      document.readyState === "complete" && !!document.body.innerText.trim()), 60);
  }

  /** On another macOS Space WebKit can suspend the animation clock at frame
   * zero. Let finite transitions reach their actual end state there. Visible
   * windows run normally, and all visibility and click checks still apply. */
  private async settleHiddenWindow() {
    await this.browser.execute(() => {
      if (!document.hidden) return;
      for (const animation of document.getAnimations()) {
        if (!Number.isFinite(animation.effect?.getComputedTiming().endTime)) continue;
        // Transitions already have their target CSS applied. Release the
        // interpolated value, including SVG checkmarks waiting on a delay.
        if (animation instanceof CSSTransition) animation.cancel();
        else if (animation.playState === "running") animation.finish();
      }
    });
  }

  /** A button by its name: what it says, or its label for screen readers. Waits until it can be pressed. */
  async press(name: string, within = "") {
    const quoted = JSON.stringify(name);
    const button = this.browser.$(`${within}//button[normalize-space(.)=${quoted} or @aria-label=${quoted}]`);
    await this.settleHiddenWindow();
    await button.waitForClickable({ timeoutMsg: `No button “${name}” to press` });
    await button.click();
  }

  /** Picks `option` in the select whose label contains `label`. */
  async choose(label: string, option: string) {
    await this.browser.$(`//button[@role="combobox"][@id=//label[contains(normalize-space(.), ${JSON.stringify(label)})]/@for]`).click();
    const item = this.browser.$(`//*[contains(@class, "ui-selc__option-label")][normalize-space(.)=${JSON.stringify(option)}]`);
    await item.waitForExist({ timeoutMsg: `No option “${option}” in ${label}` });
    // The list fades in, which a hidden window never finishes.
    await this.settleHiddenWindow();
    await item.waitForClickable({ timeoutMsg: `“${option}” in ${label} can't be clicked` });
    await item.click();
  }

  /** A field by its label. */
  field(label: string) {
    return this.browser.$(`//*[self::input or self::textarea][@aria-label=${JSON.stringify(label)} or @id=//label[contains(normalize-space(.), ${JSON.stringify(label)})]/@for]`);
  }

  /** Goes to a page from the sidebar and waits for its heading. */
  async open(page: string, heading = page) {
    const link = this.browser.$(`//nav[@aria-label="Primary navigation"]//a[normalize-space(.)=${JSON.stringify(page)}]`);
    await link.waitForClickable({ timeoutMsg: `No “${page}” in the sidebar` });
    await link.click();
    await this.browser.$(`//h1[normalize-space(.)=${JSON.stringify(heading)}]`).waitForDisplayed();
  }

  /** The text on screen, or in the first element matching `within`. */
  async text(within = "body"): Promise<string> {
    return this.browser.execute((selector) => (document.querySelector(selector) as HTMLElement | null)?.innerText ?? "", within);
  }

  async see(words: string, within = "body", seconds = 20) {
    await until(`“${words}” on screen`, async () => (await this.text(within)).includes(words), seconds);
  }

  /** Saves what the window shows as `results/<mac>-<name>.png`. */
  async picture(name: string) {
    await this.settleHiddenWindow();
    const image = await this.browser.saveScreenshot(join(RESULTS, `${this.mac.name}-${name}.png`));
    // A blank window compresses to almost nothing.
    if (image.length < 30_000) throw new Error(`The picture “${name}” looks blank (${image.length} bytes)`);
  }

  /** Ends the app the way macOS does at shutdown, and waits until it is gone. */
  async quit(): Promise<number | null> {
    if (this.running) {
      const gone = new Promise((resolve) => this.process.once("exit", resolve));
      this.process.kill("SIGTERM");
      const ended = await Promise.race([gone.then(() => true), sleep(15_000, false, { ref: false })]);
      if (!ended) {
        this.process.kill("SIGKILL");
        throw new Error("Memoprism did not quit within 15 seconds");
      }
    }
    return this.process.exitCode;
  }
}

/** Where the installed app keeps this account's data. Only installed.e2e.ts, on GitHub's Mac, looks inside. */
export const REAL_DATA = join(homedir(), "Library/Application Support/com.memoprism.desktop");
