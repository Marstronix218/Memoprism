import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach, beforeEach } from "vitest";
import { clearResourceCache } from "../hooks/useResource";
import { resetNowConversation } from "../lib/nowConversation";
import { resetSearchSession } from "../lib/searchSession";
import { resetPreviewProjects } from "../lib/mockData";
import { resetPreviewFacts } from "../lib/factsPreview";
import { resetPreviewAgentAccess } from "../lib/agentAccessPreview";
import { resetPreviewProgress } from "../lib/progressPreview";
import { resetUndo } from "../lib/undo";
import { resetUpdates } from "../lib/updates";

// jsdom has no layout; the Select scrolls its active option into view.
Element.prototype.scrollIntoView ??= function scrollIntoView() {};
// jsdom has no matchMedia; affectUI components check reduced motion and pointer type with it.
window.matchMedia ??= (query: string) => ({
  matches: false,
  media: query,
  onchange: null,
  addEventListener: () => {},
  removeEventListener: () => {},
  addListener: () => {},
  removeListener: () => {},
  dispatchEvent: () => false,
}) as MediaQueryList;
// jsdom has no ResizeObserver; the segmented control measures its options with one.
globalThis.ResizeObserver ??= class ResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
};
// Nothing comes into view by itself; updates.test.tsx says when it does.
globalThis.IntersectionObserver ??= class {
  observe() {}
  disconnect() {}
} as unknown as typeof IntersectionObserver;
// jsdom has no modal <dialog>; the affectUI Dialog opens one with showModal().
if (typeof HTMLDialogElement !== "undefined" && !HTMLDialogElement.prototype.showModal) {
  HTMLDialogElement.prototype.show = function show(this: HTMLDialogElement) { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.showModal = function showModal(this: HTMLDialogElement) { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function close(this: HTMLDialogElement) {
    if (!this.hasAttribute("open")) return;
    this.removeAttribute("open");
    this.dispatchEvent(new Event("close"));
  };
}

beforeEach(() => {
  localStorage.setItem("memoprism.setup-complete", "true");
});

afterEach(() => {
  cleanup();
  clearResourceCache();
  resetNowConversation();
  resetSearchSession();
  resetPreviewProjects();
  resetPreviewAgentAccess();
  resetPreviewProgress();
  resetUndo();
  resetUpdates();
  resetPreviewFacts();
  localStorage.clear();
  window.location.hash = "";
  delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
});
