import { FormEvent, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { TextArea } from "@/components/ui/text-area";
import { TextField } from "@/components/ui/text-field";
import { errorMessage, Modal } from "../ui";
import { api } from "../../lib/api";
import { projectHref } from "../../lib/routes";
import type { MemoryProvenance, ProjectRecord } from "../../types";
import { relativeSeconds } from "../ProjectMemory";

export const PROJECT_NAME_LIMIT = 120;
export const PROJECT_DESCRIPTION_LIMIT = 1_000;

/** Fired by the sidebar, the command menu and All projects; the shell opens one dialog. */
export const CREATE_PROJECT_EVENT = "memoprism:create-project";

export function requestCreateProject() {
  window.dispatchEvent(new Event(CREATE_PROJECT_EVENT));
}

/** Newest activity first, falling back to when the project last changed. */
export function byRecency(a: ProjectRecord, b: ProjectRecord): number {
  return (b.lastActiveAt ?? b.updatedAt) - (a.lastActiveAt ?? a.updatedAt);
}

/** Active projects as the sidebar lists them: pinned first, then recently active. */
export function sidebarProjects(projects: ProjectRecord[]): ProjectRecord[] {
  const active = projects.filter((project) => project.status === "active");
  return [...active.filter((project) => project.pinned).sort(byRecency), ...active.filter((project) => !project.pinned).sort(byRecency)];
}

export function lastActiveLabel(project: ProjectRecord, now = new Date()): string {
  return project.lastActiveAt ? `Active ${relativeSeconds(project.lastActiveAt, now)}` : "No activity yet";
}

/** Where a claim came from, in the words the workspace shows beside it. */
export function provenanceLabel(provenance: MemoryProvenance | "user_authored", agentName?: string | null): string {
  switch (provenance) {
    case "user_authored": return "Added by you";
    case "user_confirmed": return "Confirmed by you";
    case "observed": return "Seen in your activity";
    case "inferred": return "Memoprism's guess";
    case "agent_reported": return `Reported by ${agentName || "an AI app"}`;
  }
}

/** Name (required) and what the user is working on; opens the new project's Overview. */
export function CreateProjectDialog({ onClose }: { onClose: () => void }) {
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [nameError, setNameError] = useState("");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const nameRef = useRef<HTMLInputElement>(null);

  // The pressed button is disabled while saving, which drops its focus: a failure returns it to the name.
  useEffect(() => { if (error) nameRef.current?.focus(); }, [error]);
  useEffect(() => { if (name.trim()) setNameError(""); }, [name]);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!name.trim()) {
      setNameError("Give the project a name.");
      nameRef.current?.focus();
      return;
    }
    setSaving(true);
    setError("");
    try {
      const project = await api.createProject(name.trim(), description.trim() || undefined);
      onClose();
      window.location.hash = projectHref(project.id);
    } catch (cause) {
      setError(errorMessage(cause));
      setSaving(false);
    }
  };

  return (
    <Modal title="Create project" onClose={() => { if (!saving) onClose(); }}>
      <form className="stack-form create-project-form" noValidate onSubmit={(event) => void submit(event)}>
        <TextField
          ref={nameRef}
          label="Project name"
          data-autofocus
          counter
          required
          maxLength={PROJECT_NAME_LIMIT}
          value={name}
          error={nameError || undefined}
          onChange={(event) => setName(event.target.value)}
          placeholder="Thesis, Client portal, Home renovation…"
        />
        <TextArea
          label="What are you working on?"
          optional
          counter
          maxLength={PROJECT_DESCRIPTION_LIMIT}
          minRows={3}
          value={description}
          onChange={(event) => setDescription(event.target.value)}
          hint="A sentence or two. You can add more on the project's About tab."
        />
        <p className="field-hint">Memoprism looks for this project’s name in recorded activity and keeps matching new work. You can also match a folder or website from Overview.</p>
        {error && <p className="error-message" role="alert">{error}</p>}
        <div className="modal-actions">
          <Button variant="secondary" disabled={saving} onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={saving} loading={saving}>Create project</Button>
        </div>
      </form>
    </Modal>
  );
}
