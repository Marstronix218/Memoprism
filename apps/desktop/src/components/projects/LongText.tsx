import { type ReactNode, type RefObject, useLayoutEffect, useRef, useState } from "react";
import { ShowAll } from "../ShowAll";

/** The height long text starts at (as in project-tabs.css), and how far past it is not worth a button. */
const HEIGHT = 320;
const SLACK = 80;

/** Saved text that starts folded when it is long. `card` is what closing returns to. */
export function LongText({ text, card, children }: { text: string; card: RefObject<HTMLElement | null>; children: ReactNode }) {
  const body = useRef<HTMLDivElement>(null);
  const [long, setLong] = useState(false);
  const [all, setAll] = useState(false);
  const clipped = long && !all;
  useLayoutEffect(() => {
    const element = body.current!;
    // A hidden tab has no height, which says nothing about the text.
    const measure = () => { if (element.scrollHeight) setLong(element.scrollHeight > HEIGHT + SLACK); };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    // The content too: while folded, the box keeps its height as that grows.
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    if (element.firstElementChild) observer.observe(element.firstElementChild);
    return () => observer.disconnect();
  }, [text]);
  return (
    <>
      <div
        ref={body}
        className={`context-field-body${clipped ? " is-clipped" : ""}`}
        // The keyboard must not land on a link that can't be seen.
        onFocus={(event) => { if (clipped && event.target.getBoundingClientRect().bottom > event.currentTarget.getBoundingClientRect().bottom) setAll(true); }}
      >
        {children}
      </div>
      {long && <ShowAll list={card} all={all} more="Show all" fewer="Show less" onChange={setAll} />}
    </>
  );
}
