import { Row, Select } from "./Controls";
import { formatBytes } from "../formatBytes";
import { sandboxTierDescription, sandboxTierName } from "./sandboxTierText";
import type { SandboxTierId, SandboxTierInfo } from "../types";

/** The sandbox's pre-loaded tools, shared by Setup and Settings. A tier not published yet shows but cannot be picked. */
export default function SandboxTierRow({
  tiers,
  value,
  onChange,
  description,
  language,
  t,
}: {
  tiers: SandboxTierInfo[];
  value: SandboxTierId;
  onChange: (tier: SandboxTierId) => void;
  /** In place of the chosen tier's own description, as while it downloads. Null shows none. */
  description?: string | null;
  language: string;
  t: (key: string) => string;
}) {
  const chosen = tiers.find((tier) => tier.id === value);
  return (
    <Row label={t("sandboxTier")} description={description === undefined ? chosen && sandboxTierDescription(chosen, language, t) : (description ?? undefined)}>
      <Select
        label={t("sandboxTier")}
        value={value}
        options={tiers.map((tier) => ({
          id: tier.id,
          label: sandboxTierName(tier.id, t),
          hint: tier.downloadBytes === null ? t("sandboxTierNotPublished") : formatBytes(tier.downloadBytes, language),
          disabled: !tier.pinned,
        }))}
        onChange={(id) => {
          const picked = tiers.find((tier) => tier.id === id);
          if (picked?.pinned && picked.id !== value) onChange(picked.id);
        }}
      />
    </Row>
  );
}
