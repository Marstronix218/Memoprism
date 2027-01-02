import { Check, CircleHelp, Copy } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import type { McpClientKind } from "../types";

/** Where each app keeps the instructions it reads on every task. */
const INSTRUCTIONS_PLACE: Record<McpClientKind, string> = {
  claude_code: "your project’s CLAUDE.md",
  claude_desktop: "your Claude project’s instructions",
  codex: "your project’s AGENTS.md",
  cursor: "your project’s AGENTS.md",
  other: "the instructions your AI app reads, such as AGENTS.md",
};

export const REPORT_INSTRUCTIONS = "At the end of a task, use Memoprism's `report_project_update` tool to report what was finished, decided or left open in this project. Keep it short, leave out secrets and personal details, and skip it when nothing is new.\n\nIf `get_project_context` shows no `about` text for this project, also send an `about_suggestion` that says what the project is and who it's for. I'll review it before it's saved.";

/** A small "?" beside "Report progress on projects": how to make the app report without being asked. */
export function ReportHelp({ kind, access }: { kind: McpClientKind; access: "allow" | "ask" | "deny" | "unset" }) {
  const [open, setOpen] = useState(false);
  const [status, setStatus] = useState<"idle" | "copied" | "failed">("idle");
  const root = useRef<HTMLSpanElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const titleId = useId();

  useEffect(() => {
    if (!open) return;
    setStatus("idle");
    const onPointer = (event: MouseEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      setOpen(false);
      trigger.current?.focus();
    };
    document.addEventListener("mousedown", onPointer);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onPointer);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const copy = async () => {
    try { await navigator.clipboard.writeText(REPORT_INSTRUCTIONS); setStatus("copied"); }
    catch { setStatus("failed"); }
  };

  return <span className="report-help" ref={root}>
    <button ref={trigger} type="button" className="report-help-button" aria-label="How to get progress reports" title="How to get progress reports" aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)}>
      <CircleHelp size={15} aria-hidden="true" />
    </button>
    {open && <div className="report-help-popover" role="dialog" aria-labelledby={titleId}>
      <strong id={titleId}>Get reports without asking</strong>
      <p>Paste this into {INSTRUCTIONS_PLACE[kind]}. The project also needs to be in Memoprism.</p>
      <p>It also asks for a project description when About is empty. You’ll find it in the project’s About tab, and nothing is saved until you accept it.</p>
      <pre>{REPORT_INSTRUCTIONS}</pre>
      {access === "deny" ? <p>Reporting is set to Never now, so change that rule first.</p>
        : access !== "allow" && <p>To skip approving each report, allow writing under Edit sharing.</p>}
      <Button size="sm" variant="secondary" icon={status === "copied" ? <Check size={14} /> : <Copy size={14} />} onClick={() => void copy()}>{status === "copied" ? "Copied" : "Copy"}</Button>
      {status === "failed" && <p role="alert">Couldn’t copy. Select the text and press ⌘C.</p>}
    </div>}
  </span>;
}
