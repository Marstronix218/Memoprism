import { AppWindow, Check, ChevronRight, Clock3, Globe2, HeartPulse, KeyRound, Landmark, Plus, ShieldCheck, X, type LucideIcon } from "lucide-react";
import { FormEvent, useState } from "react";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { TextField } from "@/components/ui/text-field";
import { TimePicker } from "@/components/ui/time-picker";
import { ToggleGroup } from "@/components/ui/toggle-group";
import { useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import {
  appLabel,
  describeDays,
  describeWindow,
  EXCLUSION_PRESETS,
  isOvernight,
  normalizeSiteInput,
  presetIsOn,
  sameWindow,
  timeToMinutes,
  WEEKDAYS,
  type ExclusionPreset,
} from "../lib/exclusions";
import type { ExclusionSpec, PurgeCounts, SettingsData, TimeWindow } from "../types";
import { errorMessage, Modal } from "./ui";

type ExclusionPatch = Pick<SettingsData, "excludedApps" | "excludedDomains" | "excludedTimeWindows">;

interface PendingPurge {
  spec: ExclusionSpec;
  description: string;
  counts: PurgeCounts;
}

const PRESET_ICONS: Record<string, LucideIcon> = { "password-managers": KeyRound, "password-sites": Globe2, banking: Landmark, health: HeartPulse };

function itemCount(count: number): string {
  return `${count} ${count === 1 ? "item" : "items"}`;
}

/**
 * Apps, sites and recurring times that are never recorded. Each change saves
 * at once; after adding one, matching data that is already stored can be
 * deleted too.
 */
export function ExclusionsSettings({
  settings,
  onSaved,
  tiles = false,
}: {
  settings: SettingsData;
  onSaved: (settings: SettingsData) => void;
  /** Settings shows the suggested groups as tiles; setup keeps its plain list. */
  tiles?: boolean;
}) {
  const recentApps = useResource(() => api.recentApps(), []);
  const [appInput, setAppInput] = useState("");
  const [siteInput, setSiteInput] = useState("");
  const [days, setDays] = useState<number[]>([1, 2, 3, 4, 5]);
  const [start, setStart] = useState("22:00");
  const [end, setEnd] = useState("07:00");
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState<{ tone: "ok" | "error"; text: string }>();
  const [pendingPurge, setPendingPurge] = useState<PendingPurge>();
  const [purging, setPurging] = useState(false);

  const apps = settings.excludedApps;
  const sites = settings.excludedDomains;
  const windows = settings.excludedTimeWindows ?? [];
  const lists: ExclusionPatch = { excludedApps: apps, excludedDomains: sites, excludedTimeWindows: windows };
  const normalizedSite = siteInput.trim() ? normalizeSiteInput(siteInput) : undefined;
  const startMinute = timeToMinutes(start);
  const endMinute = timeToMinutes(end);
  // A group that is on shows as one row, not as dozens of chips.
  const grouped = EXCLUSION_PRESETS.filter((preset) => presetIsOn(preset, settings));
  const inGroup = (kind: "apps" | "sites", value: string) => grouped.some((preset) => preset[kind].some((item) => item.toLowerCase() === value.toLowerCase()));
  const suggestions = (recentApps.data ?? [])
    .filter((name) => !apps.some((app) => app.toLowerCase() === name.toLowerCase()))
    .slice(0, 8);

  const save = async (patch: Partial<ExclusionPatch>, added?: Omit<PendingPurge, "counts">) => {
    setBusy(true);
    setStatus(undefined);
    try {
      onSaved(await api.saveSettings({ ...lists, ...patch }));
      if (!added) {
        setStatus({ tone: "ok", text: "Removed. Activity it covered can be recorded again." });
        return true;
      }
      const counts = await api.previewExclusionPurge(added.spec);
      if (counts.total > 0) {
        setPendingPurge({ ...added, counts });
      } else {
        setStatus({ tone: "ok", text: `${added.description}: excluded. Nothing already stored matches.` });
      }
      return true;
    } catch (cause) {
      setStatus({ tone: "error", text: errorMessage(cause) });
      return false;
    } finally {
      setBusy(false);
    }
  };

  const addApp = async (value: string) => {
    const name = value.trim().replace(/\.app$/i, "").trim();
    if (!name) {
      setStatus({ tone: "error", text: "Enter an app name." });
      return;
    }
    if (apps.some((app) => app.toLowerCase() === name.toLowerCase())) {
      setStatus({ tone: "error", text: `${name} is already excluded.` });
      return;
    }
    if (await save({ excludedApps: [...apps, name] }, { spec: { apps: [name] }, description: name })) {
      setAppInput("");
    }
  };

  const addSite = async (event: FormEvent) => {
    event.preventDefault();
    if (!normalizedSite) {
      setStatus({ tone: "error", text: "Enter a site such as example.com, or paste a full address." });
      return;
    }
    if (sites.includes(normalizedSite)) {
      setStatus({ tone: "error", text: `${normalizedSite} is already excluded.` });
      return;
    }
    if (await save(
      { excludedDomains: [...sites, normalizedSite] },
      { spec: { domains: [normalizedSite] }, description: normalizedSite },
    )) {
      setSiteInput("");
    }
  };

  const addPreset = (preset: ExclusionPreset) => {
    const missing = (have: string[], wanted: string[]) => wanted.filter((item) => !have.some((value) => value.toLowerCase() === item.toLowerCase()));
    return save(
      { excludedApps: [...apps, ...missing(apps, preset.apps)], excludedDomains: [...sites, ...missing(sites, preset.sites)] },
      { spec: { ...(preset.apps.length ? { apps: preset.apps } : {}), ...(preset.sites.length ? { domains: preset.sites } : {}) }, description: preset.label },
    );
  };

  const removePreset = (preset: ExclusionPreset) => {
    const other = grouped.filter((entry) => entry.id !== preset.id);
    const drop = (kind: "apps" | "sites") => (value: string) =>
      !preset[kind].some((item) => item.toLowerCase() === value.toLowerCase()) || other.some((entry) => entry[kind].includes(value));
    return save({ excludedApps: apps.filter(drop("apps")), excludedDomains: sites.filter(drop("sites")) });
  };

  const addWindow = async (event: FormEvent) => {
    event.preventDefault();
    if (days.length === 0) {
      setStatus({ tone: "error", text: "Choose at least one day." });
      return;
    }
    if (startMinute === null || endMinute === null) {
      setStatus({ tone: "error", text: "Enter a start and an end time." });
      return;
    }
    if (startMinute === endMinute) {
      setStatus({ tone: "error", text: "The start and end time must differ." });
      return;
    }
    const window: TimeWindow = { days: [...days].sort((left, right) => left - right), startMinute, endMinute };
    if (windows.some((existing) => sameWindow(existing, window))) {
      setStatus({ tone: "error", text: "That time window already exists." });
      return;
    }
    await save(
      { excludedTimeWindows: [...windows, window] },
      { spec: { timeWindows: [window] }, description: describeWindow(window) },
    );
  };

  const purge = async () => {
    if (!pendingPurge) return;
    setPurging(true);
    try {
      const deleted = await api.purgeExcludedData(pendingPurge.spec);
      setStatus({ tone: "ok", text: `Deleted ${itemCount(deleted.total)} already stored for ${pendingPurge.description}.` });
      setPendingPurge(undefined);
    } catch (cause) {
      setStatus({ tone: "error", text: errorMessage(cause) });
      setPendingPurge(undefined);
    } finally {
      setPurging(false);
    }
  };

  const keepStored = () => {
    if (pendingPurge) {
      setStatus({ tone: "ok", text: `${pendingPurge.description}: excluded from now on. Stored items were kept.` });
    }
    setPendingPurge(undefined);
  };

  return (
    <div className="exclusions">
      <p className="exclusions-promise">{tiles && <ShieldCheck size={17} aria-hidden="true" />}Excluded apps, sites and times are never recorded.</p>

      <section className="exclusion-group" aria-labelledby="excluded-groups-heading">
        <h3 id="excluded-groups-heading">Suggested</h3>
        <ul className="exclusion-presets">
          {EXCLUSION_PRESETS.map((preset) => {
            const on = grouped.includes(preset);
            const items = [...preset.apps.map(appLabel), ...preset.sites];
            const Icon = PRESET_ICONS[preset.id] ?? AppWindow;
            const covers = (
              <details className={tiles ? "exclusion-tile-covers" : "fact-why"}>
                <summary aria-label={`What ${preset.label} covers`}>{tiles && <ChevronRight size={14} aria-hidden="true" />}{items.length} {preset.sites.length ? "sites" : "apps"}</summary>
                <p>{items.join(", ")}</p>
              </details>
            );
            const action = (
              <Button
                size="sm"
                variant={on ? "ghost" : "secondary"}
                disabled={busy}
                icon={on ? <Check size={14} /> : <Plus size={14} />}
                aria-label={on ? `${preset.label} excluded. Press to record again` : `Exclude ${preset.label}`}
                onClick={() => void (on ? removePreset(preset) : addPreset(preset))}
              >
                {on ? "Excluded" : "Exclude"}
              </Button>
            );
            return tiles ? (
              <li key={preset.id} className={on ? "is-on" : undefined}>
                <div className="exclusion-tile">
                  <span className="exclusion-tile-icon" aria-hidden="true"><Icon size={17} /></span>
                  <strong>{preset.label}</strong>
                  {action}
                  <p>{preset.detail}</p>
                </div>
                {covers}
              </li>
            ) : (
              <li key={preset.id}>
                <div>
                  <strong>{preset.label}</strong>
                  <p>{preset.detail}</p>
                  {covers}
                </div>
                {action}
              </li>
            );
          })}
        </ul>
      </section>

      <section className="exclusion-group" aria-labelledby="excluded-apps-heading">
        <h3 id="excluded-apps-heading">{tiles && <AppWindow size={15} aria-hidden="true" />}Apps</h3>
        <ExclusionChips
          label="Excluded apps"
          items={apps.filter((app) => !inGroup("apps", app))}
          empty={apps.length ? "No other apps excluded." : "No apps excluded."}
          disabled={busy}
          onRemove={(app) => void save({ excludedApps: apps.filter((value) => value !== app) })}
        />
        <form className="exclusion-add" onSubmit={(event) => { event.preventDefault(); void addApp(appInput); }}>
          <TextField className="exclusion-field" aria-label="App name" value={appInput} placeholder="App name, e.g. Messages" onChange={(event) => { setAppInput(event.target.value); setStatus(undefined); }} />
          <Button type="submit" variant="secondary" disabled={busy} icon={<Plus size={14} />}>Add app</Button>
        </form>
        {suggestions.length > 0 && (
          <div className="exclusion-suggestions" role="group" aria-label="Recently used apps">
            <span>Recently used</span>
            {suggestions.map((name) => (
              <button key={name} type="button" disabled={busy} aria-label={`Exclude ${name}`} onClick={() => void addApp(name)}>
                <Plus size={12} aria-hidden="true" /> {name}
              </button>
            ))}
          </div>
        )}
      </section>

      <section className="exclusion-group" aria-labelledby="excluded-sites-heading">
        <h3 id="excluded-sites-heading">{tiles && <Globe2 size={15} aria-hidden="true" />}Sites</h3>
        <ExclusionChips
          label="Excluded sites"
          items={sites.filter((site) => !inGroup("sites", site))}
          empty={sites.length ? "No other sites excluded." : "No sites excluded."}
          disabled={busy}
          onRemove={(site) => void save({ excludedDomains: sites.filter((value) => value !== site) })}
        />
        <form className="exclusion-add" onSubmit={(event) => void addSite(event)}>
          <TextField className="exclusion-field" aria-label="Site" value={siteInput} placeholder="example.com or a full address" onChange={(event) => { setSiteInput(event.target.value); setStatus(undefined); }} />
          <Button type="submit" variant="secondary" disabled={busy} icon={<Plus size={14} />}>Add site</Button>
        </form>
        {normalizedSite !== undefined && (
          <p className={`field-hint${normalizedSite ? "" : " invalid"}`} aria-live="polite">
            {normalizedSite
              ? `Excludes ${normalizedSite} and all of its subdomains.`
              : "Not a web address Memoprism can exclude."}
          </p>
        )}
      </section>

      <section className="exclusion-group" aria-labelledby="excluded-times-heading">
        <h3 id="excluded-times-heading">{tiles && <Clock3 size={15} aria-hidden="true" />}Times</h3>
        {windows.length === 0 ? (
          <p className="status-detail">No times excluded.</p>
        ) : (
          <ul className="exclusion-windows" aria-label="Excluded times">
            {windows.map((window) => {
              const description = describeWindow(window);
              return (
                <li key={description}>
                  <span>{description}</span>
                  <button type="button" disabled={busy} aria-label={`Remove ${description}`} onClick={() => void save({ excludedTimeWindows: windows.filter((value) => value !== window) })}>
                    <X size={13} />
                  </button>
                </li>
              );
            })}
          </ul>
        )}
        <form className="window-form" onSubmit={(event) => void addWindow(event)}>
          <ToggleGroup
            aria-label="Days to exclude"
            variant="buttons"
            size="sm"
            items={WEEKDAYS.map((day) => ({ value: String(day.value), label: day.short, ariaLabel: day.long }))}
            value={days.map(String)}
            onChange={(values) => setDays(values.map(Number))}
          />
          <p className="field-hint" role="status">{days.length ? `Days to exclude: ${describeDays(days)}` : "No days chosen"}</p>
          <div className="window-times">
            <TimePicker label="From" value={start} onChange={(value) => setStart(value ?? "")} />
            <TimePicker label="To" value={end} onChange={(value) => setEnd(value ?? "")} />
            <Button type="submit" variant="secondary" disabled={busy} icon={<Plus size={14} />}>Add time</Button>
          </div>
          {startMinute !== null && endMinute !== null && startMinute !== endMinute && isOvernight({ startMinute, endMinute }) && (
            <p className="field-hint">Runs overnight and ends the next morning.</p>
          )}
        </form>
      </section>

      {busy && <p className="status-detail"><Spinner size={13} /> Saving…</p>}
      {status && (status.tone === "ok"
        ? <p className="success-message" role="status"><Check size={14} />{status.text}</p>
        : <p className="error-message" role="alert">{status.text}</p>)}

      {pendingPurge && (
        <Modal title="Delete matching stored data?" onClose={keepStored}>
          <p className="modal-copy">
            {pendingPurge.description}: now excluded and never recorded. {itemCount(pendingPurge.counts.total)} that match it {pendingPurge.counts.total === 1 ? "is" : "are"} already stored on this Mac.
          </p>
          <div className="modal-actions">
            <Button variant="secondary" disabled={purging} onClick={keepStored}>Keep stored items</Button>
            <Button variant="destructive" disabled={purging} loading={purging} onClick={() => void purge()}>
              {`Also delete ${itemCount(pendingPurge.counts.total)} already stored`}
            </Button>
          </div>
        </Modal>
      )}
    </div>
  );
}

function ExclusionChips({
  label,
  items,
  empty,
  disabled,
  onRemove,
}: {
  label: string;
  items: string[];
  empty: string;
  disabled: boolean;
  onRemove: (item: string) => void;
}) {
  if (items.length === 0) return <p className="status-detail">{empty}</p>;
  return (
    <ul className="exclusion-chips" aria-label={label}>
      {items.map((item) => (
        <li key={item}>
          <span>{appLabel(item)}</span>
          <button type="button" disabled={disabled} aria-label={`Remove ${appLabel(item)}`} onClick={() => onRemove(item)}>
            <X size={12} />
          </button>
        </li>
      ))}
    </ul>
  );
}
