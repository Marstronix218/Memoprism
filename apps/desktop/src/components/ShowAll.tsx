import { type RefObject, useLayoutEffect, useRef } from "react";
import "./show-all.css";

/** Opens and closes something long. While open it stays in view, so closing never means scrolling to the end. */
export function ShowAll({ list, all, more, fewer = "Show fewer", onChange }: { list: RefObject<HTMLElement | null>; all: boolean; more: string; fewer?: string; onChange: (all: boolean) => void }) {
  const wasAll = useRef(all);
  useLayoutEffect(() => {
    // What was on screen is gone: go back to the list, not to whatever followed it.
    if (wasAll.current && !all) list.current?.scrollIntoView({ block: "nearest" });
    wasAll.current = all;
  }, [all, list]);
  return <button type="button" className="now-link show-all" aria-expanded={all} onClick={() => onChange(!all)}>{all ? fewer : more}</button>;
}
