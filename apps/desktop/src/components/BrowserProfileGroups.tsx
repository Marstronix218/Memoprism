import { useId, useState, type ReactNode } from "react";
import { ChevronDown } from "lucide-react";
import { Checkbox } from "@/components/ui/checkbox";
import { useAppIcon } from "../lib/appIcon";
import type { BrowserProfile } from "../types";

export interface BrowserGroup {
  browser: string;
  name: string;
  profiles: BrowserProfile[];
}

/** Profiles grouped by browser, in the order the desktop app lists them. */
export function groupProfilesByBrowser(profiles: BrowserProfile[]): BrowserGroup[] {
  const groups = new Map<string, BrowserGroup>();
  for (const profile of profiles) {
    let group = groups.get(profile.browser);
    if (!group) {
      group = { browser: profile.browser, name: profile.browserName ?? profile.browser, profiles: [] };
      groups.set(profile.browser, group);
    }
    group.profiles.push(profile);
  }
  return [...groups.values()];
}

/** What tells a profile apart from the others: its account, or its folder when that isn't enough. */
function profileDetail(profile: BrowserProfile, group: BrowserGroup): string | undefined {
  if (group.profiles.length < 2) return profile.account ?? undefined;
  const twin = group.profiles.some((other) => other.id !== profile.id && other.name === profile.name && other.account === profile.account);
  const folder = profile.account && !twin ? undefined : profile.path.split("/").filter(Boolean).pop();
  return [profile.account, folder !== profile.name && folder].filter(Boolean).join(" · ") || undefined;
}

/** The browser's own app icon, or its first letter when the app can't be found. */
function BrowserLogo({ appName }: { appName: string }) {
  const icon = useAppIcon(appName);
  const [failed, setFailed] = useState(false);
  return (
    <span className="browser-logo" aria-hidden="true">
      {icon && !failed
        ? <img src={icon} alt="" onError={() => setFailed(true)} />
        : appName.slice(0, 1).toUpperCase()}
    </span>
  );
}

/**
 * One collapsible section per browser, all collapsed when first shown. Each profile is its own checkbox, and
 * the section's "All" checkbox selects or clears every profile of that browser.
 * `onChange` gets the whole next selection, with the changed profiles named.
 */
export function BrowserProfileGroups({
  profiles,
  selected,
  disabled,
  onChange,
  renderLabel = (profile) => profile.name,
  renderDescription,
}: {
  profiles: BrowserProfile[];
  selected: string[];
  disabled?: boolean;
  onChange: (next: string[], changed: { profiles: BrowserProfile[]; checked: boolean; group?: BrowserGroup }) => void;
  renderLabel?: (profile: BrowserProfile) => ReactNode;
  renderDescription?: (profile: BrowserProfile) => ReactNode;
}) {
  const groups = groupProfilesByBrowser(profiles);
  // Every browser starts collapsed, each time the list is shown.
  const [open, setOpen] = useState<Set<string>>(() => new Set());
  const baseId = useId();

  const toggleOpen = (browser: string) => setOpen((current) => {
    const next = new Set(current);
    if (next.has(browser)) next.delete(browser);
    else next.add(browser);
    return next;
  });

  const describe = (profile: BrowserProfile, group: BrowserGroup) => {
    const detail = profileDetail(profile, group);
    const more = renderDescription?.(profile);
    if (!detail && !more && !profile.note) return undefined;
    return <>
      {detail && <span className="profile-detail">{detail}</span>}
      {more}
      {profile.note && <span className="profile-note">{profile.note}</span>}
    </>;
  };

  return (
    <div className="browser-groups">
      {groups.map((group) => {
        const ids = group.profiles.filter((profile) => profile.support !== "unavailable").map((profile) => profile.id);
        const chosen = ids.filter((id) => selected.includes(id));
        const all = ids.length > 0 && chosen.length === ids.length;
        const isOpen = open.has(group.browser);
        const panelId = `${baseId}-${group.browser}`;
        return (
          <section className="browser-group" key={group.browser} data-open={isOpen || undefined}>
            <div className="browser-group-header">
              <button
                type="button"
                className="browser-group-toggle"
                aria-expanded={isOpen}
                aria-controls={panelId}
                onClick={() => toggleOpen(group.browser)}
              >
                <ChevronDown size={16} aria-hidden="true" className="browser-group-chevron" />
                <BrowserLogo appName={group.name} />
                <span className="browser-group-name">{group.name}</span>
                <span className="browser-group-count">
                  {chosen.length} of {ids.length} selected
                </span>
              </button>
              <Checkbox
                label="All"
                aria-label={`Select all ${group.name} profiles`}
                checked={all}
                indeterminate={chosen.length > 0 && !all}
                disabled={disabled || ids.length === 0}
                onChange={() => {
                  const changed = group.profiles.filter((profile) => ids.includes(profile.id) && (all ? chosen.includes(profile.id) : !chosen.includes(profile.id)));
                  const next = all
                    ? selected.filter((id) => !ids.includes(id))
                    : [...selected, ...ids.filter((id) => !selected.includes(id))];
                  onChange(next, { profiles: changed, checked: !all, group });
                }}
              />
            </div>
            <div className="browser-group-profiles" id={panelId} hidden={!isOpen}>
              {group.profiles.map((profile) => (
                <Checkbox
                  key={profile.id}
                  variant="card"
                  label={renderLabel(profile)}
                  description={describe(profile, group)}
                  checked={selected.includes(profile.id)}
                  // An unavailable profile can still be cleared if it was selected.
                  disabled={disabled || (profile.support === "unavailable" && !selected.includes(profile.id))}
                  onChange={(event) => {
                    const checked = event.target.checked;
                    onChange(
                      checked ? [...selected, profile.id] : selected.filter((id) => id !== profile.id),
                      { profiles: [profile], checked },
                    );
                  }}
                />
              ))}
            </div>
          </section>
        );
      })}
    </div>
  );
}
