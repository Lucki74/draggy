import { useState } from "react";
import { Choice } from "../onboarding/steps/Choice";
import { commandsOnTheMac, permissionModes, shownMode } from "../app/modes";
import { useSmartState } from "../app/riskModel";
import { useSandbox } from "../app/sandbox";
import SmartDownload from "../chat/SmartDownload";
import type { PermissionMode } from "../types";

interface PermissionChoiceProps {
  value: PermissionMode;
  onChange: (mode: PermissionMode) => void;
  label: string;
  t: (key: string) => string;
}

// The permission modes side by side, each saying what it lets the model do.
export default function PermissionChoice({ value: held, onChange, label, t }: PermissionChoiceProps) {
  const value = shownMode(held);
  const [askSmart, setAskSmart] = useState(false);
  const smart = useSmartState();
  const modes = permissionModes(commandsOnTheMac(useSandbox().status), smart, value);
  return (
    <>
      <div role="radiogroup" aria-label={label} className="grid gap-2 sm:grid-cols-2">
        {modes.map((option) => {
          const selected = option.id === value;
          return (
            <Choice key={option.id} selected={selected} onSelect={() => (option.id === "smart" && smart === "missing" ? setAskSmart(true) : onChange(option.id))} title={t(option.label)}>
              {t(option.hint)}
            </Choice>
          );
        })}
      </div>
      <SmartDownload open={askSmart} onClose={() => setAskSmart(false)} onPick={() => onChange("smart")} t={t} />
    </>
  );
}
