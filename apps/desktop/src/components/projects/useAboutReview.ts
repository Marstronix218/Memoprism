import { useEffect, useRef, useState } from "react";
import { errorMessage } from "../ui";
import { useAutoRefresh } from "../../hooks/useAutoRefresh";
import { useResource } from "../../hooks/useResource";
import { api, isConflictError } from "../../lib/api";
import type { AboutSuggestion, ProjectContext } from "../../types";

type ContextResource = Pick<ReturnType<typeof useResource<ProjectContext>>, "data" | "setData">;

/** After a card goes, another can move under the pointer: how long the rest ignore clicks, so a double-click can't settle two. */
const REST_MS = 500;

/** A suggestion on screen, and the one its app sent since to replace it. */
interface SuggestionCard { suggestion: AboutSuggestion; newer?: AboutSuggestion }

/**
 * What to show after the list loaded again. No card turns into another, so a
 * click never lands on text that just arrived: a replaced suggestion stays until
 * the user asks for the newer one, and others are added below. One that is simply
 * gone goes, which moves those below it up; see `REST_MS`.
 */
function nextCards(cards: SuggestionCard[], data: AboutSuggestion[] = []): SuggestionCard[] {
  const fresh = data.filter((item) => !cards.some((card) => card.suggestion.id === item.id));
  const kept = cards.flatMap((card) => {
    if (data.some((item) => item.id === card.suggestion.id)) return [{ suggestion: card.suggestion }];
    const at = fresh.findIndex((item) => item.clientName === card.suggestion.clientName);
    return at < 0 ? [] : [{ suggestion: card.suggestion, newer: fresh.splice(at, 1)[0] }];
  });
  return [...kept, ...fresh.map((suggestion) => ({ suggestion }))];
}

/**
 * The descriptions AI apps suggested for one project, and what the user does
 * with them: use one as it is, edit it first, or dismiss it. Nothing is stored
 * before that, and never over text the user hasn't seen.
 */
export function useAboutReview(projectId: string, context: ContextResource, revision: number) {
  const list = useResource(() => api.projectAboutSuggestions(projectId), [projectId, revision], `about-suggestions:${projectId}`);
  const { reload } = list;
  useEffect(() => {
    let active = true;
    let stop: (() => void) | undefined;
    void api.onAboutSuggestion((id) => { if (active && id === projectId) void reload(); })
      .then((unlisten) => { if (active) stop = unlisten; else unlisten(); })
      .catch(() => undefined);
    return () => { active = false; stop?.(); };
  }, [projectId, reload]);
  // Also what changes without that event, such as one withdrawn or moved by a merge.
  useAutoRefresh(() => void list.refresh(), 30_000);
  const [shown, setShown] = useState<{ data?: AboutSuggestion[]; cards: SuggestionCard[] }>({ cards: [] });
  /** How often a card went, and how many of those the cards have rested from. */
  const [removals, setRemovals] = useState(0);
  const [rested, setRested] = useState(0);
  // While rendering, so that a replaced suggestion is never drawn as usable.
  if (shown.data !== list.data) {
    const cards = nextCards(shown.cards, list.data);
    setShown({ data: list.data, cards });
    if (shown.cards.some((old) => !cards.some((item) => item.suggestion.id === old.suggestion.id))) setRemovals((count) => count + 1);
  }
  useEffect(() => {
    const timer = window.setTimeout(() => setRested(removals), REST_MS);
    return () => window.clearTimeout(timer);
  }, [removals]);
  const card = useRef<HTMLElement>(null);
  /** The suggestion in the editor, as it was when opened. */
  const [opened, setOpened] = useState<AboutSuggestion>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  /** Where the keyboard goes once its control is gone: this suggestion's own button, else the card's heading. */
  const focusNext = useRef<string>(undefined);
  useEffect(() => {
    const next = focusNext.current;
    if (next === undefined) return;
    focusNext.current = undefined;
    if (document.activeElement && document.activeElement !== document.body) return;
    const own = [...card.current?.querySelectorAll<HTMLButtonElement>("[data-suggestion]:enabled") ?? []].find((button) => button.dataset.suggestion === next);
    (own ?? card.current?.querySelector<HTMLElement>("h2"))?.focus({ preventScroll: true });
  });

  const clear = () => { setError(""); setNotice(""); };
  const settled = (id: string, words: string) => {
    focusNext.current = "";
    setShown((current) => ({ ...current, cards: current.cards.filter((item) => item.suggestion.id !== id) }));
    setRemovals((count) => count + 1);
    list.setData((items) => items?.filter((item) => item.id !== id));
    setNotice(words);
    void list.reload();
  };

  /** The opened suggestion was replaced or withdrawn. Unknown while the list loads again. */
  const gone = Boolean(opened && list.data && !list.data.some((item) => item.id === opened.id && item.text === opened.text));

  const use = async (suggestion: AboutSuggestion) => {
    if (!context.data) return;
    clear();
    setBusy(true);
    try {
      context.setData(await api.acceptProjectAboutSuggestion(projectId, suggestion.id, suggestion.text, context.data.updatedAt));
      settled(suggestion.id, "Saved");
    } catch (cause) {
      focusNext.current = suggestion.id;
      if (isConflictError(cause)) {
        try {
          context.setData(await api.projectUserContext(projectId));
          setError("Your notes for this project changed somewhere else, so nothing was replaced. Check the text, then choose again.");
        } catch (failure) {
          setError(`Couldn't load your latest text: ${errorMessage(failure)}`);
        }
      } else {
        setError(`Couldn't use this description: ${errorMessage(cause)}`);
        void list.reload();
      }
    } finally {
      setBusy(false);
    }
  };

  const dismiss = async (suggestion: AboutSuggestion) => {
    clear();
    setBusy(true);
    try {
      await api.dismissProjectAboutSuggestion(projectId, suggestion.id);
      settled(suggestion.id, "Suggestion dismissed");
    } catch (cause) {
      focusNext.current = suggestion.id;
      setError(`Couldn't dismiss it: ${errorMessage(cause)}`);
      void list.reload();
    } finally {
      setBusy(false);
    }
  };

  /** Stores the edited text. Once the suggestion is gone it is simply the user's own, and a newer one stays to review. */
  const acceptEdited = async (value: string, expectedUpdatedAt: number) => {
    if (!opened || gone) return api.saveProjectUserContext(projectId, { about: value }, expectedUpdatedAt);
    try {
      return await api.acceptProjectAboutSuggestion(projectId, opened.id, value, expectedUpdatedAt);
    } catch (cause) {
      if (!isConflictError(cause)) void list.reload();
      throw cause;
    }
  };

  const showNewer = ({ suggestion, newer }: SuggestionCard) => {
    if (!newer) return;
    clear();
    focusNext.current = newer.id;
    setShown((current) => ({ ...current, cards: current.cards.map((item) => (item.suggestion.id === suggestion.id ? { suggestion: newer } : item)) }));
  };

  const close = (saved: boolean) => {
    if (!opened) return;
    if (saved) settled(opened.id, "Saved");
    else focusNext.current = opened.id;
    setOpened(undefined);
  };

  return {
    card,
    cards: shown.cards,
    loadFailed: !list.data && Boolean(list.failure),
    reload: list.reload,
    opened,
    gone,
    newer: gone && list.data?.some((item) => item.clientName === opened?.clientName),
    busy,
    /** No card takes a click: one is being settled, or has just gone. */
    cardsOff: busy || removals !== rested,
    error, notice, clear, use, dismiss, showNewer, acceptEdited, close,
    open: (suggestion: AboutSuggestion) => { clear(); setOpened(suggestion); },
  };
}

export type AboutReview = ReturnType<typeof useAboutReview>;
