/** Whether a shell waits at its prompt, read off the line its cursor is on. Enter moves the cursor away from the
 * prompt, so this also sees a loop or a cmdlet, which start no program of their own. */

/** The names of conda and venv environments stand before the prompt. */
const ENVIRONMENTS = String.raw`(\([^)]+\) ?)*`;
const POWERSHELL = new RegExp(String.raw`^${ENVIRONMENTS}PS [^>]+>`);
const CMD = new RegExp(String.raw`^${ENVIRONMENTS}[A-Z]:\\[^>]*>`, "i");
/** Git Bash puts "$ " on a line of its own; a Linux shell in WSL names the user, computer and folder first. */
const UNIX = new RegExp(String.raw`^${ENVIRONMENTS}([\w.-]+@[\w.-]+:\S*)?[$#] `);

/** False for a prompt it doesn't know: a needless question costs less than a lost command. */
export function atPrompt(shell: string, cursorLine: string | undefined): boolean {
  if (cursorLine === undefined) return false;
  const id = shell.toLowerCase().replace(/\.exe$/, "");
  const prompt = id === "pwsh" || id === "powershell" ? POWERSHELL : id === "cmd" ? CMD : UNIX;
  return prompt.test(cursorLine);
}

/** Rust tells from the terminal's line mode on Linux and macOS. Windows has none, and PowerShell never sets it. */
export const screenTells = (shell: string): boolean =>
  /Windows/i.test(navigator.userAgent) || /^(pwsh|powershell)/i.test(shell);
