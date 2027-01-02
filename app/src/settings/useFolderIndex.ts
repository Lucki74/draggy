import { useCallback, useEffect, useRef, useState } from "react";
import { installedMatch, isEmbedModel, planEmbedModel } from "../embedModel";
import { backendError } from "../backendErrors";
import { isActivePull, type ModelManager } from "./useModelManager";
import type { LibraryProgress } from "../types";

interface FolderIndexInput {
  /** Whose folder it is: Chat's, or one project's. Neither sees the other's. */
  workspaceId: string;
  manager: ModelManager;
  embedModel: string;
  onIndexed: () => void;
  t: (key: string) => string;
}

/** Indexes a folder for the Library's search, and fetches the embedding model first when it was never downloaded. */
export function useFolderIndex({ workspaceId, manager, embedModel, onIndexed, t }: FolderIndexInput) {
  const [progress, setProgress] = useState<LibraryProgress | null>(null);
  const [error, setError] = useState("");
  const [failed, setFailed] = useState<{ count: string; total: string } | null>(null);
  const indexed = useRef(onIndexed);
  useEffect(() => {
    indexed.current = onIndexed;
  }, [onIndexed]);

  const api = window.draggy?.library;
  useEffect(
    () =>
      api?.onProgress((next) => {
        setProgress(next.phase === "done" ? null : next);
        if (next.phase === "done") indexed.current();
      }),
    [api],
  );

  const plan = planEmbedModel({ override: embedModel, installed: manager.installed.map((entry) => entry.name), vram: manager.vram });

  const resolveModel = async (): Promise<string | null> => {
    if (!plan.download) return plan.model;
    if (!(await manager.startPull(plan.download.reference, { immediate: true }))) return null;

    // The file keeps the name the repository gave it, so it is looked up again once it has landed.
    const files = (await window.draggy?.gguf?.listModels()) ?? [];
    return installedMatch(plan.download.model, files.map((file) => file.filename));
  };

  const index = async (path: string) => {
    if (!api) return;

    setError("");
    setFailed(null);
    const model = await resolveModel();
    if (!model) {
      setError(manager.error || t("embedModelFailed"));
      return;
    }

    setProgress({ phase: "indexing", current: 0, total: 0, file: "" });
    const result = await api.index(path, model, workspaceId);
    setProgress(null);

    if (!result?.success) setError(backendError(result?.error) || t("indexingFailed"));
    else if (result.failed) setFailed({ count: String(result.failed), total: String(result.files ?? result.failed) });
    indexed.current();
  };

  return {
    index,
    progress,
    error,
    /** How many of the folder's files the last run could not take in. */
    failed,
    clearError: useCallback(() => setError(""), []),
    /** The model that has to be downloaded before the first index run. */
    download: plan.download,
    // A chat model downloading on the Models tab shares this manager and must not take over here.
    pull: manager.pulls.find((pull) => isActivePull(pull) && isEmbedModel(pull.name, embedModel)),
  };
}
