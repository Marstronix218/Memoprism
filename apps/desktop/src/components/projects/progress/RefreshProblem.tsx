import { useLayoutEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { momentLabel } from "../../../lib/progressFormat";
import "./progress.css";

/** Causes on screen now, so parts of one page that fail together are announced once. */
const announced = new Map<string, number>();

/** `error` where a button beside it says "Try again", and what is shown says how old it is. */
export function withoutAdvice(error: string): string {
  return error.replace(/(?:, so these figures may be out of date)?\. Try again\.$/, ".");
}

/**
 * Says that recorded work couldn't be loaded or refreshed, with Try again. It
 * stays through retries in the background, so those are not announced; a retry
 * the user asks for is. When it goes, the keyboard moves to the part of the
 * page it was in, which is marked `refresh-home`.
 */
export function RefreshProblem({ what, error, since, note, shared = false, className = "error-message", onRetry }: {
  what: string;
  error: string;
  /** When what is still shown was measured; left out when nothing is. */
  since?: number;
  note?: string;
  /** One of several parts that show the same cause: only the first is an alert. */
  shared?: boolean;
  className?: string;
  onRetry: () => Promise<unknown>;
}) {
  const [retrying, setRetrying] = useState(false);
  const [asked, setAsked] = useState(false);
  const [first, setFirst] = useState(!shared);
  const root = useRef<HTMLParagraphElement>(null);

  useLayoutEffect(() => {
    if (!shared) return;
    const others = announced.get(error) ?? 0;
    announced.set(error, others + 1);
    setFirst(others === 0);
    return () => {
      const left = (announced.get(error) ?? 1) - 1;
      if (left) announced.set(error, left);
      else announced.delete(error);
    };
  }, [shared, error]);
  useLayoutEffect(() => {
    const problem = root.current;
    return () => {
      if (problem?.contains(document.activeElement)) problem.closest<HTMLElement>(".refresh-home")?.focus({ preventScroll: true });
    };
  }, []);

  const retry = async () => {
    setAsked(true);
    setRetrying(true);
    try {
      await onRetry();
    } finally {
      setRetrying(false);
    }
  };
  const text = [`${what}: ${withoutAdvice(error)}`, since !== undefined && `What you see is from ${momentLabel(since)}.`, note].filter(Boolean).join(" ");
  return (
    <p ref={root} className={className} role={first || asked ? "alert" : undefined}>
      {retrying ? "Trying again…" : text}{" "}
      <Button size="sm" variant="secondary" loading={retrying} onClick={() => void retry()}>Try again</Button>
    </p>
  );
}
