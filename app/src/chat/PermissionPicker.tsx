import { useState } from "react";
import { commandsOnTheMac, permissionModes, yoloConfirm } from "../app/modes";
import { useSandbox } from "../app/sandbox";
import { Button, Chip, Dialog, Icon, Menu, type MenuEntry } from "../ui";
import type { PermissionMode } from "../types";

interface PermissionPickerProps {
  mode: PermissionMode;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onPick: (mode: PermissionMode) => void;
  /** The model cannot use tools, so only Plan only means anything: the rest are shown but not offered. */
  toolsUnavailable?: boolean;
  t: (key: string) => string;
}

// The Code composer's permission chip: how much the model may do in this project without asking.
export default function PermissionPicker({
  mode,
  open,
  onOpenChange,
  onPick,
  toolsUnavailable = false,
  t,
}: PermissionPickerProps) {
  const [askYolo, setAskYolo] = useState(false);
  const onTheMac = commandsOnTheMac(useSandbox().status);
  const modes = permissionModes(onTheMac);
  const current = modes.find((one) => one.id === mode) ?? modes[1];

  const items: MenuEntry[] = modes.map((option) => {
    const disabled = toolsUnavailable && option.id !== "plan";
    return {
      id: option.id,
      label: t(option.label),
      description: t(option.hint),
      checked: option.id === mode,
      disabled,
      title: disabled ? t("needsToolModel") : undefined,
      onSelect: () => {
        // YOLO leaves the sandbox, so entering it takes one explicit yes.
        if (option.id === "auto" && mode !== "auto") {
          setAskYolo(true);
          return;
        }
        onPick(option.id);
      },
    };
  });

  return (
    <>
      <Menu
        label={t("permissionMode")}
        side="top"
        className="w-72"
        open={open}
        onOpenChange={onOpenChange}
        items={items}
        trigger={(props) => (
          <Chip
            {...props}
            dropdown
            label={t(current.label)}
            title={`${t("permissionMode")}: ${t(current.label)}${toolsUnavailable ? `. ${t("needsToolModel")}` : ""}`}
            className={`max-w-[220px] ${mode === "auto" ? "!text-warn" : ""}`}
            icon={
              toolsUnavailable ? (
                <span
                  data-testid="no-tools-warning"
                  role="img"
                  aria-label={t("needsToolModel")}
                  className="flex text-warn"
                >
                  <Icon name="warning" size={16} />
                </span>
              ) : undefined
            }
          />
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
