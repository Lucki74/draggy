import { useEffect, useRef, useState } from "react";
import { isRemote } from "../ai/providers";
import { downloadModel, type BootBridge } from "../boot/bootSequence";
import { formatBytes } from "../formatBytes";
import { displayModelName, quantizationOf } from "../llama";
import { Button, Checkbox, Dialog } from "../ui";
import { ProgressLine } from "../ui/ProgressLine";
import type { ChatSession, HereticProgress, LibraryModel } from "../types";
import { noLimitsOf, setPendingNoLimits, usePendingNoLimits, type NoLimitsFlag } from "./chatFlag";
import { installedVariant, isUnrestricted, pickVariant, variantQueries, type VariantPick } from "./variants";
import { backendError } from "../backendErrors";

const FIELD =
    "h-8 w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus";
const REPO = /^[A-Za-z0-9][A-Za-z0-9._-]*\/[A-Za-z0-9][A-Za-z0-9._-]*$/;

const STAGES: Record<HereticProgress["stage"], string> = {
    tools: "noLimitsStageTools",
    python: "noLimitsStagePython",
    packages: "noLimitsStagePackages",
    converter: "noLimitsStageConverter",
    abliterate: "noLimitsStageAbliterate",
    convert: "noLimitsStageConvert",
    quantize: "noLimitsStageQuantize",
    done: "noLimitsStageConvert",
};

type Step =
    | { kind: "idle" }
    | { kind: "warn" }
    | { kind: "busy"; label: string; progress?: number; cancel: () => void }
    | { kind: "found"; pick: VariantPick; bytes: number }
    | { kind: "build"; repo: string }
    | { kind: "failed"; message: string };

export interface NoLimitsOptions {
    chatId: string | null;
    session: ChatSession | undefined;
    /** The model the chat's next turn runs on. */
    model: string;
    warned: boolean;
    onWarned: () => void;
    selectModel: (name: string) => void;
    /** Saves to the open chat's generation, once it has a session. */
    remember: (change: Partial<NoLimitsFlag>) => void;
    t: (key: string) => string;
}

/** The label for a build step, with the trial count while Heretic searches. */
export function stageLabel(progress: HereticProgress, t: (key: string) => string): string {
    const label = t(STAGES[progress.stage]);
    if (progress.stage !== "abliterate" || !progress.total) return label;
    const trial = t("noLimitsTrial")
        .replace("{done}", String(progress.done ?? 0))
        .replace("{total}", String(progress.total));
    return `${label} · ${trial}`;
}

/** The No limits switch for the open chat, and the dialogs it walks through when turned on. */
export function useNoLimits({ chatId, session, model, warned, onWarned, selectModel, remember, t }: NoLimitsOptions) {
    usePendingNoLimits();
    const flag = chatId ? noLimitsOf(chatId, session) : { noLimits: false };
    const [step, setStep] = useState<Step>({ kind: "idle" });
    const [stepChat, setStepChat] = useState(chatId);
    const [dontWarn, setDontWarn] = useState(false);
    // A finished search or download for a chat the user has left, or after a cancel, changes nothing.
    const run = useRef(0);
    const stopWork = useRef<(() => void) | null>(null);

    if (stepChat !== chatId) {
        setStepChat(chatId);
        setStep({ kind: "idle" });
    }

    useEffect(() => {
        run.current++;
        stopWork.current?.();
        stopWork.current = null;
    }, [chatId]);

    const apply = (next: NoLimitsFlag) => {
        if (!chatId) return;
        if (session) {
            remember({ noLimits: next.noLimits, limitedModel: next.limitedModel });
            setPendingNoLimits(chatId, null);
        } else {
            setPendingNoLimits(chatId, next.noLimits ? next : null);
        }
    };

    const promptOnly = () => {
        setStep({ kind: "idle" });
        apply({ noLimits: true });
    };

    const switchTo = (name: string) => {
        setStep({ kind: "idle" });
        selectModel(name);
        apply({ noLimits: true, limitedModel: model });
    };

    const fail = (error: unknown) => setStep({ kind: "failed", message: backendError(error) });

    const find = async () => {
        if (isRemote(model) || isUnrestricted(model)) return promptOnly();
        const id = ++run.current;
        const live = () => run.current === id;
        const cancel = () => {
            run.current++;
            setStep({ kind: "idle" });
        };
        setStep({ kind: "busy", label: t("noLimitsLooking"), cancel });
        try {
            const installed = (await window.draggy?.gguf?.listModels()) ?? [];
            if (!live()) return;
            const local = installedVariant(model, installed.map((entry) => entry.filename));
            if (local) return switchTo(local);

            const results: LibraryModel[] = [];
            for (const query of variantQueries(model)) {
                const found = await window.draggy?.searchModels(query);
                if (found?.success && found.models) results.push(...found.models);
            }
            if (!live()) return;
            const pick = pickVariant(model, results);
            if (pick) {
                const size = await window.draggy?.modelSize(pick.repo, pick.quant);
                if (!live()) return;
                setStep({ kind: "found", pick, bytes: size?.bytes ?? 0 });
                return;
            }
            const own = installed.find((entry) => entry.filename === model);
            setStep({ kind: "build", repo: own?.baseModels?.[0] ?? "" });
        } catch (error) {
            if (live()) fail(error);
        }
    };

    const download = async (pick: VariantPick) => {
        const id = ++run.current;
        const controller = new AbortController();
        const label = t("noLimitsDownloading").replace("{name}", displayModelName(pick.repo.split("/").pop() ?? pick.repo));
        const cancel = () => {
            run.current++;
            controller.abort();
            setStep({ kind: "idle" });
        };
        stopWork.current = () => controller.abort();
        setStep({ kind: "busy", label, cancel });
        try {
            const filename = await downloadModel(
                window.draggy as BootBridge,
                pick.reference,
                (progress) => {
                    if (run.current !== id || !progress) return;
                    const share = progress.total > 0 ? progress.completed / progress.total : undefined;
                    setStep({ kind: "busy", label, progress: share, cancel });
                },
                controller.signal,
            );
            if (run.current === id) switchTo(filename);
        } catch (error) {
            if (run.current === id && !controller.signal.aborted) fail(error);
        } finally {
            stopWork.current = null;
        }
    };

    const build = async (repo: string) => {
        const heretic = window.draggy?.heretic;
        if (!heretic) return;
        const id = ++run.current;
        const cancel = () => {
            run.current++;
            void heretic.cancel();
            setStep({ kind: "idle" });
        };
        stopWork.current = () => void heretic.cancel();
        setStep({ kind: "busy", label: t("noLimitsStageTools"), cancel });
        const stop = heretic.onProgress((progress) => {
            if (run.current !== id) return;
            const share = progress.total ? (progress.done ?? 0) / progress.total : undefined;
            setStep({ kind: "busy", label: stageLabel(progress, t), progress: share, cancel });
        });
        try {
            const result = await heretic.build({
                repo: repo.trim(),
                quant: quantizationOf(model) || "Q4_K_M",
                name: displayModelName(model.split(/[\\/]/).pop() ?? model),
            });
            if (run.current !== id) return;
            if (result.success && result.filename) switchTo(result.filename);
            else if (!result.cancelled) fail(result.error ?? "");
        } catch (error) {
            if (run.current === id) fail(error);
        } finally {
            stop();
            stopWork.current = null;
        }
    };

    const toggle = (on: boolean) => {
        if (!chatId) return;
        if (!on) {
            run.current++;
            setStep({ kind: "idle" });
            if (flag.limitedModel && flag.limitedModel !== model) selectModel(flag.limitedModel);
            apply({ noLimits: false });
            return;
        }
        if (warned) void find();
        else setStep({ kind: "warn" });
    };

    const close = () => setStep({ kind: "idle" });
    const closeLabel = t("closeDialog");
    const promptOnlyButton = (
        <Button variant="secondary" onClick={promptOnly}>
            {t("noLimitsPromptOnlyAction")}
        </Button>
    );

    const dialog = (
        <>
            <Dialog
                open={step.kind === "warn"}
                onClose={close}
                title={t("noLimitsWarnTitle")}
                description={t("noLimitsWarnBody")}
                closeLabel={closeLabel}
                width={460}
                actions={
                    <>
                        <Button variant="secondary" onClick={close} data-autofocus>
                            {t("cancel")}
                        </Button>
                        <Button
                            variant="danger"
                            onClick={() => {
                                if (dontWarn) onWarned();
                                void find();
                            }}
                        >
                            {t("noLimitsTurnOn")}
                        </Button>
                    </>
                }
            >
                <label className="flex items-center gap-2 text-[0.8125rem] text-text-secondary">
                    <Checkbox checked={dontWarn} onChange={setDontWarn} />
                    <span>{t("noLimitsDontWarn")}</span>
                </label>
            </Dialog>
            <Dialog
                open={step.kind === "busy"}
                onClose={() => step.kind === "busy" && step.cancel()}
                title={t("noLimits")}
                closeLabel={closeLabel}
                scrimCloses={false}
                actions={
                    <Button variant="secondary" onClick={() => step.kind === "busy" && step.cancel()} data-autofocus>
                        {t("cancel")}
                    </Button>
                }
            >
                {step.kind === "busy" ? <ProgressLine label={step.label} progress={step.progress} /> : null}
            </Dialog>
            <Dialog
                open={step.kind === "found"}
                onClose={close}
                title={t("noLimitsFoundTitle")}
                description={
                    step.kind === "found"
                        ? t("noLimitsFoundBody")
                              .replace("{repo}", step.pick.repo)
                              .replace("{size}", step.bytes > 0 ? formatBytes(step.bytes) : step.pick.quant)
                        : undefined
                }
                closeLabel={closeLabel}
                actions={
                    <>
                        {promptOnlyButton}
                        <Button variant="primary" onClick={() => step.kind === "found" && void download(step.pick)} data-autofocus>
                            {t("download")}
                        </Button>
                    </>
                }
            />
            <Dialog
                open={step.kind === "build"}
                onClose={close}
                title={t("noLimitsBuildTitle")}
                description={t("noLimitsBuildBody")}
                closeLabel={closeLabel}
                width={480}
                actions={
                    <>
                        {promptOnlyButton}
                        <Button
                            variant="primary"
                            disabled={step.kind !== "build" || !REPO.test(step.repo.trim())}
                            onClick={() => step.kind === "build" && void build(step.repo)}
                        >
                            {t("noLimitsBuild")}
                        </Button>
                    </>
                }
            >
                <label className="block space-y-2">
                    <span className="text-[0.8125rem] font-medium text-text-secondary">{t("noLimitsBuildRepo")}</span>
                    <input
                        type="text"
                        className={FIELD}
                        placeholder="owner/model"
                        spellCheck={false}
                        data-autofocus
                        value={step.kind === "build" ? step.repo : ""}
                        onChange={(event) => setStep({ kind: "build", repo: event.target.value })}
                    />
                </label>
            </Dialog>
            <Dialog
                open={step.kind === "failed"}
                onClose={close}
                title={t("noLimitsFailed")}
                description={step.kind === "failed" ? step.message : undefined}
                closeLabel={closeLabel}
                actions={
                    <>
                        {promptOnlyButton}
                        <Button variant="primary" onClick={close} data-autofocus>
                            {closeLabel}
                        </Button>
                    </>
                }
            />
        </>
    );

    return { noLimits: flag.noLimits, toggle, dialog };
}
