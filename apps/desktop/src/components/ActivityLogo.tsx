import { useState } from "react";
import { useAppIcon } from "../lib/appIcon";
import type { ActivityEvent } from "../types";

/** The app or site icon for an observed event, falling back to its initial. */
export function ActivityLogo({ event }: { event: ActivityEvent }) {
  const icon = useAppIcon(event.appName, event.url);
  const [failed, setFailed] = useState(false);

  const fallback = event.appName.slice(0, 1).toUpperCase();
  return (
    <div className="app-token">
      {icon && !failed
        ? <img src={icon} alt="" aria-hidden="true" onError={() => setFailed(true)} />
        : fallback}
    </div>
  );
}
