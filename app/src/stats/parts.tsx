import { ProviderIcon } from "../providers/ProviderIcon";
import { modelLogo } from "../providers/modelLogo";
import { useOrgAvatar } from "./useOrgAvatar";
import { Pairs } from "./Readout";
import { duration, figurePairs, seriesColor, speedText, type Look } from "./format";
import { firstToken, writingSpeed, type ModelLine } from "./statistics";
export function Swatch({ slot, dim = false }: { slot: number | null; dim?: boolean }) {
  return (
    <span
      aria-hidden="true"
      className="inline-block h-2.5 w-2.5 flex-shrink-0 rounded-[3px]"
      style={{ background: dim ? "var(--series-other)" : seriesColor(slot) }}
    />
  );
}

/** A model's mark: its first letter on a tile. */
export function ModelBadge({ name, size = 18 }: { name: string; size?: number }) {
  return (
    <span
      aria-hidden="true"
      className="inline-flex flex-shrink-0 items-center justify-center rounded-[5px] bg-surface-raised font-semibold leading-none text-text-secondary shadow-[inset_0_0_0_1px_var(--rule-strong)]"
      style={{ width: size, height: size, fontSize: `${(size * 0.6) / 16}rem` }}
    >
      {name.slice(0, 1).toUpperCase()}
    </span>
  );
}

/** A model's icon: its family's logo, else a cloud provider's, else its Hugging Face organization's avatar. */
export function ModelMark({ line, size = 18 }: { line: ModelLine; size?: number }) {
  const family = modelLogo(line.name);
  const provider = !line.local && line.providerType ? line.providerType : null;
  const avatar = useOrgAvatar(family || provider ? null : line.org);
  const box = { width: size, height: size };
  if (family || provider) {
    return (
      <span className="inline-flex flex-shrink-0 items-center justify-center" style={box}>
        <ProviderIcon type={family ?? provider ?? undefined} name={line.name} size="w-full h-full" />
      </span>
    );
  }
  if (avatar) return <img src={avatar} alt="" aria-hidden="true" className="flex-shrink-0 rounded-[5px] object-cover" style={box} />;
  return <ModelBadge name={line.name} size={size} />;
}

export function ModelName({ line, badge = 18 }: { line: ModelLine; badge?: number }) {
  return (
    <span className="flex min-w-0 items-center gap-2">
      <Swatch slot={line.slot} />
      <ModelMark line={line} size={badge} />
      <span className="truncate font-mono text-[0.75rem]">{line.name}</span>
    </span>
  );
}

export function SpeedPairs({ line, look }: { line: ModelLine; look: Look }) {
  const first = firstToken(line.figures);
  return (
    <Pairs
      rows={[
        [look.t("statsWriting"), speedText(writingSpeed(line.figures), look)],
        [look.t("statsFirstToken"), first === null ? "–" : duration(first, look)],
        ...figurePairs(line, line.figures, look),
      ]}
    />
  );
}

