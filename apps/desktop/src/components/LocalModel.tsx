import { Brain, Download, LoaderCircle, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import { useModelStatus } from "../hooks/useModelStatus";
import { useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import type { ModelInfo, ModelStatus } from "../types";
import { errorMessage, Modal, SettingsHeading } from "./ui";

export function formatBytes(bytes: number): string {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  if (bytes >= 1e6) return `${Math.round(bytes / 1e6)} MB`;
  return `${Math.round(bytes / 1e3)} KB`;
}

export function modelStatusLabel(status: ModelStatus): string {
  switch (status.state) {
    case "notInstalled":
      return "Not installed";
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

/** The Settings card: status, download and progress, facts, and removal. */
export function LocalModelCard() {
  const { status, error } = useModelStatus();
  const info = useModelInfo(status);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const model = info.data;

  const act = async (work: () => Promise<ModelInfo>) => {
    setBusy(true);
    setActionError("");
    try {
      info.setData(await work());
      setConfirmDelete(false);
    } catch (cause) {
      setActionError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  const state = status?.state;
  const downloading = state === "downloading" || state === "verifying";
  const partial = model?.partialBytes ?? 0;

  return (
    <section className="panel settings-card">
      <SettingsHeading icon={<Brain />} title="Local model" detail="Profiles, chat, and workflow interviews run on this Mac." />
      <p className="status-detail" role="status">Status: {status ? modelStatusLabel(status) : error ?? "Checking…"}</p>
      {status?.state === "downloading" && <ModelDownloadProgress bytes={status.detail.bytes} total={status.detail.total} />}
      {model && (
        <dl className="model-facts">
          <div><dt>Model</dt><dd>{model.name}</dd></div>
          <div><dt>Size</dt><dd>{formatBytes(model.sizeBytes)}</dd></div>
          <div><dt>License</dt><dd>{model.license}</dd></div>
          <div><dt>Location</dt><dd>{model.directory}</dd></div>
        </dl>
      )}
      {model && !model.runtimeAvailable && <p className="status-detail">This build of Knov doesn’t include the model runtime.</p>}
      <div className="inline-actions">
        {downloading && (
          <button className="ghost-button" disabled={busy || state === "verifying"} onClick={() => void act(() => api.cancelModelDownload())}>Cancel download</button>
        )}
        {state === "notInstalled" && (
          <button className="primary-button" disabled={busy} onClick={() => void act(() => api.downloadModel())}>
            <Download size={14} /> {partial > 0 ? `Resume download (${formatBytes(partial)} of ${formatBytes(model?.sizeBytes ?? 0)})` : `Download model${approximateSize(model)}`}
          </button>
        )}
        {state === "error" && (
          <button className="primary-button" disabled={busy} onClick={() => void act(() => api.downloadModel())}>Retry</button>
        )}
        {!downloading && (model?.installed || partial > 0) && (
          <button className="danger-button" disabled={busy} onClick={() => setConfirmDelete(true)}><Trash2 size={14} /> Delete model</button>
        )}
      </div>
      <p className="status-detail">The model is downloaded once from Hugging Face and checked against a pinned SHA-256 fingerprint. The download carries no personal data, and an interrupted download resumes where it stopped.</p>
      {actionError && <p className="error-message" role="alert">{actionError}</p>}
      {confirmDelete && (
        <Modal title="Delete the local model?" onClose={() => setConfirmDelete(false)}>
          <p className="modal-copy">This frees {formatBytes(model?.sizeBytes ?? 0)}. Your profile and activity stay. Profiles, chat, and interviews pause until you download the model again.</p>
          <div className="modal-actions">
            <button className="ghost-button" disabled={busy} onClick={() => setConfirmDelete(false)}>Keep model</button>
            <button className="danger-button" disabled={busy} onClick={() => void act(() => api.deleteModel())}>{busy && <LoaderCircle size={14} className="spin" />} Delete model</button>
          </div>
        </Modal>
      )}
    </section>
  );
}

/** The onboarding step: start the download and keep going. */
export function ModelSetupStep() {
  const { status } = useModelStatus();
  const info = useModelInfo(status);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState("");

  const start = async () => {
    setBusy(true);
    setActionError("");
    try {
      info.setData(await api.downloadModel());
    } catch (cause) {
      setActionError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  const state = status?.state;
  return (
    <div className="setup-content narrow">
      <div className="setup-icon"><Download size={30} /></div>
      <div className="eyebrow">On-device model</div>
      <h1>Download the local model{approximateSize(info.data)}.</h1>
      <p>Knov builds your profile and answers questions with a model that runs on this Mac. The download is only the model file: none of your data is sent, and the file is checked against a pinned fingerprint before Knov uses it.</p>
      {status?.state === "downloading" && <ModelDownloadProgress bytes={status.detail.bytes} total={status.detail.total} />}
      {state === "verifying" && <p className="setup-progress-note" role="status"><LoaderCircle size={14} className="spin" /> Verifying the download…</p>}
      {state === "starting" && <p className="setup-progress-note" role="status"><LoaderCircle size={14} className="spin" /> Starting the local model…</p>}
      {state === "ready" && <p className="success-message" role="status">The local model is ready.</p>}
      {status?.state === "error" && <p className="error-message" role="alert">{status.detail}</p>}
      {(state === "notInstalled" || state === "error") && (
        <button className="primary-button setup-action" disabled={busy} onClick={() => void start()}>
          {busy ? <LoaderCircle size={15} className="spin" /> : <Download size={15} />} {state === "error" ? "Try again" : "Download the model"}
        </button>
      )}
      {actionError && <p className="error-message" role="alert">{actionError}</p>}
      <span className="setup-skip">You can continue setup while it downloads, or download it later in Settings.</span>
    </div>
  );
}
