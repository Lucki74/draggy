import { useEffect } from "react";
import { swallowed } from "../logger";

/** Checks for updates when the computer comes back online, as the Updates tab promises. The main
 * process ignores the call while first-run setup holds updates. */
export function useRecheckOnline() {
  useEffect(() => {
    const recheck = () => {
      window.draggy?.updater?.check({ auto: true }).catch(swallowed("app", "the main process already logged this call"));
    };
    window.addEventListener("online", recheck);
    return () => window.removeEventListener("online", recheck);
  }, []);
}
