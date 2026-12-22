import { Choice } from "../onboarding/steps/Choice";
import { Block, Row } from "./Controls";
import { sandboxTierDescription, sandboxTierName } from "./sandboxTierText";
import type { SandboxTierId, SandboxTierInfo } from "../types";

/** The sandbox's pre-loaded tools, shared by Setup and Settings. A tier not published yet shows but cannot be picked. */
export default function SandboxTierRow({
  tiers,
  value,
  onChange,
  note,
  language,
  t,
}: {
  tiers: SandboxTierInfo[];
  value: SandboxTierId;
  onChange: (tier: SandboxTierId) => void;
  /** Shown under the label, as while a tier downloads. */
  note?: string;
  language: string;
  t: (key: string) => string;
}) {
  return (
    <>
      <Row label={t("sandboxTier")} description={note} />
      <Block>
        <div role="radiogroup" aria-label={t("sandboxTier")} className="space-y-2">
          {tiers.map((tier) => (
            <Choice
              key={tier.id}
              selected={tier.id === value}
              disabled={!tier.pinned}
              onSelect={() => {
                if (tier.id !== value) onChange(tier.id);
              }}
              title={sandboxTierName(tier.id, t)}
            >
              {sandboxTierDescription(tier, language, t)}
            </Choice>
          ))}
        </div>
      </Block>
    </>
  );
}
