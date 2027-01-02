import { createContext, useContext } from "react";
import type { RemoteModel, RemoteModelGroup, RemoteState } from "../protocol";
import type { RemoteConnection } from "./connection";

/** What every screen here needs: the link, what the app last said, and a way to report a refusal. */
export interface RemoteTools {
  connection: RemoteConnection;
  state: RemoteState;
  /** Null until the app has listed them. */
  models: RemoteModelGroup[] | null;
  setModels: (models: RemoteModelGroup[]) => void;
  modelsFailed: boolean;
  /** Goes to the page with all models or all extensions. */
  openPage: (page: "models" | "extensions") => void;
  t: (key: string) => string;
  fail: (error: unknown) => void;
}

export const RemoteContext = createContext<RemoteTools | null>(null);

export function useRemoteTools(): RemoteTools {
  const tools = useContext(RemoteContext);
  if (!tools) throw new Error("useRemoteTools needs RemoteContext");
  return tools;
}

/** The name of the project whose session is on screen, for the approval card. Empty in a chat. */
export const ProjectNameContext = createContext("");

export function modelNamed(groups: RemoteModelGroup[] | null, ref: string): RemoteModel | undefined {
  return groups?.flatMap((group) => group.models).find((model) => model.ref === ref);
}
