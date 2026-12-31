import { FileText, Pencil, ScrollText, Share2, Target, type LucideIcon } from "lucide-react";
import { ReactNode, useRef } from "react";
import { Button } from "@/components/ui/button";
import { TextArea } from "@/components/ui/text-area";
import { MarkdownMessage } from "../MarkdownMessage";
import { ProjectMemorySection } from "../ProjectMemory";
import { relativeSeconds } from "../ProjectMemory";
import { useResource } from "../../hooks/useResource";
import type { ProjectContext, ProjectContextField, ProjectRecord } from "../../types";
import { LongText } from "./LongText";
import { ProjectImportSection } from "./ProjectImportSection";
import { ProjectResources } from "./ProjectResources";
import { type ContextFieldEditor, useContextField } from "./useContextField";
import "./project-tabs.css";

type ContextResource = ReturnType<typeof useResource<ProjectContext>>;

/** Saving…, Saved, Failed with Retry, or a conflict to settle; announced politely. */
export function SaveStatus({ editor }: { editor: ContextFieldEditor }) {
  const { state } = editor;
  if (state.kind === "idle") return editor.dirty ? <small className="context-save-state">Unsaved changes</small> : null;
  if (state.kind === "saving") return <small className="context-save-state" role="status">Saving…</small>;
  if (state.kind === "saved") return <small className="context-save-state is-saved" role="status">Saved</small>;
  if (state.kind === "failed") {
    return (
      <span className="context-save-state is-failed" role="alert">
        Couldn't save: {state.message} <button type="button" className="now-link" onClick={() => void editor.save()}>Try again</button>
      </span>
    );
  }
  return (
    <span className="context-save-state is-conflict" role="alert">
      This changed somewhere else since you started editing.{" "}
      <button type="button" className="now-link" onClick={() => void editor.reloadLatest()}>Reload latest</button>
      {" · "}
      <button type="button" className="now-link" onClick={() => void editor.keepMine()}>Keep mine</button>
    </span>
  );
}

/** The editing form for one context field: text area with a limit, Save and Cancel. */
export function ContextFieldForm({ editor, label, hint, minRows = 6 }: { editor: ContextFieldEditor; label: string; hint?: ReactNode; minRows?: number }) {
  const busy = editor.state.kind === "saving";
  return (
    <form
      className="context-field-form"
      onSubmit={(event) => { event.preventDefault(); void editor.save(); }}
      onKeyDown={(event) => {
        if (event.key === "Escape" && !editor.dirty) { event.preventDefault(); editor.cancel(); }
      }}
    >
      <TextArea
        label={label}
        autoFocus
        counter
        maxLength={editor.limit}
        minRows={minRows}
        maxRows={24}
        value={editor.draft ?? ""}
        hint={hint}
        onChange={(event) => editor.setDraft(event.target.value)}
        onSubmitShortcut={() => void editor.save()}
      />
      <div className="context-field-actions">
        <Button type="submit" variant="primary" size="sm" disabled={busy} loading={busy}>Save</Button>
        <Button variant="ghost" size="sm" disabled={busy} onClick={editor.cancel}>Cancel</Button>
        <SaveStatus editor={editor} />
      </div>
    </form>
  );
}

const SHARING_RULE = "Shared with AI apps that can read this project.";

const FIELDS: { field: ProjectContextField; icon: LucideIcon; title: string; detail: string; empty: string; markdown: boolean; hint: string }[] = [
  {
    field: "about",
    icon: FileText,
    title: "About this project",
    detail: "What it is, who it's for, and anything an assistant should know. Written by you; Memoprism never rewrites it.",
    empty: "Nothing written yet.",
    markdown: true,
    hint: "Markdown. Up to 50,000 characters.",
  },
  {
    field: "objective",
    icon: Target,
    title: "Current objective",
    detail: "What you're trying to get done now. It shows as one line on Overview, and only you set it.",
    empty: "No objective set.",
    markdown: false,
    hint: "Plain text. Up to 2,000 characters.",
  },
  {
    field: "instructions",
    icon: ScrollText,
    title: "Project instructions",
    detail: "How AI apps should work on this project. Delivered as your project instructions, below Memoprism's own permission rules.",
    empty: "No instructions yet.",
    markdown: true,
    hint: "Markdown. Up to 20,000 characters.",
  },
];

function ContextFieldSection({ projectId, context, config }: { projectId: string; context: ContextResource; config: (typeof FIELDS)[number] }) {
  const editor = useContextField(projectId, config.field, context);
  const value = editor.saved;
  const headingId = `context-${config.field}-title`;
  const Icon = config.icon;
  const card = useRef<HTMLElement>(null);
  return (
    <section ref={card} className={`context-doc is-${config.field}${value.trim() || editor.editing ? "" : " is-empty"}`} aria-labelledby={headingId}>
      <div className="context-doc-head">
        <span className="context-doc-icon" aria-hidden="true"><Icon size={18} /></span>
        <div>
          <h2 id={headingId}>{config.title}</h2>
          <p>{config.detail}</p>
        </div>
        {!editor.editing && (
          <Button variant="secondary" size="sm" icon={<Pencil size={14} />} disabled={!context.data} onClick={editor.start} aria-label={`Edit ${config.title.toLowerCase()}`}>Edit</Button>
        )}
      </div>
      {editor.editing ? (
        <ContextFieldForm editor={editor} label={config.title} hint={config.hint} minRows={config.field === "objective" ? 2 : 8} />
      ) : (
        value.trim()
          ? config.markdown
            ? <LongText text={value} card={card}><MarkdownMessage>{value}</MarkdownMessage></LongText>
            : <div className="context-field-body"><p>{value}</p></div>
          : <p className="context-doc-empty">{config.empty}</p>
      )}
      <footer>
        <span className="context-doc-rule"><Share2 size={14} aria-hidden="true" />{SHARING_RULE}</span>
        {!editor.editing && <SaveStatus editor={editor} />}
      </footer>
    </section>
  );
}

/**
 * The project's Context tab: what the user wrote (about, objective, instructions),
 * then what Memoprism learned and what agents reported, then importing and attached resources.
 */
export function ProjectContextTab({ project, context, activityRevision, onImported }: { project: ProjectRecord; context: ContextResource; activityRevision: number; onImported: () => void }) {
  return (
    <div className="project-context">
      {context.error && !context.data && (
        <p className="notice error" role="alert">Couldn't load your notes for this project: {context.error} <Button variant="secondary" size="sm" onClick={() => void context.reload()}>Try again</Button></p>
      )}
      {context.loading && !context.data && <p className="field-hint" role="status">Loading…</p>}
      {FIELDS.map((config) => <ContextFieldSection key={config.field} projectId={project.id} context={context} config={config} />)}
      {context.data && context.data.updatedAt > 0 && <p className="context-updated">Last edited {relativeSeconds(context.data.updatedAt)}</p>}

      <ProjectMemorySection revision={activityRevision} project={{ id: project.id, name: project.name, names: [project.name, ...project.aliases] }} />

      {project.status === "active" && <ProjectImportSection projectId={project.id} onImported={onImported} />}

      <ProjectResources revision={activityRevision} projectId={project.id} />
    </div>
  );
}
