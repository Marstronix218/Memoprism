import { describe, expect, it } from "vitest";
import { errorMessage } from "./errors";

describe("errorMessage", () => {
  it("says what to do instead of showing technical text", () => {
    expect(errorMessage("database error: database is locked")).toBe("Memoprism is busy saving something. Try again in a moment.");
    expect(errorMessage("database error: database or disk is full")).toMatch(/out of storage/);
    expect(errorMessage("I/O error: No such file or directory (os error 2)")).toMatch(/couldn't find that file or folder/);
    expect(errorMessage("I/O error: Operation not permitted (os error 1)")).toMatch(/System Settings/);
    for (const technical of ["database error: no such column: foo", "database error: UNIQUE constraint failed: facts.id", "serialization error: missing field `id` at line 1"]) {
      expect(errorMessage(new Error(technical))).toBe("Something went wrong inside Memoprism. Try again. If this keeps happening, send Feedback.");
    }
  });

  it("keeps messages written for the user, without the prefix", () => {
    expect(errorMessage("invalid input: That project no longer exists.")).toBe("That project no longer exists.");
    expect(errorMessage(new Error("Enter a web address."))).toBe("Enter a web address.");
  });
});
