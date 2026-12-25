import { Check, ChevronRight, CircleHelp, Eye, FolderClosed, Laptop, LockKeyhole, PenLine, Pencil, Plus, RefreshCw, Share2, Trash2, X } from "lucide-react";
import { FormEvent, ReactNode, useState } from "react";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { TextArea } from "@/components/ui/text-area";
import { TextField } from "@/components/ui/text-field";
import { CopyProfile } from "../components/CopyProfile";
import { ProfilePreviewButton } from "../components/ProfilePreview";
import { EarlierDecisions, SharedFacts, UnsharedFacts, usePersonalFacts, WaitingFacts } from "../components/PersonalFacts";
import { conflictOf } from "../components/ProjectMemory";
import { errorMessage, Modal, PageHeader, ResourceState } from "../components/ui";
import { useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import { projectHref } from "../lib/routes";
import { offerUndo } from "../lib/undo";
import { useAppStatus } from "../state/AppStatus";
import type { ProfileData, ProfileItem } from "../types";

/** Profile sections are personal; the projects section holds only older name-based project corrections. */
const PROJECTS_SECTION = "projects";

/** Inferred sections whose items can become facts about the user. */
const FACT_SECTIONS = new Set(["interests", "skills", "patterns"]);

const PROVENANCE_WORDS: Record<ProfileItem["provenance"], string> = { user: "Added by you", inferred: "Memoprism's guess", observed: "Seen in your activity" };

/** Observed and guessed items look different and say which they are; the key above the list explains the icons. */
const LEARNED_ICONS = { inferred: CircleHelp, observed: Eye };

function PartHead({ id, title, icon, tone, children }: { id: string; title: string; icon: ReactNode; tone: "shared" | "local"; children: ReactNode }) {
  return (
    <div className="about-part-head">
      <span className={`about-part-icon is-${tone}`} aria-hidden="true">{icon}</span>
      <div>
        <h2 id={id}>{title}</h2>
        <p>{children}</p>
      </div>
    </div>
  );
}

/**
 * About you, in three parts that each have one sharing rule: what waits for an
 * answer (not shared), what AI apps can read, and what stays on this Mac. Each
 * project keeps its own memory on its Context tab, linked at the end.
 */
export function ProfilePage() {
  const resource = useResource(() => api.profile(), [], "profile");
  const facts = usePersonalFacts();
  const [showForm, setShowForm] = useState(false);
  const [label, setLabel] = useState("");
  const [description, setDescription] = useState("");
  const [editingId, setEditingId] = useState<string>();
  const [summaryDraft, setSummaryDraft] = useState("");
  const [showSummaryForm, setShowSummaryForm] = useState(false);
  const [error, setError] = useState("");
  const [formError, setFormError] = useState("");
  const [saving, setSaving] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshMessage, setRefreshMessage] = useState("");

  // Re-derives the summary and inferences with the on-device model; corrections stay authoritative.
  const refresh = async () => {
    setRefreshing(true);
    setRefreshMessage("Updating what Memoprism understands…");
    try {
      await api.refreshProfile();
      await Promise.all([resource.reload(), facts.reload()]);
      setRefreshMessage("Updated from recent activity.");
    } catch (cause) {
      setRefreshMessage(errorMessage(cause));
    } finally {
      setRefreshing(false);
    }
  };

  const mutate = (work: Promise<ProfileData>) => {
    setError("");
    void work.then(resource.setData).catch((cause) => setError(errorMessage(cause)));
  };

  /** A removal that can be taken back for a few seconds. */
  const remove = (work: Promise<ProfileData>, message: string) => {
    mutate(work.then((profile) => {
      offerUndo(profile.undoId, message, resource.reload);
      return profile;
    }));
  };

  // Confirming a guess moves it to the shared facts, the one place facts are approved.
  const confirm = (item: ProfileItem) => mutate(api.confirmProfileItem(item.id).then(async (profile) => { await facts.reload(); return profile; }));

  const openForm = (item?: ProfileItem) => {
    setEditingId(item?.id);
    setLabel(item?.label ?? "");
    setDescription(item?.description ?? "");
    setFormError("");
    setShowForm(true);
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setFormError("");
    try {
      const profile = editingId
        ? await api.saveCorrection(label, description || undefined, editingId)
        : await api.saveCorrection(label, description || undefined);
      resource.setData(profile);
      setLabel("");
      setDescription("");
      setEditingId(undefined);
      setShowForm(false);
    } catch (cause) {
      setFormError(errorMessage(cause));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="page memory-page">
      <PageHeader
        eyebrow="Your profile"
        title="About you"
        description="What Memoprism knows about you, and who can see it."
        actions={(
          <>
            <Button variant="secondary" icon={<RefreshCw size={16} className={refreshing ? "spin" : ""} />} disabled={refreshing} onClick={() => void refresh()}>Refresh understanding</Button>
            <Button variant="primary" icon={<Plus size={16} />} onClick={() => openForm()}>Add a note about you</Button>
          </>
        )}
      />
      {refreshMessage && <p className="refresh-status" role="status">{refreshMessage}</p>}
      {error && <p className="notice error" role="alert">{error}</p>}
      <ResourceState {...resource}>
        {(profile) => {
          const personal = profile.sections.filter((section) => section.id !== PROJECTS_SECTION);
          const told = personal.flatMap((section) => section.items.filter((item) => item.provenance === "user"));
          const projectCorrections = profile.sections.find((section) => section.id === PROJECTS_SECTION)?.items.filter((item) => item.correctionId) ?? [];
          const learned = personal
            .map((section) => ({ ...section, items: section.items.filter((item) => item.provenance !== "user") }))
            .filter((section) => section.items.length);
          return (
            <div className="memory-layout">
              <WaitingFacts facts={facts} />

              <section className="about-part" aria-labelledby="profile-shared-title">
                <PartHead id="profile-shared-title" title="Shared with your AI apps" icon={<Share2 size={20} />} tone="shared">
                  Apps you let read your profile get what fits their question from this list, never all of it at once. <a className="now-link" href="#/agents">See which apps</a>
                </PartHead>
                <div className="about-part-actions"><ProfilePreviewButton /><CopyProfile /></div>
                <SharedFacts facts={facts} />
                <div className="memory-group fact-group">
                  <div className="fact-group-title">
                    <h3>Your notes</h3>
                    <Button size="sm" variant="ghost" icon={<Plus size={14} />} onClick={() => openForm()}>Add note</Button>
                  </div>
                  {told.length ? (
                    <div className="note-cards">
                      {told.map((item) => (
                        <article key={item.id} className="note-card">
                          <strong>{item.label}</strong>
                          {item.description && <p>{item.description}</p>}
                          <footer>
                            <small><PenLine size={14} aria-hidden="true" />{PROVENANCE_WORDS.user}</small>
                            <div className="fact-tools">
                              <IconButton variant="ghost" size="sm" label={`Edit note: ${item.label}`} title="Edit" icon={<Pencil size={15} />} onClick={() => openForm(item)} />
                              <IconButton variant="ghost" size="sm" label={`Remove note: ${item.label}`} title="Remove" icon={<Trash2 size={15} />} onClick={() => remove(api.removeCorrection(item.id), `Removed “${item.label}”.`)} />
                            </div>
                          </footer>
                        </article>
                      ))}
                    </div>
                  ) : <p className="fact-empty">Nothing yet. A note is something Memoprism should always treat as true.</p>}
                </div>
              </section>

              <section className="about-part is-local" aria-labelledby="profile-local-title">
                <PartHead id="profile-local-title" title="Only on this Mac" icon={<Laptop size={20} />} tone="local">
                  AI apps never get these. Memoprism uses them to answer you here.
                </PartHead>
                <div className="memory-group about-summary">
                  <div className="fact-group-title">
                    <h3>Summary</h3>
                    <div className="fact-tools">
                      <Button variant="ghost" size="sm" icon={<Pencil size={14} />} onClick={() => { setSummaryDraft(profile.summary); setFormError(""); setShowSummaryForm(true); }}>Edit summary</Button>
                      {profile.summary && <Button variant="ghost" size="sm" onClick={() => remove(api.saveProfileSummary(""), "Cleared your summary.")}>Clear</Button>}
                    </div>
                  </div>
                  <p className={profile.summary ? undefined : "is-quiet"}>{profile.summary || "No summary yet. Refresh understanding after some activity, or write one yourself."}</p>
                </div>
                <UnsharedFacts facts={facts} />
                <div className="memory-group fact-group">
                  <h3>What Memoprism has learned</h3>
                  <p className="fact-group-note">Confirm what's right to add it to the facts you share. Hide what isn't.</p>
                  {learned.length > 0 && (
                    <p className="learned-key" aria-hidden="true">
                      {(["inferred", "observed"] as const).filter((kind) => learned.some((section) => section.items.some((item) => item.provenance === kind))).map((kind) => {
                        const Icon = LEARNED_ICONS[kind];
                        return <span key={kind}><Icon size={14} />{PROVENANCE_WORDS[kind]}</span>;
                      })}
                    </p>
                  )}
                  {learned.map((section) => (
                    <div key={section.id} className="learned-group">
                      <h4>{section.title}</h4>
                      <ul className="learned-chips">
                        {section.items.map((item) => {
                          const guess = item.provenance === "inferred";
                          const Icon = guess ? LEARNED_ICONS.inferred : LEARNED_ICONS.observed;
                          return (
                            <li key={item.id} className={guess ? "is-guess" : undefined}>
                              <Icon size={15} aria-hidden="true" />
                              <div>
                                <strong>{item.label}</strong>
                                <span className="facts-sr">{PROVENANCE_WORDS[item.provenance]}</span>
                                {item.description && <p>{item.description}</p>}
                              </div>
                              {guess && (
                                <div className="fact-tools">
                                  {FACT_SECTIONS.has(section.id) && <IconButton variant="ghost" size="sm" label={`Confirm ${item.label}`} title="That's right" icon={<Check size={15} />} onClick={() => confirm(item)} />}
                                  <IconButton variant="ghost" size="sm" label={`Hide ${item.label}`} title="Hide" icon={<X size={15} />} onClick={() => remove(api.dismissInference(item.id), `Hid “${item.label}”.`)} />
                                </div>
                              )}
                            </li>
                          );
                        })}
                      </ul>
                    </div>
                  ))}
                  {!learned.length && <p className="fact-empty">Nothing yet. Refresh understanding once Memoprism has seen some of your work.</p>}
                </div>
                <EarlierDecisions facts={facts} />
              </section>

              <ProjectMemoryLinks>
                {projectCorrections.length > 0 && (
                  <div className="profile-items">
                    {projectCorrections.map((item) => (
                      <article key={item.id}>
                        <div>
                          <strong>{item.label}</strong>
                          <p>{item.description ?? "Project you named"}. Rename, archive or merge it in <a className="now-link" href="#/projects">Projects</a>.</p>
                        </div>
                        <span className="provenance user"><LockKeyhole size={13} />{PROVENANCE_WORDS.user}</span>
                        <div className="row-actions">
                          <IconButton variant="secondary" size="sm" label={`Remove correction for ${item.label}`} title="Remove" icon={<Trash2 size={15} />} onClick={() => remove(api.removeCorrection(item.correctionId!), `Removed “${item.label}”.`)} />
                        </div>
                      </article>
                    ))}
                  </div>
                )}
              </ProjectMemoryLinks>
            </div>
          );
        }}
      </ResourceState>
      {showForm && (
        <Modal title={editingId ? "Edit your note" : "Add a note about you"} onClose={() => setShowForm(false)}>
          <form className="stack-form" onSubmit={(event) => void submit(event)}>
            <TextField label="What should Memoprism know?" required value={label} onChange={(event) => setLabel(event.target.value)} placeholder="Privacy is more important to me than adding features" />
            <TextArea label="More detail (optional)" value={description} onChange={(event) => setDescription(event.target.value)} placeholder="This always wins over a guess." />
            <p className="field-hint">AI apps you let read your profile can read this.</p>
            {formError && <p className="error-message" role="alert">{formError}</p>}
            <div className="modal-actions"><Button variant="secondary" onClick={() => setShowForm(false)}>Cancel</Button><Button type="submit" variant="primary" disabled={saving}>Save</Button></div>
          </form>
        </Modal>
      )}
      {showSummaryForm && (
        <Modal title="Edit profile summary" onClose={() => setShowSummaryForm(false)}>
          <form className="stack-form" onSubmit={(event) => {
            event.preventDefault();
            setFormError("");
            void api.saveProfileSummary(summaryDraft).then((profile) => {
              resource.setData(profile);
              setShowSummaryForm(false);
            }).catch((cause) => setFormError(errorMessage(cause)));
          }}>
            <TextArea label="Summary" maxLength={600} value={summaryDraft} onChange={(event) => setSummaryDraft(event.target.value)} />
            {formError && <p className="error-message" role="alert">{formError}</p>}
            <div className="modal-actions"><Button variant="secondary" onClick={() => setShowSummaryForm(false)}>Cancel</Button><Button type="submit" variant="primary">Save summary</Button></div>
          </form>
        </Modal>
      )}
    </div>
  );
}

/** Not part of the profile: each project's memory is on its Context tab. Folded, unless something there needs review. */
function ProjectMemoryLinks({ children }: { children?: ReactNode }) {
  const { projects } = useAppStatus();
  const memory = useResource(() => api.projectMemory(), [], "project-memory");
  const active = (projects.data ?? []).filter((project) => project.status === "active").sort((a, b) => a.name.localeCompare(b.name));
  const conflicts = (project: { name: string; aliases: string[] }) => {
    const names = new Set([project.name, ...project.aliases].map((name) => name.trim().toLowerCase()));
    return (memory.data ?? [])
      .filter((entry) => [entry.project.name, ...entry.project.aliases].some((name) => names.has(name.trim().toLowerCase())))
      .flatMap((entry) => entry.items.filter((item) => conflictOf(item, entry.items) && ["current", "open"].includes(item.status))).length;
  };
  const toReview = active.reduce((sum, project) => sum + conflicts(project), 0);
  return (
    <details className="about-projects" open={toReview > 0 || undefined}>
      <summary><ChevronRight size={15} aria-hidden="true" />Memory in your projects{toReview > 0 && <small className="project-memory-review"> {toReview} to review</small>}</summary>
      <p className="fact-group-note">Each project keeps its own memory, and you choose per project which AI apps can read it. Open one to review what Memoprism learned there.</p>
      {active.length ? (
        <ul className="about-project-links" aria-label="Your projects">
          {active.map((project) => {
            const review = conflicts(project);
            return (
              <li key={project.id}>
                <a href={projectHref(project.id, "context")} title={project.name}>
                  <FolderClosed size={15} aria-hidden="true" />
                  <span>{project.name}</span>
                </a>
                {review > 0 && <small className="project-memory-review">{review} to review</small>}
              </li>
            );
          })}
        </ul>
      ) : <p className="field-hint">No projects yet. <a className="now-link" href="#/projects">Open All projects</a></p>}
      {children}
    </details>
  );
}
