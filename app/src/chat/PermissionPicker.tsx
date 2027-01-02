import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { commandsOnTheMac, permissionModes, shownMode, yoloConfirm } from "../app/modes";
import { refreshRiskModel, useSmartState, type SmartState } from "../app/riskModel";
import { useSandbox } from "../app/sandbox";
import { Button, Dialog, Icon, Menu, type MenuEntry } from "../ui";
import type { IconName } from "../ui/icons/Icon";
import SmartDownload from "./SmartDownload";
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
  /** What Smart can do on that other computer. Its risk model is only ever downloaded from there. */
  smartThere?: SmartState;
  t: (key: string) => string;
}

/** The shield in the composer follows the mode; the two that act without asking wear a warning in it. */
const SHIELD: Record<PermissionMode, IconName> = {
  plan: "lightbulb",
  ask: "shield",
  acceptEdits: "shield-star",
  smart: "shield-star",
  turbo: "shield-warning",
  auto: "shield-triangle",
};

/** Each mode in a few words. */
const SHORT: Record<PermissionMode, string> = {
  plan: "permissionPlanShort",
  ask: "permissionAskShort",
  acceptEdits: "permissionEditsShort",
  smart: "permissionSmartShort",
  turbo: "permissionTurboShort",
  auto: "permissionAutoShort",
};

// The Code composer's permission shield: how much the model may do in this project without asking.
export default function PermissionPicker({
  mode: held,
  open,
  onOpenChange,
  onPick,
  toolsUnavailable = false,
  onEnableTools,
  commandsOutside,
  smartThere,
  t,
}: PermissionPickerProps) {
  const mode = shownMode(held);
  const [askYolo, setAskYolo] = useState(false);
  const [askSmart, setAskSmart] = useState(false);
  const smartHere = useSmartState();
  const smart = smartThere ?? smartHere;
  useEffect(() => {
    if (open) void refreshRiskModel();
  }, [open]);
  const here = commandsOnTheMac(useSandbox().status);
  const onTheMac = commandsOutside ?? here;
  const modes = permissionModes(onTheMac, smart, mode);
  const current = modes.find((one) => one.id === mode) ?? modes[1];
  const title = `${t("permissionMode")}: ${t(current.label)} (${keyLabel("Mod+Shift+M")})${toolsUnavailable ? `. ${t("needsToolModel")}` : ""}`;
  const warn = mode === "turbo" || mode === "auto";

  // One line each. A finger has nothing to highlight a row with, so there every row keeps its sentence.
  const row = ({ id, label, hint }: (typeof modes)[number]) => (
    <>
      <span className="flex items-baseline gap-3">
        <span className="flex-shrink-0">{t(label)}</span>
        <span aria-hidden="true" className="ms-auto truncate text-[0.75rem] text-text-secondary pointer-coarse:hidden">{t(SHORT[(id === "turbo" && onTheMac) || (id === "smart" && smart === "off") ? "acceptEdits" : id])}</span>
      </span>{" "}
      <span className="sr-only whitespace-normal text-[0.75rem] leading-4 text-text-secondary pointer-coarse:not-sr-only pointer-coarse:block">{t(hint)}</span>
    </>
  );
  // All sentences lie on one another, so the menu is as high as the longest and never jumps.
  const about = (highlighted: string) => (
    <div aria-hidden="true" className="mt-1 grid border-t border-rule px-3 pt-2 pb-1.5 text-[0.75rem] leading-4 text-text-secondary pointer-coarse:hidden">
      {modes.map((option) => (
        <p key={option.id} className={`col-start-1 row-start-1 ${option.id === highlighted ? "" : "invisible"}`}>
          {t(option.hint)}
        </p>
      ))}
    </div>
  );

  const items: MenuEntry[] = modes.map((option) => {
    const needsTools = toolsUnavailable && option.id !== "plan";
    const pick = () => {
      // YOLO leaves the sandbox, so entering it takes one explicit yes.
      if (option.id === "auto" && mode !== "auto") setAskYolo(true);
      else if (option.id === "smart" && !smartThere && smart === "missing") setAskSmart(true);
      else onPick(option.id);
    };
    return {
      id: option.id,
      label: row(option),
      icon: <Icon name={SHIELD[option.id]} size={16} className={option.id === "turbo" || option.id === "auto" ? "text-warn" : ""} />,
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
        className="w-[28rem]"
        fitWindow
        overAll
        about={about}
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
      <SmartDownload open={askSmart} onClose={() => setAskSmart(false)} onPick={() => onPick("smart")} t={t} />
      {/* On the page itself, so the sidebar does not lie over it in a small window. */}
      {createPortal(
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
        />,
        document.body,
      )}
    </>
  );
}
