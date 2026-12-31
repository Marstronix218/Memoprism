import { Clipboard, Eye, FileText, Folder, FolderOpen, Library, Link2, Lock, Pencil, Pin, PinOff, Plus, RefreshCw, Share2, StickyNote, Trash2, TriangleAlert, type LucideIcon } from "lucide-react";
import { FormEvent, KeyboardEvent as ReactKeyboardEvent, useEffect, useId, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { Switch } from "@/components/ui/switch";
import { TextArea } from "@/components/ui/text-area";
import { TextField } from "@/components/ui/text-field";
import { MarkdownMessage } from "../MarkdownMessage";
import { errorMessage, Modal } from "../ui";
import { useKeptState } from "../../hooks/useKeptState";
import { useResource } from "../../hooks/useResource";
import { useWithdrawn } from "../../hooks/useWithdrawn";
import { api } from "../../lib/api";
import { displayUrl } from "../../lib/workRecap";
import type { ProjectResourceInput, ProjectResourceRecord, ResourceKind } from "../../types";
import "./project-tabs.css";

const KIND_LABEL: Record<ResourceKind, string> = { note: "Note", text: "Text", file: "File", folder: "Folder", url: "Link" };
const KIND_ICON: Record<ResourceKind, LucideIcon> = { note: StickyNote, text: Clipboard, file: FileText, folder: Folder, url: Link2 };
const STATUS_LABEL: Record<ProjectResourceRecord["status"], string> = {
  ready: "Ready", missing: "Missing", unsupported: "Not imported", tooLarge: "Too large", error: "Error",
};
const NOTE_LIMIT = 20_000;
const TEXT_LIMIT = 200_000;

type AddKind = ResourceKind;
const ADD_ITEMS: { kind: AddKind; label: string }[] = [
  { kind: "note", label: "Note" },
  { kind: "text", label: "Paste text" },
  { kind: "file", label: "File…" },
  { kind: "folder", label: "Folder…" },
  { kind: "url", label: "Link" },
];

type Dialog =
  | { type: "add"; kind: AddKind }
  | { type: "view"; resource: ProjectResourceRecord }
  | { type: "rename"; resource: ProjectResourceRecord }
  | { type: "remove"; resource: ProjectResourceRecord };

/** "+ Add": Note, Paste text, File…, Folder…, Link. Arrow keys move, Escape closes. */
function AddMenu({ onPick }: { onPick: (kind: AddKind) => void }) {
  const [open, setOpen] = useState(false);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLUListElement>(null);

  useEffect(() => {
    if (!open) return;
    menuRef.current?.querySelector<HTMLButtonElement>("button")?.focus();
    const close = (event: MouseEvent) => {
      if (!menuRef.current?.contains(event.target as Node) && !buttonRef.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", close);
    return () => document.removeEventListener("mousedown", close);
  }, [open]);

  const onKeyDown = (event: ReactKeyboardEvent<HTMLUListElement>) => {
    const buttons = [...(menuRef.current?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "Escape" || event.key === "Tab") {
      if (event.key === "Escape") event.preventDefault();
      setOpen(false);
      buttonRef.current?.focus();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      buttons[(index + (event.key === "ArrowDown" ? 1 : -1) + buttons.length) % buttons.length]?.focus();
    }
  };

  return (
    <div className="project-menu">
      <Button ref={buttonRef} variant="secondary" size="sm" icon={<Plus size={14} />} aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((value) => !value)}>
        Add
      </Button>
      {open && (
        <ul ref={menuRef} className="project-menu-list" role="menu" aria-label="Add a resource" onKeyDown={onKeyDown}>
          {ADD_ITEMS.map((item) => (
            <li key={item.kind} role="none">
              <button type="button" role="menuitem" onClick={() => { setOpen(false); onPick(item.kind); }}>{item.label}</button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

const ADD_TITLE: Record<AddKind, string> = { note: "Add a note", text: "Paste text", file: "Import a file", folder: "Attach a folder", url: "Save a link" };

function AddResourceDialog({ projectId, kind, onClose, onAdded }: { projectId: string; kind: AddKind; onClose: () => void; onAdded: () => void }) {
  const [label, setLabel] = useState("");
  const [value, setValue] = useState("");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const [choosing, setChoosing] = useState(false);

  const choose = async () => {
    setChoosing(true);
    setError("");
    try {
      const path = await api.chooseProjectPath(kind === "folder");
      if (path) setValue(path);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setChoosing(false);
    }
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!value.trim()) {
      setError(kind === "url" ? "Enter a web address." : kind === "file" || kind === "folder" ? `Choose a ${kind} first.` : "Write something first.");
      return;
    }
    const name = label.trim() || undefined;
    const input: ProjectResourceInput = kind === "note" || kind === "text"
      ? { kind, label: name, content: value }
      : kind === "url" ? { kind, url: value.trim(), label: name } : { kind, path: value.trim(), label: name };
    setSaving(true);
    setError("");
    try {
      await api.addProjectResource(projectId, input);
      onAdded();
      onClose();
    } catch (cause) {
      setError(errorMessage(cause));
      setSaving(false);
    }
  };

  return (
    <Modal title={ADD_TITLE[kind]} wide={kind === "text"} onClose={() => { if (!saving) onClose(); }}>
      <form className="stack-form" noValidate onSubmit={(event) => void submit(event)}>
        {kind === "note" && (
          <TextArea label="Note" data-autofocus counter maxLength={NOTE_LIMIT} minRows={4} value={value} onChange={(event) => setValue(event.target.value)} hint="Plain text or Markdown. Up to 20,000 characters." />
        )}
        {kind === "text" && (
          <TextArea label="Text" data-autofocus counter maxLength={TEXT_LIMIT} minRows={10} maxRows={20} value={value} onChange={(event) => setValue(event.target.value)} hint="Paste a document, spec or notes as Markdown. Up to 200,000 characters." />
        )}
        {(kind === "file" || kind === "folder") && (
          <Button variant="secondary" data-autofocus icon={<FolderOpen size={15} />} loading={choosing} disabled={choosing || saving} onClick={() => void choose()}>Choose a {kind}…</Button>
        )}
        {kind === "file" && (
          <TextField
            label="Or type its path"
            value={value}
            onChange={(event) => setValue(event.target.value)}
            placeholder="~/Documents/project/spec.md"
            hint="Memoprism imports a text copy (Markdown, text, data or source code, up to 1 MB). Keys, .env and credentials files are refused."
          />
        )}
        {kind === "folder" && (
          <TextField
            label="Or type its path"
            value={value}
            onChange={(event) => setValue(event.target.value)}
            placeholder="~/code/project"
            hint="It's saved as a reference and helps Memoprism recognize work in it. Its files are not read or imported."
          />
        )}
        {kind === "url" && (
          <TextField
            label="Web address"
            data-autofocus
            value={value}
            onChange={(event) => setValue(event.target.value)}
            placeholder="https://…"
            hint="Saved as a reference only. Memoprism never opens or downloads it."
          />
        )}
        <TextField label="Name" optional maxLength={200} value={label} onChange={(event) => setLabel(event.target.value)} hint="Shown in the list. Defaults to the first line, file name or address." />
        {error && <p className="error-message" role="alert">{error}</p>}
        <div className="modal-actions">
          <Button variant="secondary" disabled={saving} onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={saving} loading={saving}>Add</Button>
        </div>
      </form>
    </Modal>
  );
}

function isMarkdown(resource: ProjectResourceRecord) {
  return resource.kind === "note" || resource.kind === "text" || /\.(md|markdown|mdx)$/i.test(resource.location ?? "");
}

/** Memoprism's stored copy, rendered as safe Markdown or plain text. */
function ViewResourceDialog({ resource, onClose }: { resource: ProjectResourceRecord; onClose: () => void }) {
  const full = useResource(() => api.getProjectResource(resource.id), [resource.id], undefined, { dropWithdrawn: true });
  const content = full.data?.content;
  return (
    <Modal title={resource.label} wide onClose={onClose}>
      <p className="field-hint">Memoprism's stored copy{resource.refreshedAt ? `, imported ${new Date(resource.refreshedAt * 1000).toLocaleString()}` : ""}. Shown as text; nothing in it runs.</p>
      {full.loading && !full.data && <p className="field-hint" role="status">Loading…</p>}
      {full.error && <p className="error-message" role="alert">{full.error}</p>}
      {full.data && (content
        ? <div className="project-resource-content">{isMarkdown(resource) ? <MarkdownMessage>{content}</MarkdownMessage> : <pre>{content}</pre>}</div>
        : <p className="projects-empty">No stored text.</p>)}
      <div className="modal-actions"><Button variant="secondary" onClick={onClose}>Close</Button></div>
    </Modal>
  );
}

function RenameResourceDialog({ resource, onClose, onSaved }: { resource: ProjectResourceRecord; onClose: () => void; onSaved: () => void }) {
  const [label, setLabel] = useState(resource.label);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setError("");
    try {
      await api.updateProjectResource(resource.id, { label });
      onSaved();
      onClose();
    } catch (cause) {
      setError(errorMessage(cause));
      setSaving(false);
    }
  };
  return (
    <Modal title="Rename resource" onClose={() => { if (!saving) onClose(); }}>
      <form className="stack-form" noValidate onSubmit={(event) => void submit(event)}>
        <TextField label="Name" data-autofocus maxLength={200} value={label} onChange={(event) => setLabel(event.target.value)} />
        {error && <p className="error-message" role="alert">{error}</p>}
        <div className="modal-actions">
          <Button variant="secondary" disabled={saving} onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={saving || !label.trim()} loading={saving}>Save</Button>
        </div>
      </form>
    </Modal>
  );
}

function RemoveResourceDialog({ resource, onClose, onRemoved }: { resource: ProjectResourceRecord; onClose: () => void; onRemoved: () => void }) {
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const remove = async () => {
    setSaving(true);
    setError("");
    try {
      await api.removeProjectResource(resource.id);
      onRemoved();
      onClose();
    } catch (cause) {
      setError(errorMessage(cause));
      setSaving(false);
    }
  };
  const original = resource.kind === "file" ? " Your original file is never touched." : resource.kind === "folder" ? " The folder itself is never touched." : "";
  return (
    <Modal title={saving ? "Removing…" : `Remove "${resource.label}"?`} onClose={() => { if (!saving) onClose(); }}>
      <p>
        This deletes Memoprism's stored copy and removes it from this project, so search, briefs and AI apps can no longer find it.{original}
      </p>
      {resource.kind === "folder" && <p className="field-hint">Memoprism also stops using this folder to recognize work for the project, unless you added that rule yourself.</p>}
      {error && <p className="error-message" role="alert">{error}</p>}
      <div className="modal-actions">
        <Button variant="secondary" disabled={saving} onClick={onClose}>Cancel</Button>
        <Button variant="destructive" disabled={saving} loading={saving} onClick={() => void remove()}>Remove</Button>
      </div>
    </Modal>
  );
}

function ResourceRow({ resource, onChanged, onOpen }: { resource: ProjectResourceRecord; onChanged: () => void; onOpen: (dialog: Dialog) => void }) {
  const [busy, setBusy] = useState(false);
  // The row goes while the list loads again; why its change failed must not.
  const [error, setError] = useKeptState(`resource:${resource.id}`, "");
  const stateId = useId();
  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setError("");
    try {
      await work();
      onChanged();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };
  const viewable = resource.kind === "note" || resource.kind === "text" || (resource.kind === "file" && resource.mode === "imported");
  const detail = resource.kind === "url"
    ? `${displayUrl(resource.location ?? "")} · saved as a reference, not fetched`
    : resource.location ?? resource.preview;
  const Icon = KIND_ICON[resource.kind];
  const shared = resource.sharedWithAgents;
  return (
    <li className="resource-tile">
      <div className="resource-tile-main">
        <span className={`resource-tile-icon is-${resource.kind}`} aria-hidden="true"><Icon size={18} /></span>
        <div>
          <strong>{resource.pinned && <Pin size={13} aria-label="Pinned" />}{resource.label}</strong>
          <small>
            {KIND_LABEL[resource.kind]}
            {resource.mode === "imported" && resource.kind === "file" ? " · imported copy" : ""}
            {" · "}
            <span className={resource.status === "ready" ? undefined : "resource-tile-problem"}>{STATUS_LABEL[resource.status]}</span>
          </small>
        </div>
      </div>
      {detail && <p className="resource-tile-detail">{detail}</p>}
      {resource.error && <p className="resource-tile-problem"><TriangleAlert size={14} aria-hidden="true" /><span>{resource.error}</span></p>}
      {error && <p className="error-message" role="alert">{error}</p>}
      <div className="resource-tile-actions">
        {viewable && <IconButton size="sm" icon={<Eye size={16} />} label={`View ${resource.label}`} title="View" onClick={() => onOpen({ type: "view", resource })} />}
        <IconButton size="sm" icon={resource.pinned ? <PinOff size={16} /> : <Pin size={16} />} label={`${resource.pinned ? "Unpin" : "Pin"} ${resource.label}`} title={resource.pinned ? "Unpin" : "Pin"} disabled={busy} onClick={() => void run(() => api.updateProjectResource(resource.id, { pinned: !resource.pinned }))} />
        {(resource.kind === "file" || resource.kind === "folder") && (
          <IconButton size="sm" icon={<RefreshCw size={16} />} label={`Refresh ${resource.label}`} title="Refresh" disabled={busy} onClick={() => void run(() => api.refreshProjectResource(resource.id))} />
        )}
        <IconButton size="sm" icon={<Pencil size={16} />} label={`Rename ${resource.label}`} title="Rename" onClick={() => onOpen({ type: "rename", resource })} />
        <IconButton size="sm" icon={<Trash2 size={16} />} label={`Remove ${resource.label}`} title="Remove" onClick={() => onOpen({ type: "remove", resource })} />
      </div>
      <div className={`resource-share${shared ? " is-on" : ""}`}>
        {shared ? <Share2 size={16} aria-hidden="true" /> : <Lock size={16} aria-hidden="true" />}
        <Switch
          placement="end"
          label="Shared with AI apps"
          aria-describedby={stateId}
          checked={shared}
          disabled={busy}
          onChange={(event) => { const next = event.target.checked; void run(() => api.updateProjectResource(resource.id, { sharedWithAgents: next })); }}
        />
        <small id={stateId}>{shared ? <><b>On.</b> AI apps you let read this project can get its name and {resource.kind === "url" ? "address" : "short excerpts"}.</> : <><b>Off.</b> Private. AI apps don't get this attachment.</>}</small>
      </div>
    </li>
  );
}

/** The Context tab's "Knowledge and resources": attach, share, pin, view, refresh, rename and remove. */
export function ProjectResources({ projectId, revision = 0 }: { projectId: string; revision?: number }) {
  const resources = useResource(() => api.listProjectResources(projectId), [projectId, revision], undefined, { dropWithdrawn: true });
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const reload = () => void resources.refresh();
  useWithdrawn(() => setDialog((open) => (open?.type === "view" ? null : open)));
  const list = resources.data ?? [];
  return (
    <section className="about-tab-part" aria-labelledby="project-resources-title">
      <div className="about-tab-part-head">
        <span className="about-part-icon is-waiting" aria-hidden="true"><Library size={20} /></span>
        <div>
          <h2 id="project-resources-title">Knowledge and resources</h2>
          <p>
            Notes, text, files, folders and links you attach to this project. Search and your briefs use them. Each one is private
            until you turn on <em>Shared with AI apps</em>: then AI apps you allowed to read this project get its name and short
            excerpts, marked as your documents rather than instructions. Links are saved as references and never fetched.
          </p>
        </div>
        <AddMenu onPick={(kind) => setDialog({ type: "add", kind })} />
      </div>
      {resources.error && !resources.data && (
        <p className="notice error" role="alert">Couldn't load resources: {resources.error} <Button variant="secondary" size="sm" onClick={reload}>Try again</Button></p>
      )}
      {resources.loading && !resources.data && <p className="field-hint" role="status">Loading…</p>}
      {resources.data && (list.length
        ? <ul className="resource-tiles" aria-label="Attached resources">{list.map((resource) => <ResourceRow key={resource.id} resource={resource} onChanged={reload} onOpen={setDialog} />)}</ul>
        : <p className="fact-empty">Nothing attached yet. Add a note, paste a document, import a file, or save a link.</p>)}
      {dialog?.type === "add" && <AddResourceDialog projectId={projectId} kind={dialog.kind} onClose={() => setDialog(null)} onAdded={reload} />}
      {dialog?.type === "view" && <ViewResourceDialog resource={dialog.resource} onClose={() => setDialog(null)} />}
      {dialog?.type === "rename" && <RenameResourceDialog resource={dialog.resource} onClose={() => setDialog(null)} onSaved={reload} />}
      {dialog?.type === "remove" && <RemoveResourceDialog resource={dialog.resource} onClose={() => setDialog(null)} onRemoved={reload} />}
    </section>
  );
}
