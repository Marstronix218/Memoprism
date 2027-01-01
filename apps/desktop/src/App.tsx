import {
  Activity,
  ArrowUpRight,
  BarChart3,
  Check,
  ChevronRight,
  CircleCheck,
  CircleDot,
  Clock3,
  CornerDownRight,
  Eye,
  FileCode2,
  FlaskConical,
  FolderOpen,
  GitCommitHorizontal,
  Globe2,
  Inbox,
  Info,
  LayoutDashboard,
  Lightbulb,
  LockKeyhole,
  Pause,
  ScanText,
  Search,
  Settings,
  Share2,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
  Telescope,
  Trash2,
  UserRound,
  Workflow as WorkflowIcon,
  X,
} from "lucide-react";
import { FormEvent, type ReactNode, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import "./App.css";
import "./pages/projects.css";
import "./pages/activity.css";
import "./pages/settings.css";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { Checkbox } from "@/components/ui/checkbox";
import { BrowserProfileGroups, type BrowserGroup } from "@/components/BrowserProfileGroups";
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
  RangePicker,
  ResourceState,
  Segmented,
  SettingsHeading,
  Toggle,
} from "./components/ui";
import { useResource } from "./hooks/useResource";
import { useAppOpened } from "./hooks/useAppOpened";
import { useAutoRefresh } from "./hooks/useAutoRefresh";
import { ModelSetupStep, ModelStatusPanel } from "./components/LocalModel";
import { DayPicker } from "./components/DayPicker";
import { api, isDesktopRuntime } from "./lib/api";
import { percent } from "./lib/agentFormat";
import { domainFromUrl, formatDuration, formatPercentage, formatTime } from "./lib/format";
import {
  collapseRepeatedEvents,
  mergeScreenSegments,
  linkedMoment,
  nearestEntryIndex,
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
import { ThreadRecapLine } from "./components/ProjectMemory";
import { AlertDialog } from "@/components/ui/dialog";
import { CloseNotice } from "./components/CloseNotice";
import { UndoBar } from "./components/UndoBar";
import { UpdateNotice, UpdateSettings } from "./components/Updates";
import { updateDisclosure } from "./lib/updates";
import { CREATE_PROJECT_EVENT, CreateProjectDialog, PROJECT_DESCRIPTION_LIMIT, PROJECT_NAME_LIMIT, requestCreateProject } from "./components/projects/projectShared";
import { SidebarProjects } from "./components/projects/SidebarProjects";
import { ProfilePage } from "./pages/ProfilePage";
import { ProjectsPage } from "./pages/ProjectsPage";
import { ProjectWorkspace } from "./pages/ProjectWorkspace";
import { SearchPage } from "./pages/SearchPage";
import { discardUnsavedChanges, hasUnsavedChanges, isProjectRoute, parseActivityRoute, parseProjectRoute, parseSearchRoute, projectHref } from "./lib/routes";
import { commitDetails, editorFilePath, makeThreadContext } from "./lib/activityDetails";
import { WorkflowsPage } from "./pages/WorkflowsPage";
import { AppStatusProvider, useAppStatus } from "./state/AppStatus";
import { AccountAccess, AccountSettings } from "./components/AccountAccess";
import type {
  ActivityEvent,
  BrowserProfile,
  DashboardData,
  McpClientSetup,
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
// point and the profile, to the user's projects, to what is shared, Labs and settings.
// Projects opens All projects; its toggle lists the active ones under it, closed at first.
const navigation = [
  { to: "/dashboard", label: "Now", icon: LayoutDashboard, group: "Home" },
  { to: "/profile", label: "About you", icon: UserRound, group: "Home" },
  { to: "/search", label: "Search", icon: Search, group: "Home" },
  { to: "/projects", label: "Projects", icon: FolderOpen, group: "Projects" },
  { to: "/agents", label: "AI apps", icon: Share2, group: "Context" },
  { to: "/activity", label: "Activity", icon: Activity, group: "Context" },
  { to: "/workflows", label: "Workflows", icon: WorkflowIcon, group: "Labs", labs: true },
  { to: "/discovery", label: "Workflow Discovery", icon: FlaskConical, group: "Labs", labs: true },
  { to: "/settings", label: "Settings", icon: Settings, group: "System" },
];
const UNLABELED_GROUPS = new Set(["Home", "Projects", "Context", "System"]);
const LABS_ROUTES = new Set(["/workflows", "/discovery", "/knowledge"]);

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
  return <AccountAccess><ActivatedApp /></AccountAccess>;
}

function ActivatedApp() {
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
  useAppOpened();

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
  const activityRoute = parseActivityRoute(route);
  const path = searchRoute ? "/search" : activityRoute ? "/activity" : route;
  useScrollToTop(path);
  const page = projectRoute ? <ProjectWorkspace key={projectRoute.projectId} projectId={projectRoute.projectId} tab={projectRoute.tab} /> : {
    "/dashboard": <NowPage />,
    "/search": <SearchPage query={searchRoute?.query} projectId={searchRoute?.projectId} />,
    "/projects": <ProjectsPage unassigned={<UnassignedWork />} />,
    "/workflows": <WorkflowsPage />,
    "/discovery": <DiscoveryPage threadContexts={(dashboard) => deriveThreads(dashboard).map(makeThreadContext)} />,
    "/knowledge": <KnowledgePage />,
    "/agents": <AgentsPage />,
    "/activity": <ActivityPage at={activityRoute?.at} />,
    "/profile": <ProfilePage />,
    "/settings": <SettingsPage />,
  }[path];

  return (
    <div className="app-shell">
      <Sidebar route={path} onOpenPalette={() => setPaletteOpen(true)} />
      <main className="main-stage" id="main">
        {!isDesktopRuntime() && <div className="demo-banner">Browser preview · sample data · controls do not change your Mac</div>}
        {LABS_ROUTES.has(route) && !labs ? <EmptyState title="Labs is off" detail="Turn on Labs in Settings, under Advanced, to use this." /> : page}
      </main>
      <McpApprovals listed={path === "/agents"} />
      <UndoBar />
      <UpdateNotice />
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
      label: "Ask about your work",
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
    ...(settings.data?.labsEnabled ? [{
      id: "rescan",
      label: "Rescan workflows",
      group: "Labs",
      keywords: "mine discover patterns",
      run: async () => {
        await api.rescanWorkflows();
        await refreshContext();
        window.location.hash = "/workflows";
      },
    }] : []),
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
  // Activity keeps the moment a link points at (#/activity?at=…).
  if (parseActivityRoute(candidate)) return candidate;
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
  const [setup, setSetup] = useState<McpClientSetup[]>();
  const [projectName, setProjectName] = useState("");
  const [projectDescription, setProjectDescription] = useState("");
  const [projectError, setProjectError] = useState("");
  const [creatingProject, setCreatingProject] = useState(false);
  const [firstProject, setFirstProject] = useState<string>();
  const { settings, mcp, setCollectionEnabled: saveCollectionChoice } = useAppStatus();
  const browsers = useResource(() => api.browserProfiles(), []);
  const titlesAllowed = titlesGranted || (settings.data?.collectionStatus.accessibilityGranted ?? false);

  useScrollToTop(step);

  const steps = ["Collection", "Exclusions", "First project", "Local model", "Review"];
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
        <div key={step} className="setup-body" role="region" aria-label={`${steps[step]} setup`} tabIndex={0}>
          {step === 0 && <div className="setup-content setup-collection">
            <h1>Find what you were working on.</h1>
            <p>Find a page you saw, pick up a project or prepare a brief for your AI. Search runs on this Mac.</p>
            <div className="setup-privacy-summary">
              <ShieldCheck size={20} aria-hidden="true" />
              <p>Memoprism records app names, times and durations on this Mac. It never records screenshots, audio, keystrokes or your clipboard. Page and document text stays out unless you turn on Screen context in Settings.</p>
            </div>
            <div className="setup-choices">
              <section className="setup-choice" aria-labelledby="setup-titles-title">
                <h2 id="setup-titles-title">Window titles <span className="setup-optional">Optional</span></h2>
                <p>Use macOS Accessibility to remember page and document titles. Memoprism reads window text only if you enable Screen context later.</p>
                <Button variant="secondary" className="setup-action" disabled={permissionBusy} loading={permissionBusy} onClick={() => void requestPermission()}>Open macOS permission prompt</Button>
                {permissionMessage && <p className="setup-permission-note" role="status">{permissionMessage}</p>}
                <small>You can continue with app names only.</small>
              </section>
              <section className="setup-choice" aria-labelledby="setup-browsers-title">
                <h2 id="setup-browsers-title">Browser profiles <span className="setup-optional">Optional</span></h2>
                <p>Find past pages right away. Memoprism reads up to 90 days of history to build your first profile, then keeps only the last 30. Only profiles you select are imported.</p>
                <ResourceState {...browsers}>{(profiles) => <div className="setup-browser-groups">
                  <BrowserProfileGroups
                    profiles={profiles}
                    selected={selectedProfiles}
                    onChange={(next) => setSelectedProfiles(next)}
                    renderLabel={(profile) => <span className="profile-label"><ProfileAvatar profile={profile} />{profile.name}</span>}
                    renderDescription={(profile) => profile.note ? undefined : SUPPORT_WORDS[profile.support]}
                  />
                </div>}</ResourceState>
              </section>
            </div>
            <details className="setup-sharing-details">
              <summary>You decide what AI apps get</summary>
              <p>Memoprism suggests short facts about you, such as “Planning a trip to Tokyo”. You say yes or no, and only a yes is shared with the AI apps you let read your profile. You review each app's access before it connects.</p>
            </details>
            <p className="setup-download-note">The local model downloads from Hugging Face (about 2.5 GB). No activity is sent. Search works during download.</p>
          </div>}
          {step === 1 && <div className="setup-content">
            <h1>Choose what stays out.</h1>
            <ResourceState {...settings}>{(value) => <ExclusionsSettings settings={value} onSaved={settings.setData} />}</ResourceState>
          </div>}
          {step === PROJECT_STEP && <div className="setup-content narrow">
            <div className="setup-icon"><FolderOpen size={30} /></div>
            <h1>Create your first project.</h1>
            <p>A project keeps related work together, so you can pick it back up and give an AI the background it needs. Memoprism also suggests projects as it notices your work.</p>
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
          {step === 4 && <div className="setup-content setup-final">
            <h1>Review your choices</h1>
            <div className="setup-review">
              <Checkbox label="Start collecting app activity" description={collectionEnabled ? "You can pause anytime from the sidebar." : "Capture will stay off until you turn it on in the sidebar."} checked={collectionEnabled} onChange={(event) => setCollectionEnabled(event.target.checked)} disabled={busy} />
              <p>{selectedProfiles.length ? `${selectedProfiles.length} browser profile${selectedProfiles.length === 1 ? "" : "s"} selected for history import.` : "No past browser history will be imported."} Your exclusions apply before collection starts.</p>
              {!selectedProfiles.length && !titlesAllowed && <p>Without window titles or browser history, expect few facts about you. You can turn on either one later in Settings.</p>}
              <p ref={updateDisclosure}>About once a day, Memoprism asks memoprism.com for a new version. The site sees your IP address. You can turn this off in Settings.</p>
            </div>
            <h2>Connect an AI app.</h2>
            <p>Optional. Every connection needs your approval. Choose what Claude, Codex or Cursor may read. You can connect later or revoke access under AI apps.</p>
            <Button variant="secondary" disabled={busy} onClick={() => setConnect(true)}>Connect an AI app</Button>
            {progress && <p className="setup-progress-note" role="status"><Spinner size={14} /> {progress}</p>}
            {message && <p className="error-message" role="alert">{message}</p>}
          </div>}
        </div>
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
      {setup && <SetupSnippet setups={setup} onClose={() => setSetup(undefined)} />}
      <McpApprovals />
      <CloseNotice />
    </div>
  );
}

function Sidebar({ route, onOpenPalette }: { route: string; onOpenPalette: () => void }) {
  const { settings, mcp } = useAppStatus();
  const items = visibleNavigation(settings.data?.labsEnabled ?? false);
  // An open project belongs to Projects, so that entry stays highlighted.
  const activeRoute = route === "/knowledge" ? "/discovery" : isProjectRoute(route) ? "/projects" : route;
  const badges: Record<string, number | undefined> = { "/agents": mcp.data?.pending.length || undefined };
  const groups = [...new Set(items.map((item) => item.group))];

  return (
    <aside className="sidebar">
      <div className="brand-lockup">
        <LogoMark />
        <div className="brand-name">Memoprism <span className="beta-badge">Beta</span></div>
      </div>

      <nav className="sidebar-nav" aria-label="Primary navigation">
        {groups.map((group) => (
          <div className={`nav-group${group === "Projects" ? " sidebar-projects" : ""}`} key={group}>
            {!UNLABELED_GROUPS.has(group) && <span className="nav-group-label">{group}</span>}
            {items.filter((item) => item.group === group).map(({ to, label, icon: Icon }) => (
              <a key={to} href={`#${to}`} className={`nav-link${activeRoute === to ? " active" : ""}`} aria-current={route === to ? "page" : activeRoute === to ? "true" : undefined}>
                <Icon size={18} aria-hidden="true" />
                <span>{label}</span>
                {badges[to] !== undefined && <span className="nav-badge" title="Requests waiting for you">{badges[to]}</span>}
              </a>
            ))}
            {group === "Projects" && <SidebarProjects route={route} />}
          </div>
        ))}
      </nav>

      <div className="sidebar-spacer" />

      <button type="button" className="palette-hint" onClick={onOpenPalette}>
        <span>Command menu</span> <Kbd keys={["mod", "K"]} />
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
    <section className="attention-suggestions" aria-label="Suggestions">
      <div className="attention-block-head">
        <h3>From your recent activity</h3>
        <small>Guesses, not conclusions · dismiss anything that doesn’t fit</small>
      </div>
      <div className="suggestion-cards">
        {visible.map((recommendation) => (
          <article className="suggestion-card" key={recommendation.id}>
            <div className="suggestion-body">
              <div className="suggestion-kind">
                <span className="suggestion-icon" aria-hidden="true"><Lightbulb size={16} /></span>
                <span>Next step</span>
                <button type="button" className="suggestion-dismiss" disabled={pendingId === recommendation.id} aria-label={`Dismiss ${recommendation.title}`} title="Dismiss" onClick={() => void dismiss(recommendation)}><X size={15} aria-hidden="true" /></button>
              </div>
              <h4>{recommendation.title}</h4>
              <p>{recommendation.body}</p>
              <Button variant="ghost" size="sm" className="suggestion-feedback" disabled={pendingId === recommendation.id} onClick={() => void dismiss(recommendation, "not-relevant")}>Not relevant</Button>
            </div>
            <details className="suggestion-why"><summary><ChevronRight size={14} aria-hidden="true" />Why Memoprism suggested this</summary><p>{recommendation.evidence}</p></details>
          </article>
        ))}
        {insights.map((insight) => (
          <article className="suggestion-card is-pattern" key={insight.id}>
            <div className="suggestion-body">
              <div className="suggestion-kind">
                <span className="suggestion-icon" aria-hidden="true"><BarChart3 size={16} /></span>
                <span>Pattern · {insight.metric}</span>
              </div>
              <h4>{insight.title}</h4>
              <p>{insight.description}</p>
            </div>
            <details className="suggestion-why"><summary><ChevronRight size={14} aria-hidden="true" />Why Memoprism noticed this</summary><p>{insight.evidence}</p></details>
          </article>
        ))}
      </div>
      {message && <p className="action-message" role="status">{message}</p>}
    </section>
  );
}

const USAGE_SHOWN = 8;
/** The backend sends at most this many rows; shares are still of the whole total. */
const USAGE_LIMIT = 25;

/** Time per app or site, longest first. One hue: the length and the numbers carry the meaning. */
function UsageBars({ title, subtitle, items, kind }: { title: string; subtitle: string; items: UsageSlice[]; kind: "app" | "site" }) {
  const [all, setAll] = useState(false);
  const shown = all ? items : items.slice(0, USAGE_SHOWN);
  return (
    <section className={`usage-card is-${kind}`} aria-label={title}>
      <h3>{title}</h3>
      <p>{subtitle}</p>
      {items.length ? (
        <ul className="usage-bars">
          {shown.map((item) => (
            <li key={item.name}>
              <span className="usage-name">{item.name}{item.detail && <small>{item.detail}</small>}</span>
              <strong>{formatDuration(item.seconds)}</strong>
              <span className="usage-share">{formatPercentage(item.percentage)}</span>
              <span className="usage-bar" aria-hidden="true"><i style={{ width: `${item.percentage}%` }} /></span>
            </li>
          ))}
        </ul>
      ) : <p className="usage-none">No time recorded for these dates.</p>}
      {items.length > USAGE_SHOWN && (
        <Button variant="ghost" size="sm" aria-expanded={all} onClick={() => setAll(!all)}>{all ? "Show fewer" : `Show ${items.length - USAGE_SHOWN} more`}</Button>
      )}
      {all && items.length >= USAGE_LIMIT && <p className="usage-limit">Only the {USAGE_LIMIT} with the most time are listed.</p>}
    </section>
  );
}

function EvidenceRail({ events }: { events: ActivityEvent[] }) {
  return (
    <div className="evidence-rail">
      <EditorChangeSummary events={events} />
      <details open>
        <summary className="evidence-heading"><Eye size={16} /><span>Why this thread?</span><small>Seen on this Mac</small><ChevronRight size={15} /></summary>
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
        }) : <p className="evidence-empty">This topic is Memoprism's guess from several signals. There is no single moment to show for these dates.</p>}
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
 * "Unassigned work" on Projects while no project is active: local topic threads,
 * with their evidence. Topics are only built then (work_threads.rs). Topic threads carry no work-session id, so there is no
 * "Assign to project" here until the backend exposes one.
 */
function UnassignedWork() {
  const [range, setRange] = useState<RangeKey>("7d");
  const resource = useResource(() => api.dashboard(range), [range], `dashboard:${range}`);
  const [selectedId, setSelectedId] = useState<string>();
  const threads = resource.data ? deriveThreads(resource.data).filter((thread) => thread.origin === "topic") : [];
  return (
    <section className="projects-section unassigned-work" aria-labelledby="unassigned-title">
      <div className="projects-section-head">
        <div>
          <h2 id="unassigned-title">Unassigned work</h2>
          <p>Activity Memoprism grouped by topic, outside any project. These are guesses: check what's behind one before relying on it.</p>
        </div>
        {/* Topics always look back at least 7 days, so there is no "Today" here. */}
        <Segmented label="Date range" value={range} onChange={setRange} options={[{ value: "7d", label: "7 days" }, { value: "30d", label: "30 days" }]} />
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
        ) : (
          <p className="projects-empty">
            No topic had enough activity in the last {range === "7d" ? 7 : 30} days to list here.{" "}
            <a className="now-link" href="#/activity">See everything recorded</a>
          </p>
        )}
      </ResourceState>
    </section>
  );
}

const RANGE_WORDS: Partial<Record<ActivityRange, string>> = { today: "since midnight today", "7d": "in the last 7 days", "30d": "in the last 30 days" };

/** `at`: an ISO timestamp from a link; its local day opens at the nearest row. */
function ActivityPage({ at }: { at?: string }) {
  const linked = useMemo(() => linkedMoment(at), [at]);
  // The timeline shows one local day at a time; only Attention sums over longer spans.
  const todayKey = dayKey(new Date());
  const dayRange = (day: string): ActivityRange => (day === todayKey ? "today" : `day:${day}`);
  const [range, setRange] = useState<ActivityRange>(() => (linked === undefined ? "today" : dayRange(dayKey(new Date(linked)))));
  const [attentionRange, setAttentionRange] = useState<RangeKey>("today");
  const selectedDay = range === "today" ? todayKey : range.slice(4);
  /** The linked moment still to show; picking another day drops it. */
  const [focusAt, setFocusAt] = useState<number>();
  const pickDay = (day: string) => {
    setFocusAt(undefined);
    setRange(dayRange(day));
  };
  const [tab, setTab] = useState<"timeline" | "attention" | "screen">("timeline");
  const [query, setQuery] = useState("");
  const [visibleCount, setVisibleCount] = useState(ACTIVITY_PAGE_SIZE);
  useLayoutEffect(() => {
    setFocusAt(linked);
    if (linked === undefined) return;
    setTab("timeline");
    setQuery("");
    setRange(dayRange(dayKey(new Date(linked))));
    // A new link applies once; later day changes are the user's.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [linked]);
  // Results carry the day they were asked for, so one day's rows never show under another's date.
  const resource = useResource(async () => ({ day: selectedDay, events: await api.activity(range) }), [range, selectedDay], undefined, { dropWithdrawn: true });
  const events = resource.data?.day === selectedDay ? resource.data.events : undefined;
  const summary = useResource(() => api.dashboard(attentionRange), [attentionRange], `dashboard:${attentionRange}`);
  const filtered = useMemo(
    () => events?.filter((event) => `${event.appName} ${event.windowTitle} ${event.pageTitle} ${event.searchQuery} ${event.topic}`.toLowerCase().includes(query.toLowerCase())),
    [events, query],
  );
  const screen = useResource(async () => ({ day: selectedDay, segments: (await api.screenContext(range)).segments }), [range, selectedDay], undefined, { dropWithdrawn: true });
  const daySegments = screen.data?.day === selectedDay ? screen.data.segments : undefined;
  // The collectors keep writing in the background; keep the open timeline current.
  useAutoRefresh(() => {
    void resource.reload();
    void screen.reload();
  }, TIMELINE_REFRESH_MS, tab === "timeline");
  const entries = useMemo(() => collapseRepeatedEvents(filtered ?? []), [filtered]);
  const items = useMemo(() => {
    const since = rangeStartSeconds(range);
    const segments = (daySegments ?? []).filter((segment) => segment.endedAt >= since && segmentMatches(segment, query));
    return mergeScreenSegments(entries, segments);
  }, [entries, daySegments, range, query]);
  useEffect(() => setVisibleCount(ACTIVITY_PAGE_SIZE), [range, query]);
  const focusIndex = focusAt !== undefined && !query && dayKey(new Date(focusAt)) === selectedDay ? nearestEntryIndex(entries, focusAt) : -1;
  const focusId = entries[focusIndex]?.event.id;
  // Enough pages to include the linked row.
  const rowLimit = Math.max(visibleCount, Math.ceil((focusIndex + 1) / ACTIVITY_PAGE_SIZE) * ACTIVITY_PAGE_SIZE);
  const visibleItems = takeActivityRows(items, rowLimit);
  const shownRows = Math.min(rowLimit, entries.length);
  const scrolledTo = useRef<number>(undefined);
  // Summaries load on their own and push rows down, so scroll once they are in.
  const settled = daySegments !== undefined || (screen.error !== undefined && !screen.loading);
  useEffect(() => {
    if (focusAt === undefined) scrolledTo.current = undefined;
    if (focusAt === undefined || focusId === undefined || !settled || tab !== "timeline" || scrolledTo.current === focusAt) return;
    scrolledTo.current = focusAt;
    document.querySelector(".activity-row.is-linked")?.scrollIntoView({ block: "center" });
  }, [focusAt, focusId, settled, tab]);
  const hasMore = shownRows < entries.length;
  return (
    <div className="page activity-page">
      <PageHeader
        eyebrow="What was recorded"
        title="Your local timeline"
        description="The apps, pages and file saves Memoprism recorded. Cards marked Screen context are summaries written on this Mac, so check them against the rows below."
        actions={tab === "timeline" ? <DayPicker value={selectedDay} onChange={pickDay} /> : tab === "attention" ? <RangePicker value={attentionRange} onChange={setAttentionRange} /> : undefined}
      />
      <div className="activity-views">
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
          <div className="attention-title"><h2>Attention summary</h2><small>{summary.data ? `Where your time went ${RANGE_WORDS[summary.data.range] ?? ""} · ` : ""}not a productivity score</small></div>
          <ResourceState {...summary}>
            {(data) => (
              <>
              <div className="usage-cards">
                <UsageBars kind="app" title="Application attention" subtitle="Total time each app was in front, and its share of all app time" items={data.appUsage} />
                <UsageBars kind="site" title="Web attention" subtitle="Share of the time spent on websites, including imported browser history" items={data.siteUsage} />
              </div>
              <SuggestionSection recommendations={data.recommendations} insights={data.insights} />
              </>
            )}
          </ResourceState>
        </section>
      ) : (
        <>
          <div className="activity-tools">
            <TextField className="activity-filter" prefix={<Search size={16} aria-hidden="true" />} aria-label="Filter activity" autoComplete="off" spellCheck={false} value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Filter apps, pages, or topics" />
            <span className="activity-kept"><LockKeyhole size={14} aria-hidden="true" /> Stored locally for 30 days</span>
          </div>
          <section className="activity-day">
            <SavedFiles events={filtered ?? []} />
            <ResourceState data={events} error={resource.error} loading={resource.loading || !resource.error} reload={resource.reload}>
              {() => (
                <>
                  {entries.some(({ event }) => event.source === "history") && (
                    <p className="history-note"><Info size={14} aria-hidden="true" /><span>Times on “history” rows come from your browser: how long a page stayed open, even in the background. Visits over 12 hours, or with no time from the browser, show “visited”.</span></p>
                  )}
                  {!events?.length && !items.length && !query
                    ? <EmptyState title="Nothing recorded on this day" detail="Memoprism keeps activity for 30 days, so older days are empty." />
                    : <ActivityList items={visibleItems} events={filtered ?? []} linkedId={focusId} />}
                  {hasMore && (
                    <div className="activity-more">
                      <span>Showing {shownRows} of {entries.length} rows</span>
                      <Button variant="secondary" size="sm" onClick={() => setVisibleCount(rowLimit + ACTIVITY_PAGE_SIZE)}>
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

/** A screen summary over the timeline rows that started inside its window. The model wrote it, so it says so. */
function ScreenSummaryRow({ segment }: { segment: ScreenSegment }) {
  const from = formatTime(new Date(segment.startedAt * 1000).toISOString());
  const to = formatTime(new Date(segment.endedAt * 1000).toISOString());
  return (
    <article className="summary-row" aria-label={`Screen context ${from}–${to}`}>
      <time>{to}</time>
      <span className="moment-node is-summary" aria-hidden="true"><ScanText size={15} /></span>
      <div className="summary-card">
        <small className="summary-kind">Screen context · {from}–{to}</small>
        <strong>{segment.title}</strong>
        <p>{segment.summary}</p>
        {segment.actions.length > 0 && <ul>{segment.actions.map((action) => <li key={action}>{action}</li>)}</ul>}
        <small className="summary-author">Summary written by the model on this Mac</small>
      </div>
    </article>
  );
}

function ActivityRow({ entry, events, linked = false, hourStart = false }: { entry: TimelineEntry; events: ActivityEvent[]; linked?: boolean; hourStart?: boolean }) {
  const { event, count, durationSeconds, firstStartedAt } = entry;
  const appContext = codeActivityContext(event, events);
  const firstTime = formatTime(firstStartedAt);
  const lastTime = formatTime(event.startedAt);
  const path = editorFilePath(event);
  const form = event.source === "editor" ? " is-save" : event.source === "commit" ? " is-commit" : "";
  return (
    <article className={`activity-row${form}${hourStart ? " is-hour" : ""}${linked ? " is-linked" : ""}`} aria-current={linked || undefined}>
      <time title={count > 1 ? `${count} recorded events, ${firstTime}–${lastTime}` : undefined}>{lastTime}</time>
      {event.source === "editor" || event.source === "commit"
        ? <span className="moment-node" aria-hidden="true">{event.source === "editor" ? <FileCode2 size={15} /> : <GitCommitHorizontal size={15} />}</span>
        : <ActivityLogo event={event} />}
      <div className="moment-copy">
        <strong>{path || event.pageTitle || event.windowTitle || event.appName}</strong>
        <p>
          <span title={appContext?.title}>{event.appName}{appContext ? ` · ${appContext.label}` : ""}</span>
          <span>{activitySubtitle(event)}</span>
        </p>
      </div>
      <span className="moment-source">
        {event.source === "editor" ? "file save" : event.source === "commit" ? "Commit" : event.source}
        {count > 1 && <span className="moment-repeat" aria-label={`${count} recorded events`}> ×{count}</span>}
      </span>
      <span className="moment-measure">{activityMeasure({ ...event, durationSeconds })}</span>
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

/** The first row of each hour, whose time stands out as the marker for scanning. */
function hourStarts(items: TimelineItem[]): Set<string> {
  const starts = new Set<string>();
  let last: string | undefined;
  for (const item of items) {
    if (item.kind !== "activity") continue;
    const at = new Date(item.entry.event.startedAt);
    const hour = `${dayKey(at)} ${at.getHours()}`;
    if (hour !== last) starts.add(item.entry.event.id);
    last = hour;
  }
  return starts;
}

function ActivityList({ items, events, linkedId }: { items: TimelineItem[]; events: ActivityEvent[]; linkedId?: string }) {
  if (!items.length) return <EmptyState title="No matching activity" detail="Try a broader filter or another time range." />;
  const hours = hourStarts(items);
  const row = (entry: TimelineEntry) => <ActivityRow key={entry.event.id} entry={entry} events={events} linked={entry.event.id === linkedId} hourStart={hours.has(entry.event.id)} />;
  return (
    <div className="activity-rail">
      {groupTimelineItems(items).map((group) =>
        group.kind === "row" ? row(group.entry) : (
          <section className="summary-span" key={`screen-${group.segment.id}`}>
            <ScreenSummaryRow segment={group.segment} />
            {group.entries.map(row)}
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

/** The day's file saves in one line; the files themselves open below it. The timeline has a row for each save. */
function SavedFiles({ events }: { events: ActivityEvent[] }) {
  const files = summarizeEditorChanges(events);
  if (!files.length) return null;
  const saveCount = files.reduce((total, file) => total + file.saves, 0);
  return (
    <section className="saved-files" aria-label="Saved files">
      <span className="saved-files-icon" aria-hidden="true"><FileCode2 size={17} /></span>
      <div>
        <p className="saved-files-line"><strong>Saved files</strong><span>{files.length} file{files.length === 1 ? "" : "s"} · {saveCount} save{saveCount === 1 ? "" : "s"}</span></p>
        <p>File paths and save times only. Memoprism does not read code or compute line diffs.</p>
        <details>
          <summary><ChevronRight size={14} aria-hidden="true" />{files.length === 1 ? "Show the file" : "Show files"}</summary>
          <ul>
            {files.slice(0, 6).map((file) => (
              <li key={file.path}>
                <code>{file.path}</code>
                <small>{file.saves} save{file.saves === 1 ? "" : "s"} · {formatTime(file.lastSavedAt)}</small>
              </li>
            ))}
          </ul>
          {files.length > 6 && <small>+{files.length - 6} more file{files.length - 6 === 1 ? "" : "s"}</small>}
        </details>
      </div>
    </section>
  );
}

function activityMeasure(event: ActivityEvent): string {
  if (event.source === "commit") return "committed";
  // The browser gave no usable time for this visit.
  if (event.source === "history" && event.durationSeconds === 0) return "visited";
  return event.source === "editor" ? "saved" : formatDuration(event.durationSeconds);
}

function threadMeasure(thread: WorkThread): string {
  return thread.events.length > 0 && thread.events.every((event) => event.source === "editor")
    ? `${thread.editorSaves} saves`
    : formatDuration(thread.totalSeconds);
}

/** What the macOS permission is used for right now. It allows more than titles, so say what Memoprism reads. */
function accessibilityUse(settings: SettingsData): string {
  if (!settings.screenContextEnabled) return "Used only to read window titles. If you turn on Screen context, it's also used to read the text in your windows.";
  return `Used to read window titles and, because Screen context is on, the text in the window you're using${settings.screenContextAllDisplays ? " and in the window each other display shows" : ""}.`;
}

const SETTINGS_GROUPS = [
  { id: "recording", title: "Recording", icon: CircleDot },
  { id: "privacy", title: "Privacy", icon: ShieldCheck },
  { id: "advanced", title: "Advanced", icon: SlidersHorizontal },
] as const;
type SettingsGroupId = (typeof SETTINGS_GROUPS)[number]["id"];
const settingsGroupId = (id: SettingsGroupId) => `settings-${id}`;

/** Jumps within the page. Buttons, not #links: the hash is the app's route. */
function SettingsJump() {
  const [current, setCurrent] = useState<SettingsGroupId>("recording");
  useEffect(() => {
    const follow = () => {
      const atEnd = window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 2;
      const passed = SETTINGS_GROUPS.filter(({ id }) => (document.getElementById(settingsGroupId(id))?.getBoundingClientRect().top ?? Infinity) < 160);
      setCurrent(window.scrollY > 0 && atEnd ? "advanced" : passed[passed.length - 1]?.id ?? "recording");
    };
    window.addEventListener("scroll", follow, { passive: true });
    return () => window.removeEventListener("scroll", follow);
  }, []);
  const jump = (id: SettingsGroupId) => {
    const heading = document.getElementById(settingsGroupId(id));
    heading?.scrollIntoView({ block: "start" });
    heading?.focus({ preventScroll: true });
    setCurrent(id);
  };
  return (
    <nav className="settings-jump" aria-label="Settings sections">
      {SETTINGS_GROUPS.map(({ id, title, icon: Icon }) => (
        <button key={id} type="button" aria-current={current === id || undefined} onClick={() => jump(id)}><Icon size={15} aria-hidden="true" />{title}</button>
      ))}
    </nav>
  );
}

function SettingsGroup({ id, children }: { id: SettingsGroupId; children: ReactNode }) {
  const { title, icon: Icon } = SETTINGS_GROUPS.find((group) => group.id === id)!;
  return (
    <section className={`settings-part is-${id}`} aria-labelledby={settingsGroupId(id)}>
      <div className="settings-part-head">
        <span aria-hidden="true"><Icon size={20} /></span>
        <h2 id={settingsGroupId(id)} tabIndex={-1}>{title}</h2>
      </div>
      {children}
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
      setHistoryImportMessage(errorMessage(cause));
    } finally {
      setHistoryImporting(false);
    }
  };

  return (
    <div className="page settings-page">
      <PageHeader eyebrow="Your choices" title="Settings" description="What Memoprism records, what stays private, and the rest." />
      <ResourceState {...resource}>
        {(settings) => (
          <div className="settings-grid">
            <SettingsJump />
            <SettingsGroup id="recording">
              <section className="settings-card">
                <SettingsHeading icon={<Eye />} title="What gets recorded" detail={`App names, window titles, times, and the browser history you choose.${settings.screenContextEnabled ? " Screen context also keeps summaries of the text in your windows." : ""} It all stays on this Mac.`} />
                <div className="settings-rows">
                  <Toggle label="Record activity" detail="The app in front, its window title, and new visits from the browsers you chose." checked={settings.collectionStatus.enabled} onChange={(enabled) => void guard(() => setCollectionEnabled(enabled))} />
                  <div className="settings-row">
                    <div><strong>Pause capture</strong><p>Same choices as the menu bar. “Until tomorrow” resumes at 06:00.</p></div>
                    <CapturePauseControls />
                  </div>
                  <Toggle label="Launch at login" detail="Start recording again after you sign in." checked={settings.launchAtLogin} onChange={(launchAtLogin) => void patch({ launchAtLogin })} />
                  <div className="settings-linked">
                    <Toggle label="Screen context (prototype)" detail="Read the text of the focused window through Accessibility and have the local model summarize it every 10 minutes. No video or images; password fields and excluded apps are never read, and raw text is deleted after summarizing." checked={settings.screenContextEnabled ?? false} onChange={(screenContextEnabled) => void patch({ screenContextEnabled })} />
                    <div className="settings-follows">
                      <CornerDownRight size={16} aria-hidden="true" />
                      <Toggle label="Screen context: all displays" detail="Also read the window each other display shows, every 30 seconds, marked as visible but not focused. Anything left open on a second monitor is read, so use exclusions for apps like chat or mail." checked={settings.screenContextAllDisplays ?? false} disabled={!settings.screenContextEnabled} onChange={(screenContextAllDisplays) => void patch({ screenContextAllDisplays })} />
                    </div>
                  </div>
                  <Toggle label="Git commits" detail="Read commit subjects, branch and changed file names from Git repositories your editor already has open. No diffs or file contents. Only your own commits from the last 14 days, checked every 10 minutes; turning it off stops collection, and stored commits follow normal retention and deletion." checked={settings.gitContextEnabled ?? false} onChange={(gitContextEnabled) => void patch({ gitContextEnabled })} />
                  <div className={`settings-row settings-permission${settings.collectionStatus.accessibilityGranted ? " is-granted" : ""}`}>
                    <div><strong>Accessibility permission</strong><p>{accessibilityUse(settings)}</p></div>
                    <div className="settings-permission-state">
                      <span>{settings.collectionStatus.accessibilityGranted ? <CircleCheck size={16} aria-hidden="true" /> : <ShieldAlert size={16} aria-hidden="true" />}{settings.collectionStatus.accessibilityGranted ? "Granted" : "Not granted"}</span>
                      {!settings.collectionStatus.accessibilityGranted && <Button variant="secondary" size="sm" onClick={() => void api.requestAccessibility()}>Open prompt</Button>}
                    </div>
                    {settings.collectionStatus.degradedReasons.map((reason) => <p className="settings-permission-reason" key={reason}>{reason}</p>)}
                  </div>
                  <div className="settings-row settings-note">
                    <FileCode2 size={17} aria-hidden="true" />
                    <p>While recording is on, Memoprism also notes which files you saved in VS Code, Cursor and Cortex Code, and which files changed in Git. It never opens the files themselves.</p>
                  </div>
                </div>
              </section>

              <section className="settings-card">
                <SettingsHeading icon={<Globe2 />} title="Browser profiles" detail="Choose which browsers Memoprism reads page visits from: Chrome, Brave, Edge, Arc, Vivaldi, Chromium, Firefox or Safari." />
                <ResourceState {...browsers}>
                  {(profiles) => (
                    <>
                      <BrowserProfileList
                        profiles={profiles}
                        savedIds={settings.selectedBrowserProfileIds}
                        onSaved={(selectedBrowserProfileIds) => resource.setData({ ...settings, selectedBrowserProfileIds })}
                      />
                      <div className="settings-row settings-reimport">
                        <p>Re-importing reads the last 30 days and updates what Memoprism knows about you. While recording is on, new visits are added about every 30 seconds.</p>
                        <Button
                          variant="secondary"
                          size="sm"
                          disabled={historyImporting || settings.selectedBrowserProfileIds.length === 0}
                          loading={historyImporting}
                          icon={<Clock3 size={15} />}
                          onClick={() => void reimportHistory()}
                        >
                          {historyImporting ? "Re-importing…" : "Re-import browser history"}
                        </Button>
                      </div>
                      {historyImportMessage && (
                        <p className={historyImportError ? "error-message" : "success-message"} role={historyImportError ? "alert" : "status"}>
                          {!historyImportError && <Check size={14} />}
                          {historyImportMessage}
                        </p>
                      )}
                    </>
                  )}
                </ResourceState>
              </section>
            </SettingsGroup>

            <SettingsGroup id="privacy">
              <section className="settings-card">
                <SettingsHeading icon={<ShieldCheck />} title="Exclusions" detail="Apps, sites and times Memoprism never records. Checked before anything is saved." />
                <ExclusionsSettings tiles settings={settings} onSaved={resource.setData} />
              </section>

              <section className="settings-card">
                <SettingsHeading icon={<Inbox />} title="AI apps" detail="Choose what each connected app may read." />
                <a className="settings-row settings-link" href="#/agents">What AI apps can read, and what they asked for <ChevronRight size={16} aria-hidden="true" /></a>
              </section>

              <section className="settings-card settings-danger">
                <SettingsHeading icon={<Trash2 />} title="Delete local Memoprism data" detail="Permanently removes everything Memoprism stored: your activity, profile, facts, decisions, notes, projects and settings, and any API keys earlier versions stored in Keychain." />
                <Button variant="destructive" onClick={() => setConfirmDelete(true)}>Delete everything</Button>
              </section>
            </SettingsGroup>

            <SettingsGroup id="advanced">
              <AccountSettings />
              <UpdateSettings settings={settings} onSaved={resource.setData} />
              <ModelStatusPanel />
              <DiagnosticsSettings settings={settings} onSaved={resource.setData} />

              <section className="settings-card">
                <SettingsHeading icon={<FlaskConical />} title="Experiments" detail="Unfinished features. They can change or disappear." />
                <Toggle label="Labs" detail="Show unfinished features: Workflows, Workflow Discovery and Predictions." checked={settings.labsEnabled ?? false} onChange={(labsEnabled) => void patch({ labsEnabled })} />
              </section>

              {settings.labsEnabled && <PredictionSettings
                enabled={settings.predictionExperimentEnabled}
                collectionEnabled={settings.collectionStatus.enabled}
                onToggle={(predictionExperimentEnabled) => patch({ predictionExperimentEnabled })}
              />}
            </SettingsGroup>
            {settingsError && <p className="notice error full-width settings-error" role="alert">{settingsError}</p>}
          </div>
        )}
      </ResourceState>
      {confirmDelete && (
        <Modal title="Delete everything?" onClose={() => setConfirmDelete(false)}>
          <p className="modal-copy">This cannot be undone from within Memoprism. Local app data, learned workflows, sharing permissions, the record of what AI apps asked for, legacy drafts, and any API keys earlier versions stored in Keychain will be removed.</p>
          {deleteError && <p className="error-message" role="alert">{deleteError}</p>}
          <div className="modal-actions"><Button variant="secondary" disabled={deleting} onClick={() => setConfirmDelete(false)}>Cancel</Button><Button variant="destructive" disabled={deleting} loading={deleting} icon={deleting ? <Trash2 size={14} /> : undefined} onClick={() => void deleteEverything()}>Delete permanently</Button></div>
        </Modal>
      )}
    </div>
  );
}

/** Rust sends null for a rate with nothing to measure. */
function formatAccuracy(value?: number | null): string {
  return value == null ? "No data yet" : formatPercentage(value * 100);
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
      setMessage(errorMessage(cause));
    } finally {
      setGenerating(false);
    }
  };

  return (
    <section className="settings-card prediction-settings">
      <SettingsHeading icon={<Telescope />} title="Prediction experiment" detail="Opt in to local shadow-mode predictions of likely next work. Default is off." />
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
          <Button variant="secondary" disabled={generating} loading={generating} icon={<Telescope size={15} />} onClick={() => void generate()}>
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
        <div className="prediction-inline-state prediction-error">Couldn’t load prediction history: {dashboard.error || history.error} <Button variant="secondary" size="sm" onClick={() => { void dashboard.reload(); void history.reload(); }}>Try again</Button></div>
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
                  <span>{prediction.matchScore == null ? "—" : formatPercentage(prediction.matchScore * 100)}</span>
                  <span>{prediction.source}</span>
                  <span>{prediction.userFeedback ?? "—"}</span>
                </div>
              ))}
            </div>
          ) : <p className="status-detail">No prediction records yet.</p>}
          {history.data.length > 8 && <p className="status-detail">Only the newest 8 are listed.</p>}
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

/** Only what limits a profile is worth saying. */
const SUPPORT_WORDS: Partial<Record<BrowserProfile["support"], string>> = { "best-effort": "May miss some pages", unavailable: "Not available" };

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
          renderLabel={(profile) => <span className="profile-label"><ProfileAvatar profile={profile} />{profile.name}{SUPPORT_WORDS[profile.support] && <span className="support-badge">{SUPPORT_WORDS[profile.support]}</span>}</span>}
        />
      </div>
      {missing.length > 0 && (
        <div className="missing-profiles" role="note">
          <span>{missing.length === 1 ? "A previously selected profile" : `${missing.length} previously selected profiles`} no longer exist{missing.length === 1 ? "s" : ""} in their browser. Memoprism skips {missing.length === 1 ? "it" : "them"}.</span>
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
