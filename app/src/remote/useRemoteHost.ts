import { useEffect, useRef } from "react";
import { commandsOnTheMac } from "../app/modes";
import { useSmartState } from "../app/riskModel";
import { useSandbox } from "../app/sandbox";
import { swallowed } from "../logger";
import { createRemoteHost, type HostDeps } from "./host";

/** Connects paired devices to this window. Nothing is answered until the chats and projects have loaded. */
export function useRemoteHost(input: Omit<HostDeps, "commandsOutside" | "smart"> & { ready: boolean }) {
  const commandsOutside = commandsOnTheMac(useSandbox().status);
  const smart = useSmartState();
  const latest = useRef<HostDeps>({ ...input, commandsOutside, smart });
  const host = useRef<ReturnType<typeof createRemoteHost> | null>(null);

  useEffect(() => {
    latest.current = { ...input, commandsOutside, smart };
    host.current?.sync();
  });

  useEffect(() => {
    const api = window.draggy;
    if (!api?.remote || !input.ready) return;
    const current = createRemoteHost(() => latest.current);
    host.current = current;
    const off = [
      api.remote.onCall((call) => void current.handle(call)),
      api.remote.onStatus((status) =>
        current.keep(
          status.devices.filter((one) => one.online).map((one) => one.id),
          status.devices.map((one) => one.id),
        ),
      ),
      api.shell.onData(({ id, data }) => current.terminalData(id, data)),
      api.shell.onExit(({ id, exitCode }) => current.terminalExit(id, exitCode)),
    ];
    // Ask already-connected devices to reopen their state after a window reload.
    void api.remote.push({ deviceId: "", name: "resync", value: null }).catch(swallowed("remote", "no paired device is connected yet"));
    return () => {
      host.current = null;
      current.closeAll();
      for (const stop of off) stop();
    };
  }, [input.ready, input.settingsUnread]);
}
