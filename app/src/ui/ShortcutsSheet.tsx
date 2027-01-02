import React from "react";
import { Dialog } from "./Dialog";
import { Kbd } from "./Kbd";
import { keyLabel, onMac } from "./shortcuts";

export interface ShortcutsSheetProps {
  open: boolean;
  onClose: () => void;
  t: (key: string) => string;
}

interface ShortcutItem {
  label: string;
  keys: string[];
}

interface ShortcutGroup {
  title: string;
  items: ShortcutItem[];
}

/** Shows the full keyboard map grouped by task, opened with Mod+/. */
export function ShortcutsSheet({ open, onClose, t }: ShortcutsSheetProps) {
  const groups: ShortcutGroup[] = [
    {
      title: t("shortcutsSectionGeneral"),
      items: [
        { label: t("commandPalette"), keys: [keyLabel("Mod+K"), keyLabel("Mod+Shift+P")] },
        { label: t("keyboardShortcuts"), keys: [keyLabel("Mod+/")] },
        { label: t("settings"), keys: [keyLabel("Mod+,")] },
        { label: t("settingsSearch"), keys: [keyLabel("Mod+F")] },
        { label: t("toggleSidebar"), keys: [keyLabel("Mod+B")] },
        { label: t("reloadWindow"), keys: onMac() ? [keyLabel("Mod+R")] : [keyLabel("Mod+R"), "F5"] },
        { label: t("stopGenerating"), keys: ["Esc"] },
      ],
    },
    {
      title: t("shortcutsSectionNavigation"),
      items: [
        { label: t("newDiscussion"), keys: [keyLabel("Mod+N")] },
        { label: `${t("chatMode")} / ${t("codeMode")}`, keys: [keyLabel("Mod+Shift+X")] },
        { label: t("nextSession"), keys: [keyLabel("Ctrl+Tab")] },
        { label: t("previousSession"), keys: [keyLabel("Ctrl+Shift+Tab")] },
        { label: t("sessionAboveBelow"), keys: [keyLabel("Alt+↑/↓")] },
        { label: t("viewMode"), keys: [keyLabel("Mod+O")] },
      ],
    },
    {
      title: t("shortcutsSectionPanes"),
      items: [
        { label: t("toggleRightSidebar"), keys: [keyLabel("Mod+J")] },
        { label: t("projectFiles"), keys: [keyLabel("Mod+Shift+F")] },
        { label: t("diffPane"), keys: [keyLabel("Mod+Shift+D")] },
        { label: t("browser"), keys: [keyLabel("Mod+Shift+B")] },
        { label: t("reloadPage"), keys: [keyLabel("Mod+R")] },
        { label: t("plan"), keys: [keyLabel("Mod+Shift+L")] },
        { label: t("terminal"), keys: [keyLabel("Mod+Shift+T")] },
        { label: t("sendToBackground"), keys: [keyLabel("Mod+Alt+B")] },
        { label: t("closePane"), keys: [keyLabel("Mod+\\")] },
        { label: t("talk"), keys: [keyLabel("Mod+Shift+Space")] },
      ],
    },
    {
      title: t("shortcutsSectionComposer"),
      items: [
        { label: t("permissionMode"), keys: [keyLabel("Mod+Shift+M")] },
        { label: t("model"), keys: [keyLabel("Mod+Shift+I")] },
        { label: t("effort"), keys: [keyLabel("Mod+Shift+E")] },
        { label: t("mentionFiles"), keys: ["@"] },
        { label: t("queueSendNext"), keys: [keyLabel("Enter")] },
        { label: t("queueAdd"), keys: [keyLabel("Mod+Enter")] },
        { label: t("queueSendNow"), keys: [keyLabel("Mod+Shift+Enter")] },
      ],
    },
  ];

  return (
    <Dialog open={open} onClose={onClose} title={t("keyboardShortcuts")} closeLabel={t("closeDialog")} width={560}>
      <div className="grid grid-cols-1 md:grid-cols-2 gap-x-6 gap-y-4 max-h-[60vh] overflow-y-auto pe-1">
        {groups.map((group) => (
          <div key={group.title} className="space-y-2">
            <h3 className="text-[0.75rem] font-medium text-text-tertiary">{group.title}</h3>
            <div className="divide-y divide-rule/60">
              {group.items.map((item) => (
                <div key={item.label} className="flex items-center justify-between py-1.5 text-[0.8125rem]">
                  <span className="text-text-secondary truncate pe-2">{item.label}</span>
                  <div className="flex items-center gap-1 flex-shrink-0">
                    {item.keys.map((k) => (
                      <Kbd key={k}>{k}</Kbd>
                    ))}
                  </div>
                </div>
              ))}
            </div>
          </div>
        ))}
      </div>
    </Dialog>
  );
}
