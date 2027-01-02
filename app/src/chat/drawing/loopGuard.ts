import { parse, type Node } from "acorn";

/** Where an engine runs page and app in one process, an endless loop stops both. So each loop and function of a page
 * asks whether the script has run for too long. What goes in adds no line, so an error keeps its line. */

/** The function of framePageStart.js that ends a script which never pauses. */
const ASK = "draggyStep()";
/** WebKit does not say what went wrong in a page without an origin, except in a module. So an error is written down on
 * its way out, and goes on as it was. */
const TRY = "try{";
const NOTE = "}catch(error){throw draggyNote(error)}";

const LOOPS = new Set(["WhileStatement", "DoWhileStatement", "ForStatement", "ForInStatement", "ForOfStatement"]);
const FUNCTIONS = new Set(["FunctionDeclaration", "FunctionExpression", "ArrowFunctionExpression"]);

/** Where the code stands: it is a script or a module, or an expression whose value is used. */
export type CodeKind = "script" | "module" | "expression";

type Part = Node & Record<string, unknown>;

const isNode = (value: unknown): value is Part => typeof (value as Part | null)?.type === "string";

function partsOf(node: Part): Part[] {
  return Object.values(node).flatMap((value) => (Array.isArray(value) ? value.filter(isNode) : isNode(value) ? [value] : []));
}

/** Every name in what is on the left of a declaration, and with `{ a = b }` one too many. */
function namesIn(pattern: Part): unknown[] {
  return pattern.type === "Identifier" ? [pattern.name] : partsOf(pattern).flatMap(namesIn);
}

interface Change {
  start: number;
  before: string;
  end: number;
  after: string;
}

const NAMED_BY_VARIABLE = new Set(["FunctionExpression", "ArrowFunctionExpression", "ClassExpression"]);

/** Notes the errors of the statements of a script. What it declares is there for the scripts after it, so a declaration
 * stays where it is, and only its value is noted. */
function aroundStatement(statement: Part): Change[] {
  if (/Function|Class|Empty/.test(statement.type) || typeof statement.directive === "string") return [];
  if (statement.type !== "VariableDeclaration" || statement.kind === "var") return [{ start: statement.start, before: TRY, end: statement.end, after: NOTE }];
  return (statement.declarations as { init: Part | null }[]).flatMap(({ init }) => {
    let value = init;
    while (value?.type === "ParenthesizedExpression") value = value.expression as Part;
    return init && value && !NAMED_BY_VARIABLE.has(value.type) ? [{ start: init.start, before: `(()=>{${TRY}return `, end: init.end, after: `${NOTE}})()` }] : [];
  });
}

/** In a block, a function may not have the name of another one or of a `var` in the same function. */
function canBeInBlock(parts: Part[]): boolean {
  const names = parts.flatMap((part) => (part.type === "FunctionDeclaration" ? [(part.id as Part).name] : []));
  if (names.length === 0) return true;
  if (new Set(names).size < names.length) return false;
  const left = [...parts];
  for (let node = left.pop(); node; node = left.pop()) {
    if (FUNCTIONS.has(node.type)) continue;
    if (node.type === "VariableDeclaration" && node.kind === "var" && (node.declarations as Part[]).some(({ id }) => namesIn(id as Part).some((name) => names.includes(name)))) return false;
    for (const part of partsOf(node)) left.push(part);
  }
  return true;
}

/** What goes in before and after the body of a loop or function, and where. */
function around(owner: Part, isNoted: boolean): Change | null {
  const body = owner.body as Part;
  if (FUNCTIONS.has(owner.type)) {
    if (body.type !== "BlockStatement") {
      return isNoted
        ? { start: body.start, before: `{${TRY}${ASK};return `, end: body.end, after: `${NOTE}}` }
        : { start: body.start, before: `(${ASK},`, end: body.end, after: ")" };
    }
    // "use strict" only counts as the first thing in a function.
    const rules = (body.body as Part[]).filter((part) => typeof part.directive === "string");
    const start = rules.at(-1)?.end ?? body.start + 1;
    const end = rules.length > 0 ? ";" : "";
    const parts = (body.body as Part[]).slice(rules.length);
    if (!isNoted || parts.length === 0 || !canBeInBlock(parts)) return { start, before: `${end}${ASK};`, end: start, after: "" };
    return { start, before: `${end}${TRY}${ASK};`, end: body.end - 1, after: NOTE };
  }
  if (!LOOPS.has(owner.type)) return null;
  if (body.type === "BlockStatement") return { start: body.start + 1, before: `${ASK};`, end: body.start + 1, after: "" };
  return { start: body.start, before: `{${ASK};`, end: body.end, after: "}" };
}

/** The script with a question in each loop and function, or null when it cannot be read or needs another file. */
export function guardScript(code: string, kind: CodeKind = "script"): string | null {
  let program: Part;
  try {
    program = parse(code, { sourceType: kind === "module" ? "module" : "script", ecmaVersion: "latest", preserveParens: true }) as Node as Part;
  } catch {
    // silent-ok: the caller shows the page without its scripts and says so.
    return null;
  }
  // No file is ever loaded, so a module that asks for one would never start, and nobody would hear of it.
  if ((program.body as Part[]).some((part) => /^(?:Import|Export)/.test(part.type) && isNode(part.source))) return null;
  const before: [number, string][] = [];
  const after: [number, string][] = [];
  const add = (change: Change) => {
    before.push([change.start, change.before]);
    if (change.after) after.push([change.end, change.after]);
  };
  if (kind === "script") (program.body as Part[]).flatMap(aroundStatement).forEach(add);
  // Without recursion, as code can be nested deeper than the stack. What is inside comes after what is around it.
  const left: Part[] = [program];
  for (let node = left.pop(); node; node = left.pop()) {
    const change = around(node, kind !== "module");
    if (change) add(change);
    for (const part of partsOf(node)) left.push(part);
  }
  // At one place, what closes the inner part comes first and what opens the outer part.
  const changes = [...after.reverse(), ...before].sort(([a], [b]) => a - b);
  let guarded = "";
  let from = 0;
  for (const [at, text] of changes) {
    guarded += code.slice(from, at) + text;
    from = at;
  }
  return guarded + code.slice(from);
}

/** The handler of an attribute such as onclick, as a function with the names such a handler sees. CODE is its text. */
export const HANDLER = `function(event){${TRY}with(document){with(this.form||{}){with(this){CODE\n}}}${NOTE}}`;
