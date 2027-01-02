import { useEffect, useMemo, useState } from "react";
import { parseDiff, type ParsedFileDiff } from "../../diff/diffParser";
import { uiFill } from "../../i18n";
import { CHANGE_COLOR, CHANGE_LETTER } from "../../project/gitView";
import type { GitChange } from "../../types";
import { Button, Dialog, Icon, Menu } from "../../ui";
import type { RemoteGitStatus } from "../protocol";
import { CodeLines } from "./CodeLines";
import { useRemoteTools } from "./remoteContext";

const OPEN_UP_TO = 5;

interface ChangedFileProps {
  workspaceId: string;
  change: GitChange;
  startsOpen: boolean;
  /** Moves on each time the folder was looked at again, so an open diff follows. */
  revision: number;
}

function ChangedFile({ workspaceId, change, startsOpen, revision }: ChangedFileProps) {
  const { connection, t, fail } = useRemoteTools();
  const [open, setOpen] = useState(startsOpen);
  const [diff, setDiff] = useState<ParsedFileDiff | "none" | "failed" | null>(null);

  useEffect(() => {
    if (!open) return;
    let current = true;
    connection
      .call("git.diff", { workspaceId, path: change.path })
      .then((text) => current && setDiff(parseDiff(text)[0] ?? "none"))
      .catch((error: unknown) => {
        if (!current) return;
        fail(error);
        setDiff((last) => last ?? "failed");
      });
    return () => {
      current = false;
    };
  }, [connection, workspaceId, change.path, open, revision, fail]);

  const file = typeof diff === "string" ? null : diff;
  const empty = diff === null ? "loading" : diff === "failed" ? "remoteErrorFailed" : "gitNoDiff";
  return (
    <section>
      <button type="button" className="r-file" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon name="file-code" size={20} />
        <span title={change.path}>{change.path}</span>
        {file && !file.binary ? (
          <>
            <em data-sign="add">+{file.added}</em>
            <em data-sign="remove">−{file.removed}</em>
          </>
        ) : (
          <em className={CHANGE_COLOR[change.kind]}>{CHANGE_LETTER[change.kind]}</em>
        )}
        <Icon name="caret-down" size={16} className="r-turn" />
      </button>
      {open &&
        (file && file.hunks.length ? (
          <CodeLines file={file} />
        ) : (
          <p className="r-none r-none-row">{t(empty)}</p>
        ))}
    </section>
  );
}

/** Names the files that go into a commit and asks for its message. */
export function CommitDialog({ workspaceId, files, onClose, onDone }: { workspaceId: string; files: GitChange[]; onClose: () => void; onDone: () => void }) {
  const { connection, t, fail } = useRemoteTools();
  const [message, setMessage] = useState("");
  // What was there when the dialog opened. A file that changes later is listed without a tick.
  const [picked, setPicked] = useState<ReadonlySet<string>>(() => new Set(files.map((file) => file.path)));
  const [busy, setBusy] = useState(false);
  const paths = files.map((file) => file.path).filter((path) => picked.has(path));

  const commit = async () => {
    setBusy(true);
    try {
      await connection.call("git.commit", { workspaceId, paths, message: message.trim() });
      onDone();
      onClose();
    } catch (error) {
      fail(error);
      setBusy(false);
    }
  };
  const toggle = (path: string) => {
    const next = new Set(picked);
    if (!next.delete(path)) next.add(path);
    setPicked(next);
  };

  return (
    <Dialog
      open
      onClose={onClose}
      title={t("remoteCommit")}
      closeLabel={t("closeDialog")}
      actions={
        <Button loading={busy} disabled={!message.trim() || !paths.length} onClick={() => void commit()}>
          {uiFill("remoteCommitFiles", { count: String(paths.length) })}
        </Button>
      }
    >
      <label className="r-label">
        {t("remoteCommitMessage")}
        <textarea data-autofocus rows={3} value={message} onChange={(event) => setMessage(event.target.value)} />
      </label>
      <div className="r-picks">
        {files.map((file) => (
          <label key={file.path}>
            <input type="checkbox" checked={picked.has(file.path)} onChange={() => toggle(file.path)} />
            <span>{file.path}</span>
          </label>
        ))}
      </div>
    </Dialog>
  );
}

function BranchMenu({ workspaceId, status, onSwitched }: { workspaceId: string; status: RemoteGitStatus; onSwitched: () => void }) {
  const { connection, t, fail } = useRemoteTools();
  const [branches, setBranches] = useState<{ name: string; current: boolean }[]>([]);
  const [failed, setFailed] = useState(false);
  const load = () => {
    setFailed(false);
    connection
      .call("git.branches", { workspaceId })
      .then(setBranches)
      .catch((error: unknown) => {
        setFailed(true);
        fail(error);
      });
  };
  const checkout = (branch: string) => {
    connection.call("git.checkout", { workspaceId, branch }).then(onSwitched).catch(fail);
  };
  return (
    <Menu
      label={t("gitSwitchBranch")}
      fitWindow
      onOpenChange={(open) => open && load()}
      items={
        branches.length
          ? branches.map((branch) => ({
              id: branch.name,
              label: branch.name,
              checked: branch.current,
              onSelect: () => !branch.current && checkout(branch.name),
            }))
          : [{ id: "loading", label: t(failed ? "remoteErrorFailed" : "loading"), disabled: true, onSelect: () => undefined }]
      }
      trigger={(trigger) => (
        <button type="button" {...trigger} className="r-branch">
          <Icon name="git-branch" size={16} />
          <span>{status.branch || t("gitDetached")}</span>
          {status.ahead > 0 && <small>↑{status.ahead}</small>}
          {status.behind > 0 && <small>↓{status.behind}</small>}
          <Icon name="caret-down" size={14} />
        </button>
      )}
    />
  );
}

interface ChangesProps {
  workspaceId: string;
  status: RemoteGitStatus | null;
  failed: boolean;
  revision: number;
  onRefresh: () => void;
}

/** What changed in the project since the last commit, with the diffs and a commit. */
export function Changes({ workspaceId, status, failed, revision, onRefresh }: ChangesProps) {
  const { t } = useRemoteTools();
  const [committing, setCommitting] = useState(false);
  const files = useMemo(() => status?.files ?? [], [status]);
  if (!status && failed)
    return (
      <div className="r-none">
        <p>{t("remoteErrorFailed")}</p>
        <Button onClick={onRefresh}>{t("retry")}</Button>
      </div>
    );
  if (!status) return <p className="r-none">{t("loading")}</p>;
  if (!status.repo) return <p className="r-none">{t("remoteNoGit")}</p>;
  return (
    <>
      <div className="r-strip">
        <BranchMenu workspaceId={workspaceId} status={status} onSwitched={onRefresh} />
        <button type="button" className="r-ib" aria-label={t("refresh")} onClick={onRefresh}>
          <Icon name="arrow-clockwise" size={20} />
        </button>
      </div>
      <div className="r-scroll">
        {!files.length && <p className="r-none">{t("gitClean")}</p>}
        {files.map((change) => (
          <ChangedFile key={change.path} workspaceId={workspaceId} change={change} startsOpen={files.length <= OPEN_UP_TO} revision={revision} />
        ))}
      </div>
      {files.length > 0 && (
        <div className="r-foot">
          <button type="button" className="r-btn r-go" onClick={() => setCommitting(true)}>
            {uiFill("remoteCommitFiles", { count: String(files.length) })}
          </button>
        </div>
      )}
      {committing && <CommitDialog workspaceId={workspaceId} files={files} onClose={() => setCommitting(false)} onDone={onRefresh} />}
    </>
  );
}
