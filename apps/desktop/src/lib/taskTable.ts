import { parseTable, type ParsedTable } from "./importTable";
import type { TaskRow } from "../types";

export type TaskField = "title" | "sourceId" | "status" | "due";
/** The column of each field; undefined when the list has none. */
export type TaskColumns = Partial<Record<TaskField, number>>;

export interface TaskTable extends ParsedTable {
  /** Memoprism's reading of the columns, for the user to correct. */
  columns: TaskColumns;
}

export const TASK_LIMIT = 500;

const NAMES: Record<TaskField, RegExp> = {
  title: /^(?:task(?: name)?|tasks|title|name|summary|issue|to-?do|action(?: item)?|content|タスク(?:名)?|作業|件名|名前|内容)$/i,
  sourceId: /^(?:id|key|issue (?:key|id|number)|identifier|task id|number|#|番号)$/i,
  status: /^(?:status|state|stage|progress|done|completed?|checked|状態|ステータス|進捗|完了)$/i,
  due: /^(?:due(?: date| on)?|deadline|target date|期限|締め?切り?|納期)$/i,
};
/** A column whose cells only say yes or no. */
const CHECK_COLUMN = /^(?:done|completed?|checked|完了)$/i;

function guessColumns(headers: string[]): TaskColumns {
  const columns: TaskColumns = {};
  for (const field of Object.keys(NAMES) as TaskField[]) {
    const index = headers.findIndex((header) => NAMES[field].test(header.trim()));
    if (index >= 0) columns[field] = index;
  }
  return columns;
}

const table = (parsed: ParsedTable): TaskTable => ({ ...parsed, columns: guessColumns(parsed.headers) });

/** "| Task | Status |" with its rule line, as Notion and GitHub copy it. */
function markdownTable(lines: string[]): ParsedTable | undefined {
  const start = lines.findIndex((line, index) => line.includes("|") && /^\s*\|?\s*:?-{2,}:?\s*(?:\|\s*:?-{2,}:?\s*)*\|?\s*$/.test(lines[index + 1] ?? ""));
  if (start < 0) return;
  const cells = (line: string) => line.trim().replace(/^\||(?<!\\)\|$/g, "").split(/(?<!\\)\|/).map((cell) => cell.replace(/\\\|/g, "|").trim());
  const headers = cells(lines[start]);
  const rows: string[][] = [];
  for (const line of lines.slice(start + 2)) {
    if (!line.includes("|")) break;
    const row = cells(line).slice(0, headers.length);
    if (row.some(Boolean)) rows.push(row);
  }
  return rows.length ? { headers, rows } : undefined;
}

/** The "Task: Book · Status: Open" lines a table import makes. */
function labelledLines(lines: string[]): ParsedTable | undefined {
  const headers: string[] = [];
  const rows: string[][] = [];
  for (const line of lines) {
    const row: string[] = [];
    for (const part of line.split(" · ")) {
      const [, label, value] = part.match(/^([^:]{1,40}): (.+)$/) ?? [];
      if (!label) return;
      let index = headers.indexOf(label);
      if (index < 0) index = headers.push(label) - 1;
      row[index] = value.trim();
    }
    rows.push(row);
  }
  return guessColumns(headers).title === undefined ? undefined : { headers, rows: rows.map((row) => headers.map((_, index) => row[index] ?? "")) };
}

const LIST_HEADERS = ["Task", "ID", "Status", "Due"];

/** Bullets, checkboxes or plain lines: "- [x] ACM-12 Send the draft (due 2026-12-30)". */
function listed(lines: string[]): ParsedTable {
  const bullet = /^\s*(?:[-*+•]|\d+[.)])\s+/;
  const checkbox = /^\s*(?:[-*+•]\s+)?\[([ xX])\]\s+/;
  // With bullets in the text, the other lines are headings and notes.
  const onlyBullets = lines.some((line) => bullet.test(line) || checkbox.test(line));
  const rows = lines.flatMap((line) => {
    const check = line.match(checkbox);
    if (/^\s*#{1,6}\s/.test(line) || (onlyBullets && !check && !bullet.test(line))) return [];
    let title = line.replace(check ? checkbox : bullet, "").trim();
    const due = title.match(/\s*\(?\b(?:due|deadline):?\s+([^()]+?)\)?$/i);
    if (due?.index) title = title.slice(0, due.index).trim();
    const id = title.match(/^\[?([A-Z][A-Z0-9]{1,9}-\d+|#\d+)\]?:?\s+(?=\S)/);
    if (id) title = title.slice(id[0].length);
    return title ? [[title, id?.[1] ?? "", check ? (check[1] === " " ? "To do" : "Done") : "", due?.[1] ?? ""]] : [];
  });
  const used = LIST_HEADERS.map((_, index) => index === 0 || rows.some((row) => row[index]));
  return { headers: LIST_HEADERS.filter((_, index) => used[index]), rows: rows.map((row) => row.filter((_, index) => used[index])) };
}

/** Reads a pasted or exported task list. Nothing is looked up or stored. */
export function readTasks(text: string): TaskTable {
  const lines = text.replace(/^\uFEFF/, "").split(/\r\n?|\n/).filter((line) => line.trim());
  if (!lines.length) throw new Error("Paste a task list or choose an exported table first.");
  const markdown = markdownTable(lines);
  if (markdown) return table(markdown);
  if (lines[0].includes("\t")) return table(parseTable(text, "\t"));
  const headers = lines[0].split(",").map((cell) => cell.replace(/^"|"$/g, ""));
  if (headers.length > 1 && guessColumns(headers).title !== undefined) return table(parseTable(text, ","));
  const found = table(labelledLines(lines) ?? listed(lines));
  if (!found.rows.length) throw new Error("No tasks found. Paste one task per line, or a table with a header row.");
  return found;
}

/** The rows to review, as the chosen columns read them. */
export function taskRows({ headers, rows }: ParsedTable, columns: TaskColumns): TaskRow[] {
  const checks = columns.status !== undefined && CHECK_COLUMN.test(headers[columns.status].trim());
  const cell = (row: string[], field: TaskField) => (columns[field] === undefined ? undefined : row[columns[field]]?.trim() || undefined);
  return rows.map((row) => {
    let status = cell(row, "status");
    if (checks) {
      if (!status || /^(?:no|false|0|unchecked|いいえ)$/i.test(status)) status = "To do";
      else if (/^(?:yes|true|1|x|✓|✔|✅|checked|はい)$/i.test(status)) status = "Done";
    }
    return { title: cell(row, "title") ?? "", sourceId: cell(row, "sourceId"), status, due: cell(row, "due") };
  });
}
