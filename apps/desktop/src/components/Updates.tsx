import { Download } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { api } from "../lib/api";
import { checkForUpdates, followUpdates, installUpdate, updateDisclosure, updateLater, useUpdates } from "../lib/updates";
import type { SettingsData } from "../types";
import { errorMessage, SettingsHeading, Toggle } from "./ui";

/** Says that a new version is there. In the corner, never in the way: it waits until the user chooses. */
export function UpdateNotice() {
  const { status, later, installing, percent, error } = useUpdates();
  useEffect(followUpdates, []);
  const available = status?.available;
  return (
    <div className="update-area" role="status" aria-label="Updates">
      {available && available.version !== later && (
        <div className="update-notice">
          <strong>Update ready</strong>
          <p>Memoprism {available.version} is out. You have {status.currentVersion}.</p>
          {available.notes && <p className="update-notes">{available.notes}</p>}
          {error && <p className="error-message" role="alert">{error}</p>}
          {installing ? (
            <div className="model-progress">
              <div className="model-progress-track" role="progressbar" aria-label="Update download" aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent}>
                <span style={{ width: `${percent ?? 0}%` }} />
              </div>
              <small>{percent === 100 ? "Installing. Memoprism will restart." : "Downloading. You can keep working."}</small>
            </div>
          ) : (
            <div className="update-actions">
              <Button size="sm" onClick={() => void installUpdate()}>Update and restart</Button>
              <Button size="sm" variant="ghost" onClick={updateLater}>Later</Button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/** The version in use and a button that looks for a newer one. Also works once beta access has ended. */
export function UpdateCheck() {
  const { status, installing } = useUpdates();
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const check = async () => {
    setBusy(true); setMessage(""); setError("");
    try {
      const { available } = await checkForUpdates();
      setMessage(available ? `Memoprism ${available.version} is ready to install.` : "No newer version was found.");
    } catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  return (
    <div className="settings-row">
      <div>
        <strong>{status ? `Version ${status.currentVersion}` : "Version"}</strong>
        {message && <p role="status">{message}</p>}
        {error && <p className="error-message" role="alert">{error}</p>}
      </div>
      <Button variant="secondary" size="sm" disabled={busy || installing} loading={busy} onClick={() => void check()}>Check for updates</Button>
    </div>
  );
}

/** The choice, with what a check tells memoprism.com. Also works without beta access. */
function AutomaticUpdates({ settings, onSaved }: { settings: SettingsData; onSaved: (settings: SettingsData) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const save = async (enabled: boolean) => {
    setBusy(true); setError("");
    try { onSaved(await api.setUpdateChecks(enabled)); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  return <div ref={updateDisclosure}>
    <Toggle label="Check for updates automatically" detail="Asks memoprism.com for a new version about once a day. The site sees your IP address. Nothing about you or your activity is sent." checked={settings.updateChecksEnabled ?? true} disabled={busy} onChange={(enabled) => void save(enabled)} />
    {error && <p className="error-message" role="alert">{error}</p>}
  </div>;
}

export function UpdateSettings({ settings, onSaved }: { settings: SettingsData; onSaved: (settings: SettingsData) => void }) {
  return <section className="settings-card">
    <SettingsHeading icon={<Download />} title="Updates" detail="Nothing is downloaded or installed until you choose Update and restart." />
    <div className="settings-rows">
      <UpdateCheck />
      <AutomaticUpdates settings={settings} onSaved={onSaved} />
    </div>
  </section>;
}

/** The same choice on the sign-in screen, where Settings can't be reached. */
export function SignInUpdates() {
  const [settings, setSettings] = useState<SettingsData>();
  useEffect(() => { api.settings().then(setSettings, () => undefined); }, []);
  return settings && <AutomaticUpdates settings={settings} onSaved={setSettings} />;
}
