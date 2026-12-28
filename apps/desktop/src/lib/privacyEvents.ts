/**
 * Cache-clear reason sent after a memory item is forgotten or disputed:
 * answers that cited it must not stay on screen. Kept in its own module so
 * the API client and Now's conversation store share it without importing
 * each other.
 */
export const FORGET_MEMORY_EVENT = "forget_project_memory";
/** Cache-clear reason sent after a fact about the user is rejected, deleted or no longer true. */
export const FORGET_FACT_EVENT = "forget_personal_fact";

/** Commands that change what Memoprism may show: exclusions, purges, deletion, sources, forgotten or disputed memory, removed facts, deleted projects, resources and agent reports. */
export const PRIVACY_COMMANDS: ReadonlySet<string> = new Set([
  "save_settings",
  "purge_excluded_data",
  "delete_all_data",
  "set_browser_profiles",
  "reimport_chrome_history",
  "remove_profile_correction",
  "dismiss_profile_inference",
  "delete_agent_report",
  "delete_project",
  "ignore_project_suggestion",
  "remove_project_resource",
  // Re-reads the file: what was taken out of it is gone here too.
  "refresh_project_resource",
  // Can put back a correction, which is a rule about what to show.
  "undo_change",
  FORGET_MEMORY_EVENT,
  FORGET_FACT_EVENT,
]);

/** Corrections and answers: they change figures, but take nothing out of what may be shown. */
const KEEPS_IN_VIEW: ReadonlySet<string> = new Set(["correct_project_time", "edit_project_deliverable", "answer_progress_review", "undo_progress_review"]);

/**
 * Whether what was loaded before `command` may hold something that must not be
 * shown after it. Any command not known to be harmless counts, so a new one
 * (or `remove_project_tasks`, which deletes a private list) can't be missed.
 */
export function withdraws(command?: string): boolean {
  return command === undefined || !KEEPS_IN_VIEW.has(command);
}
