import { markForeground, unmarkForeground } from "../tasks/taskStore";
import { appendAgentBlock, finishAgentBlock, startAgentBlock } from "../terminal/terminalBus";

/** Under "core" the command tool runs in Rust, so the terminal pane's blocks and the send-to-background shortcut
 * are fed from its events, as `runInBox` in tools/commands.ts feeds them under "web". */
export function watchCoreCommands(): () => void {
  const api = window.draggy?.commands;
  if (!api) return () => {};
  const stops = [
    api.onBlockStart((event) => {
      startAgentBlock({ id: event.runId, command: event.command, shell: event.shell ?? undefined, chatId: event.chatId });
      markForeground(event.runId);
    }),
    api.onOutput((event) => appendAgentBlock(event.runId, event.chunk)),
    api.onBlockEnd((event) => {
      unmarkForeground(event.runId);
      finishAgentBlock(event.runId, { status: event.status, exitCode: event.exitCode, shell: event.shell ?? undefined });
    }),
  ];
  return () => stops.forEach((stop) => stop());
}
