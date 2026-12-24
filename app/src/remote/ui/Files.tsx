import { useEffect, useMemo, useState } from "react";
import { baseName, sortEntries } from "../../files/tree";
import type { DirectoryEntry } from "../../types";
import { Icon } from "../../ui";
import type { RemoteFile } from "../protocol";
import { CodeLines } from "./CodeLines";
import { plainFile } from "./plainFile";
import { useRemoteTools } from "./remoteContext";

interface FolderProps {
  workspaceId: string;
  path: string;
  depth: number;
  edited: ReadonlySet<string>;
  revision: number;
  onOpen: (path: string) => void;
}

const pathBelow = (folder: string, name: string) => (folder ? `${folder}/${name}` : name);

/** One folder's rows. A folder inside it is read when it is opened. */
function Folder({ workspaceId, path, depth, edited, revision, onOpen }: FolderProps) {
  const { connection, t, fail } = useRemoteTools();
  const [entries, setEntries] = useState<DirectoryEntry[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());

  useEffect(() => {
    let current = true;
    connection
      .call("files.list", { workspaceId, path })
      .then((listed) => {
        if (!current) return;
        setEntries(sortEntries(listed));
        setFailed(false);
      })
      .catch((error: unknown) => {
        if (!current) return;
        fail(error);
        setFailed(true);
      });
    return () => {
      current = false;
    };
  }, [connection, workspaceId, path, revision, fail]);

  const indent = { paddingInlineStart: 18 + depth * 18 };
  if (!entries?.length) {
    return (
      <p className="r-none r-none-row" style={indent}>
        {t(entries ? "emptyFolder" : failed ? "remoteErrorFailed" : "loading")}
      </p>
    );
  }
  const toggle = (name: string) => {
    const next = new Set(open);
    if (!next.delete(name)) next.add(name);
    setOpen(next);
  };
  return entries.map((entry) => {
    const own = pathBelow(path, entry.name);
    const unfolded = open.has(entry.name);
    return (
      <div key={entry.name}>
        <button
          type="button"
          className="r-row r-entry"
          style={indent}
          aria-expanded={entry.isDirectory ? unfolded : undefined}
          onClick={() => (entry.isDirectory ? toggle(entry.name) : onOpen(own))}
        >
          <Icon name={entry.isDirectory ? "folder-open" : "file"} size={20} />
          <span className="r-t">{entry.name}</span>
          {edited.has(own) && <span className="r-end r-lit">{t("remoteEdited")}</span>}
          {entry.isDirectory && <Icon name="caret-down" size={16} className="r-turn" />}
        </button>
        {unfolded && <Folder workspaceId={workspaceId} path={own} depth={depth + 1} edited={edited} revision={revision} onOpen={onOpen} />}
      </div>
    );
  });
}

function OpenFile({ workspaceId, path, revision, onBack }: { workspaceId: string; path: string; revision: number; onBack: () => void }) {
  const { connection, t, fail } = useRemoteTools();
  const [file, setFile] = useState<RemoteFile | null>(null);
  useEffect(() => {
    let current = true;
    connection
      .call("files.read", { workspaceId, path })
      .then((read) => current && setFile(read))
      .catch((error: unknown) => {
        if (!current) return;
        fail(error);
        onBack();
      });
    return () => {
      current = false;
    };
  }, [connection, workspaceId, path, revision, fail, onBack]);
  const lines = useMemo(() => (file && !file.dataUrl ? plainFile(path, file.text) : null), [file, path]);
  return (
    <>
      <button type="button" className="r-file" aria-label={`${t("browserBack")}: ${path}`} onClick={onBack}>
        <Icon name="arrow-left" size={20} />
        <span>{path}</span>
      </button>
      <div className="r-scroll">
        {!file && <p className="r-none">{t("loading")}</p>}
        {file?.dataUrl && <img className="r-image" src={file.dataUrl} alt={baseName(path)} />}
        {lines && <CodeLines file={lines} />}
      </div>
    </>
  );
}

interface FilesProps {
  workspaceId: string;
  edited: ReadonlySet<string>;
  revision: number;
}

/** The project's files. The tree keeps its open folders while a file is read over it. */
export function Files({ workspaceId, edited, revision }: FilesProps) {
  const [reading, setReading] = useState<string | null>(null);
  const [close] = useState(() => () => setReading(null));
  return (
    <>
      {reading !== null && <OpenFile key={reading} workspaceId={workspaceId} path={reading} revision={revision} onBack={close} />}
      <div className="r-scroll" hidden={reading !== null}>
        <Folder workspaceId={workspaceId} path="" depth={0} edited={edited} revision={revision} onOpen={setReading} />
      </div>
    </>
  );
}
