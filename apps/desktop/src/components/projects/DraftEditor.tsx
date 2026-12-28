import { Check, Copy, RotateCcw } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import "./project-update.css";

/**
 * For a dialog around a draft: closing it asks once before it drops text the
 * user wrote and has not copied.
 */
export function useDraftGuard(onClose: () => void) {
  const unsaved = useRef(false);
  const [asking, setAsking] = useState(false);
  const keep = useRef<HTMLButtonElement>(null);
  useEffect(() => { if (asking) keep.current?.focus(); }, [asking]);
  return {
    onUnsavedChange: (value: boolean) => { unsaved.current = value; if (!value) setAsking(false); },
    // Once asked, only the answer closes it: a second × or Escape may be a double press.
    requestClose: () => { if (unsaved.current) setAsking(true); else onClose(); },
    question: asking && (
      <div className="draft-guard" role="alert">
        <p>Close and lose your edits? They haven't been copied.</p>
        <Button ref={keep} size="sm" variant="secondary" onClick={() => setAsking(false)}>Keep editing</Button>
        <Button size="sm" variant="ghost" onClick={onClose}>Discard edits</Button>
      </div>
    ),
  };
}

/**
 * A prepared text the user edits and copies. New choices prepare new text, but
 * never replace what the user wrote: their version stays until they take the
 * new one. Nothing is sent or stored.
 */
export function DraftEditor({ label, prepared, loading = false, copyLabel, onUnsavedChange }: {
  label: string;
  /** The text for the present choices; undefined until it arrives. */
  prepared?: string;
  loading?: boolean;
  copyLabel: string;
  /** Whether the text holds edits that were not copied. */
  onUnsavedChange?: (unsaved: boolean) => void;
}) {
  const id = useId();
  /** The user's version, and the prepared text it began from. */
  const [edited, setEdited] = useState<{ text: string; from?: string }>();
  const [copiedText, setCopiedText] = useState<string>();
  const [failed, setFailed] = useState(false);
  const text = edited?.text ?? prepared ?? "";
  const outdated = edited !== undefined && !loading && prepared !== undefined && edited.from !== prepared;
  // Any other text, typed or newly prepared, is not the one on the clipboard.
  const copied = copiedText === text;
  const unsaved = edited !== undefined && !copied;
  const report = useRef(onUnsavedChange);
  report.current = onUnsavedChange;
  useEffect(() => { report.current?.(unsaved); }, [unsaved]);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedText(text);
      setFailed(false);
    } catch { setFailed(true); }
  };

  return (
    <div className="now-brief-editor">
      {prepared === undefined && loading && <p className="now-quiet" role="status"><Spinner size={14} /> Preparing the text…</p>}
      {outdated && (
        <p className="now-quiet" role="status">
          Your edited text doesn't include the latest choices.{" "}
          <button type="button" className="now-link" onClick={() => setEdited(undefined)}>Replace my edits</button>
        </p>
      )}
      <label htmlFor={id} className="sr-only">{label}</label>
      <textarea
        id={id}
        className="now-brief-text"
        value={text}
        spellCheck={false}
        rows={Math.min(16, Math.max(8, text.split("\n").length + 1))}
        onChange={(event) => { setEdited({ text: event.target.value, from: edited ? edited.from : prepared }); setFailed(false); }}
      />
      <div className="now-brief-actions">
        {/* Until the new choice arrives, unedited text still holds what was just left out. */}
        <Button variant="primary" icon={copied ? <Check size={15} /> : <Copy size={15} />} disabled={!text.trim() || (loading && !edited)} onClick={() => void copy()}>
          {copied ? "Copied" : copyLabel}
        </Button>
        {edited && !outdated && <Button variant="ghost" icon={<RotateCcw size={15} />} onClick={() => setEdited(undefined)}>Undo edits</Button>}
        <small role="status">
          {failed ? "Couldn't copy automatically. Select the text and press ⌘C."
            : copied ? "On your clipboard. Nothing was sent anywhere." : "Edit freely; changes only affect this copy."}
        </small>
      </div>
    </div>
  );
}
