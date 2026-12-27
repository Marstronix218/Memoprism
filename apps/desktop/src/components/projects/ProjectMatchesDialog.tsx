import { FolderOpen, Link2, Trash2 } from "lucide-react";
import { FormEvent, useState } from "react";
import { Button } from "@/components/ui/button";
import { TextField } from "@/components/ui/text-field";
import { errorMessage, Modal } from "../ui";
import { useResource } from "../../hooks/useResource";
import { api } from "../../lib/api";
import { projectHref } from "../../lib/routes";
import type { AssociationKind, ProjectAssociation } from "../../types";
import "./project-matches.css";

const KIND_WORDS: Record<AssociationKind, string> = { folder: "Folder", repository: "Repository", domain: "Website", urlPrefix: "Web address" };

/** Matching rules only use recorded metadata; choosing a folder never scans its contents. */
export function ProjectMatchesDialog({ projectId, onClose, onChanged }: { projectId: string; onClose: () => void; onChanged: () => void }) {
  const details = useResource(async () => {
    const [project, associations, resources] = await Promise.all([
      api.getProject(projectId), api.listProjectAssociations(projectId), api.listProjectResources(projectId),
    ]);
    return { project, associations, resources };
  }, [projectId]);
  const [folder, setFolder] = useState("");
  const [address, setAddress] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const editable = details.data?.project.status === "active";
  const disabled = busy || !editable;
  const run = async (work: () => Promise<void>) => {
    setBusy(true); setError(""); setNotice("");
    try { await work(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  const add = (kind: "folder" | "urlPrefix", value: string, clear: () => void) => {
    if (!value.trim()) return;
    void run(async () => {
      const added = await api.addProjectAssociation(projectId, kind, value.trim());
      details.setData((current) => current && ({ ...current, associations: [...current.associations.filter((rule) => rule.id !== added.id), added] }));
      clear(); setNotice("Matching rule saved. Recorded activity is being matched again."); onChanged();
    });
  };
  const remove = (rule: ProjectAssociation) => void run(async () => {
    await api.removeProjectAssociation(projectId, rule.id);
    details.setData((current) => current && ({ ...current, associations: current.associations.filter((item) => item.id !== rule.id) }));
    setNotice("Matching rule removed. Recorded activity is being matched again."); onChanged();
  });
  const choose = () => void run(async () => {
    const path = await api.chooseProjectPath(true);
    if (path) setFolder(path);
  });
  const submitAddress = (event: FormEvent) => { event.preventDefault(); add("urlPrefix", address, () => setAddress("")); };
  const submitFolder = (event: FormEvent) => { event.preventDefault(); add("folder", folder, () => setFolder("")); };
  const attachedFolder = (rule: ProjectAssociation) => rule.kind === "folder" && rule.mode === "include" && details.data?.resources.some((resource) =>
    resource.kind === "folder" && resource.location?.replace(/\/+$/, "") === rule.value.replace(/\/+$/, ""));

  return (
    <Modal title="Match work" onClose={() => { if (!busy) onClose(); }}>
      <div className="project-matches-dialog">
        <p>Help Memoprism recognize this project in your recorded activity. Your exclusions still apply. Matched work can be read by AI apps with access to this project and its activity.</p>
        {details.loading && !details.data && <p role="status" className="field-hint">Loading matching rules…</p>}
        {details.error && <p role="alert" className="error-message">Couldn't load matching rules. {details.error} <Button variant="ghost" size="sm" onClick={() => void details.reload()}>Try again</Button></p>}
        {details.data && !editable && <p className="field-hint">Restore or accept this project before changing its matches.</p>}
        {details.data && <>
          <section aria-labelledby="match-rules-title">
            <h3 id="match-rules-title">Matching rules</h3>
            {details.data.associations.length ? <ul className="project-match-rules" aria-label="Matching rules">{details.data.associations.map((rule) => (
              <li key={rule.id}>
                <div><small>{rule.mode === "exclude" ? "Exclude" : "Include"} · {KIND_WORDS[rule.kind]}</small><p>{rule.value}</p>
                  {attachedFolder(rule) && <a className="now-link" href={projectHref(projectId, "context")} onClick={onClose}>Manage this attached folder in About</a>}
                </div>
                {!attachedFolder(rule) && <Button variant="ghost" size="sm" icon={<Trash2 size={14} />} aria-label={`Remove matching rule ${rule.value}`} disabled={disabled} onClick={() => remove(rule)}>Remove</Button>}
              </li>
            ))}</ul> : <p className="field-hint">No rules yet. Memoprism uses the project's name and related activity to find matches.</p>}
          </section>
          {editable && <>
            <form onSubmit={submitFolder} className="project-match-form">
              <h3><FolderOpen size={16} aria-hidden="true" />Match a folder</h3>
              <p className="field-hint">Match recorded editor activity to this folder. Its files are never scanned or imported.</p>
              <Button variant="secondary" size="sm" disabled={disabled} onClick={choose}>Choose a folder…</Button>
              <TextField label="Folder path" maxLength={1024} value={folder} onChange={(event) => setFolder(event.target.value)} placeholder="~/code/my-project" disabled={disabled} />
              <Button type="submit" variant="secondary" size="sm" disabled={disabled || !folder.trim()}>Match folder</Button>
            </form>
            <form onSubmit={submitAddress} className="project-match-form">
              <h3><Link2 size={16} aria-hidden="true" />Match web addresses</h3>
              <TextField label="Project web address" maxLength={1024} value={address} onChange={(event) => setAddress(event.target.value)} placeholder="https://github.com/your-team/your-project" hint="Use a project-specific address. Pages whose address starts here can match. The page is never fetched." disabled={disabled} />
              <Button type="submit" variant="secondary" size="sm" disabled={disabled || !address.trim()}>Match web address</Button>
            </form>
          </>}
        </>}
        {error && <p role="alert" className="error-message">{error}</p>}
        {notice && <p role="status" className="field-hint">{notice}</p>}
        <div className="modal-actions"><Button variant="secondary" disabled={busy} onClick={onClose}>Done</Button></div>
      </div>
    </Modal>
  );
}
