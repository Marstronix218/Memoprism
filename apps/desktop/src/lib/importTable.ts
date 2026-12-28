const MAX_BYTES = 1024 * 1024;
const MAX_TEXT = 200_000;
const MAX_COLUMNS = 2_000;

export interface ParsedTable {
  /** Unique, readable column names, one for every column in use. */
  headers: string[];
  /** Data rows with something in them; a line break in a cell reads as " / ". */
  rows: string[][];
}

/** Turns a user-selected CSV/TSV export into text, one line per row. */
export function importTable(input: string, separator: "," | "\t"): string {
  const { headers, rows } = parseTable(input, separator);
  const text = rows.map((row) => row.flatMap((value, index) => (value ? [`${headers[index]}: ${value}`] : [])).join(" · ")).join("\n");
  if (text.length > MAX_TEXT) throw new Error("The imported table would exceed 200,000 characters. Export a smaller selection.");
  return text;
}

/** Reads a CSV/TSV export into its cells, which are never evaluated. */
export function parseTable(input: string, separator: "," | "\t"): ParsedTable {
  if (separator !== "," && separator !== "\t") throw new Error("Choose a CSV or TSV export.");
  if (input.length > MAX_BYTES || new TextEncoder().encode(input).byteLength > MAX_BYTES) {
    throw new Error("This table is larger than 1 MB. Export a smaller selection.");
  }
  if (input.includes("\0")) throw new Error("This file is not a readable text table. Export it as UTF-8 CSV or TSV.");

  const source = input.replace(/^\uFEFF/, "");
  const headers: string[] = [];
  const usedLabels = new Set<string>();
  const rows: string[][] = [];
  let hasHeader = false;
  let row: string[] = [];
  let cell = "";
  let state: "start" | "plain" | "quoted" | "closed" = "start";
  // One line per exported row, including cells with line breaks.
  const readable = (value: string) => value.replace(/\r\n?|\n/g, " / ").trim();
  const addHeader = (proposed = "") => {
    const base = readable(proposed) || `Column ${headers.length + 1}`;
    let label = base;
    for (let number = 2; usedLabels.has(label); number++) label = `${base} (${number})`;
    usedLabels.add(label);
    headers.push(label);
  };
  const finishCell = () => {
    if (row.length >= MAX_COLUMNS) throw new Error("This table has too many columns. Export a smaller selection.");
    row.push(cell);
    cell = "";
    state = "start";
  };
  const finishRow = () => {
    finishCell();
    if (row.some((value) => value.trim()) || (!hasHeader && row.length > 1)) {
      if (!hasHeader) {
        row.forEach((value) => addHeader(value));
        hasHeader = true;
      } else {
        while (headers.length < row.length) addHeader();
        rows.push(row.map(readable));
      }
    }
    row = [];
  };
  const malformed = () => new Error("This table has invalid quotes. Export it again as CSV or TSV, or paste the visible text.");

  for (let index = 0; index < source.length; index++) {
    const character = source[index];
    if (state === "quoted") {
      if (character === '"') {
        if (source[index + 1] === '"') { cell += '"'; index++; }
        else state = "closed";
      } else if (character === "\r") {
        cell += "\n";
        if (source[index + 1] === "\n") index++;
      } else cell += character;
    } else if (character === separator) finishCell();
    else if (character === "\r" || character === "\n") {
      finishRow();
      if (character === "\r" && source[index + 1] === "\n") index++;
    } else if (character === '"') {
      if (state !== "start") throw malformed();
      state = "quoted";
    } else {
      if (state === "closed") throw malformed();
      cell += character;
      state = "plain";
    }
  }
  if (state === "quoted") throw new Error("This table ends inside a quoted cell. Export the complete table again.");
  if (row.length || state !== "start" || cell) finishRow();
  if (!rows.length) throw new Error("This table has no data rows. Include a header row and at least one populated row.");
  return { headers, rows };
}
