import { useEffect, useState } from "react";
import { api } from "./api";

const appIconCache = new Map<string, Promise<string | null>>();

/** The installed app's own icon as a data URL, or null when it can't be found. Shared across the app. */
export function useAppIcon(appName: string, url?: string): string | null | undefined {
  const [icon, setIcon] = useState<string | null>();

  useEffect(() => {
    let active = true;
    const cacheKey = `app:${appName}`;
    let request = appIconCache.get(cacheKey);
    if (!request) {
      request = api.activityIcon(appName, url).catch(() => null);
      appIconCache.set(cacheKey, request);
    }
    void request.then((resolved) => {
      if (active) setIcon(resolved);
    });
    return () => {
      active = false;
    };
  }, [appName, url]);

  return icon;
}
