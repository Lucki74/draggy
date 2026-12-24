import type { RemoteApi, RemoteCallName, RemoteEvents } from "../protocol";

export type ConnectionStatus = "connecting" | "connected" | "offline" | "refused" | "elsewhere";

export interface RemoteRoute {
  tab: "chat" | "code" | "models" | "extensions";
  open: { chatId: string | null; workspaceId: string } | null;
}

/** The encrypted link, held by the page the relay serves (`shared/remote-client/client.js`). */
export interface RemoteConnection {
  readonly status: ConnectionStatus;
  onStatus: (listener: (status: ConnectionStatus) => void) => () => void;
  on: <Name extends keyof RemoteEvents>(name: Name, listener: (value: RemoteEvents[Name]) => void) => () => void;
  call: <Name extends RemoteCallName>(name: Name, args: RemoteApi[Name]["args"]) => Promise<RemoteApi[Name]["result"]>;
  retry: () => void;
  openLink?: (url: string) => void;
  copyText?: (text: string) => Promise<void>;
  route?: {
    current: () => RemoteRoute;
    inside: () => boolean;
    subscribe: (listener: () => void) => () => void;
    go: (next: RemoteRoute, how: "push" | "replace") => void;
    back: () => void;
  };
}
