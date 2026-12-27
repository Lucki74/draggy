import Logo from "../Logo";
import { fill } from "../onboarding/text";
import { ProviderIcon } from "../providers/ProviderIcon";
import { Button } from "../ui";
import { useSeeingModel } from "./seeingModel";

/** Said beside photos the chosen model cannot see, with the one click that helps. */
export function UnseenPhotos({
    id,
    model,
    favorites,
    onSwitch,
    onChoose,
    t,
}: {
    /** Names the sentence, so the message field can point to it. */
    id: string;
    model: string;
    favorites?: readonly string[];
    onSwitch: (name: string) => void;
    onChoose: () => void;
    t: (key: string) => string;
}) {
    const best = useSeeingModel(true, model, favorites);
    const owner = best?.provider && (best.cloud ? `${best.provider.label}, ${t("cloudModelBadge")}` : best.provider.label);
    return (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-[0.8125rem] text-text-secondary">
            <p id={id} role="status">
                {t("photoNeedsEyes")}
            </p>
            {best && (
                <Button
                    variant="secondary"
                    size="dense"
                    className="h-auto min-h-7 max-w-full py-1 text-start wrap-anywhere"
                    icon={
                        best.provider ? (
                            <ProviderIcon type={best.provider.type} name={best.provider.label} size="w-3.5 h-3.5" />
                        ) : (
                            <Logo className="w-3.5 h-3.5 flex-shrink-0" />
                        )
                    }
                    onClick={() => onSwitch(best.name)}
                >
                    {fill(t("switchToModel"), { model: owner ? `${best.label} (${owner})` : best.label })}
                </Button>
            )}
            {best === null && (
                <Button variant="secondary" size="dense" className="h-auto min-h-7 max-w-full py-1 text-start" onClick={onChoose}>
                    {t("chooseSeeingModel")}
                </Button>
            )}
        </div>
    );
}
