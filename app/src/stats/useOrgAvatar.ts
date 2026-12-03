import { useEffect, useState } from "react";
import { logSwallow } from "../logger";

/** Avatars already read this run, by organization; a miss offline is not kept, so it is asked again later. */
const known = new Map<string, string | null>();
const asking = new Map<string, Promise<string | null>>();

function ask(org: string): Promise<string | null> {
  const online = navigator.onLine !== false;
  const pending =
    asking.get(org) ??
    (window.draggy?.orgAvatar?.(org, online) ?? Promise.resolve({ success: false, url: null }))
      .then((answer) => answer?.url ?? null)
      .catch((error: unknown) => {
        logSwallow("stats", error, "organization avatar unread: shows the letter");
        return null;
      })
      .then((url) => {
        asking.delete(org);
        if (url || online) known.set(org, url);
        return url;
      });
  asking.set(org, pending);
  return pending;
}

/** The Hugging Face avatar of an organization, from the disk cache or the hub once; null while unknown. */
export function useOrgAvatar(org: string | null): string | null {
  const [url, setUrl] = useState<{ org: string; url: string | null } | null>(null);
  useEffect(() => {
    if (!org || known.has(org)) return;
    let current = true;
    void ask(org).then((answer) => {
      if (current) setUrl({ org, url: answer });
    });
    return () => {
      current = false;
    };
  }, [org]);
  if (!org) return null;
  return known.get(org) ?? (url?.org === org ? url.url : null);
}
