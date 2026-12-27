import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Select } from "@/components/ui/select-clean";
import { errorMessage, Modal } from "../ui";
import { api } from "../../lib/api";
import type { MergePreview, ProjectRecord } from "../../types";

function count(value: number, one: string, many = `${one}s`) {
  return `${value} ${value === 1 ? one : many}`;
}

/**
 * Merge one project into another: pick the target, read what moves and who
 * gains access, then confirm. The source's names become aliases of the target.
 */
export function MergeDialog({ source, candidates, initialTargetId, onClose, onMerged }: {
  source: ProjectRecord;
  candidates: ProjectRecord[];
  /** Preselected target, when the caller already has one in mind. */
  initialTargetId?: string;
  onClose: () => void;
  onMerged: (target: ProjectRecord) => void;
}) {
  const options = candidates.filter((project) => project.id !== source.id && project.status === "active");
  const [targetId, setTargetId] = useState((options.find((project) => project.id === initialTargetId) ?? options[0])?.id ?? "");
  const [preview, setPreview] = useState<MergePreview>();
  const [previewError, setPreviewError] = useState("");
  const [accepted, setAccepted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!targetId) return;
    let live = true;
    setPreview(undefined);
    setPreviewError("");
    setAccepted(false);
    api.previewProjectMerge(source.id, targetId)
      .then((value) => { if (live) setPreview(value); })
      .catch((cause) => { if (live) setPreviewError(errorMessage(cause)); });
    return () => { live = false; };
  }, [source.id, targetId]);

  const gaining = preview?.agentsGainingAccess ?? [];
  const merge = async () => {
    setBusy(true);
    setError("");
    try {
      onMerged(await api.mergeProjects(source.id, targetId));
    } catch (cause) {
      setError(errorMessage(cause));
      setBusy(false);
    }
  };

  return (
    <Modal title={`Merge “${source.name}” into…`} onClose={() => { if (!busy) onClose(); }}>
      {options.length === 0 ? (
        <>
          <p className="modal-copy">There is no other active project to merge into.</p>
          <div className="modal-actions"><Button variant="secondary" onClick={onClose}>Close</Button></div>
        </>
      ) : (
        <div className="stack-form merge-dialog">
          <Select label="Merge into" options={options.map((project) => ({ value: project.id, label: project.name }))} value={targetId} onChange={(value) => setTargetId(String(value))} />
          {previewError && <p className="error-message" role="alert">{previewError}</p>}
          {!preview && !previewError && <p className="field-hint" role="status">Checking what would move…</p>}
          {preview && (
            <div className="merge-preview">
              <p>
                {count(preview.sessions, "work session")}, {count(preview.memoryItems, "memory item")}, {count(preview.resources, "resource")} and {count(preview.agentReports, "update from AI apps", "updates from AI apps")} move to <strong>{preview.target.name}</strong>.
                {" "}{preview.names.length > 0 && <>“{preview.names.join("”, “")}” {preview.names.length === 1 ? "becomes another name" : "become other names"} for it, so future activity under {preview.names.length === 1 ? "it" : "them"} lands there too.</>}
              </p>
              {preview.conflicts.length > 0 && (
                <p>Both projects have their own {preview.conflicts.map((conflict) => conflict.field).join(", ")}. {preview.target.name}'s text is kept and {source.name}'s is added below it.</p>
              )}
              {preview.agentsLosingAccess.length > 0 && (
                <p>{preview.agentsLosingAccess.map((agent) => agent.label).join(", ")} can read {source.name} but not {preview.target.name}, so {preview.agentsLosingAccess.length === 1 ? "it loses" : "they lose"} access to this content.</p>
              )}
              {gaining.length > 0 && (
                <div className="merge-warning" role="note">
                  <p><strong>{gaining.map((agent) => agent.label).join(", ")}</strong> can read {preview.target.name} but not {source.name}. After merging, {gaining.length === 1 ? "it" : "they"} can read what moves.</p>
                  <Checkbox label={`Let ${gaining.length === 1 ? "this AI app" : "these AI apps"} read the merged content`} checked={accepted} onChange={(event) => setAccepted(event.target.checked)} />
                </div>
              )}
            </div>
          )}
          {error && <p className="error-message" role="alert">{error}</p>}
          <div className="modal-actions">
            <Button variant="secondary" disabled={busy} onClick={onClose}>Cancel</Button>
            <Button variant="primary" disabled={!preview || busy || (gaining.length > 0 && !accepted)} loading={busy} onClick={() => void merge()}>Merge projects</Button>
          </div>
        </div>
      )}
    </Modal>
  );
}
