import { Check, Copy } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { TextArea } from "@/components/ui/text-area";
import { api } from "../lib/api";
import type { SharedProfile } from "../types";
import { errorMessage, Modal } from "./ui";

/** The approved facts, decisions and notes as text for an AI app that can't connect. Empty when there are none. */
export function profileText({ facts, notes }: SharedProfile): string {
  const line = (text: string, reason?: string | null, ruledOut?: string | null) => {
    const details = [reason && `reason: ${reason}`, ruledOut && `ruled out: ${ruledOut}`].filter(Boolean).join("; ");
    return `- ${text}${details ? ` (${details})` : ""}`;
  };
  const decisions = facts.filter((fact) => fact.category === "decision" || fact.reason || fact.ruledOut);
  const plain = facts.filter((fact) => !decisions.includes(fact));
  const part = (title: string, lines: string[]) => (lines.length ? [`${title}\n${lines.join("\n")}`] : []);
  const parts = [
    ...part("Facts", plain.map((fact) => line(fact.text))),
    ...part("Decisions", decisions.map((fact) => line(fact.text, fact.reason, fact.ruledOut))),
    ...part("Notes", notes.map((note) => line(note))),
  ];
  return parts.length ? ["About me. I approved or wrote everything here.", ...parts].join("\n\n") : "";
}

/**
 * "Copy my profile": for ChatGPT and other apps that can't connect. It opens
 * on exactly what will be copied, which the user can trim, and copies only
 * when they press Copy.
 */
export function CopyProfile({ size = "sm" }: { size?: "sm" | "md" }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button size={size} variant="secondary" icon={<Copy size={14} />} onClick={() => setOpen(true)}>Copy my profile</Button>
      {open && <CopyDialog onClose={() => setOpen(false)} />}
    </>
  );
}

function CopyDialog({ onClose }: { onClose: () => void }) {
  // Read afresh every time: what is approved or excluded may have changed.
  const [text, setText] = useState<string>();
  const [empty, setEmpty] = useState(false);
  const [error, setError] = useState("");
  const [status, setStatus] = useState<"idle" | "copied" | "failed">("idle");
  useEffect(() => {
    let active = true;
    api.sharedProfile()
      .then((profile) => { if (!active) return; const next = profileText(profile); setText(next); setEmpty(!next); })
      .catch((cause) => { if (active) setError(errorMessage(cause)); });
    return () => { active = false; };
  }, []);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text ?? "");
      setStatus("copied");
    } catch {
      setStatus("failed");
    }
  };
  return (
    <Modal title="Copy my profile" onClose={onClose}>
      <p className="modal-copy">For ChatGPT and other AI apps that can't connect to Memoprism. This is exactly what gets copied: the facts and decisions you approved and the notes you wrote. Take out anything you don't want in that chat.</p>
      {error && <p className="error-message" role="alert">{error}</p>}
      {text === undefined && !error && <p className="field-hint" role="status">Getting your profile…</p>}
      {empty && <p className="field-hint">Nothing to copy yet. Say Yes to a fact, save a decision or write a note first.</p>}
      {text !== undefined && !empty && (
        <TextArea label="What will be copied" className="profile-copy" value={text} onChange={(event) => { setText(event.target.value); setStatus("idle"); }} />
      )}
      <p className="field-hint" role="status">
        {status === "copied" ? "Copied. Paste it into your chat. Nothing was sent anywhere." : status === "failed" ? "Couldn't copy automatically. Select the text and press ⌘C." : ""}
      </p>
      <div className="modal-actions">
        <Button variant="secondary" onClick={onClose}>Close</Button>
        <Button variant="primary" icon={status === "copied" ? <Check size={15} /> : <Copy size={15} />} disabled={!text?.trim()} onClick={() => void copy()}>{status === "copied" ? "Copied" : "Copy"}</Button>
      </div>
    </Modal>
  );
}
