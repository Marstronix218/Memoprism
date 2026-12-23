import {
  Activity,
  Archive,
  ArrowUpRight,
  BarChart3,
  Brain,
  Check,
  ChevronRight,
  CircleUserRound,
  Clock3,
  Command,
  Eye,
  FileCode2,
  FlaskConical,
  Inbox,
  Layers3,
  LayoutDashboard,
  LockKeyhole,
  Pause,
  Pencil,
  Plus,
  RefreshCw,
  ScanText,
  Search,
  Settings,
  Share2,
  ShieldCheck,
  Sparkles,
  Trash2,
  Workflow as WorkflowIcon,
  X,
} from "lucide-react";
import { FormEvent, useEffect, useMemo, useState } from "react";
import "./App.css";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { Checkbox } from "@/components/ui/checkbox";
import { BrowserProfileGroups, type BrowserGroup } from "@/components/BrowserProfileGroups";
import { IconButton } from "@/components/ui/icon-button";
import { Kbd } from "@/components/ui/kbd";
import { TextArea } from "@/components/ui/text-area";
import { TextField } from "@/components/ui/text-field";
import { ScreenContextView } from "./components/ScreenContext";
import { CapturePauseControls, SidebarCaptureCard, useCaptureSummary } from "./components/CaptureControls";
import { CommandPalette, PaletteCommand } from "./components/CommandPalette";
import { DiagnosticsSettings, FeedbackButton } from "./components/DiagnosticsSettings";
import { ExclusionsSettings } from "./components/ExclusionsSettings";
import {
  EmptyState,
  errorMessage,
  Modal,
  PageHeader,
  PanelHeader,
  RangePicker,
  ResourceState,
  Segmented,
  SettingsHeading,
  Toggle,
} from "./components/ui";
import { clearResourceCache, useResource } from "./hooks/useResource";
import { useAutoRefresh } from "./hooks/useAutoRefresh";
import { ModelSetupStep, ModelStatusPanel } from "./components/LocalModel";
import { DayPicker } from "./components/DayPicker";
import { api, isDesktopRuntime } from "./lib/api";
import { percent } from "./lib/agentFormat";
import { domainFromUrl, formatDuration, formatPercentage, formatTime } from "./lib/format";
import {
  collapseRepeatedEvents,
  mergeScreenSegments,
  rangeStartSeconds,
  dayKey,
  segmentMatches,
  takeActivityRows,
  type TimelineEntry,
  type TimelineItem,
} from "./lib/timeline";
import { AgentsPage, ConnectWizard, SetupSnippet, McpApprovals } from "./pages/AgentsPage";
import { DiscoveryPage } from "./pages/DiscoveryPage";
import { KnowledgePage } from "./pages/KnowledgePage";
import { NowPage, requestAskFocus } from "./pages/NowPage";
import { ActivityLogo } from "./components/ActivityLogo";
import { formatPredictionTime } from "./components/PredictionSection";
import { ProjectMemorySection, ThreadRecapLine } from "./components/ProjectMemory";
import { commitDetails, editorFilePath, makeThreadContext } from "./lib/activityDetails";
import { WorkflowsPage } from "./pages/WorkflowsPage";
import { AppStatusProvider, useAppStatus } from "./state/AppStatus";
import type {
  ActivityEvent,
  BrowserProfile,
  DashboardData,
  McpClientSetup,
  ProfileData,
  ProfileItem,
  ProfileSection,
  RangeKey,
  ActivityRange,
  ScreenSegment,
  Recommendation,
  SettingsData,
  TopicInsight,
  UsageSlice,
  WorkThread,
} from "./types";

// Order is the on-screen order: ⌘1–9 follow it. Groups run from the daily entry
// point, to what Memoprism knows (most refined → raw), to tools, Labs and settings.
const navigation = [
  { to: "/dashboard", label: "Now", icon: LayoutDashboard, group: "Home" },
  { to: "/agents", label: "Agents", icon: Share2, group: "Home" },
  { to: "/profile", label: "Memory", icon: Brain, group: "What Memoprism knows" },
  { to: "/workflows", label: "Workflows", icon: WorkflowIcon, group: "What Memoprism knows" },
  { to: "/threads", label: "Threads", icon: Layers3, group: "What Memoprism knows" },
  { to: "/activity", label: "Activity", icon: Activity, group: "What Memoprism knows" },
  { to: "/discovery", label: "Workflow Discovery", icon: FlaskConical, group: "Labs", labs: true },
  { to: "/settings", label: "Settings", icon: Settings, group: "System" },
];
const UNLABELED_GROUPS = new Set(["Home", "System"]);
const LABS_ROUTES = new Set(["/discovery", "/knowledge"]);

function visibleNavigation(labs: boolean) {
  return navigation.filter((item) => labs || !item.labs);
}

const ACTIVITY_PAGE_SIZE = 100;
const TIMELINE_REFRESH_MS = 30_000;

function App() {
  const [setupComplete, setSetupComplete] = useState(
    () => localStorage.getItem("memoprism.setup-complete") === "true",
  );
  const route = useHashRoute();

  if (!setupComplete) {
    return (
      <AppStatusProvider><SetupWizard
        onComplete={() => {
          localStorage.setItem("memoprism.setup-complete", "true");
          setSetupComplete(true);
        }}
      /></AppStatusProvider>
    );
  }

  return (
    <AppStatusProvider>
      <AppShell route={route} />
    </AppStatusProvider>
  );
}

function AppShell({ route }: { route: string }) {
  const [paletteOpen, setPaletteOpen] = useState(false);
  const commands = useCommands();
  const { settings } = useAppStatus();
  const labs = settings.data?.labsEnabled ?? false;

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
      if (event.key.toLowerCase() === "k") {
        event.preventDefault();
        setPaletteOpen((open) => !open);
        return;
      }
      const index = Number(event.key) - 1;
      const items = visibleNavigation(labs);
      if (Number.isInteger(index) && items[index]) {
        event.preventDefault();
        window.location.hash = items[index].to;
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [labs]);

  const page = {
    "/dashboard": <NowPage />,
    "/threads": <ThreadsPage />,
    "/workflows": <WorkflowsPage />,
    "/discovery": <DiscoveryPage threadContexts={(dashboard) => deriveThreads(dashboard).map(makeThreadContext)} />,
    "/knowledge": <KnowledgePage />,
    "/agents": <AgentsPage />,
    "/activity": <ActivityPage />,
    "/profile": <ProfilePage />,
    "/settings": <SettingsPage />,
  }[route];

  return (
    <div className="app-shell">
      <Sidebar route={route} onOpenPalette={() => setPaletteOpen(true)} />
      <main className="main-stage" id="main">
        {!isDesktopRuntime() && <div className="demo-banner">Browser preview · sample data · controls do not change your Mac</div>}
        {LABS_ROUTES.has(route) && !labs ? <EmptyState title="Labs is off" detail="Enable Labs in Settings to use Workflow Discovery." /> : page}
      </main>
      <McpApprovals />
      {paletteOpen && <CommandPalette commands={commands} onClose={() => setPaletteOpen(false)} />}
    </div>
  );
}

function useCommands(): PaletteCommand[] {
  const { settings, setCollectionEnabled, setCapturePause, refreshContext } = useAppStatus();
  const collecting = settings.data?.collectionStatus.enabled ?? false;
  const captureMode = useCaptureSummary().mode;
  return useMemo(() => [
    ...navigation.filter((item) => item.to !== "/discovery" || settings.data?.labsEnabled).map((item, index) => ({
      id: `go-${item.label.toLowerCase()}`,
      label: `Go to ${item.label}`,
      group: "Navigate",
      hint: `⌘${index + 1}`,
      run: () => { window.location.hash = item.to; },
    })),
    {
      id: "ask",
      label: "Ask about your context",
      group: "Context",
      keywords: "chat question ai search find",
      run: () => {
        window.location.hash = "/dashboard";
        requestAskFocus();
      },
    },
    {
      id: "collection",
      label: collecting ? "Pause collection" : "Resume collection",
      group: "Privacy",
      keywords: "capture recording stop start",
      run: () => setCollectionEnabled(!collecting),
    },
    ...(captureMode === "off" ? [] : captureMode === "paused" ? [{
      id: "capture-resume",
      label: "Resume capture",
      group: "Privacy",
      keywords: "pause recording start",
      run: () => setCapturePause("resume"),
    }] : [{
      id: "capture-pause-hour",
      label: "Pause capture for 1 hour",
      group: "Privacy",
      keywords: "pause recording stop break",
      run: () => setCapturePause("1h"),
    }]),
    {
      id: "rescan",
      label: "Rescan workflows",
      group: "Context",
      keywords: "mine discover patterns",
      run: async () => {
        await api.rescanWorkflows();
        await refreshContext();
        window.location.hash = "/workflows";
      },
    },
  ], [collecting, captureMode, setCollectionEnabled, setCapturePause, refreshContext, settings.data?.labsEnabled]);
}

// Knowledge has no sidebar entry (it is a tab inside Workflow Discovery) but stays routable.
const validRoutes = new Set([...navigation.map(({ to }) => to), ...LABS_ROUTES]);

function routeFromHash(): string {
  const candidate = window.location.hash.slice(1);
  return validRoutes.has(candidate) ? candidate : "/dashboard";
}

function useHashRoute(): string {
  const [route, setRoute] = useState(routeFromHash);

  useEffect(() => {
    const syncRoute = () => setRoute(routeFromHash());
    window.addEventListener("hashchange", syncRoute);
    // Ask now lives in Now; old #/ask and #/assistant links land there too.
    if (!validRoutes.has(window.location.hash.slice(1))) {
      window.history.replaceState(null, "", "#/dashboard");
    }
    return () => window.removeEventListener("hashchange", syncRoute);
  }, []);

  return route;
}

function SetupWizard({ onComplete }: { onComplete: () => void }) {
  const [step, setStep] = useState(0);
  const [selectedProfiles, setSelectedProfiles] = useState<string[]>([]);
  const [collectionEnabled, setCollectionEnabled] = useState(true);
  const [permissionBusy, setPermissionBusy] = useState(false);
  const [permissionMessage, setPermissionMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [progress, setProgress] = useState("");
  const [connect, setConnect] = useState(false);
  const [setup, setSetup] = useState<McpClientSetup>();
  const { settings, mcp, setCollectionEnabled: saveCollectionChoice } = useAppStatus();
  const browsers = useResource(() => api.browserProfiles(), []);

  const steps = ["Collection", "Exclusions", "Local model", "Connect agent"];

  const requestPermission = async () => {
    setPermissionBusy(true);
    setPermissionMessage("");
    try {
      const granted = await api.requestAccessibility();
      setPermissionMessage(granted
        ? "Window title access is enabled."
        : "Enable Memoprism in macOS System Settings to include window titles. You can also continue with app names only.");
    } catch (cause) {
      setPermissionMessage(`Could not request permission. ${errorMessage(cause)} You can continue and try again in Settings.`);
    } finally {
      setPermissionBusy(false);
    }
  };

  const finish = async () => {
    setBusy(true);
    setMessage("");
    try {
      await api.setBrowserProfiles(selectedProfiles);
      // Exclusions have been saved before collection or import can begin.
      await saveCollectionChoice(collectionEnabled);
      setProgress(selectedProfiles.length ? "Importing selected history. This can take a minute…" : "Preparing your workspace…");
      await api.startBootstrap();
      void api.recordProductEvent("setup_completed").catch(() => undefined);
      onComplete();
    } catch (cause) {
      setMessage(errorMessage(cause));
    } finally {
      setBusy(false);
      setProgress("");
    }
  };

  return (
    <div className="setup-shell">
      <section className="setup-panel">
        <div className="setup-brand"><LogoMark /><strong>Memoprism</strong><span className="beta-badge">Beta</span></div>
        <div className="setup-progress" aria-label="Setup progress">
          {steps.map((label, index) => (
            <div className={index <= step ? "active" : ""} key={label} aria-current={index === step ? "step" : undefined}>
              <span>{index < step ? <Check size={12} /> : index + 1}</span>
              <small>{label}</small>
            </div>
          ))}
        </div>
        {step === 0 && <div className="setup-content">
          <div className="setup-icon"><ShieldCheck size={30} /></div>
          <h1>Your context, on your terms.</h1>
          <p>Memoprism never records screenshots, audio, keystrokes or page contents. It can use app names, times and durations to help you resume work. You choose whether to include window titles and browser history.</p>
          <p className="setup-skip">Memoprism is downloading its on-device model (about 2.5 GB) from Hugging Face in the background. None of your data is sent.</p>
          <h2>Window titles <span className="setup-optional">Optional</span></h2>
          <p>Accessibility permission lets Memoprism read the title of the focused window. App tracking works without this permission.</p>
          <Button variant="secondary" className="setup-action" disabled={permissionBusy} loading={permissionBusy} onClick={() => void requestPermission()}>Open macOS permission prompt</Button>
          {permissionMessage && <p className="setup-permission-note" role="status">{permissionMessage}</p>}
          <h2>Browser profiles <span className="setup-optional">Optional</span></h2>
          <p>Select profiles to import their last 30 days of history. You can leave these unselected.</p>
          <ResourceState {...browsers}>{(profiles) => <div className="setup-browser-groups">
            <BrowserProfileGroups
              profiles={profiles}
              selected={selectedProfiles}
              onChange={(next) => setSelectedProfiles(next)}
              renderLabel={(profile) => <span className="profile-label"><ProfileAvatar profile={profile} />{profile.name}</span>}
              renderDescription={(profile) => profile.support === "required" || profile.note ? undefined : profile.support}
            />
          </div>}</ResourceState>
        </div>}
        {step === 1 && <div className="setup-content">
          <h1>Choose what stays out.</h1>
          <ResourceState {...settings}>{(value) => <ExclusionsSettings settings={value} onSaved={settings.setData} />}</ResourceState>
        </div>}
        {step === 2 && <ModelSetupStep />}
        {step === 3 && <div className="setup-content narrow">
          <div className="setup-icon"><Inbox size={30} /></div>
          <h1>Connect an AI agent.</h1>
          <p>Choose which context Claude Desktop, Claude Code, Cursor or Codex may read. Every agent needs your approval to connect, and you can revoke access at any time.</p>
          <Button variant="secondary" disabled={busy} onClick={() => setConnect(true)}>Connect an agent</Button>
          <p className="setup-skip">Optional. You can connect one later from Agents.</p>
          <div className="setup-review">
            <h2>Ready for your first thread</h2>
            <p>{selectedProfiles.length ? `${selectedProfiles.length} browser profile${selectedProfiles.length === 1 ? "" : "s"} selected for history import.` : "No past browser history will be imported."} Your exclusions apply before collection starts.</p>
            <Checkbox label="Start collecting app activity" description="Build context as you work. You can pause anytime from the sidebar." checked={collectionEnabled} onChange={(event) => setCollectionEnabled(event.target.checked)} disabled={busy} />
            <p>{collectionEnabled || selectedProfiles.length ? "Once there’s enough activity, you’ll see related work grouped into threads." : "You’ll start with capture off. You can turn it on later from the sidebar."}</p>
          </div>
          {progress && <p className="setup-progress-note" role="status"><Spinner size={14} /> {progress}</p>}
          {message && <p className="error-message" role="alert">{message}</p>}
        </div>}
        <footer className="setup-footer">
          <Button variant="secondary" disabled={step === 0 || busy} onClick={() => setStep((value) => value - 1)}>Back</Button>
          <span>{step + 1} of {steps.length}</span>
          {step < steps.length - 1
            ? <Button variant="primary" disabled={step === 1 && !settings.data} iconRight={<ChevronRight size={15} />} onClick={() => setStep((value) => value + 1)}>Continue</Button>
            : <Button variant="primary" disabled={busy} loading={busy} icon={<Check size={15} />} onClick={() => void finish()}>Finish setup</Button>}
        </footer>
      </section>
      {connect && <ConnectWizard onClose={() => setConnect(false)} onCreated={(value) => { setSetup(value); setConnect(false); void mcp.reload(); }} />}
      {setup && <SetupSnippet setup={setup} onClose={() => setSetup(undefined)} />}
      <McpApprovals />
    </div>
  );
}

function Sidebar({ route, onOpenPalette }: { route: string; onOpenPalette: () => void }) {
  const { settings, mcp } = useAppStatus();
  const items = visibleNavigation(settings.data?.labsEnabled ?? false);
  const activeRoute = route === "/knowledge" ? "/discovery" : route;
  const badges: Record<string, number | undefined> = { "/agents": mcp.data?.pending.length || undefined };
  const groups = [...new Set(items.map((item) => item.group))];

  return (
    <aside className="sidebar">
      <div className="brand-lockup">
        <LogoMark />
        <div>
          <div className="brand-name">Memoprism <span className="beta-badge">Beta</span></div>
          <div className="brand-caption">Your context, your rules.</div>
        </div>
      </div>

      <nav className="sidebar-nav" aria-label="Primary navigation">
        {groups.map((group) => (
          <div className="nav-group" key={group}>
            {!UNLABELED_GROUPS.has(group) && <span className="nav-group-label">{group}</span>}
            {items.filter((item) => item.group === group).map(({ to, label, icon: Icon }) => (
              <a key={to} href={`#${to}`} className={`nav-link${activeRoute === to ? " active" : ""}`} aria-current={activeRoute === to ? "page" : undefined}>
                <Icon size={18} aria-hidden="true" />
                <span>{label}</span>
                {badges[to] !== undefined && <span className="nav-badge" title="Agent requests waiting">{badges[to]}</span>}
              </a>
            ))}
          </div>
        ))}
      </nav>

      <div className="sidebar-spacer" />

      <button type="button" className="palette-hint" onClick={onOpenPalette}>
        <Command size={14} aria-hidden="true" /> <span>Command menu</span> <Kbd keys={["mod", "K"]} />
      </button>

      <SidebarCaptureCard />

      <FeedbackButton />
      <div className="privacy-note">
        <ShieldCheck size={16} />
        <span>Local-first by design</span>
      </div>
    </aside>
  );
}

function LogoMark() {
  return <img className="brand-mark" src="/memoprism-icon.svg" alt="" aria-hidden="true" />;
}

// Threads are grouped natively (projects after Memory corrections, else local topics).
function deriveThreads(data: DashboardData): WorkThread[] {
  return data.threads;
}

/** One place for everything Memoprism suggests: dismissible recommendations, then cautious patterns. */
function SuggestionSection({ recommendations, insights }: { recommendations: Recommendation[]; insights: TopicInsight[] }) {
  const [dismissedIds, setDismissedIds] = useState<Set<string>>(() => new Set());
  const [pendingId, setPendingId] = useState<string>();
  const [message, setMessage] = useState("");
  const visible = recommendations.filter((recommendation) => !dismissedIds.has(recommendation.id));

  const dismiss = async (recommendation: Recommendation, feedback?: string) => {
    setPendingId(recommendation.id);
    setMessage("");
    try {
      await api.dismissRecommendation(recommendation.id, feedback);
      setDismissedIds((current) => new Set(current).add(recommendation.id));
      setMessage(feedback ? "Feedback stored locally." : "Recommendation dismissed.");
    } catch {
      setMessage("Could not save that change. The recommendation is still visible.");
    } finally {
      setPendingId(undefined);
    }
  };

  if (visible.length === 0 && insights.length === 0) return null;
  return (
    <section className="recommendation-section" aria-label="Suggestions">
      <div className="section-title-row">
        <div><div className="eyebrow">Suggestions</div><h2>From your recent activity</h2></div>
        <small>Cautious inferences, not conclusions · dismiss anything that doesn’t fit</small>
      </div>
      <div className="recommendation-grid">
        {visible.map((recommendation) => (
          <article className={`recommendation-card ${recommendation.kind}`} key={recommendation.id}>
            <div className="recommendation-top">
              <span><Sparkles size={13} />{recommendation.kind === "continuity" ? "Next step" : "Break & focus"}</span>
              <button disabled={pendingId === recommendation.id} aria-label={`Dismiss ${recommendation.title}`} title="Dismiss" onClick={() => void dismiss(recommendation)}><X size={15} /></button>
            </div>
            <h3>{recommendation.title}</h3>
            <p>{recommendation.body}</p>
            <details><summary>Why Memoprism suggested this</summary><p>{recommendation.evidence}</p></details>
            <button disabled={pendingId === recommendation.id} className="recommendation-feedback" onClick={() => void dismiss(recommendation, "not-relevant")}>Not relevant</button>
          </article>
        ))}
        {insights.map((insight) => (
          <article className="recommendation-card pattern" key={insight.id}>
            <div className="recommendation-top">
              <span><BarChart3 size={13} />Pattern · {insight.metric}</span>
            </div>
            <h3>{insight.title}</h3>
            <p>{insight.description}</p>
            <details><summary>Why Memoprism noticed this</summary><p>{insight.evidence}</p></details>
          </article>
        ))}
      </div>
      {message && <p className="action-message" role="status">{message}</p>}
    </section>
  );
}

function UsageBars({ items }: { items: UsageSlice[] }) {
  return (
    <div className="usage-list">
      {items.map((item) => (
        <div className="usage-row" key={item.name}>
          <div className="usage-meta">
            <span>{item.name}</span>
            <small>{item.detail}</small>
          </div>
          <div className="usage-track"><span style={{ width: `${item.percentage}%`, backgroundColor: item.color }} /></div>
          <strong>{formatPercentage(item.percentage)}</strong>
          <time>{formatDuration(item.seconds)}</time>
        </div>
      ))}
    </div>
  );
}

function DonutSummary({ items }: { items: UsageSlice[] }) {
  const gradient = items
    .reduce<{ stop: number; segments: string[] }>(
      (acc, item) => {
        const start = acc.stop;
        acc.stop += item.percentage;
        acc.segments.push(`${item.color} ${start}% ${acc.stop}%`);
        return acc;
      },
      { stop: 0, segments: [] },
    )
    .segments.join(", ");
  return (
    <div className="donut-layout">
      <div className="donut" style={{ background: `conic-gradient(${gradient})` }}>
        <div><strong>{items.length - 1}</strong><span>top sites</span></div>
      </div>
      <div className="legend">
        {items.map((item) => (
          <div key={item.name}><i style={{ background: item.color }} /><span>{item.name}</span><strong>{formatPercentage(item.percentage)}</strong></div>
        ))}
      </div>
    </div>
  );
}

function EvidenceRail({ events }: { events: ActivityEvent[] }) {
  return (
    <div className="evidence-rail">
      <EditorChangeSummary events={events} />
      <details open>
        <summary className="evidence-heading"><Eye size={16} /><span>Why this thread?</span><small>Observed locally</small><ChevronRight size={15} /></summary>
        {events.length ? events.slice(0, 4).map((event, index) => {
          const appContext = codeActivityContext(event, events);
          return (
            <article key={event.id}>
              <span className="evidence-index">{String(index + 1).padStart(2, "0")}</span>
              <ActivityLogo event={event} />
              <div>
                <strong>{event.pageTitle || event.windowTitle || event.appName}</strong>
                <small title={appContext?.title}>{domainFromUrl(event.url) || event.appName}{appContext ? ` · ${appContext.label}` : ""} · {formatTime(event.startedAt)}</small>
              </div>
              <time>{activityMeasure(event)}</time>
            </article>
          );
        }) : <p className="evidence-empty">This topic is inferred from aggregate signals; no detailed event is available in this range.</p>}
      </details>
    </div>
  );
}

function ThreadCard({ thread, selected = false, onSelect }: { thread: WorkThread; selected?: boolean; onSelect: () => void }) {
  return (
    <button className={`thread-card${selected ? " selected" : ""}`} aria-pressed={selected} onClick={onSelect}>
      <span className="thread-card-top"><span className={`thread-state ${thread.status}`} />{thread.status === "discovered" ? "needs review" : thread.status}<small>{thread.lastActiveAt ? formatTime(thread.lastActiveAt) : "No activity seen"}</small></span>
      <strong>{thread.title}</strong>
      <p>{thread.summary}</p>
      <span className="thread-meta"><span>{thread.signalCount} signal{thread.signalCount === 1 ? "" : "s"}</span><span>{threadMeasure(thread)}</span><ChevronRight size={15} /></span>
    </button>
  );
}

interface ThreadNotice { text: string; undoId?: string }

/** What a thread marked "needs review" means, and the ways to settle it. */
function ThreadReview({ thread, onChanged }: { thread: WorkThread; onChanged: (notice: ThreadNotice) => void }) {
  const [renaming, setRenaming] = useState(false);
  const [name, setName] = useState(thread.title);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const run = async (work: () => Promise<ProfileData>, text: string, undoable: boolean) => {
    setBusy(true);
    setError("");
    try {
      const profile = await work();
      clearResourceCache("save_project_correction");
      setRenaming(false);
      onChanged({ text, undoId: undoable ? profile.savedCorrectionId : undefined });
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };
  if (thread.origin === "topic") {
    return (
      <div className="thread-review" aria-label="Why this needs review">
        <strong>Why “needs review”?</strong>
        <p>This topic only shows up in activity older than 7 days. Nothing needs fixing: if you return to it, it becomes active again; otherwise it drops off this list on its own.</p>
      </div>
    );
  }

  const seen = thread.lastActiveAt
    ? `Memoprism last saw matching activity ${formatTime(thread.lastActiveAt)}, but not enough in the last 7 days to call it active.`
    : "Memoprism found this project in your profile, but no activity matching its name.";
  return (
    <div className="thread-review" aria-label="Why this needs review">
      <strong>Why “needs review”?</strong>
      <p>{seen} Pick whichever fits:</p>
      <ul>
        <li><b>Still working on it?</b> Nothing to do. It becomes active as soon as Memoprism sees matching work.</li>
        <li><b>Your windows and files call it something else?</b> Rename it so Memoprism can match the activity.</li>
        <li><b>Finished or not yours?</b> Retire it. You can restore it later in Memory.</li>
      </ul>
      {renaming ? (
        <form className="stack-form" onSubmit={(event) => { event.preventDefault(); void run(() => api.saveProjectCorrection("project_rename", name, thread.title), `Renamed ${thread.title} to ${name.trim()}.`, true); }}>
          <TextField label="New project name" required maxLength={120} value={name} onChange={(event) => setName(event.target.value)} />
          <div className="inline-actions">
            <Button variant="secondary" size="sm" onClick={() => setRenaming(false)}>Cancel</Button>
            <Button type="submit" variant="primary" size="sm" disabled={busy}>Save name</Button>
          </div>
        </form>
      ) : (
        <div className="inline-actions">
          <Button variant="secondary" size="sm" icon={<Pencil size={15} />} disabled={busy} onClick={() => { setName(thread.title); setRenaming(true); }}>Rename</Button>
          <Button variant="secondary" size="sm" icon={<Archive size={15} />} disabled={busy} onClick={() => void run(() => api.saveProjectCorrection("project_retire", thread.title), `Retired ${thread.title}.`, true)}>Retire project</Button>
        </div>
      )}
      {error && <p className="error-message" role="alert">{error}</p>}
    </div>
  );
}

function ThreadsPage() {
  const [range, setRange] = useState<RangeKey>("7d");
  const resource = useResource(() => api.dashboard(range), [range], `dashboard:${range}`);
  const [selectedId, setSelectedId] = useState<string>();
  const [notice, setNotice] = useState<ThreadNotice>();
  const changed = (next: ThreadNotice) => {
    setNotice(next);
    void resource.reload();
  };
  const undo = async (id: string) => {
    try {
      await api.removeCorrection(id);
      clearResourceCache("remove_profile_correction");
      setNotice({ text: "Undone." });
      void resource.reload();
    } catch (cause) {
      setNotice({ text: errorMessage(cause) });
    }
  };
  return (
    <div className="page threads-page">
      <PageHeader eyebrow="Reconstructed work" title="Your threads" description="Memoprism groups related activity into provisional work streams. Review the evidence before treating an inference as intent." actions={<RangePicker value={range} onChange={setRange} />} />
      {notice && (
        <p className="refresh-status" role="status">
          {notice.text}
          {notice.undoId && <> <Button variant="secondary" size="sm" onClick={() => void undo(notice.undoId!)}>Undo</Button></>}
        </p>
      )}
      <ResourceState {...resource}>
        {(data) => {
          const threads = deriveThreads(data);
          const selected = threads.find((thread) => thread.id === selectedId);
          return (
            <div className="threads-layout">
              <section className="threads-list" aria-label="Work threads">
                {threads.map((thread) => <ThreadCard key={thread.id} thread={thread} selected={thread.id === selectedId} onSelect={() => setSelectedId(thread.id)} />)}
              </section>
              <aside className="thread-detail">
                {selected ? (
                  <>
                    <div className="eyebrow">Thread evidence</div>
                    <h2>{selected.title}</h2>
                    <ThreadRecapLine thread={selected} />
                    {selected.status === "discovered"
                      ? <ThreadReview key={selected.id} thread={selected} onChanged={changed} />
                      : <div className="next-move"><Sparkles size={17} /><span><small>Suggested next move</small><strong>{selected.nextMove}</strong></span></div>}
                    <EvidenceRail events={selected.events} />
                    {selected.status !== "discovered" && <a className="primary-button large" href="#/dashboard" onClick={() => localStorage.setItem("memoprism.selected-thread", selected.id)}>Continue in Now <ArrowUpRight size={17} /></a>}
                  </>
                ) : <EmptyState title="Choose a thread" detail="Select a thread to inspect the local evidence and suggested next move." />}
              </aside>
            </div>
          );
        }}
      </ResourceState>
    </div>
  );
}

function ActivityPage() {
  // The timeline shows one local day at a time; only Attention sums over longer spans.
  const [range, setRange] = useState<ActivityRange>("today");
  const [attentionRange, setAttentionRange] = useState<RangeKey>("today");
  const todayKey = dayKey(new Date());
  const selectedDay = range === "today" ? todayKey : range.slice(4);
  const pickDay = (day: string) => setRange(day === todayKey ? "today" : `day:${day}`);
  const [tab, setTab] = useState<"timeline" | "attention" | "screen">("timeline");
  const [query, setQuery] = useState("");
  const [visibleCount, setVisibleCount] = useState(ACTIVITY_PAGE_SIZE);
  const resource = useResource(() => api.activity(range), [range]);
  const summary = useResource(() => api.dashboard(attentionRange), [attentionRange], `dashboard:${attentionRange}`);
  const filtered = useMemo(
    () => resource.data?.filter((event) => `${event.appName} ${event.windowTitle} ${event.pageTitle} ${event.searchQuery} ${event.topic}`.toLowerCase().includes(query.toLowerCase())),
    [resource.data, query],
  );
  const screen = useResource(() => api.screenContext(range), [range]);
  // The collectors keep writing in the background; keep the open timeline current.
  useAutoRefresh(() => {
    void resource.reload();
    void screen.reload();
  }, TIMELINE_REFRESH_MS, tab === "timeline");
  const entries = useMemo(() => collapseRepeatedEvents(filtered ?? []), [filtered]);
  const items = useMemo(() => {
    const since = rangeStartSeconds(range);
    const segments = (screen.data?.segments ?? []).filter((segment) => segment.endedAt >= since && segmentMatches(segment, query));
    return mergeScreenSegments(entries, segments);
  }, [entries, screen.data, range, query]);
  useEffect(() => setVisibleCount(ACTIVITY_PAGE_SIZE), [range, query]);
  const visibleItems = takeActivityRows(items, visibleCount);
  const shownRows = Math.min(visibleCount, entries.length);
  const hasMore = shownRows < entries.length;
  return (
    <div className="page">
      <PageHeader
        eyebrow="Observed activity"
        title="Your local timeline"
        description="Exactly what Memoprism recorded—no hidden content, no reconstructed stories."
        actions={tab === "timeline" ? <DayPicker value={selectedDay} onChange={pickDay} /> : tab === "attention" ? <RangePicker value={attentionRange} onChange={setAttentionRange} /> : undefined}
      />
      <div className="activity-tabs">
        <Segmented
          label="Activity view"
          value={tab}
          onChange={setTab}
          options={[{ value: "timeline", label: "Timeline" }, { value: "attention", label: "Attention" }, { value: "screen", label: "Screen context" }]}
        />
      </div>
      {tab === "screen" ? (
        <ScreenContextView />
      ) : tab === "attention" ? (
        <section className="attention-view" aria-label="Attention summary">
          <div className="attention-heading"><h2><BarChart3 size={17} aria-hidden="true" /> Attention summary</h2><small>Where observed time went · not a productivity score</small></div>
          <ResourceState {...summary}>
            {(data) => (
              <>
              <SuggestionSection recommendations={data.recommendations} insights={data.insights} />
              <div className="attention-grid">
                <section className="panel"><PanelHeader title="Application attention" subtitle="Observed foreground usage" /><UsageBars items={data.appUsage} /></section>
                <section className="panel"><PanelHeader title="Web attention" subtitle="Active and imported browser activity" /><DonutSummary items={data.siteUsage} /></section>
              </div>
              </>
            )}
          </ResourceState>
        </section>
      ) : (
        <>
          <div className="toolbar">
            <TextField className="search-field" prefix={<Search size={16} aria-hidden="true" />} aria-label="Filter activity" autoComplete="off" spellCheck={false} value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Filter apps, pages, or topics" />
            <span className="fact-badge"><LockKeyhole size={14} /> Stored locally for 30 days</span>
          </div>
          <section className="panel activity-panel">
            <EditorChangeSummary events={filtered ?? []} />
            <ResourceState {...resource}>
              {() => (
                <>
                  <ActivityList items={visibleItems} events={filtered ?? []} />
                  {hasMore && (
                    <div className="activity-load-more">
                      <span>Showing {shownRows} of {entries.length} rows</span>
                      <Button variant="secondary" size="sm" onClick={() => setVisibleCount((count) => count + ACTIVITY_PAGE_SIZE)}>
                        Show more
                      </Button>
                    </div>
                  )}
                </>
              )}
            </ResourceState>
          </section>
        </>
      )}
    </div>
  );
}

/** A screen summary over the timeline rows that started inside its window. */
function ScreenSummaryRow({ segment }: { segment: ScreenSegment }) {
  const from = formatTime(new Date(segment.startedAt * 1000).toISOString());
  const to = formatTime(new Date(segment.endedAt * 1000).toISOString());
  return (
    <article className="screen-span-header" aria-label={`Screen context ${from}–${to}`}>
      <div className="screen-span-body">
        <header>
          <ScanText size={14} aria-hidden="true" />
          <strong>{segment.title}</strong>
          <small>Screen context · {from}–{to}</small>
        </header>
        <p>{segment.summary}</p>
        {segment.actions.length > 0 && <ul>{segment.actions.map((action) => <li key={action}>{action}</li>)}</ul>}
      </div>
    </article>
  );
}

function ActivityRow({ entry, events }: { entry: TimelineEntry; events: ActivityEvent[] }) {
  const { event, count, durationSeconds, firstStartedAt } = entry;
  const appContext = codeActivityContext(event, events);
  const firstTime = formatTime(firstStartedAt);
  const lastTime = formatTime(event.startedAt);
  return (
    <article className="activity-row">
      <time title={count > 1 ? `${count} recorded events, ${firstTime}–${lastTime}` : undefined}>{lastTime}</time>
      <div className="timeline-marker" />
      <ActivityLogo event={event} />
      <div className="activity-copy">
        <div>
          <strong>{editorFilePath(event) || event.pageTitle || event.windowTitle || event.appName}</strong>
          <span title={appContext?.title}>{event.appName}{appContext ? ` · ${appContext.label}` : ""}</span>
        </div>
        <p>{activitySubtitle(event)}</p>
      </div>
      <span className={`source-tag ${event.source}`}>
        {event.source === "editor" ? "file save" : event.source === "commit" ? "Commit" : event.source}
        {count > 1 && <span className="repeat-count" aria-label={`${count} recorded events`}> ×{count}</span>}
      </span>
      <strong className="duration">{activityMeasure({ ...event, durationSeconds })}</strong>
    </article>
  );
}

type ActivityGroup =
  | { kind: "row"; entry: TimelineEntry }
  | { kind: "span"; segment: ScreenSegment; entries: TimelineEntry[] };

/** Gathers each screen summary with the rows that started inside its window. */
function groupTimelineItems(items: TimelineItem[]): ActivityGroup[] {
  const groups: ActivityGroup[] = [];
  for (const item of items) {
    const last = groups[groups.length - 1];
    if (item.kind === "screen") groups.push({ kind: "span", segment: item.segment, entries: [] });
    else if (last?.kind === "span" && item.spanId === last.segment.id) last.entries.push(item.entry);
    else groups.push({ kind: "row", entry: item.entry });
  }
  return groups;
}

function ActivityList({ items, events, compact = false }: { items: TimelineItem[]; events: ActivityEvent[]; compact?: boolean }) {
  if (!items.length) return <EmptyState title="No matching activity" detail="Try a broader filter or another time range." />;
  return (
    <div className={`activity-list ${compact ? "compact" : ""}`}>
      {groupTimelineItems(items).map((group) =>
        group.kind === "row" ? (
          <ActivityRow key={group.entry.event.id} entry={group.entry} events={events} />
        ) : (
          <section className="screen-span" key={`screen-${group.segment.id}`}>
            <ScreenSummaryRow segment={group.segment} />
            {group.entries.map((entry) => <ActivityRow key={entry.event.id} entry={entry} events={events} />)}
          </section>
        ),
      )}
    </div>
  );
}

interface EditorFileChange {
  path: string;
  saves: number;
  lastSavedAt: string;
}

interface CodeActivityContext {
  label: string;
  title: string;
}

const CODE_APP_NAMES = new Set(["code", "visual studio code", "cursor", "cortex code", "xcode"]);
const CODE_FILE_PATTERN = /\.(?:[cm]?[jt]sx?|py|rs|go|java|kt|kts|swift|rb|php|cs|c|cc|cpp|h|hpp|html?|css|scss|sass|less|vue|svelte|sql|sh|bash|zsh|fish|ya?ml|json|toml|xml|graphql|proto)$/i;

function normalizedEditorName(appName: string): string | undefined {
  const normalized = appName.trim().toLocaleLowerCase();
  if (!CODE_APP_NAMES.has(normalized)) return undefined;
  return normalized === "code" || normalized === "visual studio code" ? "visual studio code" : normalized;
}

function codeFileFromWindow(event: ActivityEvent): string | undefined {
  if (!normalizedEditorName(event.appName)) return undefined;
  const candidates = [event.pageTitle, ...(event.windowTitle?.split(/\s+[—–-]\s+/) ?? [])];
  return candidates
    .map((value) => value?.trim().replace(/^[●*]\s*/, ""))
    .find((value): value is string => typeof value === "string" && CODE_FILE_PATTERN.test(value));
}

function codeFileName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() || path;
}

function activitySubtitle(event: ActivityEvent): string {
  if (event.source === "editor") return `${event.topic || "Editor history"} · File save metadata`;
  if (event.source === "commit") {
    const branch = commitDetails(event)?.branch;
    return `${event.topic || "Git"} · Commit${branch ? ` on ${branch}` : ""} · subject and file names only`;
  }
  return domainFromUrl(event.url) || event.topic || "Application focus";
}

function codeActivityContext(event: ActivityEvent, events: ActivityEvent[]): CodeActivityContext | undefined {
  const commit = commitDetails(event);
  if (commit) {
    if (!commit.files.length) return undefined;
    const names = commit.files.slice(0, 2).map(codeFileName).join(", ");
    const overflow = commit.files.length > 2 ? ` +${commit.files.length - 2} more` : "";
    return { label: `Changed ${names}${overflow}`, title: `Committed changes to ${commit.files.join(", ")}` };
  }
  const editorName = normalizedEditorName(event.appName);
  if (!editorName && event.source !== "editor") return undefined;

  const directFile = editorFilePath(event);
  let modifiedFiles = directFile ? [directFile] : [];
  if (!directFile && editorName) {
    const startedAt = Date.parse(event.startedAt);
    const endedAt = startedAt + Math.max(event.durationSeconds, 0) * 1_000;
    modifiedFiles = events.flatMap((candidate) => {
      if (candidate.source !== "editor" || normalizedEditorName(candidate.appName) !== editorName) return [];
      const savedAt = Date.parse(candidate.startedAt);
      return savedAt >= startedAt - 60_000 && savedAt <= endedAt + 60_000
        ? editorFilePath(candidate) ?? []
        : [];
    });
  }

  const uniqueFiles = [...new Map(modifiedFiles.map((path) => [path.toLocaleLowerCase(), path])).values()];
  if (uniqueFiles.length) {
    const names = uniqueFiles.slice(0, 2).map(codeFileName).join(", ");
    const overflow = uniqueFiles.length > 2 ? ` +${uniqueFiles.length - 2} more` : "";
    return {
      label: `Modified ${names}${overflow}`,
      title: `Modified ${uniqueFiles.join(", ")}`,
    };
  }

  const workspaceFiles = [...new Map(
    (event.modifiedFiles ?? []).map((path) => [path.toLocaleLowerCase(), path]),
  ).values()];
  if (workspaceFiles.length) {
    const names = workspaceFiles.slice(0, 2).map(codeFileName).join(", ");
    const overflow = workspaceFiles.length > 2 ? ` +${workspaceFiles.length - 2} more` : "";
    return {
      label: `Changed ${names}${overflow}`,
      title: `Recent workspace changes: ${workspaceFiles.join(", ")}`,
    };
  }

  const visibleFile = codeFileFromWindow(event);
  return visibleFile
    ? { label: `Open ${codeFileName(visibleFile)}`, title: `Visible file: ${visibleFile}; no save detected` }
    : undefined;
}

function summarizeEditorChanges(events: ActivityEvent[]): EditorFileChange[] {
  const files = new Map<string, EditorFileChange>();
  events.forEach((event) => {
    const path = editorFilePath(event);
    if (!path) return;
    const key = path.toLocaleLowerCase();
    const existing = files.get(key);
    if (!existing) {
      files.set(key, { path, saves: 1, lastSavedAt: event.startedAt });
      return;
    }
    existing.saves += 1;
    if (Date.parse(event.startedAt) > Date.parse(existing.lastSavedAt)) existing.lastSavedAt = event.startedAt;
  });
  return [...files.values()].sort((a, b) => Date.parse(b.lastSavedAt) - Date.parse(a.lastSavedAt));
}

function EditorChangeSummary({ events }: { events: ActivityEvent[] }) {
  const files = summarizeEditorChanges(events);
  if (!files.length) return null;
  const saveCount = files.reduce((total, file) => total + file.saves, 0);
  return (
    <section className="editor-change-summary" aria-label="Saved files">
      <div className="editor-change-heading">
        <FileCode2 size={17} />
        <span><strong>Saved files</strong><small>{files.length} file{files.length === 1 ? "" : "s"} · {saveCount} save{saveCount === 1 ? "" : "s"}</small></span>
      </div>
      <div className="editor-file-list">
        {files.slice(0, 6).map((file) => (
          <div className="editor-file-row" key={file.path}>
            <code title={file.path}>{file.path}</code>
            <small>{file.saves} save{file.saves === 1 ? "" : "s"} · {formatTime(file.lastSavedAt)}</small>
          </div>
        ))}
      </div>
      {files.length > 6 && <small className="editor-file-overflow">+{files.length - 6} more file{files.length - 6 === 1 ? "" : "s"}</small>}
      <p>File paths and save times only. Memoprism does not read code or compute line diffs.</p>
    </section>
  );
}

function activityMeasure(event: ActivityEvent): string {
  if (event.source === "commit") return "committed";
  return event.source === "editor" ? "saved" : formatDuration(event.durationSeconds);
}

function threadMeasure(thread: WorkThread): string {
  return thread.events.length > 0 && thread.events.every((event) => event.source === "editor")
    ? `${thread.editorSaves} saves`
    : formatDuration(thread.totalSeconds);
}

function ProfilePage() {
  const resource = useResource(() => api.profile(), [], "profile");
  const [showForm, setShowForm] = useState(false);
  const [label, setLabel] = useState("");
  const [description, setDescription] = useState("");
  const [editingId, setEditingId] = useState<string>();
  const [summaryDraft, setSummaryDraft] = useState("");
  const [showSummaryForm, setShowSummaryForm] = useState(false);
  const [error, setError] = useState("");
  const [formError, setFormError] = useState("");
  const [saving, setSaving] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshMessage, setRefreshMessage] = useState("");

  // Re-derives projects and the summary with the on-device model; corrections stay authoritative.
  const refresh = async () => {
    setRefreshing(true);
    setRefreshMessage("Updating what Memoprism understands…");
    try {
      await api.refreshProfile();
      await resource.reload();
      setRefreshMessage("Updated from recent activity.");
    } catch (cause) {
      setRefreshMessage(errorMessage(cause));
    } finally {
      setRefreshing(false);
    }
  };

  const mutate = (work: Promise<ProfileData>) => {
    setError("");
    void work.then(resource.setData).catch((cause) => setError(errorMessage(cause)));
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setFormError("");
    try {
      const profile = editingId
        ? await api.saveCorrection(label, description || undefined, editingId)
        : await api.saveCorrection(label, description || undefined);
      resource.setData(profile);
      setLabel("");
      setDescription("");
      setEditingId(undefined);
      setShowForm(false);
    } catch (cause) {
      setFormError(errorMessage(cause));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="page">
      <PageHeader
        eyebrow="Reviewable memory"
        title="What Memoprism remembers"
        description="Profile facts and authoritative corrections are stored and retrieved locally. Raw activity stays on this Mac."
        actions={(
          <div className="inline-actions">
            <Button variant="secondary" icon={<RefreshCw size={16} className={refreshing ? "spin" : ""} />} disabled={refreshing} onClick={() => void refresh()}>Refresh understanding</Button>
            <Button variant="primary" icon={<Plus size={16} />} onClick={() => { setEditingId(undefined); setLabel(""); setDescription(""); setShowForm(true); }}>Add correction</Button>
          </div>
        )}
      />
      {refreshMessage && <p className="refresh-status" role="status">{refreshMessage}</p>}
      {error && <p className="notice error" role="alert">{error}</p>}
      <ResourceState {...resource}>
        {(profile) => (
          <div className="profile-layout">
            <section className="profile-summary">
              <div className="profile-avatar"><CircleUserRound size={34} /></div>
              <div><span>Current understanding</span><p>{profile.summary || "No generated summary is currently saved."}</p></div>
              <div className="inline-actions">
                <Button variant="secondary" size="sm" onClick={() => { setSummaryDraft(profile.summary); setShowSummaryForm(true); }}>Edit summary</Button>
                {profile.summary && <Button variant="secondary" size="sm" onClick={() => mutate(api.saveProfileSummary(""))}>Clear</Button>}
              </div>
            </section>
            <div className="profile-sections">
              {profile.sections.map((section) => section.id === "projects" ? (
                <ProjectSection key={section.id} section={section} onSaved={resource.setData} />
              ) : (
                <section className="panel profile-section" key={section.id}>
                  <PanelHeader title={section.title} subtitle={`${section.items.length} item${section.items.length === 1 ? "" : "s"}`} />
                  <div className="profile-items">
                    {section.items.map((item) => (
                      <article key={item.id}>
                        <div>
                          <strong>{item.label}</strong>
                          {item.description && <p>{item.description}</p>}
                        </div>
                        <span className={`provenance ${item.provenance}`}>
                          {item.provenance === "user" ? <LockKeyhole size={13} /> : item.provenance === "observed" ? <Eye size={13} /> : <Sparkles size={13} />}
                          {item.provenance}
                        </span>
                        {item.provenance === "user" && (
                          <div className="row-actions">
                            <IconButton variant="secondary" size="sm" label="Edit correction" icon={<Settings size={15} />} onClick={() => { setEditingId(item.id); setLabel(item.label); setDescription(item.description ?? ""); setShowForm(true); }} />
                            <IconButton variant="secondary" size="sm" label="Remove correction" icon={<Trash2 size={15} />} onClick={() => mutate(api.removeCorrection(item.id))} />
                          </div>
                        )}
                        {item.provenance === "inferred" && (
                          <IconButton variant="secondary" size="sm" label="Hide inference" icon={<X size={15} />} onClick={() => mutate(api.dismissInference(item.id))} />
                        )}
                      </article>
                    ))}
                  </div>
                </section>
              ))}
            </div>
          </div>
        )}
      </ResourceState>
      <ProjectMemorySection />
      {showForm && (
        <Modal title={editingId ? "Edit authoritative correction" : "Add authoritative correction"} onClose={() => setShowForm(false)}>
          <form className="stack-form" onSubmit={(event) => void submit(event)}>
            <TextField label="What should Memoprism know?" required value={label} onChange={(event) => setLabel(event.target.value)} placeholder="Privacy is more important to me than adding features" />
            <TextArea label="Optional context" value={description} onChange={(event) => setDescription(event.target.value)} placeholder="This will always override automatic inference." />
            {formError && <p className="error-message" role="alert">{formError}</p>}
            <div className="modal-actions"><Button variant="secondary" onClick={() => setShowForm(false)}>Cancel</Button><Button type="submit" variant="primary" disabled={saving}>Save as truth</Button></div>
          </form>
        </Modal>
      )}
      {showSummaryForm && (
        <Modal title="Edit profile summary" onClose={() => setShowSummaryForm(false)}>
          <form className="stack-form" onSubmit={(event) => {
            event.preventDefault();
            setFormError("");
            void api.saveProfileSummary(summaryDraft).then((profile) => {
              resource.setData(profile);
              setShowSummaryForm(false);
            }).catch((cause) => setFormError(errorMessage(cause)));
          }}>
            <TextArea label="Summary" maxLength={600} value={summaryDraft} onChange={(event) => setSummaryDraft(event.target.value)} />
            {formError && <p className="error-message" role="alert">{formError}</p>}
            <div className="modal-actions"><Button variant="secondary" onClick={() => setShowSummaryForm(false)}>Cancel</Button><Button type="submit" variant="primary">Save summary</Button></div>
          </form>
        </Modal>
      )}
    </div>
  );
}

type ProjectForm =
  | { mode: "add" }
  | { mode: "rename"; target: string }
  | { mode: "edit"; item: ProfileItem };

/** Memory's "Active projects": add, rename, retire, and restore retired projects. */
function ProjectSection({ section, onSaved }: { section: ProfileSection; onSaved: (profile: ProfileData) => void }) {
  const [form, setForm] = useState<ProjectForm>();
  const [name, setName] = useState("");
  const [formError, setFormError] = useState("");
  const [saving, setSaving] = useState(false);
  const [message, setMessage] = useState<{ text: string; undoId?: string }>();
  const retired = section.retired ?? [];

  const run = async (work: Promise<ProfileData>, text?: string, undoable = false) => {
    try {
      const profile = await work;
      onSaved(profile);
      setMessage(text ? { text, undoId: undoable ? profile.savedCorrectionId : undefined } : undefined);
      return true;
    } catch (cause) {
      setMessage({ text: errorMessage(cause) });
      return false;
    }
  };
  const open = (next: ProjectForm, initial = "") => {
    setForm(next);
    setName(initial);
    setFormError("");
  };
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!form) return;
    setSaving(true);
    setFormError("");
    try {
      const profile = form.mode === "add"
        ? await api.saveProjectCorrection("project_add", name)
        : form.mode === "rename"
          ? await api.saveProjectCorrection("project_rename", name, form.target)
          : form.item.correctionKind === "project_rename"
            ? await api.saveProjectCorrection("project_rename", name, form.item.renamedFrom, form.item.correctionId)
            : await api.saveProjectCorrection("project_add", name, undefined, form.item.correctionId);
      onSaved(profile);
      setMessage(profile.restoredProject ? { text: `${profile.restoredProject} was retired, so Memoprism restored it.` } : undefined);
      setForm(undefined);
    } catch (cause) {
      setFormError(errorMessage(cause));
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="panel profile-section">
      <PanelHeader title={section.title} subtitle={`${section.items.length} item${section.items.length === 1 ? "" : "s"}`} />
      <div className="profile-items">
        {section.items.map((item) => (
          <article key={item.id}>
            <div>
              <strong>{item.label}</strong>
              {item.description && <p>{item.description}</p>}
            </div>
            <span className={`provenance ${item.provenance}`}>
              {item.provenance === "user" ? <LockKeyhole size={13} /> : <Sparkles size={13} />}
              {item.provenance}
            </span>
            <div className="row-actions">
              <IconButton variant="secondary" size="sm" label={`Rename ${item.label}`} title="Rename" icon={<Pencil size={15} />} onClick={() => open({ mode: "rename", target: item.label }, item.label)} />
              <IconButton variant="secondary" size="sm" label={`Retire ${item.label}`} title="Retire" icon={<Archive size={15} />} onClick={() => void run(api.saveProjectCorrection("project_retire", item.label), `Retired ${item.label}.`, true)} />
              {item.correctionId ? (
                <>
                  <IconButton variant="secondary" size="sm" label={`Edit ${item.label}`} title="Edit" icon={<Settings size={15} />} onClick={() => open({ mode: "edit", item }, item.label)} />
                  <IconButton variant="secondary" size="sm" label={`Remove correction for ${item.label}`} title="Remove" icon={<Trash2 size={15} />} onClick={() => void run(api.removeCorrection(item.correctionId!), `Removed your change to ${item.label}.`)} />
                </>
              ) : (
                <IconButton variant="secondary" size="sm" label={`Hide ${item.label}`} title="Hide inference" icon={<X size={15} />} onClick={() => void run(api.dismissInference(item.id))} />
              )}
            </div>
          </article>
        ))}
      </div>
      {message && (
        <p className="refresh-status" role="status">
          {message.text}
          {message.undoId && <> <Button variant="secondary" size="sm" onClick={() => void run(api.removeCorrection(message.undoId!), "Restored.")}>Undo</Button></>}
        </p>
      )}
      <div className="inline-actions">
        <Button variant="secondary" icon={<Plus size={16} />} onClick={() => open({ mode: "add" })}>Add project</Button>
      </div>
      {retired.length > 0 && (
        <details>
          <summary>Retired ({retired.length})</summary>
          <div className="profile-items">
            {retired.map((item) => (
              <article key={item.id}>
                <div><strong>{item.label}</strong></div>
                <span className="provenance user"><LockKeyhole size={13} />user</span>
                <Button variant="secondary" size="sm" aria-label={`Restore ${item.label}`} onClick={() => void run(api.removeCorrection(item.correctionId ?? item.id), `Restored ${item.label}.`)}>Restore</Button>
              </article>
            ))}
          </div>
        </details>
      )}
      {form && (
        <Modal title={form.mode === "add" ? "Add project" : form.mode === "rename" ? `Rename ${form.target}` : `Edit ${form.item.label}`} onClose={() => setForm(undefined)}>
          <form className="stack-form" onSubmit={(event) => void submit(event)}>
            <TextField label="Project name" required maxLength={120} value={name} onChange={(event) => setName(event.target.value)} />
            {formError && <p className="error-message" role="alert">{formError}</p>}
            <div className="modal-actions"><Button variant="secondary" onClick={() => setForm(undefined)}>Cancel</Button><Button type="submit" variant="primary" disabled={saving}>Save project</Button></div>
          </form>
        </Modal>
      )}
    </section>
  );
}

function SettingsPage() {
  const { settings: resource, setCollectionEnabled } = useAppStatus();
  const browsers = useResource(() => api.browserProfiles(), []);
  const [settingsError, setSettingsError] = useState("");
  const [historyImportMessage, setHistoryImportMessage] = useState("");
  const [historyImportError, setHistoryImportError] = useState(false);
  const [historyImporting, setHistoryImporting] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState("");

  const guard = async (work: () => Promise<void>) => {
    setSettingsError("");
    try {
      await work();
    } catch (cause) {
      setSettingsError(errorMessage(cause));
    }
  };

  const patch = (settings: Partial<SettingsData>) => guard(async () => {
    resource.setData(await api.saveSettings(settings));
  });

  const deleteEverything = async () => {
    setDeleting(true);
    setDeleteError("");
    try {
      await api.deleteAllData();
      localStorage.removeItem("memoprism.setup-complete");
      window.location.hash = "";
      window.location.reload();
    } catch (cause) {
      setDeleteError(errorMessage(cause));
      setDeleting(false);
    }
  };

  const reimportHistory = async () => {
    setHistoryImporting(true);
    setHistoryImportError(false);
    setHistoryImportMessage("Re-importing the last 30 days of browser history…");
    try {
      await api.reimportChromeHistory();
      setHistoryImportMessage("Browser history imported.");
    } catch (cause) {
      setHistoryImportError(true);
      setHistoryImportMessage(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setHistoryImporting(false);
    }
  };

  return (
    <div className="page">
      <PageHeader eyebrow="Control & transparency" title="Settings" description="Every permission, data source, and external request remains visible and reversible." />
      <ResourceState {...resource}>
        {(settings) => (
          <div className="settings-grid">
            <ModelStatusPanel />
            <DiagnosticsSettings settings={settings} onSaved={resource.setData} />

            <section className="panel settings-card">
              <SettingsHeading icon={<Eye />} title="Collection" detail="Foreground app, window title, selected browser history, and editor workspace-change metadata." />
              <Toggle label="Collection active" detail="Collect local foreground activity and backfill selected browser and editor metadata." checked={settings.collectionStatus.enabled} onChange={(enabled) => void guard(() => setCollectionEnabled(enabled))} />
              <div className="permission-row capture-pause-row">
                <div><strong>Pause capture</strong><p>Same choices as the menu bar. “Until tomorrow” resumes at 06:00.</p></div>
                <CapturePauseControls />
              </div>
              <Toggle label="Behavioral guidance" detail="Break and focus suggestions; work-continuity guidance stays on." checked={settings.behavioralGuidanceEnabled} onChange={(behavioralGuidanceEnabled) => void patch({ behavioralGuidanceEnabled })} />
              <Toggle label="Launch at login" detail="Resume local collection after you sign in." checked={settings.launchAtLogin} onChange={(launchAtLogin) => void patch({ launchAtLogin })} />
              <Toggle label="Screen context (prototype)" detail="Read the text of the focused window through Accessibility and have the local model summarize it every 10 minutes. No video or images; password fields and excluded apps are never read, and raw text is deleted after summarizing." checked={settings.screenContextEnabled ?? false} onChange={(screenContextEnabled) => void patch({ screenContextEnabled })} />
              <Toggle label="Screen context: all displays" detail="Also read the window each other display shows, every 30 seconds, marked as visible but not focused. Anything left open on a second monitor is read, so use exclusions for apps like chat or mail." checked={settings.screenContextAllDisplays ?? false} disabled={!settings.screenContextEnabled} onChange={(screenContextAllDisplays) => void patch({ screenContextAllDisplays })} />
              <Toggle label="Git commits" detail="Read commit subjects, branch and changed file names from Git repositories your editor already has open. No diffs or file contents. Only your own commits from the last 14 days, checked every 10 minutes; turning it off stops collection, and stored commits follow normal retention and deletion." checked={settings.gitContextEnabled ?? false} onChange={(gitContextEnabled) => void patch({ gitContextEnabled })} />
              <div className="permission-row">
                <div><strong>Accessibility permission</strong><p>Required only for active window titles.</p></div>
                <span className={settings.collectionStatus.accessibilityGranted ? "status-ok" : "status-warn"}>{settings.collectionStatus.accessibilityGranted ? "Granted" : "Not granted"}</span>
                {!settings.collectionStatus.accessibilityGranted && <Button variant="secondary" size="sm" onClick={() => void api.requestAccessibility()}>Open prompt</Button>}
              </div>
              {settings.collectionStatus.degradedReasons.map((reason) => <p className="status-detail" key={reason}>{reason}</p>)}
              <p className="status-detail">While collection is active, Memoprism backfills new visits from selected browser profiles and reads metadata-only Local History indexes and Git working-tree paths from VS Code, Cursor, and Cortex Code workspaces. It never opens saved code snapshots or source contents.</p>
              {settings.collectionStatus.dataPath && <p className="status-detail">Local database: {settings.collectionStatus.dataPath}</p>}
            </section>

            <section className="panel settings-card">
              <SettingsHeading icon={<Inbox />} title="Agents" detail="Control the context connected agents may read." />
              <a className="ghost-button" href="#/agents">Sharing permissions and audit log <ChevronRight size={14} /></a>
              <Toggle label="Labs" detail="Show experimental Workflow Discovery and Predictions." checked={settings.labsEnabled ?? false} onChange={(labsEnabled) => void patch({ labsEnabled })} />
            </section>

            {settings.labsEnabled && <PredictionSettings
              enabled={settings.predictionExperimentEnabled}
              collectionEnabled={settings.collectionStatus.enabled}
              onToggle={(predictionExperimentEnabled) => patch({ predictionExperimentEnabled })}
            />}

            <section className="panel settings-card full-width">
              <SettingsHeading icon={<BarChart3 />} title="Browser profiles" detail="Select local Chrome, Brave, Edge, Arc, Vivaldi, Chromium, Firefox or Safari profiles for history import and continuous backfill." />
              <ResourceState {...browsers}>
                {(profiles) => (
                  <>
                    <BrowserProfileList
                      profiles={profiles}
                      savedIds={settings.selectedBrowserProfileIds}
                      onSaved={(selectedBrowserProfileIds) => resource.setData({ ...settings, selectedBrowserProfileIds })}
                    />
                    <div className="inline-actions">
                      <Button
                        variant="secondary"
                        disabled={historyImporting || settings.selectedBrowserProfileIds.length === 0}
                        loading={historyImporting}
                        icon={<Clock3 size={15} />}
                        onClick={() => void reimportHistory()}
                      >
                        {historyImporting ? "Re-importing…" : "Re-import browser history"}
                      </Button>
                    </div>
                    <p className="status-detail">Manual re-import reads the last 30 days and rebuilds your profile. While collection is active, new visits are also backfilled approximately every 30 seconds. Foreground app time still comes from live local collection because browser history durations are not reliable screen-time data.</p>
                    {historyImportMessage && (
                      <p className={historyImportError ? "error-message" : "success-message"}>
                        {!historyImportError && <Check size={14} />}
                        {historyImportMessage}
                      </p>
                    )}
                  </>
                )}
              </ResourceState>
            </section>

            <section className="panel settings-card full-width">
              <SettingsHeading icon={<ShieldCheck />} title="Exclusions" detail="Checked before anything is written: in live collection, browser history import, editor activity, and the browser extension." />
              <ExclusionsSettings settings={settings} onSaved={resource.setData} />
            </section>

            <section className="panel settings-card full-width danger-card">
              <SettingsHeading icon={<Trash2 />} title="Delete local Memoprism data" detail="Permanently removes local activity, profiles, corrections, recommendations, telemetry, settings, and any API keys earlier versions stored in Keychain." />
              <Button variant="destructive" onClick={() => setConfirmDelete(true)}>Delete everything</Button>
            </section>
            {settingsError && <p className="notice error full-width" role="alert">{settingsError}</p>}
          </div>
        )}
      </ResourceState>
      {confirmDelete && (
        <Modal title="Delete everything?" onClose={() => setConfirmDelete(false)}>
          <p className="modal-copy">This cannot be undone from within Memoprism. Local app data, learned workflows, sharing permissions, the agent audit log, legacy drafts, and any API keys earlier versions stored in Keychain will be removed.</p>
          {deleteError && <p className="error-message" role="alert">{deleteError}</p>}
          <div className="modal-actions"><Button variant="secondary" disabled={deleting} onClick={() => setConfirmDelete(false)}>Cancel</Button><Button variant="destructive" disabled={deleting} loading={deleting} icon={deleting ? <Trash2 size={14} /> : undefined} onClick={() => void deleteEverything()}>Delete permanently</Button></div>
        </Modal>
      )}
    </div>
  );
}

function formatAccuracy(value?: number): string {
  return value === undefined ? "—" : formatPercentage(value * 100);
}

function PredictionSettings({
  enabled,
  collectionEnabled,
  onToggle,
}: {
  enabled: boolean;
  collectionEnabled: boolean;
  onToggle: (enabled: boolean) => Promise<void>;
}) {
  const dashboard = useResource(() => api.predictionsDashboard(), []);
  const history = useResource(() => api.predictionHistory(), []);
  const [generating, setGenerating] = useState(false);
  const [message, setMessage] = useState("");

  const generate = async () => {
    setGenerating(true);
    setMessage("Generating from sanitized recent context…");
    try {
      await api.generatePredictions();
      await Promise.all([dashboard.reload(), history.reload()]);
      setMessage("Prediction set generated and stored locally.");
    } catch (cause) {
      setMessage(cause instanceof Error ? cause.message : "Could not generate predictions.");
    } finally {
      setGenerating(false);
    }
  };

  return (
    <section className="panel settings-card full-width prediction-settings">
      <SettingsHeading icon={<Sparkles />} title="Prediction experiment" detail="Opt in to local shadow-mode predictions of likely next work. Default is off." />
      <Toggle
        label="Prediction experiment"
        detail="Creates predictions at a limited cadence while collection is active. Model-based candidates use the on-device model when it is ready. Memoprism never acts automatically."
        checked={enabled}
        onChange={(next) => void onToggle(next)}
      />
      {!enabled ? (
        <div className="prediction-disabled" role="status">
          <LockKeyhole size={16} />
          <span><strong>Experiment disabled</strong><small>No new prediction sets are generated or shown on Now.</small></span>
        </div>
      ) : !collectionEnabled ? (
        <div className="prediction-disabled" role="status">
          <Pause size={16} />
          <span><strong>Collection is paused</strong><small>Prediction generation waits until collection is active again.</small></span>
        </div>
      ) : (
        <div className="inline-actions">
          <Button variant="secondary" disabled={generating} loading={generating} icon={<Sparkles size={15} />} onClick={() => void generate()}>
            {generating ? "Generating…" : "Generate now"}
          </Button>
        </div>
      )}
      {message && <p className="status-detail" role="status">{message}</p>}

      <div className="prediction-debug-heading">
        <strong>Local prediction history</strong>
        <small>Technical-alpha evaluation</small>
      </div>
      {dashboard.loading || history.loading ? (
        <div className="prediction-inline-state"><Spinner size={16} /> Loading local prediction history…</div>
      ) : dashboard.error || history.error ? (
        <div className="prediction-inline-state prediction-error">Couldn’t load prediction history: {dashboard.error || history.error}</div>
      ) : dashboard.data && history.data ? (
        <>
          <div className="prediction-stats" aria-label="Prediction statistics">
            <span><small>Total</small><strong>{dashboard.data.stats.totalPredictions}</strong></span>
            <span><small>Evaluated</small><strong>{dashboard.data.stats.evaluatedPredictions}</strong></span>
            <span><small>Matched</small><strong>{dashboard.data.stats.matched}</strong></span>
            <span><small>Partial</small><strong>{dashboard.data.stats.partial}</strong></span>
            <span><small>Missed</small><strong>{dashboard.data.stats.missed}</strong></span>
            <span><small>Provider top-1</small><strong>{formatAccuracy(dashboard.data.stats.providerTop1Accuracy)}</strong></span>
            <span><small>Baseline top-1</small><strong>{formatAccuracy(dashboard.data.stats.baselineTop1Accuracy)}</strong></span>
            <span><small>Workflow top-1</small><strong>{formatAccuracy(dashboard.data.stats.workflowTop1Accuracy)}</strong></span>
            <span><small>High-confidence</small><strong>{formatAccuracy(dashboard.data.stats.highConfidenceAccuracy)}</strong></span>
            <span><small>Positive feedback</small><strong>{formatAccuracy(dashboard.data.stats.userPositiveFeedbackRate)}</strong></span>
          </div>
          {dashboard.data.stats.calibration?.some((bin) => bin.count > 0) && (
            <div className="calibration" aria-label="Confidence calibration">
              <strong>Calibration</strong>
              <small>Stated confidence compared with how often predictions actually matched.</small>
              <div className="calibration-rows">
                {dashboard.data.stats.calibration.map((bin) => (
                  <div key={bin.label} className="calibration-row">
                    <span>{bin.label}</span>
                    <span className="calibration-bar" aria-hidden="true">
                      <i className="stated" style={{ width: `${Math.round((bin.meanConfidence ?? 0) * 100)}%` }} />
                      <i className="observed" style={{ width: `${Math.round((bin.observedAccuracy ?? 0) * 100)}%` }} />
                    </span>
                    <span>{bin.count ? `${percent(bin.observedAccuracy)} matched · ${bin.count} evaluated` : "No data"}</span>
                  </div>
                ))}
              </div>
            </div>
          )}
          {history.data.length ? (
            <div className="prediction-history" role="table" aria-label="Prediction history">
              <div className="prediction-history-row heading" role="row">
                <span>Time</span><span>Prediction</span><span>Confidence</span><span>Outcome</span><span>Match</span><span>Source</span><span>Feedback</span>
              </div>
              {history.data.slice(0, 8).map((prediction) => (
                <div className="prediction-history-row" role="row" key={prediction.id}>
                  <time dateTime={new Date(prediction.createdAt * 1000).toISOString()}>{formatPredictionTime(prediction.createdAt)}</time>
                  <strong>{prediction.intent}</strong>
                  <span>{Math.round(prediction.confidence * 100)}%</span>
                  <span>{prediction.evaluationStatus}</span>
                  <span>{prediction.matchScore === undefined ? "—" : formatPercentage(prediction.matchScore * 100)}</span>
                  <span>{prediction.source}</span>
                  <span>{prediction.userFeedback ?? "—"}</span>
                </div>
              ))}
            </div>
          ) : <p className="status-detail">No prediction records yet.</p>}
        </>
      ) : null}
    </section>
  );
}

function ProfileAvatar({ profile }: { profile: BrowserProfile }) {
  const [broken, setBroken] = useState(false);
  if (profile.avatarUrl && !broken) {
    return <img className="profile-avatar" src={profile.avatarUrl} alt="" onError={() => setBroken(true)} />;
  }
  const initial = Array.from(profile.name.trim())[0]?.toUpperCase() ?? "?";
  return (
    <span className="profile-avatar" aria-hidden="true" style={profile.color ? { background: profile.color, color: "#fff" } : undefined}>
      {initial}
    </span>
  );
}

function BrowserProfileList({
  profiles,
  savedIds,
  onSaved,
}: {
  profiles: BrowserProfile[];
  savedIds: string[];
  onSaved: (ids: string[]) => void;
}) {
  const [saving, setSaving] = useState(false);
  const [status, setStatus] = useState<{ tone: "ok" | "error"; text: string }>();
  const available = new Set(profiles.map((profile) => profile.id));
  // Only profiles the browser still has: one deleted there must not block changes.
  const selected = savedIds.filter((id) => available.has(id));
  const missing = savedIds.filter((id) => !available.has(id));

  const save = async (next: string[], success: string) => {
    setSaving(true);
    setStatus(undefined);
    try {
      await api.setBrowserProfiles(next);
      onSaved(next);
      setStatus({ tone: "ok", text: success });
    } catch (cause) {
      setStatus({ tone: "error", text: errorMessage(cause) });
    } finally {
      setSaving(false);
    }
  };

  const change = (next: string[], changed: { profiles: BrowserProfile[]; checked: boolean; group?: BrowserGroup }) => {
    const subject = changed.group
      ? `${changed.profiles.length} ${changed.group.name} profile${changed.profiles.length === 1 ? "" : "s"}`
      : changed.profiles[0]?.name ?? "profile";
    const plural = changed.profiles.length > 1;
    void save(
      // Keep ids for profiles missing from disk out of the saved selection.
      next.filter((id) => available.has(id)),
      changed.checked
        ? `Added ${subject}. New visits are imported within a minute while collection is on; choose Re-import to load ${plural ? "their" : "its"} last 30 days.`
        : `Removed ${subject}. Memoprism stops importing ${plural ? "their" : "its"} history; visits already imported expire with the rest of your activity.`,
    );
  };

  return (
    <>
      <div aria-busy={saving}>
        <BrowserProfileGroups
          profiles={profiles}
          selected={selected}
          disabled={saving}
          onChange={change}
          renderLabel={(profile) => <span className="profile-label"><ProfileAvatar profile={profile} />{profile.name} <span className={`support-badge ${profile.support}`}>{profile.support}</span></span>}
          renderDescription={(profile) => <>{profile.path}<code className="profile-id">ID: {profile.id}</code></>}
        />
      </div>
      {missing.length > 0 && (
        <div className="missing-profiles" role="note">
          <span>{missing.length === 1 ? "A previously selected profile" : `${missing.length} previously selected profiles`} no longer exist{missing.length === 1 ? "s" : ""} in their browser ({missing.join(", ")}). Memoprism skips {missing.length === 1 ? "it" : "them"}.</span>
          {selected.length > 0 && (
            <Button variant="secondary" size="sm" disabled={saving} onClick={() => void save(selected, "Removed profiles that no longer exist in their browser.")}>Clear missing</Button>
          )}
        </div>
      )}
      {status && (status.tone === "ok"
        ? <p className="success-message" role="status"><Check size={14} />{status.text}</p>
        : <p className="error-message" role="alert">{status.text}</p>)}
    </>
  );
}

export default App;
