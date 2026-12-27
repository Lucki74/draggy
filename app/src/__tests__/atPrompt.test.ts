import { describe, expect, it } from "vitest";
import { atPrompt } from "../terminal/atPrompt";

describe("a shell at its prompt, by the line its cursor is on", () => {
  it.each([
    ["powershell", "PS C:\\Users\\you> "],
    ["pwsh.exe", "PS HKLM:\\> Get-Item"],
    ["pwsh", "(base) PS /home/you> "],
    ["cmd", "C:\\Program Files>dir"],
    ["cmd.exe", "(.venv) D:\\work>"],
    ["bash", "$ "],
    ["bash", "you@pc:/mnt/c/work$ git st"],
  ])("%s waits at %s", (shell, line) => expect(atPrompt(shell, line)).toBe(true));

  it.each([
    ["powershell", ""],
    ["powershell", ">> "],
    ["powershell", "12> of 40"],
    ["pwsh", "❯ "],
    ["cmd", "Press any key to continue . . . "],
    ["bash", "100% done"],
    ["bash", "[=====>   ] "],
    ["bash", undefined],
  ])("%s is at work, or may be, at %s", (shell, line) => expect(atPrompt(shell, line)).toBe(false));
});
