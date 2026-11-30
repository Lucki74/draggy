import { describe, expect, it } from "vitest";
import { readLocalServer } from "../settings/localServer";

describe("readLocalServer", () => {
  it("splits arguments by line and reads KEY=VALUE pairs", () => {
    const server = readLocalServer(" Tool ", " /opt/tool ", "--stdio\n\n--port=1\n", "TOKEN=a=b\nbad line\n", " ");
    expect(server).toEqual({ name: "Tool", command: "/opt/tool", args: ["--stdio", "--port=1"], env: { TOKEN: "a=b" }, cwd: "" });
  });
});
