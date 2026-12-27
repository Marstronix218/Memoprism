export function relativeTime(seconds: number, now = Date.now()): string {
  const delta = Math.round(now / 1000 - seconds);
  if (delta < 45) return "just now";
  if (delta < 3_600) return `${Math.round(delta / 60)} min ago`;
  if (delta < 86_400) return `${Math.round(delta / 3_600)} h ago`;
  const days = Math.round(delta / 86_400);
  return days === 1 ? "yesterday" : `${days} days ago`;
}

export function percent(value?: number, digits = 0): string {
  return value === undefined || value === null ? "—" : `${(value * 100).toFixed(digits)}%`;
}

/** "1 step", "3 steps". */
export function count(value: number, one: string, many = `${one}s`): string {
  return `${value} ${value === 1 ? one : many}`;
}

export function minutesLabel(seconds: number): string {
  const minutes = Math.round(seconds / 60);
  if (minutes < 1) return "under a minute";
  if (minutes < 90) return `${minutes} min`;
  return `${(minutes / 60).toFixed(1)} h`;
}
