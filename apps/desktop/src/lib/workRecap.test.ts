import { describe, expect, it } from "vitest";
import type { ActivityEvent, Goal, ProfileData, ProfileItem, ScreenSegment, UnresolvedItem, WorkState } from "../types";
import { mockThread } from "./mockData";
import {
  ALL_BRIEF_SECTIONS,
  awayGap,
  buildBrief,
  buildRecap,
  confirmedNotes,
  displayUrl,
  goalForThread,
  recapIsThin,
  shortPath,
  unresolvedForThread,
} from "./workRecap";

const BASE = Date.parse("2026-12-01T12:00:00.000Z");
const at = (minutesAfterBase: number) => new Date(BASE + minutesAfterBase * 60_000).toISOString();

function event(id: string, minutes: number, overrides: Partial<ActivityEvent> = {}): ActivityEvent {
  return { id, appName: "Google Chrome", startedAt: at(minutes), durationSeconds: 60, source: "collector", ...overrides };
}

const save = (id: string, minutes: number, path: string): ActivityEvent =>
  event(id, minutes, { appName: "Visual Studio Code", source: "editor", pageTitle: path, durationSeconds: 0 });

const recapOf = (events: ActivityEvent[], segments?: ScreenSegment[], title = "Memoprism") =>
  buildRecap(mockThread(title, events), segments);

function segment(id: number, startMinutes: number, endMinutes: number, overrides: Partial<ScreenSegment> = {}): ScreenSegment {
  return {
    id,
    startedAt: Math.floor((BASE + startMinutes * 60_000) / 1000),
    endedAt: Math.floor((BASE + endMinutes * 60_000) / 1000),
    apps: ["Google Chrome"],
    title: `Memoprism segment ${id}`,
    summary: `Summary ${id}`,
    artifacts: [],
    actions: [],
    ...overrides,
  };
}

describe("shortPath", () => {
  it("replaces the macOS home folder with ~ and keeps a short result whole", () => {
    expect(shortPath("/Users/nori/notes/todo.md")).toBe("~/notes/todo.md");
  });

  it("replaces a Linux home folder with ~", () => {
    expect(shortPath("/home/sam/src/main.rs")).toBe("~/src/main.rs");
  });

  it("replaces a Windows home folder written with either slash", () => {
    expect(shortPath("C:\\Users\\me\\proj\\a.ts")).toBe("~/proj/a.ts");
    expect(shortPath("C:/Users/me/proj/a.ts")).toBe("~/proj/a.ts");
  });

  it("never shows the user name from a long home path", () => {
    const short = shortPath("/Users/nori/Desktop/memoprism/apps/desktop/src/App.tsx");

    expect(short).toBe("…/apps/desktop/src/App.tsx");
    expect(short).not.toContain("nori");
  });

  it("keeps the leading slash on a short absolute path outside a home folder", () => {
    expect(shortPath("/etc/hosts")).toBe("/etc/hosts");
  });

  it("marks a long absolute path outside a home folder as shortened", () => {
    expect(shortPath("/var/log/app/2026/12/out.log")).toBe("…/app/2026/12/out.log");
  });

  it("leaves a relative path untouched", () => {
    expect(shortPath("apps/desktop/src/deeply/nested/App.tsx")).toBe("apps/desktop/src/deeply/nested/App.tsx");
  });
});

describe("displayUrl", () => {
  it("drops the query string, fragment and www prefix", () => {
    expect(displayUrl("https://www.example.com/docs/page?token=secret#section")).toBe("example.com/docs/page");
  });

  it("omits the slash for a site root", () => {
    expect(displayUrl("https://example.com/?q=1")).toBe("example.com");
  });

  it("returns text that is not a URL as it was given", () => {
    expect(displayUrl("not a url")).toBe("not a url");
  });
});

describe("buildRecap files", () => {
  it("lists a file once and counts each save", () => {
    const recap = recapOf([save("a", 3, "src/App.tsx"), save("b", 2, "src/App.tsx"), save("c", 1, "src/App.tsx")]);

    expect(recap.files).toHaveLength(1);
    expect(recap.files[0]).toMatchObject({ path: "src/App.tsx", name: "App.tsx", saves: 3, kind: "saved" });
  });

  it("treats paths that differ only by case as one file", () => {
    const recap = recapOf([save("a", 2, "src/App.tsx"), save("b", 1, "SRC/app.tsx")]);

    expect(recap.files).toHaveLength(1);
    expect(recap.files[0].saves).toBe(2);
  });

  it("marks a file known only from a workspace scan as changed with no saves", () => {
    const recap = recapOf([event("a", 1, { appName: "Code", modifiedFiles: ["src/lib.ts"] })]);

    expect(recap.files).toEqual([expect.objectContaining({ path: "src/lib.ts", kind: "changed", saves: 0 })]);
  });

  it("upgrades a changed file to saved when an editor save for it is seen later in the list", () => {
    // Newest first: the workspace scan comes before the older save.
    const recap = recapOf([
      event("scan", 5, { appName: "Code", modifiedFiles: ["src/lib.ts"] }),
      save("save", 1, "src/lib.ts"),
    ]);

    expect(recap.files).toHaveLength(1);
    expect(recap.files[0]).toMatchObject({ kind: "saved", saves: 1 });
  });

  it("keeps a saved file saved when an older workspace scan also lists it", () => {
    const recap = recapOf([
      save("save", 5, "src/lib.ts"),
      event("scan", 1, { appName: "Code", modifiedFiles: ["src/lib.ts"] }),
    ]);

    expect(recap.files).toHaveLength(1);
    expect(recap.files[0]).toMatchObject({ kind: "saved", saves: 1 });
  });

  it("shortens absolute paths for display but keeps the file name", () => {
    const recap = recapOf([save("a", 1, "/Users/nori/Desktop/memoprism/apps/desktop/src/App.tsx")]);

    expect(recap.files[0]).toMatchObject({ path: "…/apps/desktop/src/App.tsx", name: "App.tsx" });
  });

  it("keeps up to twenty files for Now to expand", () => {
    const recap = recapOf(Array.from({ length: 24 }, (_, index) => save(`s${index}`, index, `src/file${index}.ts`)));

    expect(recap.files).toHaveLength(20);
  });

  it("lists at most five pages, four emails and four searches in the brief", () => {
    const recap = recapOf([
      ...Array.from({ length: 9 }, (_, index) => event(`p${index}`, index, { url: `https://example.com/doc/${index}`, pageTitle: `Doc ${index}` })),
      ...Array.from({ length: 7 }, (_, index) => event(`m${index}`, 10 + index, { url: `https://mail.google.com/mail/u/0/#inbox/m${index}`, pageTitle: `Invoice question ${index} - me@example.com - Gmail` })),
      ...Array.from({ length: 7 }, (_, index) => event(`q${index}`, 20 + index, { searchQuery: `topic ${index}` })),
    ]);
    expect(recap.pages.length).toBeGreaterThan(5);
    expect(recap.emails.length).toBeGreaterThan(4);
    expect(recap.searches.length).toBeGreaterThan(4);

    // Email subjects are opt-in, so turn every section on.
    const lines = buildBrief({ recap, sections: ALL_BRIEF_SECTIONS }).split("\n");
    expect(lines.filter((line) => line.startsWith("- Read \"Doc"))).toHaveLength(5);
    expect(lines.filter((line) => line.startsWith("- Read the email"))).toHaveLength(4);
    expect(lines.filter((line) => line.startsWith("- Searched for"))).toHaveLength(4);
  });

  it("lists only the six most recent files in the brief", () => {
    const recap = recapOf(Array.from({ length: 9 }, (_, index) => save(`s${index}`, index, `src/file${index}.ts`)));

    const edited = buildBrief({ recap }).split("\n").filter((line) => line.startsWith("- Edited "));
    expect(edited).toHaveLength(6);
  });
});

describe("buildRecap pages and searches", () => {
  it("lists a page once even when the URLs differ only by query string", () => {
    const recap = recapOf([
      event("new", 5, { url: "https://docs.example.com/guide?session=2", pageTitle: "Guide" }),
      event("old", 1, { url: "https://docs.example.com/guide?session=1", pageTitle: "Guide (older)" }),
    ]);

    expect(recap.pages).toHaveLength(1);
    expect(recap.pages[0]).toMatchObject({ title: "Guide", url: "https://docs.example.com/guide?session=2", domain: "docs.example.com" });
  });

  it("skips a search engine results page when the visit has a search query, and lists the query instead", () => {
    const recap = recapOf([
      event("serp", 2, { url: "https://www.google.com/search?q=tauri+capabilities", pageTitle: "tauri capabilities - Google Search", searchQuery: "tauri capabilities" }),
      event("page", 1, { url: "https://v2.tauri.app/security/", pageTitle: "Security" }),
    ]);

    expect(recap.pages.map((page) => page.domain)).toEqual(["v2.tauri.app"]);
    expect(recap.searches).toEqual([expect.objectContaining({ query: "tauri capabilities" })]);
  });

  it("keeps a search engine page that has no search query", () => {
    const recap = recapOf([event("home", 1, { url: "https://www.google.com/", pageTitle: "Google" })]);

    expect(recap.pages.map((page) => page.domain)).toEqual(["google.com"]);
  });

  it("ignores URLs that are not web pages", () => {
    const recap = recapOf([
      event("file", 2, { url: "file:///Users/nori/notes.md", pageTitle: "notes" }),
      event("cred", 1, { url: "https://user:pass@example.com/", pageTitle: "creds" }),
    ]);

    expect(recap.pages).toEqual([]);
  });

  it("lists each search once regardless of case", () => {
    const recap = recapOf([
      event("a", 2, { searchQuery: "Rust lifetimes" }),
      event("b", 1, { searchQuery: "rust lifetimes" }),
    ]);

    expect(recap.searches).toEqual([{ query: "Rust lifetimes", lastAt: at(2) }]);
  });

  it("keeps up to fifteen pages and eight searches, and the brief lists five and four", () => {
    const recap = recapOf([
      ...Array.from({ length: 18 }, (_, index) => event(`p${index}`, index, { url: `https://example.com/${index}`, pageTitle: `Page ${index}` })),
      ...Array.from({ length: 10 }, (_, index) => event(`q${index}`, 20 + index, { searchQuery: `query ${index}` })),
    ]);

    expect(recap.pages).toHaveLength(15);
    expect(recap.searches).toHaveLength(8);
    const lines = buildBrief({ recap }).split("\n");
    expect(lines.filter((line) => line.startsWith("- Read \"Page"))).toHaveLength(5);
    expect(lines.filter((line) => line.startsWith("- Searched for"))).toHaveLength(4);
  });
});

describe("buildRecap apps", () => {
  it("lists distinct apps and leaves out Memoprism and Unknown", () => {
    const recap = recapOf([
      event("a", 3, { appName: "Cursor" }),
      event("b", 2, { appName: "Memoprism" }),
      event("c", 1, { appName: "unknown" }),
      event("d", 0, { appName: "Cursor" }),
    ]);

    expect(recap.apps).toEqual(["Cursor"]);
  });
});

describe("buildRecap screen summaries", () => {
  const events = [event("a", 0, { durationSeconds: 600 })]; // 12:00 to 12:10

  it("selects a summary that overlaps the thread's activity", () => {
    const recap = recapOf(events, [segment(1, 2, 4)]);

    expect(recap.screen.map((item) => item.id)).toEqual([1]);
  });

  it("includes a summary that ended up to two minutes before the activity began", () => {
    const recap = recapOf(events, [segment(1, -10, -1)]);

    expect(recap.screen.map((item) => item.id)).toEqual([1]);
  });

  it("leaves out a summary that ended more than two minutes before the activity began", () => {
    const recap = recapOf(events, [segment(1, -30, -3)]);

    expect(recap.screen).toEqual([]);
  });

  it("leaves out a summary that began more than two minutes after the activity ended", () => {
    const recap = recapOf(events, [segment(1, 13, 20)]);

    expect(recap.screen).toEqual([]);
  });

  it("keeps the two most recent overlapping summaries, newest first", () => {
    const recap = recapOf(events, [segment(1, 1, 2), segment(2, 5, 6), segment(3, 8, 9)]);

    expect(recap.screen.map((item) => item.id)).toEqual([3, 2]);
  });

  it("has no summaries when none are supplied", () => {
    expect(recapOf(events).screen).toEqual([]);
  });
});

describe("recapIsThin", () => {
  it("is thin when only apps were seen", () => {
    expect(recapIsThin(recapOf([event("a", 1, { windowTitle: "Terminal" })]))).toBe(true);
  });

  it("is not thin when there is a page, a file, a search or a screen summary", () => {
    expect(recapIsThin(recapOf([event("a", 1, { url: "https://example.com/x" })]))).toBe(false);
    expect(recapIsThin(recapOf([save("a", 1, "src/a.ts")]))).toBe(false);
    expect(recapIsThin(recapOf([event("a", 1, { searchQuery: "something" })]))).toBe(false);
    expect(recapIsThin(recapOf([event("a", 0, { durationSeconds: 600 })], [segment(1, 1, 2)]))).toBe(false);
  });
});

describe("awayGap", () => {
  // Local-time dates: the gap counts calendar days, not elapsed hours.
  const now = new Date(2026, 11, 10, 12, 0);
  const local = (day: number, hour: number, minute = 0) => new Date(2026, 11, day, hour, minute).toISOString();

  it("is undefined without a last-active time", () => {
    expect(awayGap(undefined, now)).toBeUndefined();
  });

  it("is undefined for the same day, even many hours later", () => {
    expect(awayGap(local(10, 0, 5), now)).toBeUndefined();
    expect(awayGap(local(10, 8), new Date(2026, 11, 10, 23, 30))).toBeUndefined();
  });

  it("calls any time on the previous day yesterday, even a few hours ago", () => {
    expect(awayGap(local(9, 23, 30), new Date(2026, 11, 10, 0, 30))).toEqual({ days: 1, label: "yesterday" });
    expect(awayGap(local(9, 6), now)).toEqual({ days: 1, label: "yesterday" });
  });

  it("counts calendar days beyond yesterday", () => {
    expect(awayGap(local(8, 23), now)).toEqual({ days: 2, label: "2 days ago" });
    expect(awayGap(local(7, 12), now)).toEqual({ days: 3, label: "3 days ago" });
  });

  it("counts across a month boundary", () => {
    expect(awayGap(new Date(2026, 10, 28, 9).toISOString(), now)).toEqual({ days: 12, label: "12 days ago" });
  });
});

describe("buildBrief", () => {
  const generatedAt = new Date("2026-12-01T13:00:00.000Z");
  const goal = (status: Goal["status"]): Goal => ({
    id: "goal-1", title: "Ship the alpha", topic: "Memoprism", status, confidence: 0.8, evidence: [], activeDays: 3, observedSeconds: 100, lastActiveAt: 0,
  });
  const richRecap = () => recapOf([
    save("save-2", 5, "src/App.tsx"),
    save("save-1", 4, "src/App.tsx"),
    event("scan", 3, { appName: "Code", modifiedFiles: ["src/lib.ts"] }),
    event("page", 2, { url: "https://docs.example.com/guide?session=abc", pageTitle: "Guide" }),
    event("search", 1, { searchQuery: "rust lifetimes" }),
  ], [segment(1, 0, 2, { title: "Editing", summary: "Working in App.tsx" })]);
  const unresolved: UnresolvedItem[] = [{ kind: "needs_attention", title: "Failing build", detail: "cargo check", at: 0 }];

  it("leaves a goal Memoprism only inferred out, and promises no guesses", () => {
    const brief = buildBrief({ recap: richRecap(), goal: goal("inferred"), generatedAt });

    expect(brief).not.toContain("Ship the alpha");
    expect(brief).not.toContain("## Objective");
    expect(brief).not.toMatch(/inferred|guess/i);
    expect(brief).toContain("Unmarked lines were observed; lines starting [confirmed] came from me.");
  });

  it("labels a goal the user confirmed as confirmed", () => {
    const brief = buildBrief({ recap: richRecap(), goal: goal("confirmed"), generatedAt });

    expect(brief).toContain("- [confirmed] Ship the alpha");
    expect(brief).toContain("## Objective");
  });

  it("describes files with their save count and changes as uncommitted", () => {
    const brief = buildBrief({ recap: richRecap(), generatedAt });

    expect(brief).toMatch(/Edited src\/App\.tsx \(saved 2×\), last /);
    expect(brief).toContain("Uncommitted change in src/lib.ts");
  });

  it("gives pages without their query string, and lists searches", () => {
    const brief = buildBrief({ recap: richRecap(), generatedAt });

    expect(brief).toContain('Read "Guide" (docs.example.com/guide)');
    expect(brief).not.toContain("session=abc");
    expect(brief).toContain('Searched for "rust lifetimes"');
  });

  it("includes on-screen summaries and pending work, each labelled by origin", () => {
    const brief = buildBrief({ recap: richRecap(), unresolved, generatedAt });

    expect(brief).toContain("## What was on screen (summarized on-device, may be imprecise)");
    expect(brief).toContain("- Editing: Working in App.tsx");
    expect(brief).toContain("## Pending work");
    // Observed lines are unmarked, like the brief built from project memory.
    expect(brief).toContain("\n- Failing build: cargo check");
  });

  it("leaves a section out when it is switched off", () => {
    const brief = buildBrief({
      recap: richRecap(),
      goal: goal("confirmed"),
      unresolved,
      sections: { ...ALL_BRIEF_SECTIONS, files: false, objective: false, open: false, screen: false },
      generatedAt,
    });

    expect(brief).not.toContain("App.tsx");
    expect(brief).not.toContain("Ship the alpha");
    expect(brief).not.toContain("Pending work");
    expect(brief).not.toContain("What was on screen");
    expect(brief).toContain("Read \"Guide\"");
  });

  it("falls back to a single line when there is little detailed activity", () => {
    const brief = buildBrief({ recap: recapOf([event("a", 1, { windowTitle: "Terminal" })]), generatedAt });

    expect(brief).toContain("Memoprism has little detailed activity for this project yet");
    expect(brief).not.toContain("Recent work");
  });

  it("uses the fallback line when every work section is switched off", () => {
    const off = { ...ALL_BRIEF_SECTIONS, files: false, pages: false, searches: false, screen: false };
    const brief = buildBrief({ recap: richRecap(), sections: off, generatedAt });

    expect(brief).toContain("Memoprism has little detailed activity for this project yet");
  });

  it("starts with the thread title and ends by asking the assistant not to assume goals or plans", () => {
    const lines = buildBrief({ recap: richRecap(), generatedAt }).split("\n");

    expect(lines[0]).toBe("# Context: Memoprism");
    expect(lines[lines.length - 1]).toBe("Ask me before assuming goals, decisions or plans that aren't listed here.");
  });

  it("never includes signal counts or the word token", () => {
    const thread = mockThread("Memoprism", [
      save("a", 3, "src/App.tsx"),
      event("b", 2, { url: "https://example.com/p", pageTitle: "Docs" }),
    ], { signalCount: 7351 });
    const brief = buildBrief({ recap: buildRecap(thread), goal: goal("inferred"), unresolved, generatedAt });

    expect(brief).not.toContain("7351");
    expect(brief).not.toMatch(/signal/i);
    expect(brief).not.toMatch(/token/i);
  });

  it("adds what the user told Memoprism, labelled confirmed", () => {
    const profile = profileWith([{ id: "truth", title: "Your corrections", items: [item("Prefers small PRs", "user", "Keep Memoprism diffs reviewable")] }]);
    const brief = buildBrief({ recap: richRecap(), profile, generatedAt });

    expect(brief).toContain("## What I've told Memoprism");
    expect(brief).toContain("- [confirmed] Prefers small PRs: Keep Memoprism diffs reviewable");
  });
});

describe("confirmedNotes", () => {
  it("is empty without a profile", () => {
    expect(confirmedNotes(undefined, "Memoprism")).toEqual([]);
  });

  it("includes only items the user wrote that mention the thread", () => {
    const profile = profileWith([
      {
        id: "skills",
        title: "Skills",
        items: [
          item("Memoprism uses TypeScript", "inferred"),
          item("Memoprism spec", "observed"),
          item("Writes Rust daily", "user"),
          item("Ships Memoprism weekly", "user"),
        ],
      },
    ]);

    expect(confirmedNotes(profile, "Memoprism")).toEqual(["Ships Memoprism weekly"]);
  });

  it("leaves out notes the user wrote about other work", () => {
    const profile = profileWith([{ id: "truth", title: "Truth", items: [item("Salary is private", "user"), item("Gym on Fridays", "user", "Not work")] }]);

    expect(confirmedNotes(profile, "Memoprism")).toEqual([]);
  });

  it("matches a user note by its description as well as its label", () => {
    const profile = profileWith([{ id: "truth", title: "Truth", items: [item("Raw history", "user", "Stays on this Mac for Memoprism")] }]);

    expect(confirmedNotes(profile, "memoprism")).toEqual(["Raw history: Stays on this Mac for Memoprism"]);
  });

  it("matches a user note that mentions one of the project's aliases", () => {
    const profile = profileWith([
      { id: "projects", title: "Projects", items: [{ ...item("Native capture", "user", "Collector rewrite"), aliases: ["Chrome companion"] }] },
      { id: "truth", title: "Truth", items: [item("Chrome companion needs a signed build", "user")] },
    ]);

    expect(confirmedNotes(profile, "Native capture")).toEqual(["Collector rewrite", "Chrome companion needs a signed build"]);
  });

  it("joins a user item's label and description", () => {
    const profile = profileWith([{ id: "truth", title: "Truth", items: [item("Memoprism is local-first", "user", "Raw history stays on this Mac.")] }]);

    expect(confirmedNotes(profile, "Memoprism")).toEqual(["Memoprism is local-first: Raw history stays on this Mac."]);
  });

  it("includes the description of the project that matches the thread title", () => {
    const profile = profileWith([{
      id: "projects",
      title: "Projects",
      items: [item("Memoprism", "inferred", "Tauri desktop alpha"), item("Other", "inferred", "Unrelated project")],
    }]);

    expect(confirmedNotes(profile, "memoprism")).toEqual(["Tauri desktop alpha"]);
  });

  it("matches a project by one of its aliases", () => {
    const profile = profileWith([{
      id: "projects",
      title: "Projects",
      items: [{ ...item("Native capture", "user", "Collector rewrite"), aliases: ["Chrome companion"] }],
    }]);

    expect(confirmedNotes(profile, "Chrome companion")).toEqual(["Collector rewrite"]);
  });

  it("skips the machine-written description of a renamed project", () => {
    const profile = profileWith([{
      id: "projects",
      title: "Projects",
      items: [item("Native capture", "user", "Renamed from Chrome companion")],
    }]);

    expect(confirmedNotes(profile, "Native capture")).toEqual([]);
  });

  it("does not turn user-added projects other than the thread's into notes", () => {
    const profile = profileWith([{
      id: "projects",
      title: "Projects",
      items: [item("Beta launch", "user", "Ship in January")],
    }]);

    expect(confirmedNotes(profile, "Memoprism")).toEqual([]);
  });

  it("drops duplicates and keeps at most eight notes", () => {
    const items = [
      item("Memoprism same", "user"),
      item("Memoprism same", "user"),
      ...Array.from({ length: 12 }, (_, index) => item(`Memoprism note ${index}`, "user")),
    ];

    const notes = confirmedNotes(profileWith([{ id: "truth", title: "Truth", items }]), "Memoprism");

    expect(notes).toHaveLength(8);
    expect(notes.filter((note) => note === "Memoprism same")).toHaveLength(1);
  });
});

function item(label: string, provenance: ProfileItem["provenance"], description?: string): ProfileItem {
  return { id: label.toLowerCase().replace(/\W+/g, "-"), label, provenance, description };
}

function profileWith(sections: ProfileData["sections"]): ProfileData {
  return { summary: "", sections };
}

describe("buildRecap policy", () => {
  const thread = (events: ActivityEvent[]) => mockThread("Memoprism", events);

  it("drops every event from an excluded app", () => {
    const recap = buildRecap(thread([
      event("a", 2, { appName: "1Password", url: "https://vault.example.com/item", pageTitle: "Vault", searchQuery: "secret" }),
      event("b", 1, { appName: "Cursor", url: "https://docs.example.com/", pageTitle: "Docs" }),
    ]), [], { excludedApps: ["1password"] });

    expect(recap.apps).toEqual(["Cursor"]);
    expect(recap.pages.map((page) => page.title)).toEqual(["Docs"]);
    expect(recap.searches).toEqual([]);
  });

  it("drops pages on an excluded domain and its subdomains", () => {
    const recap = buildRecap(thread([
      event("a", 3, { url: "https://bank.example/accounts", pageTitle: "Accounts" }),
      event("b", 2, { url: "https://secure.bank.example/pay", pageTitle: "Pay" }),
      event("c", 1, { url: "https://notbank.example/", pageTitle: "Other" }),
    ]), [], { excludedDomains: ["bank.example"] });

    expect(recap.pages.map((page) => page.title)).toEqual(["Other"]);
  });

  it("drops files whose path mentions an excluded app or domain", () => {
    const recap = buildRecap(thread([
      save("a", 3, "notes/1password-recovery.md"),
      save("b", 2, "exports/bank.example-statement.csv"),
      event("c", 1, { appName: "Code", modifiedFiles: ["secrets/1Password/keys.txt", "src/ok.ts"] }),
      save("d", 0, "src/App.tsx"),
    ]), [], { excludedApps: ["1Password"], excludedDomains: ["bank.example"] });

    expect(recap.files.map((file) => file.name).sort()).toEqual(["App.tsx", "ok.ts"]);
  });

  it("ignores workspace changes when they are not to be included, but keeps editor saves", () => {
    const events = [
      event("scan", 2, { appName: "Code", modifiedFiles: ["src/lib.ts"] }),
      save("save", 1, "src/App.tsx"),
    ];

    expect(buildRecap(thread(events), [], { includeWorkspaceChanges: false }).files.map((file) => file.name)).toEqual(["App.tsx"]);
    expect(buildRecap(thread(events), [], { includeWorkspaceChanges: true }).files.map((file) => file.name).sort()).toEqual(["App.tsx", "lib.ts"]);
  });

  it("includes workspace changes by default", () => {
    const recap = buildRecap(thread([event("scan", 1, { appName: "Code", modifiedFiles: ["src/lib.ts"] })]));

    expect(recap.files).toHaveLength(1);
  });

  it("ignores very short exclusion entries rather than matching everything", () => {
    const recap = buildRecap(thread([save("a", 1, "src/App.tsx")]), [], { excludedApps: ["a"], excludedDomains: [""] });

    expect(recap.files).toHaveLength(1);
  });
});

describe("buildRecap screen summaries and apps", () => {
  const events = [event("a", 0, { appName: "Cursor", durationSeconds: 600 })];

  it("leaves out a summary from other apps even when the times overlap", () => {
    const recap = recapOf(events, [segment(1, 2, 4, { apps: ["Slack"] })]);

    expect(recap.screen).toEqual([]);
  });

  it("matches the app name regardless of case", () => {
    const recap = recapOf(events, [segment(1, 2, 4, { apps: ["cursor"] })]);

    expect(recap.screen.map((item) => item.id)).toEqual([1]);
  });

  it("keeps a summary that lists no apps when the times overlap", () => {
    const recap = recapOf(events, [segment(1, 2, 4, { apps: [] })]);

    expect(recap.screen.map((item) => item.id)).toEqual([1]);
  });
});

describe("goalForThread and unresolvedForThread", () => {
  const thread = mockThread("Memoprism implementation", [event("a", 1)], { id: "memoprism-implementation" });
  const goal = (id: string, title: string, topic: string): Goal => ({
    id, title, topic, status: "confirmed", confidence: 0.8, evidence: [], activeDays: 1, observedSeconds: 1, lastActiveAt: 0,
  });
  const item = (title: string, detail = ""): UnresolvedItem => ({ kind: "needs_attention", title, detail, at: 0 });
  const stateOf = (overrides: Partial<WorkState>): WorkState => ({
    generatedAt: 0, goals: [], recentSteps: [], openResources: [], unresolved: [], ...overrides,
  } as WorkState);

  it("is undefined without a state", () => {
    expect(goalForThread(undefined, thread)).toBeUndefined();
    expect(unresolvedForThread(undefined, thread)).toEqual([]);
  });

  it("gives the current goal when the thread is the active one, by title in any case", () => {
    const current = goal("g1", "Ship it", "Elsewhere");

    expect(goalForThread(stateOf({ activeThread: "MEMOPRISM IMPLEMENTATION", goal: current }), thread)).toBe(current);
  });

  it("gives the current goal when the active thread is named by id", () => {
    const current = goal("g1", "Ship it", "Elsewhere");

    expect(goalForThread(stateOf({ activeThread: "memoprism-implementation", goal: current }), thread)).toBe(current);
  });

  it("gives no goal for a thread that is not active and not mentioned", () => {
    const current = goal("g1", "Ship the desktop alpha", "Memoprism desktop");

    expect(goalForThread(stateOf({ activeThread: "Memoprism desktop", goal: current }), thread)).toBeUndefined();
  });

  it("matches a goal whose topic or title includes the thread title", () => {
    const byTopic = goal("g1", "Finish", "Memoprism implementation");
    const byTitle = goal("g2", "Finish Memoprism implementation work", "Other");

    expect(goalForThread(stateOf({ activeThread: "Other", goals: [byTopic] }), thread)).toBe(byTopic);
    expect(goalForThread(stateOf({ activeThread: "Other", goals: [byTitle] }), thread)).toBe(byTitle);
  });

  it("matches a goal topic that the thread title includes, when it is at least four characters", () => {
    const short = goal("g1", "Ship", "Memoprism");
    const tiny = goal("g2", "Ship", "ab");

    expect(goalForThread(stateOf({ goals: [short] }), thread)).toBe(short);
    expect(goalForThread(stateOf({ goals: [tiny] }), thread)).toBeUndefined();
  });

  it("never gives a goal that was only inferred, listed or current", () => {
    const guess: Goal = { ...goal("g1", "Finish", "Memoprism implementation"), status: "inferred" };

    expect(goalForThread(stateOf({ activeThread: "Memoprism implementation", goals: [guess], goal: guess }), thread)).toBeUndefined();
  });

  it("doesn't call a routine that wasn't seen to its end pending", () => {
    const routine: UnresolvedItem = { ...item("Unfinished: Build and test"), kind: "workflow_in_progress" };

    expect(unresolvedForThread(stateOf({ activeThread: "Memoprism implementation", unresolved: [routine, item("Another")] }), thread)).toEqual([item("Another")]);
  });

  it("checks the goal list before the current goal", () => {
    const listed = goal("g1", "Listed", "Memoprism implementation");
    const current = goal("g2", "Current", "Elsewhere");

    expect(goalForThread(stateOf({ activeThread: "Memoprism implementation", goals: [listed], goal: current }), thread)).toBe(listed);
  });

  it("gives all unresolved items when the thread is active", () => {
    const items = [item("Unrelated"), item("Another")];

    expect(unresolvedForThread(stateOf({ activeThread: "Memoprism implementation", unresolved: items }), thread)).toEqual(items);
  });

  it("gives only unresolved items that mention the thread when it is not active", () => {
    const mine = item("Unfinished: build · Memoprism implementation");
    const byDetail = item("Unfinished", "Step 2 of Memoprism implementation");
    const other = item("Unfinished: build · Payroll");

    expect(unresolvedForThread(stateOf({ activeThread: "Payroll", unresolved: [mine, other, byDetail] }), thread)).toEqual([mine, byDetail]);
  });
});

describe("recap quality on real-world browser titles", () => {
  const mail = (id: string, minutes: number, subject: string, path = "/mail/u/0/#inbox/abc") =>
    event(id, minutes, {
      appName: "Google Chrome",
      source: "chrome",
      url: `https://mail.google.com${path}`,
      pageTitle: `${subject} - student@uni.example.edu - Example University Mail`,
    });
  const page = (id: string, minutes: number, url: string, title: string) =>
    event(id, minutes, { appName: "Google Chrome", source: "chrome", url, pageTitle: title });

  it("separates email from pages, strips the account chrome, and drops inbox and calendar views", () => {
    const events = [
      mail("m1", 50, "URGENT pick up the delivery now", "/mail/u/0/#inbox/m1"),
      mail("m2", 49, "Inbox (6,817)", "/mail/u/0/#inbox"),
      page("c1", 40, "https://calendar.google.com/calendar/u/0/r", "Example University - Calendar - December 2026"),
      page("h1", 30, "https://app.hellosign.com/sign/1", "Residential Agreement Form | Example University"),
      page("h2", 29, "https://app.hellosign.com/sign/2", "Residential Agreement Form | Example University"),
    ];
    const recap = recapOf(events, [], "Example University forums");

    expect(recap.emails.map((email) => email.title)).toEqual(["URGENT pick up the delivery now"]);
    expect(recap.pages.map((item) => item.title)).toEqual(["Residential Agreement Form | Example University"]);
    expect(JSON.stringify({ ...recap, thread: undefined })).not.toContain("student@uni.example.edu");
  });

  it("attaches a screen summary only when it names the thread, not merely because the browser was open", () => {
    const events = [page("p1", 10, "https://forum.example.edu/t/1", "Week 3 discussion - Example forums")];
    const unrelated = segment(1, 5, 15, { apps: ["Google Chrome"], title: "Confirmed meeting with a partner", summary: "Reviewed a consultation handover document and LinkedIn messages." });
    const related = segment(2, 5, 15, { apps: ["Google Chrome"], title: "Replied on the forums", summary: "Posted in the Week 3 discussion thread." });

    expect(recapOf(events, [unrelated, related], "Example forums").screen.map((item) => item.id)).toEqual([2]);
  });

  it("keeps email subjects out of a new brief until the user opts in", () => {
    const recap = recapOf([mail("m1", 50, "Housing deposit question")], [], "Housing");
    expect(buildBrief({ recap })).not.toContain("Housing deposit question");
    expect(buildBrief({ recap, sections: { ...ALL_BRIEF_SECTIONS } })).toContain('Read the email "Housing deposit question"');
  });
});
