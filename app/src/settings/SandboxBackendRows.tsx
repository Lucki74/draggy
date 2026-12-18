import { useEffect, useState } from "react";
import { Button, ConfirmDialog, FIELD, Group, Row, Select } from "./Controls";
import { refreshSandbox } from "../app/sandbox";
import { swallowed } from "../logger";
import type { SandboxBackend, SandboxBackendChoice, SandboxBackendInfo } from "../types";

type Translate = (key: string) => string;

/** Where commands run: Draggy's own sandbox, a Docker container or a host from `~/.ssh/config`. The Docker image
 * downloads only after a yes, and a backend that cannot run a command falls back to Draggy's own sandbox. `group`
 * wraps the rows in a group of their own, for a machine with no sandbox where nothing else is shown. */
export default function SandboxBackendRows({ t, group }: { t: Translate; group?: string }) {
  const [api] = useState(() => (typeof window === "undefined" ? undefined : window.draggy?.sandbox));
  const [info, setInfo] = useState<SandboxBackendInfo | null>(null);
  const [image, setImage] = useState("");
  const [confirming, setConfirming] = useState(false);
  const [pulling, setPulling] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  const load = async () => {
    if (!api?.backend) return;
    const next = await api.backend();
    setInfo(next);
    setImage(next.choice.dockerImage ?? "");
  };

  useEffect(() => {
    let live = true;
    void api
      ?.backend?.()
      .then((next) => {
        if (!live) return;
        setInfo(next);
        setImage(next.choice.dockerImage ?? "");
      })
      .catch(swallowed("settings", "without the backend state the rows stay hidden"));
    return () => {
      live = false;
    };
  }, [api]);

  if (!api?.backend || !info) return null;

  const save = async (patch: Partial<SandboxBackendChoice>) => {
    setFailure(null);
    const answer = await api.setBackend({ ...info.choice, ...patch });
    if (!answer.success) setFailure(answer.error ?? "");
    await load();
    await refreshSandbox();
  };

  const pull = async () => {
    setFailure(null);
    setPulling(true);
    try {
      const answer = await api.pullDocker();
      if (!answer.success) setFailure(answer.error ?? "");
    } finally {
      setPulling(false);
    }
    await load();
    await refreshSandbox();
  };

  const backend = info.choice.backend;
  const backends: { id: SandboxBackend; label: string }[] = [
    { id: "vm", label: t("sandboxBackendVm") },
    { id: "docker", label: t("sandboxBackendDocker") },
    { id: "ssh", label: t("sandboxBackendSsh") },
  ];
  const dockerState = !info.docker.installed
    ? t("sandboxDockerMissing")
    : info.docker.ready
      ? t("sandboxDockerReady")
      : (info.docker.problem ?? "");
  const canPull = info.docker.installed && !info.docker.ready && !pulling;

  const rows = (
    <>
      <Row label={t("sandboxBackend")} description={failure || t("sandboxBackendHint")}>
        <Select
          value={backend}
          options={backends}
          onChange={(id) => void save({ backend: id as SandboxBackend })}
          label={t("sandboxBackend")}
        />
      </Row>
      {backend === "docker" && (
        <>
          <Row label={t("sandboxDockerImage")} description={pulling ? t("sandboxDockerPulling") : dockerState}>
            <div className="flex items-center gap-2">
              <input
                className={FIELD}
                value={image}
                placeholder={info.docker.pinned}
                aria-label={t("sandboxDockerImage")}
                spellCheck={false}
                onChange={(event) => setImage(event.target.value)}
                onBlur={() => {
                  const next = image.trim() || null;
                  if (next !== (info.choice.dockerImage ?? null)) void save({ dockerImage: next });
                }}
              />
              {canPull && <Button onClick={() => setConfirming(true)}>{t("sandboxDockerPull")}</Button>}
            </div>
          </Row>
          {confirming && (
            <ConfirmDialog
              title={t("sandboxDockerPullTitle")}
              body={t("sandboxDockerPullBody")}
              confirmLabel={t("sandboxConfirmDownload")}
              cancelLabel={t("cancel")}
              tone="primary"
              onCancel={() => setConfirming(false)}
              onConfirm={() => {
                setConfirming(false);
                void pull();
              }}
            />
          )}
        </>
      )}
      {backend === "ssh" && (
        <Row
          label={t("sandboxSshHost")}
          description={info.sshHosts.length === 0 ? t("sandboxSshNoHosts") : t("sandboxSshHint")}
        >
          <Select
            value={info.choice.sshHost ?? ""}
            options={info.sshHosts.map((host) => ({ id: host, label: host }))}
            onChange={(host) => void save({ sshHost: host })}
            label={t("sandboxSshHost")}
          />
        </Row>
      )}
    </>
  );
  return group ? <Group title={group}>{rows}</Group> : rows;
}
