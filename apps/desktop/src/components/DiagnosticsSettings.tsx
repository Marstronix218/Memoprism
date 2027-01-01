import { ClipboardList, MessageSquareText } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { api } from "../lib/api";
import type { DiagnosticReport, SettingsData } from "../types";
import { useResource } from "../hooks/useResource";
import { FactCounts } from "./PersonalFacts";
import { errorMessage, Modal, SettingsHeading, Toggle } from "./ui";

const NO_ADDRESS = "This version of Memoprism has no feedback address, so the draft's To field will be empty. Send it to the person who gave you Memoprism.";

/** Opens the website's feedback page in the browser. Nothing from this Mac goes with it. */
export function FeedbackButton() {
  const [error, setError] = useState("");
  const open = async () => {
    setError("");
    try { await api.openResource("https://memoprism.com/feedback"); }
    catch (cause) { setError(errorMessage(cause)); }
  };
  return <>
    <Button variant="secondary" size="sm" className="sidebar-feedback" icon={<MessageSquareText size={15} />} title="Opens memoprism.com/feedback in your browser" onClick={() => void open()}>Feedback</Button>
    {error && <p className="error-message" role="alert">{error}</p>}
  </>;
}

export function DiagnosticsSettings({ settings, onSaved }: { settings: SettingsData; onSaved: (settings: SettingsData) => void }) {
  const [report, setReport] = useState<DiagnosticReport>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const address = useResource(() => api.feedbackAddress(), []);
  const facts = useResource(() => api.personalFacts(), []);
  const run = async (work: () => Promise<void>) => {
    setBusy(true); setError(""); setNotice("");
    try { await work(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  return <section className="settings-card">
    <SettingsHeading icon={<ClipboardList />} title="Feedback report" detail="Counts that help fix problems. They stay on this Mac unless you choose to email them." />
    <div className="settings-rows">
      <Toggle label="Keep crash reports" detail="Save the time when Memoprism stops unexpectedly. No error message, title or path is recorded." checked={settings.crashReportingEnabled ?? false} disabled={busy} onChange={(crashReportingEnabled) => void run(async () => { setReport(undefined); onSaved(await api.saveSettings({ crashReportingEnabled })); })} />
      <Toggle label="Keep usage counts" detail="Count the days you use Memoprism and open past work, and how often you search, ask and use a few other features. The counts never include what you searched for, asked or opened." checked={settings.usageReportingEnabled ?? false} disabled={busy} onChange={(usageReportingEnabled) => void run(async () => { setReport(undefined); onSaved(await api.saveSettings({ usageReportingEnabled }));
        // Today counts too, even if the window closes right after this.
        if (usageReportingEnabled) await api.recordProductEvent("app_opened").catch(() => undefined);
      })} />
      <div className="settings-row">
        <p>Memoprism never sends this by itself. Your mail app opens a draft when you choose to share a report.</p>
        <div className="settings-row-actions">
          <Button variant="secondary" size="sm" disabled={busy || (!settings.crashReportingEnabled && !settings.usageReportingEnabled)} onClick={() => void run(async () => setReport(await api.diagnosticReport()))}>Review report</Button>
          <Button variant="secondary" size="sm" disabled={busy} onClick={() => void run(async () => { await api.clearCrashReports(); setReport(undefined); setNotice("Local crash reports deleted."); })}>Clear crash reports</Button>
        </div>
      </div>
    </div>
    {facts.data && <FactCounts facts={facts.data} />}
    {notice && <p className="success-message" role="status">{notice}</p>}
    {error && !report && <p role="alert" className="error-message">{error}</p>}
    {report && <Modal title="Review diagnostic report" onClose={() => setReport(undefined)} wide>
      <p>This is everything that will appear in your email draft.</p>
      {address.data === null && <p>{NO_ADDRESS}</p>}
      <pre className="mcp-snippet" aria-label="Diagnostic report contents">{JSON.stringify(report, null, 2)}</pre>
      {error && <p role="alert" className="error-message">{error}</p>}
      <div className="modal-actions">
        <Button variant="secondary" onClick={() => setReport(undefined)}>Cancel</Button>
        <Button variant="primary" disabled={busy} onClick={() => void run(async () => { await api.openFeedback(report); setReport(undefined); })}>Open email draft</Button>
      </div>
    </Modal>}
  </section>;
}
