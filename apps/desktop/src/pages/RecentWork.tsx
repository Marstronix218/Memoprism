import { differenceInCalendarDays } from "date-fns";
import { AppWindow, ArrowUpRight, CalendarDays, ChevronRight, Eye, EyeOff, FileCode2, GitCommitHorizontal, Globe, History, Layers } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { useAutoRefresh } from "../hooks/useAutoRefresh";
import { onResourceCacheClear, useResource } from "../hooks/useResource";
import { api, isDesktopRuntime } from "../lib/api";
import { reopenableWebUrl } from "../lib/activityDetails";
import { domainFromUrl, formatRelativeTime } from "../lib/format";
import { PRIVACY_COMMANDS } from "../lib/privacyEvents";
import { activityHref } from "../lib/routes";
import type { NowActivity, RecentWorkItem } from "../types";

const HIDDEN_KEY = "memoprism.hide-recent-work";

/** Keep only the display preference in storage. A hidden list never requests titles. */
export function useNowActivity() {
  const [hidden, setHidden] = useState(() => localStorage.getItem(HIDDEN_KEY) === "true");
  const { data, error, loading, reload, setData } = useResource(() => api.nowActivity(!hidden), [hidden]);
  useAutoRefresh(reload, 30_000);
  useEffect(() => onResourceCacheClear((command) => {
    if (command && PRIVACY_COMMANDS.has(command)) {
      setData(undefined);
      void reload();
    }
  }), [reload, setData]);

  const toggle = () => {
    localStorage.setItem(HIDDEN_KEY, String(!hidden));
    if (data) setData({ ...data, recent: [] });
    setHidden(!hidden);
  };
  return { data, hidden, toggle, error, loading, reload };
}

/** Offer only periods represented by a recent observation, using local calendar days. */
export function recallExamples(activity?: NowActivity) {
  if (!activity?.lastRecordedAt) return [];
  const now = new Date();
  const latest = activity.lastRecordedAt * 1000;
  if (now.getTime() - latest > 7 * 86_400_000) return [];
  const dates = [latest, ...activity.recent.map((item) => Date.parse(item.startedAt))];
  const days = dates.map((date) => differenceInCalendarDays(now, date));
  const examples = [];
  if (days.includes(0)) examples.push({ icon: CalendarDays, label: "Today’s work", question: "What have I worked on today?" });
  if (days.includes(1)) examples.push({ icon: History, label: "Yesterday’s work", question: "What was I working on yesterday?" });
  if (days.some((day) => day > 1)) examples.push({ icon: Layers, label: "Last 7 days", question: "What did I work on in the last 7 days?" });
  if (activity.recent.some((item) => item.source === "app_focus" && now.getTime() - Date.parse(item.startedAt) < 86_400_000)) {
    examples.push({ icon: AppWindow, label: "Previous app", question: "Which app was I in before this?" });
  }
  return examples;
}

export function RecentWork({ activity }: { activity: ReturnType<typeof useNowActivity> }) {
  const { data, hidden, toggle, error, loading, reload } = activity;
  const [revealing, setRevealing] = useState(false);
  if (!hidden && !error && !data?.recent.length && !revealing) return null;
  return (
    <section className="home-block home-recent" aria-labelledby="home-recent-title">
      <div className="home-block-head">
        <h2 id="home-recent-title">Recent work</h2>
        <button type="button" className="recent-toggle" aria-expanded={!hidden} onClick={() => { setRevealing(hidden); toggle(); }}
          aria-label={hidden ? "Show recent work" : "Hide recent work"}>
          {hidden ? <><Eye size={14} aria-hidden="true" /> Show</> : <><EyeOff size={14} aria-hidden="true" /> Hide</>}
        </button>
        <a className="now-link" href="#/activity">All activity <ChevronRight size={14} aria-hidden="true" /></a>
      </div>
      {!hidden && (error
        ? <p className="now-error" role="alert">Couldn’t load recent work. <button type="button" className="now-link" onClick={() => void reload()}>Try again</button></p>
        : !data?.recent.length
        ? <p className="now-quiet" role="status">{loading ? "Loading recent work…" : "No recent work to show."}</p>
        : <ul className="recent-list">
            {data.recent.map((item) => <RecentRow key={item.startedAt + item.title} item={item} />)}
          </ul>
      )}
    </section>
  );
}

function RecentRow({ item }: { item: RecentWorkItem }) {
  const [failed, setFailed] = useState(false);
  const detailId = useId();
  const url = reopenableWebUrl(item.url);
  const site = domainFromUrl(url) ?? item.domain;
  const canOpenApp = isDesktopRuntime() && item.source === "app_focus" && !site && !item.url;
  const Icon = site ? Globe : item.source === "editor_history" ? FileCode2 : item.source === "git_commit" ? GitCommitHorizontal : AppWindow;
  const open = async () => {
    setFailed(false);
    try {
      if (url) await api.openResource(url);
      else if (canOpenApp) await api.openApplication(item.appName);
    } catch {
      setFailed(true);
    }
  };
  return (
    <li>
      <a className="recent-moment" href={activityHref(item.startedAt)} aria-label={`See ${item.title} in Activity`} aria-describedby={detailId} title={`See ${item.title} in Activity`}>
        <span className={`hit-icon${site ? " is-mint" : ""}`}><Icon size={17} aria-hidden="true" /></span>
        <span className="recent-summary">
          <strong>{item.title}</strong>
          <small id={detailId}>{site ?? item.appName} · {formatRelativeTime(item.startedAt)}</small>
        </span>
        {!url && !canOpenApp && <span className="hit-open">View in Activity<ChevronRight size={15} aria-hidden="true" /></span>}
      </a>
      {(url || canOpenApp) &&
          <button type="button" className="hit-open" aria-label={failed ? `Retry opening ${url ? item.title : item.appName}` : url ? `Open ${item.title} in your browser` : `Open ${item.appName}`}
            title={url ?? `Open ${item.appName}`} onClick={() => void open()}>
            {failed ? <span className="now-open-error" role="alert">Couldn’t open. Retry</span> : <>{url ? "Open" : "Open app"}<ArrowUpRight size={15} aria-hidden="true" /></>}
          </button>}
    </li>
  );
}
