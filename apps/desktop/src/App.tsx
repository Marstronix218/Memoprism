import {
  Activity,
  ArrowUpRight,
  BarChart3,
  Brain,
  Check,
  ChevronRight,
  Clock3,
  Command,
  Eye,
  FileCode2,
  FlaskConical,
  FolderOpen,
  Inbox,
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
import { FormEvent, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import "./App.css";
import "./pages/projects.css";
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
import { useResource } from "./hooks/useResource";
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
import { PersonalFactsSection, usePersonalFacts } from "./components/PersonalFacts";
import { ThreadRecapLine } from "./components/ProjectMemory";
import { AlertDialog } from "@/components/ui/dialog";
import { CloseNotice } from "./components/CloseNotice";
import { UndoBar } from "./components/UndoBar";
import { offerUndo } from "./lib/undo";
import { CREATE_PROJECT_EVENT, CreateProjectDialog, PROJECT_DESCRIPTION_LIMIT, PROJECT_NAME_LIMIT, requestCreateProject } from "./components/projects/projectShared";
import { SidebarProjects } from "./components/projects/SidebarProjects";
import { ProjectsPage } from "./pages/ProjectsPage";
import { ProjectWorkspace } from "./pages/ProjectWorkspace";
import { SearchPage } from "./pages/SearchPage";
import { discardUnsavedChanges, hasUnsavedChanges, isProjectRoute, parseProjectRoute, parseSearchRoute, projectHref } from "./lib/routes";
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
// point, to the user's projects, to what Memoprism knows and shares, Labs and settings.
// The Projects entry renders as the sidebar's project list; ⌘3 opens All projects.
const navigation = [
  { to: "/dashboard", label: "Now", icon: LayoutDashboard, group: "Home" },
  { to: "/search", label: "Search", icon: Search, group: "Home" },
  { to: "/projects", label: "Projects", icon: FolderOpen, group: "Projects" },
  { to: "/profile", label: "Memory", icon: Brain, group: "Context" },
  { to: "/agents", label: "Agents", icon: Share2, group: "Context" },
  { to: "/workflows", label: "Workflows", icon: WorkflowIcon, group: "Context" },
  { to: "/activity", label: "Activity", icon: Activity, group: "Context" },
  { to: "/discovery", label: "Workflow Discovery", icon: FlaskConical, group: "Labs", labs: true },
  { to: "/settings", label: "Settings", icon: Settings, group: "System" },
];
const UNLABELED_GROUPS = new Set(["Home", "Context", "System"]);
const LABS_ROUTES = new Set(["/discovery", "/knowledge"]);

function visibleNavigation(labs: boolean) {
  return navigation.filter((item) => labs || !item.labs);
}

/** The window itself scrolls, so a new page or setup step would start where the last one was left. */
function useScrollToTop(place: string | number) {
  useLayoutEffect(() => {
    document.documentElement.scrollTop = 0;
  }, [place]);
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

function AppShell({ route: hashRoute }: { route: HashRoute }) {
  const { route, pending, leave, stay } = hashRoute;
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [creatingProject, setCreatingProject] = useState(false);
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

  useEffect(() => {
    const open = () => setCreatingProject(true);
    window.addEventListener(CREATE_PROJECT_EVENT, open);
    return () => window.removeEventListener(CREATE_PROJECT_EVENT, open);
  }, []);

  const projectRoute = parseProjectRoute(route);
  const searchRoute = parseSearchRoute(route);
  const path = searchRoute ? "/search" : route;
  useScrollToTop(path);
  const page = projectRoute ? <ProjectWorkspace key={projectRoute.projectId} projectId={projectRoute.projectId} tab={projectRoute.tab} /> : {
    "/dashboard": <NowPage />,
    "/search": <SearchPage query={searchRoute?.query} projectId={searchRoute?.projectId} />,
    "/projects": <ProjectsPage unassigned={<UnassignedWork />} />,
    "/workflows": <WorkflowsPage />,
    "/discovery": <DiscoveryPage threadContexts={(dashboard) => deriveThreads(dashboard).map(makeThreadContext)} />,
    "/knowledge": <KnowledgePage />,
    "/agents": <AgentsPage />,
    "/activity": <ActivityPage />,
    "/profile": <ProfilePage />,
    "/settings": <SettingsPage />,
  }[path];

  return (
    <div className="app-shell">
      <Sidebar route={path} onOpenPalette={() => setPaletteOpen(true)} />
      <main className="main-stage" id="main">
        {!isDesktopRuntime() && <div className="demo-banner">Browser preview · sample data · controls do not change your Mac</div>}
        {LABS_ROUTES.has(route) && !labs ? <EmptyState title="Labs is off" detail="Enable Labs in Settings to use Workflow Discovery." /> : page}
      </main>
      <McpApprovals />
      <UndoBar />
      <CloseNotice />
      {paletteOpen && <CommandPalette commands={commands} onClose={() => setPaletteOpen(false)} />}
      {creatingProject && <CreateProjectDialog onClose={() => setCreatingProject(false)} />}
      <AlertDialog
        open={pending !== undefined}
        onOpenChange={(open) => { if (!open) stay(); }}
        title="Discard unsaved changes?"
        description="You have edits on this project that haven't been saved. Leaving now discards them."
        confirmLabel="Discard changes"
        cancelLabel="Keep editing"
        danger
        onConfirm={leave}
        onCancel={stay}
      />
    </div>
  );
}

function useCommands(): PaletteCommand[] {
  const { settings, setCollectionEnabled, setCapturePause, refreshContext, projects } = useAppStatus();
  const collecting = settings.data?.collectionStatus.enabled ?? false;
  const captureMode = useCaptureSummary().mode;
  const activeProjects = useMemo(() => (projects.data ?? []).filter((project) => project.status === "active"), [projects.data]);
  return useMemo(() => [
    ...navigation.filter((item) => item.to !== "/discovery" || settings.data?.labsEnabled).map((item, index) => ({
      id: `go-${item.label.toLowerCase()}`,
      label: item.to === "/projects" ? "All projects" : `Go to ${item.label}`,
      group: "Navigate",
      hint: index < 9 ? `⌘${index + 1}` : undefined,
      keywords: item.to === "/projects" ? "projects list archived suggested unassigned threads" : undefined,
      run: () => { window.location.hash = item.to; },
    })),
    {
      id: "create-project",
      label: "Create project",
      group: "Projects",
      keywords: "new add project",
      run: () => requestCreateProject(),
    },
    ...activeProjects.map((project) => ({
      id: `project-${project.id}`,
      label: `Go to project: ${project.name}`,
      group: "Projects",
      keywords: project.aliases.join(" "),
      run: () => { window.location.hash = projectHref(project.id); },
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
  ], [collecting, captureMode, setCollectionEnabled, setCapturePause, refreshContext, settings.data?.labsEnabled, activeProjects]);
}

// Knowledge has no sidebar entry (it is a tab inside Workflow Discovery) but stays routable.
const validRoutes = new Set([...navigation.map(({ to }) => to), ...LABS_ROUTES]);
/** Old routes that now live elsewhere: Threads became All projects. */
const REDIRECTS: Record<string, string> = { "/threads": "/projects" };

function routeFromHash(): string {
  const candidate = window.location.hash.slice(1);
  if (REDIRECTS[candidate]) return REDIRECTS[candidate];
  // Search keeps its query and project scope (#/search?q=…&project=…).
  if (parseSearchRoute(candidate)) return candidate;
  return validRoutes.has(candidate) || isProjectRoute(candidate) ? candidate : "/dashboard";
}

interface HashRoute {
  route: string;
  /** A route the user tried to open while edits were unsaved. */
  pending?: string;
  leave: () => void;
  stay: () => void;
}

function useHashRoute(): HashRoute {
  const [route, setRoute] = useState(routeFromHash);
  const [pending, setPending] = useState<string>();
  const current = useRef(route);
  current.current = route;

  useEffect(() => {
    const syncRoute = () => {
      const next = routeFromHash();
      if (next !== current.current && hasUnsavedChanges()) {
        // Put the address back and ask first; replaceState fires no hashchange.
        window.history.replaceState(null, "", `#${current.current}`);
        setPending(next);
        return;
      }
      if (window.location.hash.slice(1) !== next) window.history.replaceState(null, "", `#${next}`);
      setRoute(next);
    };
    window.addEventListener("hashchange", syncRoute);
    // Ask now lives in Now; old #/ask and #/assistant links land there too, and #/threads opens All projects.
    if (window.location.hash.slice(1) !== routeFromHash()) {
      window.history.replaceState(null, "", `#${routeFromHash()}`);
    }
    return () => window.removeEventListener("hashchange", syncRoute);
  }, []);

  const leave = useCallback(() => {
    if (pending === undefined) return;
    discardUnsavedChanges();
    setPending(undefined);
    window.location.hash = pending;
  }, [pending]);
  const stay = useCallback(() => setPending(undefined), []);

  return { route, pending, leave, stay };
}

function SetupWizard({ onComplete }: { onComplete: () => void }) {
  const [step, setStep] = useState(0);
  const [selectedProfiles, setSelectedProfiles] = useState<string[]>([]);
  const [collectionEnabled, setCollectionEnabled] = useState(true);
  const [permissionBusy, setPermissionBusy] = useState(false);
  const [permissionMessage, setPermissionMessage] = useState("");
  const [titlesGranted, setTitlesGranted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [progress, setProgress] = useState("");
  const [connect, setConnect] = useState(false);
  const [setup, setSetup] = useState<McpClientSetup>();
  const [projectName, setProjectName] = useState("");
  const [projectDescription, setProjectDescription] = useState("");
  const [projectError, setProjectError] = useState("");
  const [creatingProject, setCreatingProject] = useState(false);
  const [firstProject, setFirstProject] = useState<string>();
  const { settings, mcp, setCollectionEnabled: saveCollectionChoice } = useAppStatus();
  const browsers = useResource(() => api.browserProfiles(), []);
  const titlesAllowed = titlesGranted || (settings.data?.collectionStatus.accessibilityGranted ?? false);

  useScrollToTop(step);

  const steps = ["Collection", "Exclusions", "First project", "Local model", "Connect agent"];
  const PROJECT_STEP = 2;

  // Optional: a project the user names now; Skip moves on without one.
  const createFirstProject = async (event: FormEvent) => {
    event.preventDefault();
    if (!projectName.trim()) {
      setProjectError("Give the project a name, or skip this step.");
      return;
    }
    setCreatingProject(true);
    setProjectError("");
    try {
      const project = await api.createProject(projectName.trim(), projectDescription.trim() || undefined);
      setFirstProject(project.name);
      setStep(PROJECT_STEP + 1);
    } catch (cause) {
      setProjectError(errorMessage(cause));
    } finally {
      setCreatingProject(false);
    }
  };

  const requestPermission = async () => {
    setPermissionBusy(true);
    setPermissionMessage("");
    try {
      const granted = await api.requestAccessibility();
      setTitlesGranted(granted);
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
          <h1>Memoprism gets to know you. You decide what it shares.</h1>
          <p>Memoprism suggests short facts about you, such as “Planning a trip to Tokyo”. You say yes or no, and only a yes is shared with the AI apps you let read your profile.</p>
          <h2>What it records</h2>
          <p>App names, times and durations, on this Mac. Never screenshots, audio, keystrokes or your clipboard. Never the contents of pages or documents either, unless you turn on Screen context in Settings.</p>
          <p className="setup-skip">Memoprism is downloading its on-device model (about 2.5 GB) from Hugging Face in the background. None of your data is sent.</p>
          <h2>Window titles <span className="setup-optional">Optional</span></h2>
          <p>Titles show what you were reading or writing, not only which app was open. Most facts come from them and from browser history. macOS asks for Accessibility permission. Without it, Memoprism still records which apps you use.</p>
          <Button variant="secondary" className="setup-action" disabled={permissionBusy} loading={permissionBusy} onClick={() => void requestPermission()}>Open macOS permission prompt</Button>
          {permissionMessage && <p className="setup-permission-note" role="status">{permissionMessage}</p>}
          <h2>Browser profiles <span className="setup-optional">Optional</span></h2>
          <p>The pages you visited can bring your first facts sooner. Memoprism reads up to 90 days of history to build your first profile, then keeps only the last 30. You can leave these unselected.</p>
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
        {step === PROJECT_STEP && <div className="setup-content narrow">
          <div className="setup-icon"><FolderOpen size={30} /></div>
          <h1>Create your first project.</h1>
          <p>A project keeps related work together, so you can pick it back up and give an AI the right context. Memoprism also suggests projects as it notices your work.</p>
          {firstProject ? (
            <p className="setup-permission-note" role="status"><Check size={14} aria-hidden="true" /> Created {firstProject}. You'll find it under Projects.</p>
          ) : (
            <form id="setup-project-form" className="stack-form" noValidate onSubmit={(event) => void createFirstProject(event)}>
              <TextField label="Project name" maxLength={PROJECT_NAME_LIMIT} value={projectName} onChange={(event) => { setProjectName(event.target.value); setProjectError(""); }} placeholder="Thesis, Client portal, Home renovation…" />
              <TextArea label="What are you working on?" optional maxLength={PROJECT_DESCRIPTION_LIMIT} minRows={2} value={projectDescription} onChange={(event) => setProjectDescription(event.target.value)} hint="A sentence or two. You can add more later." />
              {projectError && <p className="error-message" role="alert">{projectError}</p>}
            </form>
          )}
          <p className="setup-skip">Optional. You can create projects any time.</p>
        </div>}
        {step === 3 && <ModelSetupStep />}
        {step === 4 && <div className="setup-content narrow">
          <div className="setup-icon"><Inbox size={30} /></div>
          <h1>Connect an AI agent.</h1>
          <p>Choose which context Claude Desktop, Claude Code, Cursor or Codex may read. Every agent needs your approval to connect, and you can revoke access at any time.</p>
          <Button variant="secondary" disabled={busy} onClick={() => setConnect(true)}>Connect an agent</Button>
          <p className="setup-skip">Optional. You can connect one later from Agents.</p>
          <div className="setup-review">
            <h2>Ready to start</h2>
            <p>{selectedProfiles.length ? `${selectedProfiles.length} browser profile${selectedProfiles.length === 1 ? "" : "s"} selected for history import.` : "No past browser history will be imported."} Your exclusions apply before collection starts.</p>
            {!selectedProfiles.length && !titlesAllowed && <p>Without window titles or browser history, expect few facts about you. You can turn on either one later in Settings.</p>}
            <Checkbox label="Start collecting app activity" description="Build context as you work. You can pause anytime from the sidebar." checked={collectionEnabled} onChange={(event) => setCollectionEnabled(event.target.checked)} disabled={busy} />
            <p>{collectionEnabled || selectedProfiles.length ? "Once there’s enough activity, Memoprism links it to your projects and suggests new ones." : "You’ll start with capture off. You can turn it on later from the sidebar."}</p>
          </div>
          {progress && <p className="setup-progress-note" role="status"><Spinner size={14} /> {progress}</p>}
          {message && <p className="error-message" role="alert">{message}</p>}
        </div>}
        <footer className="setup-footer">
          <Button variant="secondary" disabled={step === 0 || busy} onClick={() => setStep((value) => value - 1)}>Back</Button>
          <span>{step + 1} of {steps.length}</span>
          {step === PROJECT_STEP && !firstProject
            ? <div className="setup-footer-actions">
                <Button variant="ghost" disabled={creatingProject} onClick={() => { setProjectError(""); setStep((value) => value + 1); }}>Skip</Button>
                <Button type="submit" form="setup-project-form" variant="primary" disabled={creatingProject} loading={creatingProject}>Create project</Button>
              </div>
            : step < steps.length - 1
            ? <Button variant="primary" disabled={step === 1 && !settings.data} iconRight={<ChevronRight size={15} />} onClick={() => setStep((value) => value + 1)}>Continue</Button>
            : <Button variant="primary" disabled={busy} loading={busy} icon={<Check size={15} />} onClick={() => void finish()}>Finish setup</Button>}
        </footer>
      </section>
      {connect && <ConnectWizard onClose={() => setConnect(false)} onCreated={(value) => { setSetup(value); setConnect(false); void mcp.reload(); }} />}
      {setup && <SetupSnippet setup={setup} onClose={() => setSetup(undefined)} />}
      <McpApprovals />
      <CloseNotice />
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
        {groups.map((group) => group === "Projects" ? <SidebarProjects key={group} route={route} /> : (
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

/** What a topic marked "needs review" means; nothing needs fixing. */
function ThreadReview() {
  return (
    <div className="thread-review" aria-label="Why this needs review">
      <strong>Why “needs review”?</strong>
      <p>This topic only shows up in activity older than 7 days. Nothing needs fixing: if you return to it, it becomes active again; otherwise it drops off this list on its own.</p>
    </div>
  );
}

/**
 * All projects' "Unassigned work": local topic threads that belong to no project,
 * with their evidence. Topic threads carry no work-session id, so there is no
 * "Assign to project" here until the backend exposes one.
 */
function UnassignedWork() {
  const [range, setRange] = useState<RangeKey>("7d");
  const resource = useResource(() => api.dashboard(range), [range], `dashboard:${range}`);
  const [selectedId, setSelectedId] = useState<string>();
  const threads = (resource.data ? deriveThreads(resource.data) : []).filter((thread) => thread.origin === "topic");
  return (
    <section className="projects-section unassigned-work" aria-labelledby="unassigned-title">
      <div className="projects-section-head">
        <div>
          <h2 id="unassigned-title">Unassigned work</h2>
          <p>Activity Memoprism grouped by topic but couldn't place in a project. Review the evidence before treating it as intent.</p>
        </div>
        <RangePicker value={range} onChange={setRange} />
      </div>
      <ResourceState {...resource}>
        {() => threads.length ? (
          <ul className="unassigned-list">
            {threads.map((thread) => {
              const open = thread.id === selectedId;
              return (
                <li key={thread.id} className={open ? "is-open" : undefined}>
                  <button type="button" className="unassigned-row" aria-expanded={open} onClick={() => setSelectedId(open ? undefined : thread.id)}>
                    <ChevronRight size={15} aria-hidden="true" className="unassigned-chevron" />
                    <span className="unassigned-title">{thread.title}</span>
                    <span className="unassigned-meta">
                      {thread.status === "discovered" ? "needs review · " : ""}{thread.lastActiveAt ? formatTime(thread.lastActiveAt) : "No activity seen"} · {threadMeasure(thread)}
                    </span>
                  </button>
                  {open && (
                    <div className="unassigned-detail">
                      <ThreadRecapLine thread={thread} />
                      {thread.status === "discovered" && <ThreadReview />}
                      <EvidenceRail events={thread.events} />
                      {thread.status !== "discovered" && <a className="now-link" href="#/dashboard" onClick={() => localStorage.setItem("memoprism.selected-thread", thread.id)}>Continue in Now <ArrowUpRight size={14} aria-hidden="true" /></a>}
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        ) : <p className="projects-empty">Everything Memoprism saw in this range belongs to a project.</p>}
      </ResourceState>
    </section>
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

/** Profile sections are personal; the projects section holds only older name-based project corrections. */
const PROJECTS_SECTION = "projects";

/** Inferred sections whose items can become facts about the user. */
const FACT_SECTIONS = new Set(["interests", "skills", "patterns"]);

const PROVENANCE_WORDS: Record<ProfileItem["provenance"], string> = { user: "Added by you", inferred: "Inferred", observed: "Observed" };

function ProvenanceBadge({ item }: { item: ProfileItem }) {
  return (
    <span className={`provenance ${item.provenance}`}>
      {item.provenance === "user" ? <LockKeyhole size={13} /> : item.provenance === "observed" ? <Eye size={13} /> : <Sparkles size={13} />}
      {PROVENANCE_WORDS[item.provenance]}
    </span>
  );
}

/**
 * Memory: what Memoprism keeps about the person, not a project. About you,
 * facts you approved for agents, what you told it, what it inferred (confirm
 * into a fact, or hide), and links to each
 * project's own memory, which lives on the project's Context tab.
 */
function ProfilePage() {
  const resource = useResource(() => api.profile(), [], "profile");
  const facts = usePersonalFacts();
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

  // Re-derives the summary and inferences with the on-device model; corrections stay authoritative.
  const refresh = async () => {
    setRefreshing(true);
    setRefreshMessage("Updating what Memoprism understands…");
    try {
      await api.refreshProfile();
      await Promise.all([resource.reload(), facts.reload()]);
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

  /** A removal that can be taken back for a few seconds. */
  const remove = (work: Promise<ProfileData>, message: string) => {
    mutate(work.then((profile) => {
      offerUndo(profile.undoId, message, resource.reload);
      return profile;
    }));
  };

  // Confirming an inference moves it to Facts about you, the one place facts are approved.
  const confirm = (item: ProfileItem) => mutate(api.confirmProfileItem(item.id).then(async (profile) => { await facts.reload(); return profile; }));

  const openForm = (item?: ProfileItem) => {
    setEditingId(item?.id);
    setLabel(item?.label ?? "");
    setDescription(item?.description ?? "");
    setFormError("");
    setShowForm(true);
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
    <div className="page memory-page">
      <PageHeader
        eyebrow="Personal memory"
        title="What Memoprism remembers about you"
        description="Who you are and how you work, from what you told Memoprism and what it noticed. Agents you allow see only the facts and decisions you approve and the notes you wrote. Each project keeps its own memory."
        actions={(
          <div className="inline-actions">
            <Button variant="secondary" icon={<RefreshCw size={16} className={refreshing ? "spin" : ""} />} disabled={refreshing} onClick={() => void refresh()}>Refresh understanding</Button>
            <Button variant="primary" icon={<Plus size={16} />} onClick={() => openForm()}>Add a note about you</Button>
          </div>
        )}
      />
      {refreshMessage && <p className="refresh-status" role="status">{refreshMessage}</p>}
      {error && <p className="notice error" role="alert">{error}</p>}
      <ResourceState {...resource}>
        {(profile) => {
          const personal = profile.sections.filter((section) => section.id !== PROJECTS_SECTION);
          const told = personal.flatMap((section) => section.items.filter((item) => item.provenance === "user"));
          const projectCorrections = profile.sections.find((section) => section.id === PROJECTS_SECTION)?.items.filter((item) => item.correctionId) ?? [];
          const learned = personal
            .map((section) => ({ ...section, items: section.items.filter((item) => item.provenance !== "user") }))
            .filter((section) => section.items.length);
          return (
            <div className="memory-layout">
              <section className="memory-section" aria-labelledby="memory-about-title">
                <div className="memory-section-head">
                  <h2 id="memory-about-title">About you</h2>
                  <div className="inline-actions">
                    <Button variant="ghost" size="sm" icon={<Pencil size={14} />} onClick={() => { setSummaryDraft(profile.summary); setFormError(""); setShowSummaryForm(true); }}>Edit summary</Button>
                    {profile.summary && <Button variant="ghost" size="sm" onClick={() => remove(api.saveProfileSummary(""), "Cleared your summary.")}>Clear</Button>}
                  </div>
                </div>
                <p className={`memory-summary${profile.summary ? "" : " is-quiet"}`}>{profile.summary || "No summary yet. Refresh understanding after some activity, or write one yourself."}</p>
                <p className="memory-section-note">Not shared with agents.</p>
              </section>

              <PersonalFactsSection facts={facts} />

              <section className="memory-section" aria-labelledby="memory-told-title">
                <div className="memory-section-head">
                  <h2 id="memory-told-title">Things you've told Memoprism</h2>
                </div>
                <p className="memory-section-note">Always treated as true, and never overwritten by inference. Agents you allow to read your profile can read these notes.</p>
                {told.length || projectCorrections.length ? (
                  <div className="profile-items">
                    {told.map((item) => (
                      <article key={item.id}>
                        <div>
                          <strong>{item.label}</strong>
                          {item.description && <p>{item.description}</p>}
                        </div>
                        <ProvenanceBadge item={item} />
                        <div className="row-actions">
                          <IconButton variant="secondary" size="sm" label={`Edit note: ${item.label}`} title="Edit" icon={<Pencil size={15} />} onClick={() => openForm(item)} />
                          <IconButton variant="secondary" size="sm" label={`Remove note: ${item.label}`} title="Remove" icon={<Trash2 size={15} />} onClick={() => remove(api.removeCorrection(item.id), `Removed “${item.label}”.`)} />
                        </div>
                      </article>
                    ))}
                    {projectCorrections.map((item) => (
                      <article key={item.id}>
                        <div>
                          <strong>{item.label}</strong>
                          <p>{item.description ?? "Project you named"}. Rename, archive or merge it in <a className="now-link" href="#/projects">Projects</a>.</p>
                        </div>
                        <ProvenanceBadge item={item} />
                        <div className="row-actions">
                          <IconButton variant="secondary" size="sm" label={`Remove correction for ${item.label}`} title="Remove" icon={<Trash2 size={15} />} onClick={() => remove(api.removeCorrection(item.correctionId!), `Removed “${item.label}”.`)} />
                        </div>
                      </article>
                    ))}
                  </div>
                ) : <p className="field-hint">Nothing yet. Add a note to tell Memoprism something it should always treat as true.</p>}
              </section>

              <section className="memory-section" aria-labelledby="memory-learned-title">
                <div className="memory-section-head">
                  <h2 id="memory-learned-title">What Memoprism has learned</h2>
                </div>
                <p className="memory-section-note">Not shared with agents. Confirm what's right to add it to Facts about you, which shares it with agents you allow to read your profile. Hide what isn't.</p>
                {learned.length ? learned.map((section) => (
                  <div key={section.id} className="memory-group">
                    <h3>{section.title}</h3>
                    <div className="profile-items">
                      {section.items.map((item) => (
                        <article key={item.id}>
                          <div>
                            <strong>{item.label}</strong>
                            {item.description && <p>{item.description}</p>}
                          </div>
                          <ProvenanceBadge item={item} />
                          {item.provenance === "inferred" ? (
                            <div className="row-actions">
                              {FACT_SECTIONS.has(section.id) && <IconButton variant="secondary" size="sm" label={`Confirm ${item.label}`} title="That's right" icon={<Check size={15} />} onClick={() => confirm(item)} />}
                              <IconButton variant="secondary" size="sm" label="Hide inference" title="Hide" icon={<X size={15} />} onClick={() => remove(api.dismissInference(item.id), `Hid “${item.label}”.`)} />
                            </div>
                          ) : <span />}
                        </article>
                      ))}
                    </div>
                  </div>
                )) : <p className="field-hint">Nothing inferred yet. Refresh understanding once Memoprism has seen some of your work.</p>}
              </section>
            </div>
          );
        }}
      </ResourceState>
      <ProjectMemoryLinks />
      {showForm && (
        <Modal title={editingId ? "Edit your note" : "Add a note about you"} onClose={() => setShowForm(false)}>
          <form className="stack-form" onSubmit={(event) => void submit(event)}>
            <TextField label="What should Memoprism know?" required value={label} onChange={(event) => setLabel(event.target.value)} placeholder="Privacy is more important to me than adding features" />
            <TextArea label="More detail (optional)" value={description} onChange={(event) => setDescription(event.target.value)} placeholder="This will always override automatic inference." />
            <p className="field-hint">Agents you allow to read your profile can read this.</p>
            {formError && <p className="error-message" role="alert">{formError}</p>}
            <div className="modal-actions"><Button variant="secondary" onClick={() => setShowForm(false)}>Cancel</Button><Button type="submit" variant="primary" disabled={saving}>Save</Button></div>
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

/** Project memory lives in each project's Context tab; Memory links there and says where something needs review. */
function ProjectMemoryLinks() {
  const { projects } = useAppStatus();
  const memory = useResource(() => api.projectMemory(), [], "project-memory");
  const active = (projects.data ?? []).filter((project) => project.status === "active").sort((a, b) => a.name.localeCompare(b.name));
  const conflicts = (project: { name: string; aliases: string[] }) => {
    const names = new Set([project.name, ...project.aliases].map((name) => name.trim().toLowerCase()));
    return (memory.data ?? [])
      .filter((entry) => [entry.project.name, ...entry.project.aliases].some((name) => names.has(name.trim().toLowerCase())))
      .flatMap((entry) => entry.items)
      .filter((item) => item.conflictsWith && ["current", "open"].includes(item.status)).length;
  };
  return (
    <section className="memory-section project-memory-links" aria-labelledby="project-memory-links-title">
      <div className="memory-section-head">
        <h2 id="project-memory-links-title">Project memory</h2>
      </div>
      <p className="memory-section-note">Project memory now lives in each project. Open a project's Context tab to review and correct what Memoprism learned and what agents reported.</p>
      {active.length ? (
        <ul className="project-memory-link-list">
          {active.map((project) => {
            const review = conflicts(project);
            return (
              <li key={project.id}>
                <a href={projectHref(project.id, "context")} title={project.name}>
                  <span>{project.name}</span>
                  <ChevronRight size={15} aria-hidden="true" />
                </a>
                {review > 0 && <small className="project-memory-review">{review} to review</small>}
              </li>
            );
          })}
        </ul>
      ) : <p className="field-hint">No projects yet. <a className="now-link" href="#/projects">Open All projects</a></p>}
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
