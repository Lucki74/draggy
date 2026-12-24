/** Chats and replies for the UI benchmark. The same input every run, so two results can be compared. */

const NOW = Date.UTC(2026, 0, 15);

const PARAGRAPH =
  "The writer keeps an append only log and folds it into the main table when it grows past a **fixed size**. Readers take a snapshot, so a long query never blocks a write, and `checkpoint()` runs on its own thread.";

function table(size) {
  let text = "| Case | Before | After | Notes |\n| --- | ---: | ---: | --- |\n";
  for (let row = 0; text.length < size; row += 1) text += `| run ${row} | ${row * 3} ms | ${row} ms | uses \`index_${row}\` and **${row % 7}** pages |\n`;
  return text;
}

function code(size) {
  let text = "```ts\n";
  for (let line = 0; text.length < size; line += 1) text += `export const step${line} = (input: number): string => \`value \${input * ${line}}\`; // case ${line}\n`;
  return `${text}\`\`\`\n`;
}

function list(count) {
  return Array.from({ length: count }, (_, index) => `- Item ${index}: keep the **page cache** warm and call \`flush(${index})\` after it.`).join("\n");
}

const ANSWER = [PARAGRAPH, "## What changes", list(5), PARAGRAPH, code(400), table(500), PARAGRAPH].join("\n\n");

/** Prose and lists first, then a table and a code block that take half the reply, up to 32 KB each. */
export function streamedReply(size) {
  const block = Math.min(32 * 1024, Math.floor(size / 4));
  let text = "";
  while (text.length < size - 2 * block) text += `## Part\n\n${PARAGRAPH}\n\n${list(6)}\n\n`;
  return `${text}${table(block)}\n${code(block)}`;
}

function assistantMessage(id, toolSteps) {
  const steps = Array.from({ length: toolSteps }, (_, index) => ({
    id: `${id}-tool-${index}`,
    type: "command",
    tool: "run_command",
    content: `cargo test -p storage case_${index}`,
    stdout: "running 12 tests\n............\ntest result: ok. 12 passed\n",
    isComplete: true,
    tookMs: 850,
  }));
  steps.push({ id: `${id}-text`, type: "text", content: ANSWER, isComplete: true });
  return { id, role: "assistant", content: ANSWER, textContent: ANSWER, steps };
}

function chat(id, title, messages) {
  return { id, title, messages, updatedAt: NOW, isGenerating: false };
}

function exchanges(id, count, toolSteps) {
  const messages = [];
  for (let index = 0; index < count; index += 1) {
    messages.push({ id: `${id}-user-${index}`, role: "user", content: `Question ${index}: how does the checkpoint behave under load?` });
    messages.push(assistantMessage(`${id}-assistant-${index}`, toolSteps(index)));
  }
  return messages;
}

/** The app opens the newest chat by itself, so the measured one is never the first in the list. */
export function latestChat() {
  return { ...chat("bench-latest", "Latest chat", exchanges("latest", 1, () => 0)), updatedAt: NOW + 1000 };
}

export function longChat() {
  return chat("bench-long", "Long chat", exchanges("long", 250, (index) => (index < 200 ? 1 : 0)));
}

export function smallChats(count) {
  return Array.from({ length: count }, (_, index) => chat(`bench-${index}`, `Chat ${index}`, exchanges(`small-${index}`, 10, () => 1)));
}

export function attachmentChat() {
  // The payload sits after a valid one pixel PNG, so the picture decodes and the string has its full size.
  const pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg";
  const messages = exchanges("attachment", 20, () => 0);
  for (let index = 0; index < 10; index += 1) {
    messages[index * 2].attachments = [{ name: `shot-${index}.png`, type: "image/png", content: `data:image/png;base64,${pixel}${"A".repeat(2 * 1024 * 1024)}` }];
  }
  return chat("bench-attachments", "Attachment chat", messages);
}
