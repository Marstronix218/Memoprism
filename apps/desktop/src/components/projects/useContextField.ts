import { useCallback, useEffect, useRef, useState } from "react";
import { errorMessage } from "../ui";
import type { useResource } from "../../hooks/useResource";
import { api, isConflictError } from "../../lib/api";
import { registerNavigationGuard } from "../../lib/routes";
import type { ProjectContext, ProjectContextField } from "../../types";

export const CONTEXT_LIMITS: Record<ProjectContextField, number> = {
  about: 50_000,
  objective: 2_000,
  instructions: 20_000,
};

export type SaveState =
  | { kind: "idle" }
  | { kind: "saving" }
  | { kind: "saved" }
  | { kind: "failed"; message: string }
  | { kind: "conflict" };

type ContextResource = Pick<ReturnType<typeof useResource<ProjectContext>>, "data" | "setData" | "reload">;

/** What is in force: for the objective, also one the user confirmed in memory, so it can be edited and cleared here. */
export function savedValue(context: ProjectContext | undefined, field: ProjectContextField): string {
  return context?.[field] || (field === "objective" && context?.confirmedObjective) || "";
}

/**
 * Edit one field of the user's project context: a draft while editing, save
 * with the optimistic-concurrency token, Saving…/Saved/Failed, a conflict to
 * settle (reload theirs or keep mine) and a guard against leaving with edits.
 */
export function useContextField(projectId: string, field: ProjectContextField, context: ContextResource) {
  const [draft, setDraft] = useState<string>();
  /** Whether the open editor holds a change of the user's, also when they emptied it. */
  const typed = useRef(false);
  const [state, setState] = useState<SaveState>({ kind: "idle" });
  const saved = savedValue(context.data, field);
  const current = useRef(saved);
  current.current = saved;
  const editing = draft !== undefined;
  const dirty = editing && draft !== saved;
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;

  useEffect(() => registerNavigationGuard({
    dirty: () => dirtyRef.current,
    discard: () => {
      dirtyRef.current = false;
      setDraft(undefined);
      setState({ kind: "idle" });
    },
  }), []);

  useEffect(() => {
    if (!dirty) return;
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  // An editor nobody typed in follows what is stored, so that saving it can't bring back what was forgotten.
  useEffect(() => {
    setDraft((current) => (current === undefined || typed.current ? current : saved));
  }, [saved]);
  const type = useCallback((value: string) => {
    typed.current = value !== current.current;
    setDraft(value);
  }, []);

  const start = useCallback(() => {
    typed.current = false;
    setDraft(savedValue(context.data, field));
    setState({ kind: "idle" });
  }, [context.data, field]);

  const cancel = useCallback(() => {
    dirtyRef.current = false;
    setDraft(undefined);
    setState({ kind: "idle" });
  }, []);

  const saveWith = useCallback(async (value: string, expectedUpdatedAt: number) => {
    setState({ kind: "saving" });
    try {
      const next = await api.saveProjectUserContext(projectId, { [field]: value }, expectedUpdatedAt);
      context.setData(next);
      dirtyRef.current = false;
      setDraft(undefined);
      setState({ kind: "saved" });
    } catch (cause) {
      setState(isConflictError(cause) ? { kind: "conflict" } : { kind: "failed", message: errorMessage(cause) });
    }
  }, [projectId, field, context]);

  const save = useCallback(async () => {
    if (draft === undefined || !context.data) return;
    if (draft === saved) {
      cancel();
      return;
    }
    await saveWith(draft, context.data.updatedAt);
  }, [draft, saved, context.data, cancel, saveWith]);

  /** Conflict: drop the draft and show what is stored now. */
  const reloadLatest = useCallback(async () => {
    cancel();
    await context.reload();
  }, [cancel, context]);

  /** Conflict: save the draft over what is stored now. */
  const keepMine = useCallback(async () => {
    if (draft === undefined) return;
    setState({ kind: "saving" });
    try {
      const latest = await api.projectUserContext(projectId);
      context.setData(latest);
      await saveWith(draft, latest.updatedAt);
    } catch (cause) {
      setState({ kind: "failed", message: errorMessage(cause) });
    }
  }, [draft, projectId, context, saveWith]);

  return { draft, setDraft: type, editing, dirty, saved, state, start, cancel, save, reloadLatest, keepMine, limit: CONTEXT_LIMITS[field] };
}

export type ContextFieldEditor = ReturnType<typeof useContextField>;
