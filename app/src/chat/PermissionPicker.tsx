import { useState } from "react";
import { commandsOnTheMac, permissionModes, yoloConfirm } from "../app/modes";
import { useSandbox } from "../app/sandbox";
import { Button, Dialog, Icon, Menu, type MenuEntry } from "../ui";
import type { IconName } from "../ui/icons/Icon";
import { TOOL_BUTTON } from "./toolButton";
import type { PermissionMode } from "../types";
import { keyLabel } from "../ui/shortcuts";

interface PermissionPickerProps {
  mode: PermissionMode;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onPick: (mode: PermissionMode) => void;
  /** The model was detected without tools, so every mode but Plan only first asks to turn them on. */
  toolsUnavailable?: boolean;
  /** Asks to turn tools on, then carries on with the pick after a yes. */
  onEnableTools: (carryOn: () => void) => void;
  /** Whether commands run outside a sandbox, when the computer that runs them is not this one. */
  commandsOutside?: boolean;
  t: (key: string) => string;
}

/** The shield in the composer follows the mode; the two that act without asking wear the warning shield. */
const SHIELD: Record<PermissionMode, IconName> = {
  plan: "lightbulb",
  ask: "shield",
  acceptEdits: "shield-check",
  turbo: "shield-warning",
  auto: "shield-warning",
};

// The Code composer's permission shield: how much the model may do in this project without asking.
export default function PermissionPicker({
  mode,
  open,
  onOpenChange,
  onPick,
  toolsUnavailable = false,
  onEnableTools,
  commandsOutside,
  t,
}: PermissionPickerProps) {
  const [askYolo, setAskYolo] = useState(false);
  const here = commandsOnTheMac(useSandbox().status);
  const onTheMac = commandsOutside ?? here;
  const modes = permissionModes(onTheMac);
  const current = modes.find((one) => one.id === mode) ?? modes[1];
  const title = `${t("permissionMode")}: ${t(current.label)} (${keyLabel("Mod+Shift+M")})${toolsUnavailable ? `. ${t("needsToolModel")}` : ""}`;
  const warn = mode === "turbo" || mode === "auto";

  const items: MenuEntry[] = modes.map((option) => {
    const needsTools = toolsUnavailable && option.id !== "plan";
    const pick = () => {
      // YOLO leaves the sandbox, so entering it takes one explicit yes.
      if (option.id === "auto" && mode !== "auto") setAskYolo(true);
      else onPick(option.id);
    };
    return {
      id: option.id,
      label: t(option.label),
      description: t(option.hint),
      checked: option.id === mode,
      title: needsTools ? t("needsToolModel") : undefined,
      onSelect: () => (needsTools ? onEnableTools(pick) : pick()),
    };
  });

  return (
    <>
      <Menu
        label={t("permissionMode")}
        side="top"
        align="start"
        className="w-72"
        open={open}
        onOpenChange={onOpenChange}
        items={items}
        trigger={(props) => (
          <button
            {...props}
            type="button"
            aria-label={title}
            title={title}
            data-mode={mode}
            className={`${TOOL_BUTTON} ${warn ? "!text-warn" : ""}`}
          >
            {toolsUnavailable ? (
              <span data-testid="no-tools-warning" role="img" aria-label={t("needsToolModel")} className="flex text-warn">
                <Icon name="warning" size={20} />
              </span>
            ) : (
              <span data-testid="permission-shield" className="flex">
                <Icon name={SHIELD[mode]} size={20} />
              </span>
            )}
          </button>
        )}
      />
      <Dialog
        open={askYolo}
        onClose={() => setAskYolo(false)}
        title={t("permissionAuto")}
        description={t(yoloConfirm(onTheMac))}
        closeLabel={t("closeDialog")}
        width={400}
        actions={
          <>
            <Button
              variant="secondary"
              onClick={() => setAskYolo(false)}
              data-autofocus
            >
              {t("cancel")}
            </Button>
            <Button
              variant="danger"
              onClick={() => {
                setAskYolo(false);
                onPick("auto");
              }}
            >
              {t("permissionAuto")}
            </Button>
          </>
        }
      />
    </>
  );
}
