// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { renderHook } from "@testing-library/react";
import { useToollessPlan } from "../chat/useToollessPlan";
import type { PermissionMode } from "../types";

/** A project as saved: its mode, and the mode to go back to, which the store sets together. */
interface Project {
  permissionMode: PermissionMode;
  planReturn?: PermissionMode;
}

interface Props {
  active: boolean;
  canUseTools: boolean | undefined;
  project: Project;
}

function setup(initial: Props) {
  let current = initial;
  let saved = false;
  const onPermissionMode = vi.fn((mode: PermissionMode, planReturn?: PermissionMode) => {
    current = { ...current, project: { permissionMode: mode, planReturn } };
    saved = true;
  });
  const view = renderHook(
    (props: Props) =>
      useToollessPlan({
        active: props.active,
        canUseTools: props.canUseTools,
        permissionMode: props.project.permissionMode,
        planReturn: props.project.planReturn,
        onPermissionMode,
      }),
    { initialProps: initial },
  );
  // The app saves the change, then renders the project again, until nothing more changes.
  const settle = () => {
    while (saved) {
      saved = false;
      view.rerender(current);
    }
  };
  settle();
  const show = (next: Partial<Props>) => {
    current = { ...current, ...next };
    view.rerender(current);
    settle();
  };
  return { onPermissionMode, show, project: () => current.project, unmount: view.unmount };
}

describe("a model that cannot use tools", () => {
  it("moves the project to Plan only and saves the mode to go back to", () => {
    const { onPermissionMode, project } = setup({ active: true, canUseTools: false, project: { permissionMode: "acceptEdits" } });

    expect(onPermissionMode).toHaveBeenCalledTimes(1);
    expect(project()).toEqual({ permissionMode: "plan", planReturn: "acceptEdits" });
  });

  it("does nothing when the project is already on Plan only", () => {
    const { onPermissionMode } = setup({ active: true, canUseTools: false, project: { permissionMode: "plan" } });

    expect(onPermissionMode).not.toHaveBeenCalled();
  });

  it("gives back the mode it took when a model with tools is chosen again", () => {
    const { show, project } = setup({ active: true, canUseTools: false, project: { permissionMode: "auto" } });
    show({ canUseTools: true });

    expect(project()).toEqual({ permissionMode: "auto", planReturn: undefined });
  });

  it("keeps a mode chosen since and only forgets the saved one", () => {
    const { project } = setup({ active: true, canUseTools: true, project: { permissionMode: "ask", planReturn: "auto" } });

    expect(project()).toEqual({ permissionMode: "ask", planReturn: undefined });
  });

  it("gives back the mode it took after a restart", () => {
    const before = setup({ active: true, canUseTools: false, project: { permissionMode: "auto" } });
    const saved = before.project();
    before.unmount();

    const after = setup({ active: true, canUseTools: undefined, project: saved });
    after.show({ canUseTools: true });

    expect(after.project()).toEqual({ permissionMode: "auto", planReturn: undefined });
  });

  it("leaves another project that is on Plan only alone", () => {
    const { onPermissionMode, show } = setup({ active: true, canUseTools: false, project: { permissionMode: "auto" } });
    show({ canUseTools: true, project: { permissionMode: "plan" } });

    expect(onPermissionMode).toHaveBeenCalledTimes(1);
  });

  it("does not put a mode back over one the user chose in the meantime", () => {
    const { onPermissionMode, show } = setup({ active: true, canUseTools: false, project: { permissionMode: "ask" } });
    // The picker saves the user's choice without a way back.
    show({ project: { permissionMode: "plan" } });
    show({ canUseTools: true });

    expect(onPermissionMode).toHaveBeenCalledTimes(1);
  });

  it("does not change a mode it never took", () => {
    const { onPermissionMode } = setup({ active: true, canUseTools: true, project: { permissionMode: "plan" } });

    expect(onPermissionMode).not.toHaveBeenCalled();
  });

  it("leaves Chat, which has no permission modes, alone", () => {
    const { onPermissionMode } = setup({ active: false, canUseTools: false, project: { permissionMode: "auto" } });

    expect(onPermissionMode).not.toHaveBeenCalled();
  });

  it("waits until it is known: a model still being probed changes nothing", () => {
    const { onPermissionMode } = setup({ active: true, canUseTools: undefined, project: { permissionMode: "auto" } });

    expect(onPermissionMode).not.toHaveBeenCalled();
  });
});
