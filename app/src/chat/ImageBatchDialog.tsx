import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { draggyUrl } from "../appUrl";
import { generateId } from "../utils";
import { runImageJob } from "../images/imageJob";
import { imageFailure } from "../ai/engineErrors";
import { swallowed } from "../logger";
import { BATCH_LIMIT, cellPrompt, planBatch, type BatchPlan } from "../images/imageBatch";

/** What a picture was drawn from, so it can be drawn again with changes. */
export interface ImageRecipe {
  prompt: string;
  seed?: number;
  width?: number;
  height?: number;
}

const FIELD = "w-full rounded-sm border border-rule-control bg-surface-base px-2.5 py-1.5 text-[0.8125rem] text-text-primary disabled:opacity-60";

export function ImageBatchDialog({ recipe, onClose, t }: { recipe: ImageRecipe; onClose: () => void; t: (key: string) => string }) {
  const [prompts, setPrompts] = useState(recipe.prompt);
  const [styles, setStyles] = useState("");
  const [seeds, setSeeds] = useState(recipe.seed === undefined ? "" : String(recipe.seed));
  const [plan, setPlan] = useState<BatchPlan | null>(null);
  /** File names by cell, row by row, in the order they are drawn. */
  const [files, setFiles] = useState<string[]>([]);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState("");
  const [zoomed, setZoomed] = useState("");
  const stop = useRef<AbortController | null>(null);

  useEffect(() => () => stop.current?.abort(), []);

  /** A cloud model takes no seed, so seed columns would only repeat a billed draw under different numbers. */
  const [cloud, setCloud] = useState(false);
  useEffect(() => {
    window.draggy?.sd
      ?.status?.()
      .then((status) => setCloud(Boolean(status.cloud)))
      .catch(swallowed("images", "the main process already logged this call"));
  }, []);
  const seedText = cloud ? "" : seeds;

  const next = planBatch(prompts, styles, seedText, () => 0);
  const count = next ? next.rows.length * next.seeds.length : 0;

  const run = async () => {
    const batch = planBatch(prompts, styles, seedText);
    if (!batch) return;
    const controller = new AbortController();
    stop.current = controller;
    setPlan(batch);
    setFiles([]);
    setError("");
    setZoomed("");
    setRunning(true);
    for (const row of batch.rows) {
      for (const seed of batch.seeds) {
        const result = await runImageJob(
          {
            requestId: generateId(),
            prompt: cellPrompt(row),
            seed: cloud ? undefined : seed,
            width: recipe.width,
            height: recipe.height,
            fitModel: true,
            destination: { kind: "chat" },
          },
          { signal: controller.signal },
        );
        // A failure would most likely repeat for every cell left, so the batch ends here.
        if (!result.success || !result.filename || controller.signal.aborted) {
          if (!result.success && result.code !== "E_CANCELLED") setError(imageFailure(result));
          setRunning(false);
          return;
        }
        const file = result.filename;
        setFiles((drawn) => [...drawn, file]);
      }
    }
    setRunning(false);
  };

  const label = (row: BatchPlan["rows"][number]) => [plan && new Set(plan.rows.map((one) => one.prompt)).size > 1 ? row.prompt : "", row.style].filter(Boolean).join(", ");

  return createPortal(
    <Dialog
      open
      onClose={onClose}
      title={t("imageBatchTitle")}
      description={t(cloud ? "imageBatchCloudHint" : "imageBatchHint")}
      closeLabel={t("closeDialog")}
      width={880}
      scrimCloses={!running}
      actions={
        running ? (
          <Button variant="secondary" onClick={() => stop.current?.abort()}>
            {t("imageStop")}
          </Button>
        ) : (
          <Button onClick={() => void run()} disabled={!next || count > BATCH_LIMIT}>
            {t("imageBatchRun")} {count > 0 ? `(${count})` : ""}
          </Button>
        )
      }
    >
      <div className="flex flex-col gap-3 text-[0.75rem] text-text-secondary">
        <label>
          {t("imageBatchPrompts")}
          <textarea className={FIELD} rows={3} value={prompts} disabled={running} onChange={(event) => setPrompts(event.target.value)} />
        </label>
        <label>
          {t("imageBatchStyles")}
          <textarea className={FIELD} rows={2} value={styles} disabled={running} onChange={(event) => setStyles(event.target.value)} />
        </label>
        {!cloud && (
          <label>
            {t("imageBatchSeeds")}
            <input className={FIELD} value={seeds} disabled={running} onChange={(event) => setSeeds(event.target.value)} />
          </label>
        )}
        {count > BATCH_LIMIT && <p role="alert">{t("imageBatchTooMany").replace("{max}", String(BATCH_LIMIT))}</p>}
        {error && (
          <p role="alert" className="text-danger">
            {error}
          </p>
        )}
        {zoomed && (
          <button type="button" aria-label={t("imageMinimize")} onClick={() => setZoomed("")}>
            <img src={zoomed} alt="" className="max-h-[60vh] mx-auto rounded-sm" />
          </button>
        )}
        {plan && (
          <div className="overflow-x-auto">
            <table className="border-separate border-spacing-1.5">
              {!cloud && (
                <thead>
                  <tr>
                    <td />
                    {plan.seeds.map((seed) => (
                      <th key={seed} scope="col" className="font-normal">
                        {t("imageBatchSeed")} {seed}
                      </th>
                    ))}
                  </tr>
                </thead>
              )}
              <tbody>
                {plan.rows.map((row, rowIndex) => (
                  <tr key={rowIndex}>
                    <th scope="row" className="max-w-40 text-start font-normal" title={cellPrompt(row)}>
                      <span className="line-clamp-4">{label(row)}</span>
                    </th>
                    {plan.seeds.map((seed, column) => {
                      const index = rowIndex * plan.seeds.length + column;
                      const file = files[index];
                      const src = file ? draggyUrl(`images/${encodeURIComponent(file)}`) : "";
                      return (
                        <td key={seed}>
                          {src ? (
                            <button type="button" className="block" aria-label={`${t("imageEnlarge")}: ${cellPrompt(row)}${cloud ? "" : `, ${seed}`}`} onClick={() => setZoomed(src)}>
                              <img src={src} alt={cellPrompt(row)} className="size-36 rounded-sm object-cover" />
                            </button>
                          ) : (
                            <span className="flex size-36 items-center justify-center rounded-sm bg-surface-raised" role={running && index === files.length ? "status" : undefined}>
                              {running && index === files.length ? t("imageStepGenerating") : ""}
                            </span>
                          )}
                        </td>
                      );
                    })}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </Dialog>,
    document.body,
  );
}
