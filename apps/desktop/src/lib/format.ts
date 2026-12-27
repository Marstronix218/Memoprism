import { formatDistance } from "date-fns";

export function formatDuration(totalSeconds: number): string {
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  if (hours === 0) return minutes === 0 && totalSeconds > 0 ? "<1m" : `${minutes}m`;
  return `${hours}h ${minutes.toString().padStart(2, "0")}m`;
}

export function formatRelativeTime(value: string, now: Date = new Date()): string {
  const date = new Date(value);
  // Clock skew can put the latest evidence slightly in the future.
  if (date.getTime() >= now.getTime() - 30_000) return "just now";
  return formatDistance(date, now, { addSuffix: true }).replace(/^about /, "");
}

export function formatPercentage(value: number): string {
  return `${value.toFixed(1)}%`;
}

export function formatTime(value: string): string {
  return new Intl.DateTimeFormat(undefined, {
    hour: "numeric",
    minute: "2-digit",
  }).format(new Date(value));
}

export function domainFromUrl(url?: string): string | undefined {
  if (!url) return undefined;
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch {
    return undefined;
  }
}
