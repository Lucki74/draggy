/** The risk model behind Smart mode as the renderer sees it: one status shared by the permission menu, the settings
 * pages and the paired phone, so a download started in one place shows in all of them. */
import { useEffect, useSyncExternalStore } from "react";
import { backendError } from "../backendErrors";
import { swallowed } from "../logger";
import type { SandboxStatus } from "../types";
import { NO_SANDBOX, useSandbox } from "./sandbox";

type Status = Awaited<ReturnType<NonNullable<NonNullable<Window["draggy"]>["risk"]>["status"]>>;

export interface RiskModelState {
  /** Null until it is read. */
  status: Status | null;
  /** How far a running download is, null while none runs. */
  percent: number | null;
  /** Why the last download or removal failed. */
  failure: string | null;
}

/** What Smart can do right now: rate commands, only ask because the model is not here or still on its way, or nothing
 * about commands because none runs in a sandbox. */
export type SmartState = "ready" | "missing" | "loading" | "off";

let state: RiskModelState = { status: null, percent: null, failure: null };
const listeners = new Set<() => void>();

function publish(next: Partial<RiskModelState>) {
  state = { ...state, ...next };
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export async function refreshRiskModel(): Promise<void> {
  const status = await window.draggy?.risk?.status().catch(swallowed("sandbox", "the last status stays shown", null));
  if (status) publish({ status });
}

export function useRiskModel(): RiskModelState {
  useEffect(() => {
    void refreshRiskModel();
  }, []);
  return useSyncExternalStore(subscribe, () => state);
}

/** Only after a yes. A second call while one runs changes nothing. */
export async function installRiskModel(): Promise<void> {
  const risk = window.draggy?.risk;
  if (!risk || state.percent !== null) return;
  publish({ percent: 0, failure: null });
  const stop = risk.onProgress(({ done, total }) => publish({ percent: Math.floor((done * 100) / Math.max(total, 1)) }));
  try {
    const result = await risk.install();
    if (!result.success) publish({ failure: backendError(result.error) });
  } catch (error) {
    publish({ failure: backendError(error) });
  } finally {
    stop();
    await refreshRiskModel();
    publish({ percent: null });
  }
}

export async function removeRiskModel(): Promise<void> {
  const risk = window.draggy?.risk;
  if (!risk) return;
  const result = await risk.remove().catch(swallowed("settings", "the removal shows as failed", { success: false, error: "" }));
  publish({ failure: result.success ? null : backendError(result.error) });
  await refreshRiskModel();
}

export function smartState(sandbox: SandboxStatus, model: RiskModelState): SmartState {
  // Windows can take a minute to answer about WSL, and until then its commands are meant for the sandbox.
  const sandboxed = sandbox.state === "ready" || (sandbox.state === "loading" && !NO_SANDBOX);
  if (!sandboxed || model.status?.supported === false) return "off";
  if (model.percent !== null) return "loading";
  return model.status?.installed === false ? "missing" : "ready";
}

export function useSmartState(): SmartState {
  const model = useRiskModel();
  return smartState(useSandbox().status, model);
}
