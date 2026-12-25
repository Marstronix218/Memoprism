import { Brain, CircleAlert, Download, HardDriveDownload } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { useEffect, useState } from "react";
import { useModelStatus } from "../hooks/useModelStatus";
import { useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import type { ModelInfo, ModelStatus } from "../types";
import { errorMessage, SettingsHeading } from "./ui";

export function formatBytes(bytes: number): string {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  if (bytes >= 1e6) return `${Math.round(bytes / 1e6)} MB`;
  return `${Math.round(bytes / 1e3)} KB`;
}

export function modelStatusLabel(status: ModelStatus): string {
  switch (status.state) {
    case "notInstalled":
      return "Waiting to download";
    case "downloading":
      return `Downloading (${Math.floor(status.detail.progress * 100)}%)`;
    case "verifying":
      return "Verifying the download";
    case "starting":
      return "Starting";
    case "ready":
      return "Ready";
    case "error":
      return `Error: ${status.detail}`;
  }
}

export function ModelDownloadProgress({ bytes, total }: { bytes: number; total: number }) {
  const percent = total > 0 ? Math.floor((bytes / total) * 100) : 0;
  return (
    <div className="model-progress">
      <div className="model-progress-track" role="progressbar" aria-label="Model download" aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent}>
        <span style={{ width: `${percent}%` }} />
      </div>
      <small>{formatBytes(bytes)} of {formatBytes(total)}</small>
    </div>
  );
}

/** Shown by features that need the model while it is not running. */
export function ModelNotReadyNotice({ status, error, consequence }: { status?: ModelStatus; error?: string; consequence: string }) {
  const state = error
    ? error
    : status?.state === "downloading"
      ? `The local model is downloading (${Math.floor(status.detail.progress * 100)}%).`
      : status?.state === "verifying" || status?.state === "starting"
        ? "The local model is starting."
        : status?.state === "error"
          ? `The local model isn't running: ${status.detail}`
          : "The local model isn't downloaded yet.";
  return <p className="notice info" role="status">{state} {consequence} <a href="#/settings">Open Settings</a></p>;
}

function useModelInfo(status?: ModelStatus) {
  const info = useResource(() => api.modelInfo(), []);
  const { reload } = info;
  const state = status?.state;
  // Installed and partial sizes change when the lifecycle state does.
  useEffect(() => {
    if (state) void reload();
  }, [state, reload]);
  return info;
}

function approximateSize(info?: ModelInfo): string {
  return info ? ` (≈${(info.sizeBytes / 1e9).toFixed(1)} GB)` : "";
}

/** Starts or retries the download; resolves to an error message, if any. */
function useRetry(setData: (info: ModelInfo) => void) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const retry = async () => {
    setBusy(true);
    setError("");
    try {
      setData(await api.downloadModel());
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, retry };
}

/**
 * Settings: the model is built in and downloads on its own, so this appears
 * only while it isn't ready, with progress or a way to retry.
 */
export function ModelStatusPanel() {
  const { status } = useModelStatus();
  const info = useModelInfo(status);
  const { busy, error, retry } = useRetry(info.setData);
  const model = info.data;

  if (!status || status.state === "ready") return null;
  const canRetry = (status.state === "error" || status.state === "notInstalled") && model?.runtimeAvailable !== false;

  return (
    <section className="settings-card">
      <SettingsHeading icon={<Brain />} title="Local model" detail="Profiles, chat, and workflow interviews run on this Mac." />
      <div className="settings-rows">
        <div className={`settings-row model-state${status.state === "error" ? " is-error" : ""}`}>
          {status.state === "error" ? <CircleAlert size={17} aria-hidden="true" /> : <HardDriveDownload size={17} aria-hidden="true" />}
          <div>
            <p role="status">Status: {modelStatusLabel(status)}</p>
            {status.state === "downloading" && <ModelDownloadProgress bytes={status.detail.bytes} total={status.detail.total} />}
            {model && !model.runtimeAvailable && <p>This build of Memoprism doesn’t include the model runtime.</p>}
          </div>
          {canRetry && <Button variant="primary" size="sm" disabled={busy} loading={busy} icon={<Download size={14} />} onClick={() => void retry()}>Retry download</Button>}
        </div>
        <div className="settings-row settings-note">
          <p>Memoprism downloads its model{approximateSize(model)} once from Hugging Face and checks it against a pinned SHA-256 fingerprint. The download carries no personal data and resumes where it stopped.</p>
        </div>
      </div>
      {error && <p className="error-message" role="alert">{error}</p>}
    </section>
  );
}

/** The onboarding step: the download is already running; show it and keep going. */
export function ModelSetupStep() {
  const { status } = useModelStatus();
  const info = useModelInfo(status);
  const { busy, error, retry } = useRetry(info.setData);

  const state = status?.state;
  return (
    <div className="setup-content narrow">
      <div className="setup-icon"><Download size={30} /></div>
      <div className="eyebrow">On-device model</div>
      <h1>{state === "ready" ? "The local model is ready." : `Downloading the local model${approximateSize(info.data)}.`}</h1>
      <p>Memoprism builds your profile and answers questions with a model that runs on this Mac. The download is only the model file: none of your data is sent, and the file is checked against a pinned fingerprint before Memoprism uses it.</p>
      {status?.state === "downloading" && <ModelDownloadProgress bytes={status.detail.bytes} total={status.detail.total} />}
      {state === "verifying" && <p className="setup-progress-note" role="status"><Spinner size={14} /> Verifying the download…</p>}
      {state === "starting" && <p className="setup-progress-note" role="status"><Spinner size={14} /> Starting the local model…</p>}
      {status?.state === "error" && <p className="error-message" role="alert">{status.detail}</p>}
      {(state === "notInstalled" || state === "error") && info.data?.runtimeAvailable !== false && (
        <Button variant="primary" className="setup-action" disabled={busy} loading={busy} icon={<Download size={15} />} onClick={() => void retry()}>Try again</Button>
      )}
      {error && <p className="error-message" role="alert">{error}</p>}
      {state !== "ready" && <span className="setup-skip">You can continue setup while it downloads.</span>}
    </div>
  );
}
