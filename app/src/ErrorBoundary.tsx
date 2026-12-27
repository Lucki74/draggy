import { Component } from "react";
import type { CSSProperties, ErrorInfo, ReactNode } from "react";
import { Button, Icon } from "./ui";
import { WindowFrame } from "./app/WindowControls";
import { collectErrorDetails } from "./errorDetails";
import { uiText } from "./i18n";
import { currentScreen, flushLogs, logRendererError, logSwallow } from "./logger";

interface Props {
  children?: ReactNode;
  fallback?: ReactNode;
  /** What broke: a part of the window, whose rest still works, or all of it. Without it, a single message. */
  scope?: "area" | "window";
  /** Tried again when this changes, such as another chat or another settings page. */
  resetKey?: string | null;
  /** Leaves the broken part, where it can be left. */
  onClose?: () => void;
  /** The room the broken part had, so the parts beside it stay where they are. */
  className?: string;
  style?: CSSProperties;
}

interface State {
  hasError: boolean;
  error?: Error;
  copied?: boolean;
}

export class ErrorBoundary extends Component<Props, State> {
  public state: State = {
    hasError: false,
  };

  public static getDerivedStateFromError(error: Error): State {
    return { hasError: true, error };
  }

  public componentDidCatch(error: Error, errorInfo: ErrorInfo) {
    logRendererError("react", "component threw", error, {
      componentStack: errorInfo.componentStack,
      screen: currentScreen(),
    });
    flushLogs();
  }

  public componentDidUpdate(before: Props) {
    if (this.state.hasError && before.resetKey !== this.props.resetKey) this.tryAgain();
  }

  private tryAgain = () => this.setState({ hasError: false, error: undefined, copied: false });

  private copyLog = async () => {
    try {
      const text = await collectErrorDetails({ text: this.state.error?.stack || this.state.error?.message || "", scope: "react" });
      await navigator.clipboard.writeText(text);
      this.setState({ copied: true });
      setTimeout(() => this.setState({ copied: false }), 2000);
    } catch (error) {
      logSwallow("app", error, "clipboard access can fail in restricted environments");
    }
  };

  public render() {
    if (this.state.hasError) {
      if (this.props.fallback) return this.props.fallback;

      const { scope, onClose, className = "", style } = this.props;
      const card = (
        <div role="alert" className="p-4 my-4 rounded-md border border-rule-strong bg-surface-base text-text-primary space-y-3">
          <div className="flex items-center gap-2 text-danger">
            <Icon name="warning-circle" size={18} />
            <span className="font-semibold text-sm">{uiText(scope === "window" ? "errorWindowTitle" : scope ? "errorAreaTitle" : "errorTitle")}</span>
          </div>
          {scope ? (
            <p className="text-[0.8125rem] leading-5 text-text-secondary">{uiText(scope === "window" ? "errorWindowBody" : "errorAreaBody")}</p>
          ) : (
            <p className="text-xs font-mono text-text-secondary overflow-x-auto max-h-32 p-2 rounded-sm bg-surface-canvas border border-rule break-all whitespace-pre-wrap">
              {this.state.error?.message || uiText("errorFallback")}
            </p>
          )}
          <div className="flex flex-wrap items-center gap-2 pt-1">
            <Button
              variant="secondary"
              size="dense"
              onClick={this.tryAgain}
            >
              {uiText("retry")}
            </Button>
            <Button
              variant="secondary"
              size="dense"
              onClick={() => window.location.reload()}
              icon={<Icon name="arrow-clockwise" size={14} />}
            >
              {uiText("errorReload")}
            </Button>
            <Button
              variant="ghost"
              size="dense"
              onClick={this.copyLog}
              icon={<Icon name={this.state.copied ? "check" : "copy"} size={14} />}
            >
              {this.state.copied ? uiText("errorCopied") : uiText("errorCopy")}
            </Button>
            {typeof window !== "undefined" && window.draggy?.openLogs && (
              <Button
                variant="ghost"
                size="dense"
                onClick={() => void window.draggy?.openLogs?.()}
                icon={<Icon name="folder-simple" size={14} />}
              >
                {uiText("errorOpenLogs")}
              </Button>
            )}
            {onClose && (
              <Button variant="ghost" size="dense" onClick={onClose}>
                {uiText("closeDialog")}
              </Button>
            )}
          </div>
        </div>
      );
      if (!scope) return card;
      const area = (
        <div className={`h-full min-h-0 overflow-y-auto bg-surface-canvas ${className}`} style={style}>
          <div className="mx-auto flex min-h-full max-w-lg flex-col justify-center px-4">{card}</div>
        </div>
      );
      // The title bar went with the app, and without it the window could not be moved or closed.
      return scope === "window" ? <WindowFrame language={document.documentElement.lang || "en"}>{area}</WindowFrame> : area;
    }

    return this.props.children;
  }
}

