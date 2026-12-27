/** Technical failures, in words that say what to do. The first match wins; anything else is shown as it came. */
const PLAIN: [RegExp, string][] = [
  [/database (table )?is locked|database is busy|SQLITE_BUSY/i, "Memoprism is busy saving something. Try again in a moment."],
  [/disk is full|no space left on device|SQLITE_FULL/i, "Your Mac is out of storage. Free up some space, then try again."],
  [/malformed|not a database|SQLITE_CORRUPT|unable to open database|readonly database|disk I\/O error/i, "Memoprism couldn't open its data. Quit Memoprism and open it again. If this keeps happening, send Feedback."],
  [/error sending request|dns error|failed to fetch|network is unreachable|connection reset/i, "Memoprism couldn't reach the internet. Check your connection and try again."],
  [/^I\/O error: .*(no such file|not found)/i, "Memoprism couldn't find that file or folder. It may have been moved or deleted."],
  [/^I\/O error: .*(permission denied|not permitted)/i, "macOS didn't let Memoprism open that. Check its access in System Settings, under Privacy & Security."],
  [/^(database|serialization) error:|no such (table|column|function)|constraint failed|near "[^"]*": syntax error|query returned no rows|rusqlite|poisoned|task \d+ panicked|invalid type:|missing field/i, "Something went wrong inside Memoprism. Try again. If this keeps happening, send Feedback."],
];

/** What to show for a failure: plain words for a technical one, else its own message. */
export function errorMessage(cause: unknown): string {
  const message = cause instanceof Error ? cause.message : String(cause);
  return PLAIN.find(([pattern]) => pattern.test(message))?.[1] ?? message.replace(/^invalid input: /i, "");
}
