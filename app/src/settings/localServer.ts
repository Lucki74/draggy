export interface LocalServer {
  name: string;
  command: string;
  args: string[];
  env: Record<string, string>;
  cwd: string;
}

/** Reads the form's lines: one argument per line, and KEY=VALUE per line for the environment. */
export function readLocalServer(name: string, command: string, args: string, env: string, cwd: string): LocalServer {
  const lines = (text: string) => text.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
  const vars: Record<string, string> = {};
  for (const line of lines(env)) {
    const at = line.indexOf("=");
    if (at > 0) vars[line.slice(0, at).trim()] = line.slice(at + 1).trim();
  }
  return { name: name.trim(), command: command.trim(), args: lines(args), env: vars, cwd: cwd.trim() };
}
