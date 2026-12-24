import { MessageSquareText, ShieldCheck } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { api } from "../lib/api";
import type { DiagnosticReport, SettingsData } from "../types";
import { useResource } from "../hooks/useResource";
import { FactCounts } from "./PersonalFacts";
import { errorMessage, Modal, SettingsHeading, Toggle } from "./ui";

export function FeedbackButton() {
  const [error, setError] = useState("");
  return <>
    <Button variant="secondary" size="sm" className="sidebar-feedback" icon={<MessageSquareText size={15} />} onClick={() => {
      setError("");
      void api.openFeedback().catch((cause) => setError(errorMessage(cause)));
    }}>Feedback</Button>
    {error && <p className="error-message" role="alert">{error}</p>}
  </>;
}

export function DiagnosticsSettings({ settings, onSaved }: { settings: SettingsData; onSaved: (settings: SettingsData) => void }) {
  const [report, setReport] = useState<DiagnosticReport>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const facts = useResource(() => api.personalFacts(), []);
  const run = async (work: () => Promise<void>) => {
    setBusy(true); setError(""); setNotice("");
    try { await work(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  return <section className="panel settings-card">
    <SettingsHeading icon={<ShieldCheck />} title="Feedback report" detail="Counts that help fix problems. They stay on this Mac unless you choose to email them." />
    <Toggle label="Keep crash reports" detail="Save the time when Memoprism stops unexpectedly. No error message, title or path is recorded." checked={settings.crashReportingEnabled ?? false} disabled={busy} onChange={(crashReportingEnabled) => void run(async () => { setReport(undefined); onSaved(await api.saveSettings({ crashReportingEnabled })); })} />
    <Toggle label="Keep usage counts" detail="Count a few things you do in the app. No content is included." checked={settings.usageReportingEnabled ?? false} disabled={busy} onChange={(usageReportingEnabled) => void run(async () => { setReport(undefined); onSaved(await api.saveSettings({ usageReportingEnabled })); })} />
    <div className="inline-actions">
      <Button variant="secondary" disabled={busy || (!settings.crashReportingEnabled && !settings.usageReportingEnabled)} onClick={() => void run(async () => setReport(await api.diagnosticReport()))}>Review report</Button>
      <Button variant="secondary" disabled={busy} onClick={() => void run(async () => { await api.clearCrashReports(); setReport(undefined); setNotice("Local crash reports deleted."); })}>Clear crash reports</Button>
    </div>
    <p className="status-detail">Memoprism never sends this by itself. Your mail app opens a draft when you choose to share a report.</p>
    {facts.data && <FactCounts facts={facts.data} />}
    {notice && <p role="status">{notice}</p>}
    {error && !report && <p role="alert" className="error-message">{error}</p>}
    {report && <Modal title="Review diagnostic report" onClose={() => setReport(undefined)} wide>
      <p>This is everything that will appear in your email draft.</p>
      <pre className="mcp-snippet" aria-label="Diagnostic report contents">{JSON.stringify(report, null, 2)}</pre>
      {error && <p role="alert" className="error-message">{error}</p>}
      <div className="modal-actions">
        <Button variant="secondary" onClick={() => setReport(undefined)}>Cancel</Button>
        <Button variant="primary" disabled={busy} onClick={() => void run(async () => { await api.openFeedback(report); setReport(undefined); })}>Open email draft</Button>
      </div>
    </Modal>}
  </section>;
}
