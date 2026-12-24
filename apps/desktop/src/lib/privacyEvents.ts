/**
 * Cache-clear reason sent after a memory item is forgotten or disputed:
 * answers that cited it must not stay on screen. Kept in its own module so
 * the API client and Now's conversation store share it without importing
 * each other.
 */
export const FORGET_MEMORY_EVENT = "forget_project_memory";
/** Cache-clear reason sent after a fact about the user is rejected, deleted or no longer true. */
export const FORGET_FACT_EVENT = "forget_personal_fact";
