import { describe, expect, it } from "vitest";
import { findHighlights, readExport } from "./projectImport";

const encode = (source: string) => btoa(String.fromCharCode(...new TextEncoder().encode(source)));

describe("project export readers", () => {
  it("reads a selected Gmail message as mail and refuses it in a document workflow", () => {
    const data = encode("Subject: Delivery\r\nFrom: Lin\r\n\r\nPlease check the first draft.");
    expect(readExport("Email", "test.EML", data)).toEqual({ title: "Delivery", text: "Subject: Delivery\nFrom: Lin\n\nPlease check the first draft." });
    expect(() => readExport("Notion", "test.EML", data)).toThrow(/Choose Email/);
  });
  it("cleans a Notion filename and preserves blank leading TSV cells", () => {
    expect(readExport("Notion", "Plans " + "a".repeat(32) + ".md", encode("Plan A"))).toEqual({ title: "Plans", text: "Plan A" });
    expect(readExport("Google Drive", "Plans.tsv", encode("\tOwner\nTask 1\tMika"))).toEqual({ title: "Plans", text: "Column 1: Task 1 · Owner: Mika" });
  });
  it("rejects invalid UTF-8, binary data and unhandled formats", () => {
    expect(() => readExport("Email", "mail.txt", "/w==")).toThrow(/UTF-8/);
    expect(() => readExport("Meeting notes", "plan.txt", encode("a\0b"))).toThrow(/readable text/);
    expect(() => readExport("Notion", "file.zip", "YWJj")).toThrow(/Markdown/);
  });
});

describe("local project highlights", () => {
  it("anchors Japanese and English lines without filling in facts", () => {
    const lines = ["# 予約", "京都に決定しました。", "納期：10月9日", "- [ ] 試作を提出", "Blocker: Missing logo.", "Who will review?", "Please book the hotel by Friday."];
    expect(findHighlights(lines.join("\r\n"))).toEqual([
      { kind: "Decision", line: 2, text: lines[1] },
      { kind: "Deadline", line: 3, text: lines[2] },
      { kind: "Action", line: 4, text: lines[3] },
      { kind: "Blocker", line: 5, text: lines[4] },
      { kind: "Question", line: 6, text: lines[5] },
      { kind: "Deadline", line: 7, text: lines[6] },
    ]);
  });
  it("leaves out mail metadata, completed tasks, quotes, fenced code, duplicates and signatures", () => {
    const text = [
      "Subject: Please reply", "From: Please read", "> Please confirm", "- [x] Please respond",
      "~~~", "Decision: Assign a ticket", "~~~", "タスク: 完了確認 · 状態: 完了", "質問：納品先はどちらですか？",
      "質問：納品先はどちらですか？", "-- ", "Please ignore",
    ].join("\n");
    expect(findHighlights(text)).toEqual([{ kind: "Question", line: 9, text: "質問：納品先はどちらですか？" }]);
    expect(findHighlights("On Tuesday, Ana wrote:\nPlease reply tomorrow.")).toEqual([]);
  });
  it("doesn't infer an action from a bare date or incidental words and bounds the preview", () => {
    expect(findHighlights("2026/05/06\nDeveloped by friends.\nA placeholder by money order.")).toEqual([]);
    expect(findHighlights(Array.from({ length: 100 }, (_, i) => "Task: Review " + i).join("\n"))).toHaveLength(16);
  });

  it("keeps deadline wording and avoids converting an unanswered decision question into a fact", () => {
    const lines = ["Demo due Friday", "提出は金曜日まで。", "実施は来週に決まりました。", "決定：このまま進めますか？"];
    expect(findHighlights(lines.join("\n")).map((item) => item.kind)).toEqual(["Deadline", "Deadline", "Decision", "Question"]);
  });
});
