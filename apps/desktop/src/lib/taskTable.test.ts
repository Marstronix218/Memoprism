import { describe, expect, it } from "vitest";
import { importTable } from "./importTable";
import { readTasks, taskRows } from "./taskTable";

const read = (text: string) => {
  const found = readTasks(text);
  return taskRows(found, found.columns);
};

describe("task lists", () => {
  it("reads a CSV export by its column names, in any order", () => {
    expect(read('ID,Status,Title,Assignee,Due Date\nACM-1,In Progress,"Pricing, draft",Mika,2026-12-30\nACM-2,Todo,Homepage,,\n')).toEqual([
      { title: "Pricing, draft", sourceId: "ACM-1", status: "In Progress", due: "2026-12-30" },
      { title: "Homepage", sourceId: "ACM-2", status: "Todo", due: undefined },
    ]);
  });

  it("reads pasted cells, Markdown tables and the lines a table import makes the same way", () => {
    const expected = [{ title: "Pricing draft", sourceId: undefined, status: "Doing", due: undefined }, { title: "Homepage", sourceId: undefined, status: undefined, due: undefined }];
    expect(read("Task\tStatus\nPricing draft\tDoing\nHomepage\t")).toEqual(expected);
    expect(read("# Plan\n| Task | Status |\n| --- | :---: |\n| Pricing draft | Doing |\n| Homepage | |\n\nNotes")).toEqual(expected);
    expect(read(importTable("Task,Status\nPricing draft,Doing\nHomepage,", ","))).toEqual(expected);
    expect(read("| Task |\n| --- |\n| A \\| B |")).toEqual([{ title: "A | B", sourceId: undefined, status: undefined, due: undefined }]);
  });

  it("reads checkboxes with ids and due dates and leaves headings and notes out", () => {
    expect(read("## Launch\nSome notes\n- [x] ACM-1 Pricing draft\n- [ ] Client approval (due 2026-12-30)\n* Homepage")).toEqual([
      { title: "Pricing draft", sourceId: "ACM-1", status: "Done", due: undefined },
      { title: "Client approval", sourceId: undefined, status: "To do", due: "2026-12-30" },
      { title: "Homepage", sourceId: undefined, status: undefined, due: undefined },
    ]);
    expect(read("Pricing draft\nHomepage").map((row) => row.title)).toEqual(["Pricing draft", "Homepage"]);
    expect(read("Email Mika, then Ken\nCall Aki")[0].title).toBe("Email Mika, then Ken");
  });

  it("reads yes and no in a Done column as a status", () => {
    expect(read("Name,Done\nA,Yes\nB,No\nC,").map((row) => row.status)).toEqual(["Done", "To do", "To do"]);
  });

  it("lets the user say which column is which", () => {
    const found = readTasks("Item\tPhase\nPricing\tReview");
    expect(found.columns).toEqual({});
    expect(taskRows(found, { title: 0, status: 1 })).toEqual([{ title: "Pricing", sourceId: undefined, status: "Review", due: undefined }]);
  });

  it("says when there is nothing to read", () => {
    expect(() => readTasks("  \n")).toThrow("Paste a task list");
    expect(() => readTasks("# Only a heading")).toThrow("No tasks found");
  });
});
