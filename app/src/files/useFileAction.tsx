import { useCallback, useState } from "react";
import { backendError } from "../backendErrors";
import { fill } from "../onboarding/text";
import { Toast } from "../ui/Toast";
import { baseName } from "./tree";

interface FileAnswer {
  success: boolean;
  error?: string;
}

type Failure = "fileNotMoved" | "fileNotRenamed" | "fileNotDeleted";

/** Runs a change to a file on disk and answers whether it happened. */
export type FileAction = (failure: Failure, path: string, change: () => Promise<FileAnswer>) => Promise<boolean>;

/** `act`, and the notice that says why the last change to a file of this project did not happen. A screen has one,
 * so a newer error replaces an older one. */
export function useFileAction(workspaceId: string, t: (key: string) => string) {
  const [problem, setProblem] = useState<{ workspaceId: string; failure: Failure; text: string } | null>(null);

  const act = useCallback<FileAction>(
    async (failure, path, change) => {
      const answer = await change().catch((error: unknown): FileAnswer => ({ success: false, error: error instanceof Error ? error.message : String(error) }));
      setProblem(answer.success ? null : { workspaceId, failure, text: fill(t(failure), { name: baseName(path), reason: backendError(answer.error) }) });
      return answer.success;
    },
    [workspaceId, t],
  );

  const shown = problem?.workspaceId === workspaceId ? problem : null;
  const notice = <Toast open={shown !== null} onClose={() => setProblem(null)} tone="danger" title={shown?.text} logAs={shown?.failure} />;
  return { act, notice };
}
