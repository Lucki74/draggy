import { useEffect, useRef, useState } from "react";
import { Block, Button, Group } from "./Controls";
import { requestRoutineDraft, type RoutineDraft } from "../routines/draft";
import { swallowed } from "../logger";

interface DescribeRoutineProps {
  model: string;
  onDraft: (draft: RoutineDraft) => void;
  t: (key: string) => string;
}

/** Plain words in, a filled routine form out. Nothing is saved until the user saves the form. */
export default function DescribeRoutine({ model, onDraft, t }: DescribeRoutineProps) {
  const [sentence, setSentence] = useState("");
  const [drafting, setDrafting] = useState(false);
  const [failed, setFailed] = useState(false);
  const abort = useRef<AbortController | null>(null);
  useEffect(() => () => abort.current?.abort(), []);

  const write = async () => {
    const controller = new AbortController();
    abort.current = controller;
    setDrafting(true);
    setFailed(false);
    let result: RoutineDraft | null = null;
    try {
      result = await requestRoutineDraft(model, sentence.trim(), controller.signal);
    } catch (error) {
      if (!controller.signal.aborted) swallowed("settings", "the routine draft shows as failed", String(error))(error);
    }
    if (controller.signal.aborted) return;
    setDrafting(false);
    if (result) onDraft(result);
    else setFailed(true);
  };

  const cancel = () => {
    abort.current?.abort();
    setDrafting(false);
  };

  return (
    <Group title={t("routineDescribe")} description={t("routineDescribeHint")}>
      <Block>
        <div data-setting={t("routineDescribe")}>
          <textarea
            aria-label={t("routineDescribe")}
            value={sentence}
            rows={2}
            onChange={(event) => setSentence(event.target.value)}
            className="w-full resize-none rounded-sm bg-surface-base px-3 py-2 text-[0.8125rem] leading-5 text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none focus-visible:ring-2 focus-visible:ring-focus"
          />
        </div>
        <div className="mt-2 flex items-center gap-2">
          <Button onClick={() => void write()} disabled={drafting || !model || !sentence.trim()}>
            {drafting ? t("routineDrafting") : t("routineDraft")}
          </Button>
          {drafting && <Button onClick={cancel}>{t("routineCancel")}</Button>}
          {failed && (
            <span role="status" className="text-[0.8125rem] leading-5 text-danger">
              {t("routineDraftFailed")}
            </span>
          )}
        </div>
      </Block>
    </Group>
  );
}
