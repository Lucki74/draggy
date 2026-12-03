import { useEffect } from "react";
import type { PermissionMode } from "../types";

/** A model that cannot use tools can only plan, so the project's permission mode follows it to Plan only
 * and, once a model with tools is chosen again, goes back to what it was. A mode the user picked in the
 * meantime clears the way back. Code only: Chat has no permission modes. */
export function useToollessPlan({
  active,
  canUseTools,
  permissionMode,
  planReturn,
  onPermissionMode,
}: {
  active: boolean;
  /** Undefined while the model is still being probed. */
  canUseTools: boolean | undefined;
  permissionMode?: PermissionMode;
  /** Saved with the project, so it outlives a restart and never reaches another project. */
  planReturn?: PermissionMode;
  onPermissionMode?: (mode: PermissionMode, planReturn?: PermissionMode) => void;
}) {
  useEffect(() => {
    if (!active || canUseTools === undefined || !permissionMode || !onPermissionMode) return;
    if (!canUseTools && permissionMode !== "plan") onPermissionMode("plan", permissionMode);
    // Only Plan only is given back. A mode the user chose since, even in an older build, is theirs: just forget the saved one.
    else if (canUseTools && planReturn) onPermissionMode(permissionMode === "plan" ? planReturn : permissionMode);
  }, [active, canUseTools, permissionMode, planReturn, onPermissionMode]);
}
