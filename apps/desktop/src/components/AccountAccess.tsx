import { invoke } from "@tauri-apps/api/core";
import { createContext, useContext, useEffect, useState, type FormEvent, type ReactNode } from "react";
import { LockKeyhole, ShieldCheck, UserRound } from "lucide-react";
import { api, isDesktopRuntime } from "../lib/api";
import { errorMessage } from "../lib/errors";
import { Button } from "./ui/button";
import { TextField } from "./ui/text-field";
import { Spinner } from "./ui/spinner";
import { Modal, SettingsHeading } from "./ui";
import { SignInUpdates, UpdateCheck, UpdateNotice } from "./Updates";
import "./account.css";

export type LicenseStatus = { active: boolean; expiresAt: number | null; email: string | null };
const previewStatus: LicenseStatus = { active: true, expiresAt: null, email: null };
export const licenseApi = {
  status: () => isDesktopRuntime() ? invoke<LicenseStatus>("license_status") : Promise.resolve(previewStatus),
  request: (email: string) => invoke<void>("license_request", { email }),
  activate: (email: string, code: string) => invoke<void>("license_activate", { email, code }),
  redeem: (ticket: string) => invoke<void>("license_redeem", { ticket }),
  restart: () => invoke<void>("license_restart"),
  exportData: () => invoke<string>("export_local_data"),
};
const LicenseContext = createContext<LicenseStatus>(previewStatus);

export function licenseActive(status: LicenseStatus, now = Date.now() / 1000) {
  return status.active && (status.expiresAt === null || status.expiresAt > now);
}

export function AccountAccess({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<LicenseStatus | null>(() => isDesktopRuntime() ? null : previewStatus);
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);

  useEffect(() => {
    let alive = true;
    const check = async () => {
      try {
        const next = await licenseApi.status();
        if (alive) { setStatus({ ...next, active: licenseActive(next) }); setError(""); }
      } catch (cause) {
        if (alive) { setError(errorMessage(cause)); setStatus((previous) => ({ ...(previous ?? previewStatus), active: false })); }
      }
    };
    void check();
    const timer = window.setInterval(() => void check(), 60_000);
    const focus = () => void check();
    window.addEventListener("focus", focus);
    return () => { alive = false; window.clearInterval(timer); window.removeEventListener("focus", focus); };
  }, [retry]);

  useEffect(() => {
    if (!status?.active || status.expiresAt === null) return;
    const timer = window.setTimeout(() => setStatus((previous) => previous && { ...previous, active: false }), Math.max(0, Math.min(status.expiresAt * 1000 - Date.now(), 2_147_483_647)));
    return () => window.clearTimeout(timer);
  }, [status]);

  if (!status) return <main className="account-shell"><div role="status" className="account-loading"><Spinner size={20} /> Checking beta access…</div></main>;
  if (!licenseActive(status)) return <SignIn status={status} checkError={error} retry={() => setRetry((value) => value + 1)} />;
  return <LicenseContext value={status}>{children}</LicenseContext>;
}

function SignIn({ status, checkError, retry }: { status: LicenseStatus; checkError: string; retry: () => void }) {
  const [email, setEmail] = useState(status.email ?? "");
  const [code, setCode] = useState("");
  const [sent, setSent] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [activated, setActivated] = useState(false);
  const [browserOpened, setBrowserOpened] = useState(false);
  const [ticket, setTicket] = useState("");
  const [deletions, setDeletions] = useState(0);
  const expired = status.expiresAt !== null && status.expiresAt <= Date.now() / 1000;

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      if (!sent) {
        await licenseApi.request(email.trim().toLowerCase());
        setSent(true);
      } else {
        await licenseApi.activate(email.trim().toLowerCase(), code);
        setActivated(true);
        await licenseApi.restart();
      }
    } catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };

  const google = async () => {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await api.openResource("https://memoprism.com/account?mac=1");
      setBrowserOpened(true);
    } catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  const redeem = async (event: FormEvent) => {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await licenseApi.redeem(ticket.trim());
      setActivated(true);
      await licenseApi.restart();
    } catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };

  return <main className="account-shell">
    <section className="account-panel" aria-labelledby="account-title">
      <div className="setup-brand"><ShieldCheck size={24} aria-hidden="true" /><strong>Memoprism</strong><span className="beta-badge">Beta</span></div>
      <div className="setup-icon"><LockKeyhole size={24} aria-hidden="true" /></div>
      <h1 id="account-title">{activated ? "Your Mac is activated." : expired ? "Your beta access has ended." : "Sign in to the private beta."}</h1>
      <p>{activated ? "Restart Memoprism to continue setup and start using your beta access." : expired ? "Your saved data stays on this Mac. Sign in again if your beta access has been extended." : "Use the email address on your beta invitation. Your free 14-day beta starts when you activate your first Mac."}</p>
      {!activated && <div className="account-google">
        <Button variant="secondary" disabled={busy} onClick={() => void google()}>Continue with Google</Button>
        {browserOpened && <form className="account-form" onSubmit={(event) => void redeem(event)}>
          <p role="status">Finish signing in in your browser, then copy the Mac activation code from your account and paste it here.</p>
          <TextField label="Mac activation code" autoComplete="off" spellCheck={false} autoCapitalize="none" pattern="[A-Za-z0-9_-]{32}" minLength={32} maxLength={32} required value={ticket} disabled={busy} onChange={(event) => setTicket(event.target.value.trim())} />
          <Button type="submit" disabled={busy} loading={busy}>Activate with browser code</Button>
        </form>}
        <p className="account-divider">or continue with email</p>
      </div>}
      {activated ? <Button loading={busy} disabled={busy} onClick={() => { setBusy(true); setError(""); void licenseApi.restart().catch((cause) => setError(errorMessage(cause))).finally(() => setBusy(false)); }}>Restart Memoprism</Button> : <form onSubmit={(event) => void submit(event)} className="account-form">
        <TextField label="Email address" type="email" autoComplete="email" maxLength={254} required value={email} readOnly={sent} disabled={busy} onChange={(event) => setEmail(event.target.value)} />
        {sent && <><p role="status">If this email has beta access, a sign-in code is on its way. Check your inbox and spam folder.</p><TextField key="code" label="8-digit code" autoComplete="one-time-code" inputMode="numeric" pattern="[0-9]{8}" maxLength={8} minLength={8} required autoFocus value={code} disabled={busy} onChange={(event) => setCode(event.target.value.replace(/\D/g, ""))} /></>}
        <Button type="submit" loading={busy} disabled={busy}>{sent ? "Activate this Mac" : "Email me a code"}</Button>
        {sent && <Button variant="ghost" disabled={busy} onClick={() => { setSent(false); setCode(""); setError(""); }}>Use another email or request a new code</Button>}
      </form>}
      {error && <p className="error-message" role="alert">{error}</p>}
      {checkError && <div className="account-check-error"><p className="error-message" role="alert">Couldn’t check your saved access. {checkError}</p><Button variant="secondary" size="sm" onClick={retry}>Check again</Button></div>}
      {/* Up here, so it is in view. Deleting everything resets the choice, so it starts over. */}
      <div className="account-updates"><SignInUpdates key={deletions} /></div>
      <p className="account-privacy">Google sign-in opens your browser. Activation sends your email or a one-use code and a random device ID to Memoprism. Your activity and AI answers stay on this Mac. Once activated, your beta works offline until its expiry date.</p>
      <a href="https://memoprism.com/beta" target="_blank" rel="noreferrer" onClick={(event) => { if (!isDesktopRuntime()) return; event.preventDefault(); void api.openResource("https://memoprism.com/beta").catch((cause) => setError(errorMessage(cause))); }}>Request a beta invitation</a>
      <LocalDataActions onDeleted={() => setDeletions((count) => count + 1)} />
      <section className="account-data" aria-label="Updates"><UpdateCheck /></section>
    </section>
    <UpdateNotice />
  </main>;
}

function LocalDataActions({ onDeleted }: { onDeleted: () => void }) {
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const work = async (action: "export" | "delete") => {
    setBusy(true); setMessage(""); setError("");
    try {
      if (action === "export") setMessage("Your SQLite database was saved in Downloads and revealed in Finder. " + await licenseApi.exportData());
      else {
        await api.deleteAllData();
        localStorage.removeItem("memoprism.setup-complete");
        setConfirm(false);
        onDeleted();
        setMessage("Your local Memoprism data was deleted.");
      }
    } catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  return <section className="account-data" aria-label="Your local data">
    <h2>Your local data</h2>
    <p>You can export your database or delete your data without an active beta. Database exports are saved in Downloads and kept when you delete app data.</p>
    <div className="inline-actions"><Button size="sm" variant="secondary" disabled={busy} onClick={() => void work("export")}>Export local database</Button><Button size="sm" variant="ghost" disabled={busy} onClick={() => { setError(""); setConfirm(true); }}>Delete local data</Button></div>
    {message && <p role="status">{message}</p>}
    {error && !confirm && <p className="error-message" role="alert">{error}</p>}
    {confirm && <Modal title="Delete local Memoprism data?" onClose={() => { if (!busy) setConfirm(false); }}><p className="modal-copy">Permanently removes your activity, profile, projects, notes and settings from Memoprism. Exported copies are kept. This cannot be undone.</p>{error && <p className="error-message" role="alert">{error}</p>}<div className="modal-actions"><Button variant="secondary" disabled={busy} onClick={() => setConfirm(false)}>Cancel</Button><Button variant="destructive" loading={busy} disabled={busy} onClick={() => void work("delete")}>Delete permanently</Button></div></Modal>}
  </section>;
}

export function AccountSettings() {
  const status = useContext(LicenseContext);
  const [error, setError] = useState("");
  return <section className="settings-card account-settings">
    <SettingsHeading icon={<UserRound />} title="Account and beta access" detail={status.email ?? "Development preview"} />
    <div className="settings-row"><div><strong>{status.expiresAt === null ? "Development access" : "Free private beta"}</strong><p>{status.expiresAt === null ? "A release build requires an invitation and activation." : "Access ends on " + new Date(status.expiresAt * 1000).toLocaleString() + ". Your activated Mac works offline until then."}</p></div></div>
    <p className="account-settings-note">Your email and device activation are stored by Memoprism. Your recorded activity stays on this Mac.</p>
    <a className="settings-row settings-link" href="https://memoprism.com/account" target="_blank" rel="noreferrer" onClick={(event) => { if (!isDesktopRuntime()) return; event.preventDefault(); setError(""); void api.openResource("https://memoprism.com/account").catch((cause) => setError(errorMessage(cause))); }}>Manage your account</a>
    {error && <p className="error-message" role="alert">{error}</p>}
  </section>;
}
