import { useEffect } from "react";
import { swallowed } from "../logger";

/** Holds the system awake while `on`. The first call also drops a hold left by a reload. */
export function useKeepAwake(on: boolean) {
  useEffect(() => {
    void window.draggy?.keepAwake?.(on)?.catch(swallowed("app", "the computer may sleep while a task runs"));
  }, [on]);
}
