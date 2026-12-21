import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach, beforeEach } from "vitest";
import { clearResourceCache } from "../hooks/useResource";

beforeEach(() => {
  localStorage.setItem("knov.setup-complete", "true");
});

afterEach(() => {
  cleanup();
  clearResourceCache();
  localStorage.clear();
  window.location.hash = "";
  delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
});
