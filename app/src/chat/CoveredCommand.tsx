import { coveredParts, plainly } from "./approvalDisplay";

/** The command as it will run. While an answer that is remembered is pointed at, only the part it would allow again
 * stays lit, since what follows that part may change. */
export function CoveredCommand({ command, starts, lit }: { command: string; starts: string[]; lit: boolean }) {
  const parts = coveredParts(command, starts.map(plainly));
  if (!parts?.length) return command;
  const pieces: { text: string; covered: boolean }[] = [];
  let at = 0;
  for (const [from, to] of parts) {
    if (from < at) continue;
    pieces.push({ text: command.slice(at, from), covered: false }, { text: command.slice(from, to), covered: true });
    at = to;
  }
  pieces.push({ text: command.slice(at), covered: false });
  return pieces.map((piece, index) => (
    <span
      key={index}
      data-covered={piece.covered || undefined}
      className={`rounded-xs transition-colors duration-[var(--motion-quick)] motion-reduce:transition-none ${lit ? (piece.covered ? "bg-accent-soft text-text-primary" : "text-text-tertiary") : ""}`}
    >
      {piece.text}
    </span>
  ));
}
