import { Bot, FileText, Pencil, ScrollText, Share2, Target, type LucideIcon } from "lucide-react";
import { ReactNode, useId, useLayoutEffect, useRef } from "react";
import { Button } from "@/components/ui/button";
import { TextArea } from "@/components/ui/text-area";
import { MarkdownMessage } from "../MarkdownMessage";
import { ProjectMemorySection } from "../ProjectMemory";
import { relativeSeconds } from "../ProjectMemory";
import { useResource } from "../../hooks/useResource";
import type { AboutSuggestion, ProjectContext, ProjectContextField, ProjectRecord } from "../../types";
import { LongText } from "./LongText";
import { ProjectImportSection } from "./ProjectImportSection";
import { ProjectResources } from "./ProjectResources";
import { type AboutReview, useAboutReview } from "./useAboutReview";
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
  if (state.kind === "recheck") {
    return <span className="context-save-state is-conflict" role="alert">Your notes for this project changed somewhere else, so nothing was replaced. Your edit is kept. Check the current text, then save again.</span>;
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
export function ContextFieldForm({ editor, label, hint, minRows = 6, save = "Save" }: { editor: ContextFieldEditor; label: string; hint?: ReactNode; minRows?: number; save?: string }) {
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
        <Button type="submit" variant="primary" size="sm" disabled={busy} loading={busy}>{save}</Button>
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
    detail: "What it is, who it's for, and anything an assistant should know. AI apps can suggest text, but nothing changes until you accept it.",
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

const appName = (suggestion: AboutSuggestion) => suggestion.clientName.trim() || "an AI app";
/** The name where a sentence starts with it. */
const leadingAppName = (suggestion: AboutSuggestion) => appName(suggestion).replace(/^an AI app$/, "An AI app");

/**
 * One suggested description: who sent it, what it says, and what to do with it.
 * Its source is shown whole and as it is, since that is what gets saved.
 */
function SuggestedAbout({ card, replaces, review }: { card: AboutReview["cards"][number]; replaces: boolean; review: AboutReview }) {
  const titleId = useId();
  const { suggestion, newer } = card;
  const app = appName(suggestion);
  const off = review.cardsOff || Boolean(newer);
  return (
    <article className="about-version is-suggested" aria-labelledby={titleId}>
      <h3 id={titleId}><Bot size={15} aria-hidden="true" /><span>{leadingAppName(suggestion)} suggested a description</span></h3>
      <small>{relativeSeconds(suggestion.createdAt)}</small>
      <p className="about-source">{suggestion.text}</p>
      <p className="about-version-note">Other AI apps can't see this until you use it. If you dismiss it, {app} can't suggest another for this project for 30 days.</p>
      <div className="context-field-actions">
        <Button size="sm" disabled={off} onClick={() => void review.use(suggestion)} aria-label={replaces ? `Replace current text with the description from ${app}` : `Use this description from ${app}`}>{replaces ? "Replace current text" : "Use this"}</Button>
        <Button variant="secondary" size="sm" disabled={off} data-suggestion={newer ? undefined : suggestion.id} onClick={() => review.open(suggestion)} aria-label={`Edit the description from ${app}`}>Edit</Button>
        <Button variant="ghost" size="sm" disabled={off} onClick={() => void review.dismiss(suggestion)} aria-label={`Dismiss the description from ${app}`}>Dismiss</Button>
      </div>
      {/* Below the buttons, so that they stay where they are. */}
      {newer && <p className="about-version-note" role="status">{leadingAppName(suggestion)} sent a newer version. <button type="button" className="now-link" disabled={review.cardsOff} data-suggestion={suggestion.id} onClick={() => review.showNewer(card)}>Show it</button></p>}
    </article>
  );
}

/** A suggested description being edited before it is used. */
function SuggestedAboutEditor({ projectId, context, suggestion, replaces, review }: { projectId: string; context: ContextResource; suggestion: AboutSuggestion; replaces: boolean; review: AboutReview }) {
  const editor = useContextField(projectId, "about", context, { text: suggestion.text, accept: review.acceptEdited });
  const { editing } = editor;
  const saved = editor.state.kind === "saved";
  const close = useRef(review.close);
  close.current = review.close;
  // Saved, cancelled, or discarded on the way to another page. Before the next paint, so the text is not shown twice.
  useLayoutEffect(() => { if (!editing) close.current(saved); }, [editing, saved]);
  const app = appName(suggestion);
  return (
    <div className="about-version is-suggested">
      {review.gone && editor.state.kind !== "saving" && (
        <p className="about-version-note" role="status">
          {review.newer ? `${leadingAppName(suggestion)} sent a newer description while you were editing. Your text is kept. Save it, or cancel to go back.` : "This suggestion is no longer available. Your text is kept, and you can still save it."}
        </p>
      )}
      <ContextFieldForm editor={editor} label={`Description suggested by ${app}`} hint="Markdown. Up to 50,000 characters. Other AI apps can't see this until you save it." minRows={8} save={replaces ? "Replace current text" : "Save"} />
    </div>
  );
}

function AboutSection({ revision, ...props }: { projectId: string; context: ContextResource; config: (typeof FIELDS)[number]; revision: number }) {
  return <ContextFieldSection {...props} review={useAboutReview(props.projectId, props.context, revision)} />;
}

function ContextFieldSection({ projectId, context, config, review }: { projectId: string; context: ContextResource; config: (typeof FIELDS)[number]; review?: AboutReview }) {
  const editor = useContextField(projectId, config.field, context);
  const value = editor.saved;
  const written = Boolean(value.trim());
  const headingId = `context-${config.field}-title`;
  const Icon = config.icon;
  const ownCard = useRef<HTMLElement>(null);
  const card = review?.card ?? ownCard;
  const current = useRef<HTMLElement>(null);
  const waiting = review && context.data ? review.cards : [];
  const reviewing = review && context.data && !editor.editing && (review.opened || waiting.length > 0) ? review : undefined;
  return (
    <section ref={card} className={`context-doc is-${config.field}${written || editor.editing ? "" : " is-empty"}`} aria-labelledby={headingId}>
      <div className="context-doc-head">
        <span className="context-doc-icon" aria-hidden="true"><Icon size={18} /></span>
        <div>
          <h2 id={headingId} tabIndex={review ? -1 : undefined}>{config.title}</h2>
          <p>{config.detail}</p>
        </div>
        {!editor.editing && !review?.opened && (
          <Button variant="secondary" size="sm" icon={<Pencil size={14} />} disabled={!context.data || review?.busy} onClick={() => { review?.clear(); editor.start(); }} aria-label={`Edit ${config.title.toLowerCase()}`}>Edit</Button>
        )}
      </div>
      {editor.editing ? (
        <ContextFieldForm editor={editor} label={config.title} hint={config.hint} minRows={config.field === "objective" ? 2 : 8} />
      ) : (
        written
          ? config.markdown
            ? !reviewing && <LongText text={value} card={card}><MarkdownMessage>{value}</MarkdownMessage></LongText>
            : <div className="context-field-body"><p>{value}</p></div>
          : <p className="context-doc-empty">{config.empty}</p>
      )}
      {editor.editing && waiting.length > 0 && <p className="about-aside">{waiting.length === 1 ? `${leadingAppName(waiting[0].suggestion)} suggested a description.` : `${waiting.length} AI apps suggested a description.`} Save or cancel your edit to review it.</p>}
      {review?.error && <p className="about-aside is-error" role="alert">{review.error}</p>}
      {reviewing && (
        <div className={`about-versions${written ? " is-compared" : ""}`}>
          {written && (
            <section ref={current} className="about-version" aria-label="Current text">
              <h3>Current text</h3>
              <LongText text={value} card={current}><MarkdownMessage>{value}</MarkdownMessage></LongText>
            </section>
          )}
          <div className="about-suggested">
            {reviewing.opened
              ? <SuggestedAboutEditor key={reviewing.opened.id} projectId={projectId} context={context} suggestion={reviewing.opened} replaces={written} review={reviewing} />
              : waiting.map((item) => <SuggestedAbout key={item.suggestion.id} card={item} replaces={written} review={reviewing} />)}
          </div>
        </div>
      )}
      {review?.loadFailed && <p className="about-aside is-error" role="alert">Couldn't check for suggested descriptions. <button type="button" className="now-link" onClick={() => void review.reload()}>Try again</button></p>}
      <footer>
        <span className="context-doc-rule"><Share2 size={14} aria-hidden="true" />{SHARING_RULE}</span>
        {!editor.editing && (review?.notice
          ? <small className="context-save-state is-saved" role="status">{review.notice}</small>
          : <SaveStatus editor={editor} />)}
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
      {FIELDS.map((config) => config.field === "about"
        ? <AboutSection key={config.field} projectId={project.id} context={context} config={config} revision={activityRevision} />
        : <ContextFieldSection key={config.field} projectId={project.id} context={context} config={config} />)}
      {context.data && context.data.updatedAt > 0 && <p className="context-updated">Last edited {relativeSeconds(context.data.updatedAt)}</p>}

      <ProjectMemorySection revision={activityRevision} project={{ id: project.id, name: project.name, names: [project.name, ...project.aliases] }} />

      {project.status === "active" && <ProjectImportSection projectId={project.id} onImported={onImported} />}

      <ProjectResources revision={activityRevision} projectId={project.id} />
    </div>
  );
}
