import { useEffect, useState } from "react";
import type { ActivityEvent, ThreadContext, ThreadContextEvent, WorkThread } from "../types";

/** The saved file behind an editor-history event, as the editor reported it. */
export function editorFilePath(event: ActivityEvent): string | undefined {
  if (event.source !== "editor") return undefined;
  const pageTitle = event.pageTitle?.trim();
  if (pageTitle) return pageTitle;
  const windowTitle = event.windowTitle?.trim();
  if (!windowTitle) return undefined;
  const separator = windowTitle.indexOf(" — ");
  return separator >= 0 ? windowTitle.slice(separator + 3).trim() || undefined : undefined;
}

export interface CommitDetails {
  subject: string;
  branch?: string;
  files: string[];
}

/**
 * A Git commit event's subject, branch and changed files. The backend stores
 * the subject as the page title and "{workspace} — {subject} · {branch} · {files}"
 * as the window title.
 */
export function commitDetails(event: ActivityEvent): CommitDetails | undefined {
  if (event.source !== "commit") return undefined;
  const subject = event.pageTitle?.trim() || "";
  const title = event.windowTitle ?? "";
  const separator = title.indexOf(" — ");
  const rest = separator >= 0 ? title.slice(separator + 3) : "";
  const tail = subject && rest.startsWith(`${subject} · `) ? rest.slice(subject.length + 3) : "";
  const [branch, ...files] = tail ? tail.split(" · ") : [];
  return {
    subject: subject || rest || "Commit",
    branch: branch || undefined,
    files: files.join(" · ").split(", ").map((file) => file.trim()).filter(Boolean),
  };
}

/** An http(s) URL that is safe to hand to the system browser, else undefined. */
export function reopenableWebUrl(value?: string): string | undefined {
  if (!value) return undefined;
  const candidate = value.trim();
  try {
    const parsed = new URL(candidate);
    if (
      (parsed.protocol !== "http:" && parsed.protocol !== "https:")
      || !parsed.hostname
      || parsed.username
      || parsed.password
    ) {
      return undefined;
    }
    return candidate;
  } catch {
    return undefined;
  }
}

/** host/path without query, fragment or credentials; editor paths for file saves. */
export function contextResource(event: ActivityEvent): string | undefined {
  if (event.url) {
    try {
      const url = new URL(event.url);
      if ((url.protocol === "http:" || url.protocol === "https:") && url.hostname && !url.username && !url.password) {
        const path = url.pathname === "/" ? "" : url.pathname;
        return `${url.hostname.replace(/^www\./, "")}${path}`.slice(0, 240);
      }
    } catch {
      // Fall through to metadata-only resources.
    }
  }
  return event.source === "editor" ? editorFilePath(event)?.slice(0, 240) : undefined;
}

/** The sanitized thread evidence the on-device model reads when a question is scoped to a thread. */
export function makeThreadContext(thread: WorkThread): ThreadContext {
  const events: ThreadContextEvent[] = thread.events.slice(0, 100).map((event) => ({
    observedAt: event.startedAt,
    appName: event.appName.slice(0, 100),
    source: event.source,
    title: (event.pageTitle || event.windowTitle)?.trim().slice(0, 300) || undefined,
    resource: contextResource(event),
    searchQuery: event.searchQuery?.trim().slice(0, 300) || undefined,
    observedActiveSeconds: event.source === "history" || event.source === "editor" || event.source === "commit"
      ? undefined
      : Math.max(0, event.durationSeconds),
  }));
  const modifiedFiles = [...new Map(
    thread.events.flatMap((event) => {
      const savedFile = event.source === "editor" ? editorFilePath(event) : undefined;
      return [...(savedFile ? [savedFile] : []), ...(commitDetails(event)?.files ?? []), ...(event.modifiedFiles ?? [])];
    }).map((path) => [path.toLocaleLowerCase(), path]),
  ).values()].slice(0, 16);
  return {
    version: 1,
    subject: thread.title,
    signalCount: thread.signalCount,
    apps: [...new Set(thread.events.map((event) => event.appName))].slice(0, 12),
    modifiedFiles,
    observedFrom: thread.firstActiveAt ?? thread.events[thread.events.length - 1]?.startedAt,
    observedThrough: thread.lastActiveAt,
    events,
  };
}

/** The current time, refreshed every `intervalMs` so relative times stay current. */
export function useNow(intervalMs: number): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(new Date()), intervalMs);
    return () => window.clearInterval(timer);
  }, [intervalMs]);
  return now;
}
