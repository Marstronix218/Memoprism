import { parseMail } from "./importMail";
import { importTable } from "./importTable";

/** `from` is what a draft was read from; pasted text has none. */
export interface ImportDraft { title: string; text: string; from?: "Email" | "File" }
export const IMPORT_LIMIT = 200_000;
export const HIGHLIGHT_LIMIT = 16;

/** Read a single, already vetted file. No HTML rendering, remote lookups or archive traversal. A task list keeps its columns. */
export function readExport(path: string, base64: string, asTasks = false): ImportDraft {
  const file = path.split("/").pop() ?? "";
  const extension = file.split(".").pop()?.toLowerCase();
  const bytes = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
  if (extension === "eml") {
    if (asTasks) throw new Error("An email can't be read as a task list. Use “Choose file” to import it.");
    return { ...parseMail(bytes), from: "Email" };
  }
  if (!/\.(md|markdown|txt|csv|tsv)$/i.test(file)) throw new Error(`Choose ${asTasks ? "a" : "an email (.eml),"} text, Markdown, CSV or TSV file.`);
  let text: string;
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes).replace(/\r\n?/g, "\n");
  } catch {
    throw new Error("Save the file as UTF-8 or paste its text here.");
  }
  if (!text.trim() || text.includes("\0")) throw new Error("Choose a file containing readable text.");
  // A task list keeps its columns until the user has said what they mean.
  if (!asTasks && (extension === "csv" || extension === "tsv")) text = importTable(text, extension === "csv" ? "," : "\t");
  // Notion appends the page id to its exported filenames.
  const name = file.replace(/\.[^.]+$/, "").replace(/\s+[0-9a-f]{32}$/i, "");
  return { title: text.match(/^#\s+(.+)$/m)?.[1]?.trim() || name, text: text.trim(), from: "File" };
}

export interface Highlight {
  kind: "Decision" | "Deadline" | "Action" | "Question" | "Blocker";
  line: number;
  text: string;
}

/** Suggestions are verbatim lines, never facts, calendar events or automatic memory writes. */
function classify(line: string): Highlight["kind"] | undefined {
  const body = line.replace(/^(?:[-*+•]\s+|\d+[.)]\s+|#{1,6}\s+)?/, "").replace(/\*\*/g, "");
  if (/^\[[xX]\]|^(?:From|To|Cc|Date|Subject|差出人|送信日時|件名|宛先)\s*[:：]/i.test(body)) return;
  if (/(?:^| · )(?:status|状態|ステータス)\s*[:：]\s*(?:done|completed|closed|完了|対応済み)(?: · |$)/i.test(body)) return;
  if (/^(?:blocker|blocked by|障害|課題|ブロッカー)\s*[:：]|\b(?:is|are|we're) blocked\b|が原因で進め|待ちで進め/i.test(body)) return "Blocker";

  const due = /\b(?:due(?: date)?|deadline)\s*[:：]|締め?切|〆切|期限|納期|までに|(?:曜日?|日|明日)まで(?:$|[。、「])/i;
  const byDate = /\b(?:due|deadline|by) (?:on |by |next |this )?(?:(?:monday|tuesday|wednesday|thursday|friday|saturday|sunday|mon|tue|wed|thu|fri|sat|sun|today|tomorrow|noon|eod)\b|end of |[a-z]{3,9} \d|\d)/i;
  if (due.test(body) || byDate.test(body)) return "Deadline";
  if (/^(?:open question|question|要確認|未決事項|確認事項|質問)\s*[:：]|[?？]$/i.test(body)) return "Question";

  const decision = /^(?:decision|decided|approved|agreed|決定事項|決定|合意|確定|承認)\s*[:：]/i;
  if (decision.test(body) || /\b(?:we|i|the team) (?:have )?(?:decided|agreed|approved|chose)\b/i.test(body)
      || /(?:に|で)(?:決定|合意|確定)(?:しました|した|です|[。！]|$)|に決まりました|を承認しました/.test(body)) return "Decision";

  const task = /(?:^| · )(?:to[- ]?do|task|action(?: item)?|next steps?|owner|担当者?|アクション|次の対応|対応事項|タスク|依頼)\s*[:：]/i;
  if (task.test(body) || /^\[ \]\s*\S|\bplease\s+\w|お願いします|ください/i.test(body)) return "Action";
}

/** Keep short lines once, ignore quoted replies, signatures, fenced code and completed tasks. */
export function findHighlights(text: string, limit = HIGHLIGHT_LIMIT): Highlight[] {
  const found: Highlight[] = [];
  const seen = new Set<string>();
  let inCode = false;
  let line = 0;
  for (const raw of text.split(/\r\n?|\n/)) {
    ++line;
    const value = raw.trim();
    if (/^(?:~~~|```)/.test(value)) { inCode = !inCode; continue; }
    if (inCode || !value || value.startsWith(">") || value.length > 380) continue;
    if (/^On .+ wrote:$|^-+ Original Message -+$|^-- $/i.test(raw)) break;
    const key = value.toLowerCase().replace(/\s+/g, " ");
    if (seen.has(key)) continue;
    const kind = classify(value);
    if (!kind) continue;
    seen.add(key);
    found.push({ kind, line, text: value });
    if (found.length >= limit) break;
  }
  return found;
}
