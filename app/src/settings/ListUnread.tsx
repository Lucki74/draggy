import { Button } from "../ui/Button";

/** In place of a list that could not be read, so that nothing is set up anew over what is saved. */
export function ListUnread({ problem, onRetry, t }: { problem: string; onRetry: () => void; t: (key: string) => string }) {
  return (
    <div className="flex flex-wrap items-center gap-3 px-1">
      <p role="alert" className="text-[0.8125rem] text-danger">
        {problem}
      </p>
      <Button variant="secondary" size="dense" onClick={onRetry}>
        {t("retry")}
      </Button>
    </div>
  );
}
