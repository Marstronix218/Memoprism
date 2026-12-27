import { CalendarDays, ChevronLeft, ChevronRight } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { dayKey, parseDayKey } from "../lib/timeline";

const WEEKDAYS = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

function addDays(date: Date, days: number): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() + days);
}

function startOfToday(now: Date): Date {
  return new Date(now.getFullYear(), now.getMonth(), now.getDate());
}

/**
 * Picks one local calendar day, `YYYY-MM-DD`, between `oldestDays` ago and today.
 * Arrows step a day at a time; the button opens a month calendar.
 */
export function DayPicker({
  value,
  onChange,
  oldestDays = 30,
  now = new Date(),
}: {
  /** The chosen day, or null while a multi-day range is shown. */
  value: string | null;
  onChange: (day: string) => void;
  oldestDays?: number;
  now?: Date;
}) {
  const today = startOfToday(now);
  const oldest = addDays(today, -oldestDays);
  const todayKey = dayKey(today);
  const oldestKey = dayKey(oldest);
  const selected = value ? parseDayKey(value) : undefined;
  const [open, setOpen] = useState(false);
  const [month, setMonth] = useState(() => {
    const anchor = selected ?? today;
    return new Date(anchor.getFullYear(), anchor.getMonth(), 1);
  });
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const anchor = selected ?? today;
    setMonth(new Date(anchor.getFullYear(), anchor.getMonth(), 1));
    const onPointer = (event: MouseEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", onPointer);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onPointer);
      document.removeEventListener("keydown", onKey);
    };
    // Re-anchor only when the calendar opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const cells = useMemo(() => {
    const first = new Date(month.getFullYear(), month.getMonth(), 1);
    const start = addDays(first, -first.getDay());
    return Array.from({ length: 42 }, (_, index) => addDays(start, index));
  }, [month]);

  const pick = (key: string) => {
    if (key < oldestKey || key > todayKey) return;
    onChange(key);
    setOpen(false);
  };
  const step = (days: number) => {
    const key = dayKey(addDays(selected ?? today, days));
    // A link can open a day older than the oldest one kept; step back into range.
    pick(key < oldestKey ? oldestKey : key);
  };

  const label = selected
    ? value === todayKey
      ? "Today"
      : selected.toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric" })
    : "Pick a day";
  const monthLabel = month.toLocaleDateString(undefined, { month: "long", year: "numeric" });
  const canPrevMonth = month > new Date(oldest.getFullYear(), oldest.getMonth(), 1);
  const canNextMonth = month < new Date(today.getFullYear(), today.getMonth(), 1);
  const prevDisabled = !!selected && dayKey(selected) <= oldestKey;
  const nextDisabled = !selected || dayKey(selected) >= todayKey;

  return (
    <div className="day-picker" ref={root}>
      <button type="button" className="day-picker-step" aria-label="Previous day" title="Previous day" disabled={prevDisabled} onClick={() => step(-1)}>
        <ChevronLeft size={15} aria-hidden="true" />
      </button>
      <button
        type="button"
        className={`day-picker-trigger ${selected ? "active" : ""}`}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={selected ? `Showing ${selected.toLocaleDateString(undefined, { dateStyle: "full" })}. Choose a date` : "Choose a date"}
        onClick={() => setOpen((current) => !current)}
      >
        <CalendarDays size={14} aria-hidden="true" />
        <span>{label}</span>
      </button>
      <button type="button" className="day-picker-step" aria-label="Next day" title="Next day" disabled={nextDisabled} onClick={() => step(1)}>
        <ChevronRight size={15} aria-hidden="true" />
      </button>
      {open && (
        <div className="day-picker-popover" role="dialog" aria-label="Choose a date">
          <header>
            <button type="button" className="day-picker-step" aria-label="Previous month" disabled={!canPrevMonth} onClick={() => setMonth(new Date(month.getFullYear(), month.getMonth() - 1, 1))}>
              <ChevronLeft size={15} aria-hidden="true" />
            </button>
            <strong>{monthLabel}</strong>
            <button type="button" className="day-picker-step" aria-label="Next month" disabled={!canNextMonth} onClick={() => setMonth(new Date(month.getFullYear(), month.getMonth() + 1, 1))}>
              <ChevronRight size={15} aria-hidden="true" />
            </button>
          </header>
          <div className="day-picker-grid" role="grid">
            {WEEKDAYS.map((day) => <span key={day} className="day-picker-weekday" aria-hidden="true">{day}</span>)}
            {cells.map((date) => {
              const key = dayKey(date);
              const outside = date.getMonth() !== month.getMonth();
              const unavailable = key < oldestKey || key > todayKey;
              return (
                <button
                  key={key}
                  type="button"
                  role="gridcell"
                  className={["day-picker-day", outside && "outside", key === value && "selected", key === todayKey && "today"].filter(Boolean).join(" ")}
                  disabled={unavailable}
                  aria-selected={key === value}
                  aria-label={date.toLocaleDateString(undefined, { dateStyle: "full" })}
                  title={unavailable && key < oldestKey ? `Activity is kept for ${oldestDays} days` : undefined}
                  onClick={() => pick(key)}
                >
                  {date.getDate()}
                </button>
              );
            })}
          </div>
          <footer>
            <small>Activity is kept for {oldestDays} days</small>
            <button type="button" className="day-picker-today" onClick={() => pick(todayKey)}>Today</button>
          </footer>
        </div>
      )}
    </div>
  );
}
