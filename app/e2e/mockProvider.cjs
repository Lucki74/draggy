// An OpenAI-compatible server on loopback that streams fixed replies, so the e2e suite needs no key or network.
const http = require("node:http");

const REPLY = "Hello from the e2e provider.";
const FILE = "e2e-note.txt";

const text = (content) => (typeof content === "string" ? content : JSON.stringify(content ?? ""));

// Fills the app's own file tool schema, so the suite follows whatever the tool's fields are called.
function fileCall(tools) {
  // write_file is the project tool that keeps a checkpoint, which Undo needs.
  const tool = (tools || []).map((one) => one.function).find((fn) => fn?.name === "write_file");
  if (!tool) return null;
  const args = {};
  for (const key of Object.keys(tool.parameters?.properties || {})) {
    if (/path|file/i.test(key)) args[key] = FILE;
    else if (/content|text/i.test(key)) args[key] = "written by the e2e suite\n";
  }
  return { name: tool.name, arguments: JSON.stringify(args) };
}

function chunks(body) {
  const last = body.messages?.at(-1);
  const call = last?.role === "user" && text(last.content).includes("make the file") ? fileCall(body.tools) : null;
  if (call) {
    return [
      { choices: [{ index: 0, delta: { role: "assistant", tool_calls: [{ index: 0, id: "call_e2e", type: "function", function: call }] } }] },
      { choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }] },
    ];
  }
  const words = (last?.role === "tool" ? "Done." : REPLY).split(/(?<= )/);
  return [
    ...words.map((word) => ({ choices: [{ index: 0, delta: { role: "assistant", content: word } }] })),
    { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
  ];
}

function start() {
  const server = http.createServer((req, res) => {
    if (req.method === "GET" && req.url.endsWith("/models")) {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ object: "list", data: [{ id: "e2e-model", object: "model" }] }));
      return;
    }
    let raw = "";
    req.on("data", (part) => (raw += part));
    req.on("end", async () => {
      let body = {};
      try {
        body = JSON.parse(raw || "{}");
      } catch {
        // Not JSON; answered with the plain reply.
      }
      res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
      for (const chunk of chunks(body)) {
        res.write(`data: ${JSON.stringify({ id: "e2e", object: "chat.completion.chunk", model: "e2e-model", ...chunk })}\n\n`);
        await new Promise((resolve) => setTimeout(resolve, 30));
      }
      res.end("data: [DONE]\n\n");
    });
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve({ server, baseUrl: `http://127.0.0.1:${server.address().port}/v1` })));
}

module.exports = { start, REPLY, FILE };
