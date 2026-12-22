import { useEffect, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Group, Row, Toggle } from "./Controls";
import type { LspServer } from "../types";
import { swallowed } from "../logger";

type Translate = (key: string) => string;

/** The language servers the agent checks its edits with: which ones are on PATH, and whether warnings come back too.
 * Hidden where the app offers no language servers. */
export default function LanguageServersGroup({ t }: { t: Translate }) {
  const [lsp] = useState(() => (typeof window === "undefined" ? undefined : window.draggy?.lsp));
  const [servers, setServers] = useState<LspServer[] | null>(null);
  const [warnings, setWarnings] = useState(false);

  useEffect(() => {
    let live = true;
    void lsp
      ?.servers()
      .then((next) => live && setServers(next))
      .catch(swallowed("settings", "without the list the group stays hidden"));
    void lsp
      ?.settings()
      .then((next) => live && setWarnings(next.warnings))
      .catch(swallowed("settings", "warnings stay shown as off"));
    return () => {
      live = false;
    };
  }, [lsp]);

  if (!lsp || !Array.isArray(servers)) return null;

  const toggle = (on: boolean) => {
    setWarnings(on);
    void lsp
      .setWarnings(on)
      .then((next) => setWarnings(next.warnings))
      .catch(swallowed("settings", "the toggle shows what was asked"));
  };

  return (
    <Group title={t("lspTitle")} description={t("lspHint")}>
      {servers.map((server) => (
        <Row
          key={server.id}
          label={server.program}
          description={`${server.extensions.map((extension) => `.${extension}`).join(" ")} · ${server.path ?? t("lspMissing")}`}
          icon={<Icon name={server.path ? "check-circle" : "x-circle"} size={16} />}
        />
      ))}
      <Row label={t("lspWarnings")} description={t("lspWarningsHint")}>
        <Toggle checked={warnings} onChange={toggle} label={t("lspWarnings")} />
      </Row>
    </Group>
  );
}
