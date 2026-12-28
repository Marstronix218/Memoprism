import { readableDuration, segmentsText, type Segment } from "../../../lib/progressFormat";
import "./progress.css";

/** The colour and texture a label shares with its part of a bar. Always beside its name. */
export function Swatch({ tone }: { tone: Segment["tone"] }) {
  return <i className={`time-swatch tone-${tone}`} aria-hidden="true" />;
}

/** Recorded time as a length. `scale` is the seconds of a full-width bar, the same for every bar compared. */
export function TimeBar({ segments, scale, label, thin = false }: { segments: Segment[]; scale: number; label?: string; thin?: boolean }) {
  return (
    <span className={`time-bar${thin ? " is-thin" : ""}`} role="img" aria-label={label ?? segmentsText(segments)}>
      {segments.filter((segment) => segment.seconds > 0).map((segment) => (
        <i
          key={segment.key}
          className={`tone-${segment.tone}`}
          style={{ width: `${Math.min(100, (segment.seconds / Math.max(scale, 1)) * 100)}%` }}
          title={`${segment.label}: ${readableDuration(segment.seconds)}`}
        />
      ))}
    </span>
  );
}

export function Legend({ items }: { items: { tone: Segment["tone"]; label: string }[] }) {
  return (
    <ul className="time-legend" aria-label="Legend">
      {items.map((item) => <li key={item.tone}><Swatch tone={item.tone} />{item.label}</li>)}
    </ul>
  );
}
