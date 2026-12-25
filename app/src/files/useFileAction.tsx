import { useCallback, useState } from "react";
import { fill } from "../onboarding/text";
import { Toast } from "../ui/Toast";
import { baseName } from "./tree";

interface FileAnswer {
  success: boolean;
  error?: string;
}

type Failure = "fileNotMoved" | "fileNotRenamed" | "fileNotDeleted";

/** Runs a change to a file on disk and says why when it did not happen. `act` answers whether it did. */
export function useFileAction(t: (key: string) => string) {
  const [problem, setProblem] = useState<string | null>(null);

  const act = useCallback(
    async (failure: Failure, path: string, change: () => Promise<FileAnswer>): Promise<boolean> => {
      const answer = await change().catch((error: unknown): FileAnswer => ({ success: false, error: error instanceof Error ? error.message : String(error) }));
      setProblem(answer.success ? null : fill(t(failure), { name: baseName(path), reason: answer.error ?? "" }));
      return answer.success;
    },
    [t],
  );

  const notice = <Toast open={problem !== null} onClose={() => setProblem(null)} tone="danger" title={problem ?? undefined} />;
  return { act, notice };
}
