import TitleBar from "../../app/TitleBar";
import { translations } from "../../translations";

const t = (key: string) => translations.en[key] || key;
const noop = () => {};

/** The title bar without an update and with one, whose indicator sits next to the sidebar button. */
export function TitleBarPreview() {
  return (
    <div className="space-y-3">
      {(["none", "update"] as const).map((name) => (
        <div key={name} data-gallery={`titlebar-${name}`} className="w-[968px] overflow-hidden rounded-md border border-rule">
          <TitleBar
            t={t}
            sidebarOpen
            onToggleSidebar={noop}
            onOpenUpdate={name === "update" ? noop : undefined}
            onChangeViewMode={noop}
          />
        </div>
      ))}
    </div>
  );
}
