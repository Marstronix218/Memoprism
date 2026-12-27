import { describe, expect, it } from "vitest";
import { importTable } from "./importTable";

describe("importTable", () => {
  it("turns exported rows into labelled project context", () => {
    expect(importTable("Task,Owner,Due\r\nConfirm hotel,Mika,Friday\r\nBook train,Ken,Monday\r\n", ","))
      .toBe("Task: Confirm hotel · Owner: Mika · Due: Friday\nTask: Book train · Owner: Ken · Due: Monday");
  });

  it("supports BOM, Japanese, TSV and empty cells", () => {
    expect(importTable("\uFEFF作業\t担当\t期限\n予約を確認\t美香\t金曜日\n\t健\t\n\t\t\n", "\t"))
      .toBe("作業: 予約を確認 · 担当: 美香 · 期限: 金曜日\n担当: 健");
  });

  it("keeps quoted separators, escaped quotes and line breaks within their cells", () => {
    expect(importTable('Task,Notes\n"Confirm hotel, Gion","Ask ""Mika""\r\nthen book"\n', ","))
      .toBe('Task: Confirm hotel, Gion · Notes: Ask "Mika" / then book');
    expect(importTable('Task\tNotes\nBook\t"Kyoto\tGion"', "\t"))
      .toBe("Task: Book · Notes: Kyoto\tGion");
  });

  it("retains sparse and overflow cells with unique labels", () => {
    expect(importTable("Task,,Task,Column 2\n,Friday,,Extra,Preserved\nFinish\n", ","))
      .toBe("Column 2: Friday · Column 2 (2): Extra · Column 5: Preserved\nTask: Finish");
    expect(importTable("A,A,A (2)\n1,2,3", ",")).toBe("A: 1 · A (2): 2 · A (2) (2): 3");
    expect(importTable(",,\nA,,C", ",")).toBe("Column 1: A · Column 3: C");
  });

  it("ignores empty rows and accepts a final empty quoted cell", () => {
    expect(importTable('\nTask,Note\n\nBook,""', ",")).toBe("Task: Book");
    expect(importTable("Task,Note\rBook,now\r", ",")).toBe("Task: Book · Note: now");
  });

  it("keeps formulas and markup as literal text", () => {
    expect(importTable('Task,Formula\n<script>read()</script>,"=HYPERLINK(""https://example.test"",""Open"")"', ","))
      .toBe('Task: <script>read()</script> · Formula: =HYPERLINK("https://example.test","Open")');
  });

  it("rejects incomplete or ambiguous quotes", () => {
    expect(() => importTable('Task\n"unfinished', ",")).toThrow("ends inside a quoted cell");
    for (const value of ['Task\n"closed"tail', 'Task\npart"quote"', 'Task\n "quoted"']) {
      expect(() => importTable(value, ",")).toThrow("invalid quotes");
    }
  });

  it("rejects empty tables, binary data and unsupported separators", () => {
    for (const value of ["", "\n,,\n", "Task,Owner\n", "Task,Owner\n,,\n"]) {
      expect(() => importTable(value, ",")).toThrow("no data rows");
    }
    expect(() => importTable("Task\n\0", ",")).toThrow("UTF-8 CSV or TSV");
    expect(() => importTable("Task\nBook", ";" as ",")).toThrow("Choose a CSV or TSV");
  });

  it("bounds input bytes, output length and column count", () => {
    expect(() => importTable(`Task\n${"a".repeat(1024 * 1024)}`, ",")).toThrow("larger than 1 MB");
    expect(() => importTable(`Task\n${"日".repeat(350_000)}`, ",")).toThrow("larger than 1 MB");
    expect(() => importTable(`Task\n${"a".repeat(200_000)}`, ",")).toThrow("200,000 characters");
    expect(() => importTable(`${"A,".repeat(2_000)}A\n1`, ",")).toThrow("too many columns");
    expect(importTable(`Task\n${"a".repeat(199_994)}`, ",").length).toBe(200_000);
  });
});
