import type { ToolParameter } from "./registry";

/** Reads the JSON schema of an MCP tool's arguments into one that every provider takes, that no server can make
 * endless, and that a small model can afford. The twins are core/crates/agent-tools/src/mcp_schema.rs and,
 * for the arguments of a call, core/crates/agent/src/tool_args.rs. */

type Json = Record<string, unknown>;
type Kind = NonNullable<ToolParameter["type"]>;

/** What one tool may take in the model's context, as JSON. A small local model reads all of it on every turn. */
const MAX_CHARS = 6_000;
/** Each try to fit into it: the levels of fields below an argument, then the characters of a field's description and of
 * an argument's. The names and kinds of fields help the model more than the words about them, so those go first. */
const TRIES = [[4, 1_000, 1_000], [4, 200, 1_000], [2, 60, 500], [2, 0, 300], [1, 0, 300], [0, 0, 300], [0, 0, 80]] as const;
/** A schema that names itself in several places doubles with every level. Long lists count as more than one. */
const MAX_NODES = 1_000;
const LONG_LIST = 50;
/** Wrappers around one schema: a reference to a reference, a choice of one. */
const MAX_WRAPPERS = 16;
const MAX_CHOICE_CHARS = 600;
/** What one tool may take in a prompt that lists the tools as text. */
const MAX_SHORT_CHARS = 700;
const MAX_SHORT_CHOICES = 8;

const FIELDS_LEFT_OUT = "Its fields are left out here.";
const REPEATS = "Its form repeats the one around it.";
const MAY_BE_NULL = "May be null.";
const DETAILS_LEFT_OUT = "The words about the fields of its arguments, and the deepest fields, are left out here.";
const ARGUMENTS_LEFT_OUT = "Its arguments are too many to list here.";

const isObject = (value: unknown): value is Json => typeof value === "object" && value !== null && !Array.isArray(value);
const isKind = (value: unknown): value is Kind =>
  typeof value === "string" && ["string", "integer", "number", "boolean", "array", "object"].includes(value);
const isNull = (value: unknown) => isObject(value) && value.type === "null";
const clip = (text: string, most: number) => {
  const start = [...text.slice(0, 2 * most + 2)];
  return start.length > most ? `${start.slice(0, most).join("")}…` : text;
};

/** One schema seen through what is wrapped around it. The outer words win, as a field's own description does over
 * the one of the type it refers to. */
interface Node {
  layers: Json[];
  choices: Json[];
  nullable: boolean;
  repeats: boolean;
}

/** What a reference such as `#/$defs/Item` names. Anything outside the schema is not looked up. */
function pointed(root: Json, name: string): Json | undefined {
  if (!name.startsWith("#/")) return undefined;
  let at: unknown = root;
  for (const part of name.slice(2).split("/")) {
    const key = part.replaceAll("~1", "/").replaceAll("~0", "~");
    at = isObject(at) && Object.hasOwn(at, key) ? at[key] : undefined;
  }
  return isObject(at) ? at : undefined;
}

/** `seen` holds the references on the way here and gets the ones followed now. */
function read(schema: unknown, root: Json, seen: string[]): Node {
  const node: Node = { layers: [], choices: [], nullable: false, repeats: false };
  let at = isObject(schema) ? schema : undefined;
  while (at && node.layers.length < MAX_WRAPPERS) {
    node.layers.push(at);
    if (typeof at.$ref === "string") {
      node.repeats ||= seen.includes(at.$ref);
      seen.push(at.$ref);
      at = pointed(root, at.$ref);
      continue;
    }
    if (Array.isArray(at.allOf) && at.allOf.length === 1) {
      at = isObject(at.allOf[0]) ? at.allOf[0] : undefined;
      continue;
    }
    const all: unknown = at.anyOf ?? at.oneOf;
    const choices = Array.isArray(all) ? all.filter(isObject).filter((choice) => !isNull(choice)) : [];
    node.nullable ||= Array.isArray(all) && all.some(isNull);
    if (choices.length !== 1) node.choices = choices;
    at = choices.length === 1 ? choices[0] : undefined;
  }
  const type = get(node, "type");
  node.nullable ||= Array.isArray(type) && type.includes("null");
  return node;
}

function get(node: Node, key: string): unknown {
  return node.layers.find((layer) => Object.hasOwn(layer, key) && layer[key] != null)?.[key];
}

const fieldsOf = (node: Node): Json => {
  const fields = get(node, "properties");
  return isObject(fields) ? fields : {};
};
const lengthOf = (value: unknown) => (Array.isArray(value) ? value.length : 0);
const hasFields = (node: Node) => Object.keys(fieldsOf(node)).length > 0;

/** The values it may take, without null. */
function valuesOf(node: Node): unknown[] {
  const values = get(node, "enum") ?? [get(node, "const")];
  return Array.isArray(values) ? values.filter((value) => value != null) : [];
}

const kindOfValue = (value: unknown): Kind => {
  if (typeof value === "number") return Number.isInteger(value) ? "integer" : "number";
  if (typeof value === "boolean") return "boolean";
  if (typeof value === "string") return "string";
  return Array.isArray(value) ? "array" : "object";
};

function kindsOf(node: Node): Kind[] {
  const type = get(node, "type");
  const named = [...new Set((Array.isArray(type) ? type : [type]).filter(isKind))];
  if (named.length > 0) return named;
  if (hasFields(node) || isObject(get(node, "additionalProperties"))) return ["object"];
  if (isObject(get(node, "items"))) return ["array"];
  const kinds = [...new Set(valuesOf(node).map(kindOfValue))];
  return kinds.length === 1 ? kinds : [];
}

/** Whether the choices say more than the schema around them, which often only wants one field of several. */
const takesChoices = (node: Node, kinds: Kind[]) =>
  node.choices.length > 1 && !hasFields(node) && (kinds.length === 0 || (kinds.length === 1 && kinds[0] === "object"));

/** The part of a schema for several kinds that is about one of them. */
function onlyFor(node: Node, kind: Kind): Json {
  const keys = kind === "object" ? ["properties", "required", "additionalProperties"] : kind === "array" ? ["items"] : [];
  return { type: kind, ...Object.fromEntries(keys.map((key) => [key, get(node, key)])) };
}

class TooLarge extends Error {}

class Shaper {
  private nodes = 0;
  private readonly root: Json;
  private readonly words: number;
  /** Whether the tool's description says that fields are left out, and not each field. */
  private readonly saidOnce: boolean;

  constructor(root: Json, words: number, saidOnce: boolean) {
    this.root = root;
    this.words = words;
    this.saidOnce = saidOnce;
  }

  private leaveOut(node: Node, notes: string[]) {
    if (node.repeats) notes.push(REPEATS);
    else if (!this.saidOnce) notes.push(FIELDS_LEFT_OUT);
  }

  /** Its kind alone. */
  private bare(schema: unknown, seen: string[]): { shape: Json; hasFields: boolean } {
    const node = read(schema, this.root, [...seen]);
    const [kind, second] = kindsOf(node);
    if (!kind || second) return { shape: {}, hasFields: hasFields(node) };
    return { shape: kind === "array" ? { type: kind, items: {} } : { type: kind }, hasFields: hasFields(node) };
  }

  shape(schema: unknown, depth: number, before: string[], note = "", words = this.words): Json {
    const seen = [...before];
    const node = read(schema, this.root, seen);
    this.nodes += 1 + Math.floor((lengthOf(get(node, "enum")) + lengthOf(get(node, "required"))) / LONG_LIST);
    if (this.nodes > MAX_NODES) throw new TooLarge();
    const kinds = kindsOf(node);
    const left = node.repeats ? 0 : depth;
    const out: Json = {};
    const notes: string[] = [];

    const choices = takesChoices(node, kinds) ? node.choices : null;
    if (choices || kinds.length > 1) {
      const branches: Json[] = choices ?? kinds.map((kind) => onlyFor(node, kind));
      const bare = branches.map((branch) => this.bare(branch, seen));
      out.anyOf = left > 0 ? branches.map((branch) => this.shape(branch, left - 1, seen)) : bare.map((branch) => branch.shape);
      if (left === 0 && bare.some((branch) => branch.hasFields)) this.leaveOut(node, notes);
    } else if (kinds.length === 1) {
      const [kind] = kinds;
      out.type = kind;
      if (kind === "object") this.fields(node, left, seen, out, notes);
      if (kind === "array") {
        const items = get(node, "items");
        // A list takes no level of its own, except one in a list, which could go on for ever.
        const nested = this.bare(items, seen).shape.type === "array";
        out.items = nested && left === 0 ? { type: "array", items: {} } : this.shape(items, nested ? left - 1 : left, seen);
      }
      for (const key of ["format", "minimum", "maximum"]) {
        const value = get(node, key);
        if (key === "format" ? kind === "string" && typeof value === "string" && value.length <= 40 : typeof value === "number") out[key] = value;
      }
    }
    this.values(valuesOf(node), kinds.length === 1 ? kinds[0] : undefined, out, notes);

    const description = get(node, "description");
    const described = typeof description === "string" && words > 0 ? clip(description.trim(), words) : "";
    const text = [described, ...notes, note].filter(Boolean).join(" ");
    if (text) out.description = text;
    return out;
  }

  private fields(node: Node, depth: number, seen: string[], out: Json, notes: string[]) {
    const fields = Object.entries(fieldsOf(node));
    if (fields.length > 0 && depth === 0) {
      this.leaveOut(node, notes);
      return;
    }
    if (fields.length > 0) {
      const required = requiredOf(node);
      out.properties = Object.fromEntries(
        fields.map(([key, field]) => {
          const nullable = required.includes(key) && read(field, this.root, [...seen]).nullable;
          return [key, this.shape(field, depth - 1, seen, nullable ? MAY_BE_NULL : "")];
        }),
      );
      if (required.length > 0) out.required = required;
      return;
    }
    const values = get(node, "additionalProperties");
    if (isObject(values) && Object.keys(values).length > 0 && depth > 0) out.additionalProperties = this.shape(values, depth - 1, seen);
  }

  /** The values it may take: as a list, or the first ones in words when the list is long or mixes kinds. */
  private values(values: unknown[], kind: Kind | undefined, out: Json, notes: string[]) {
    const fits = (value: unknown) => kindOfValue(value) === kind || (kind === "number" && typeof value === "number");
    let chars = 0;
    const kept = values.filter((value) => (chars += JSON.stringify(value).length) <= MAX_CHOICE_CHARS);
    if (values.length === 0) return;
    if (kept.length === values.length && kind !== "object" && kind !== "array" && values.every(fits)) {
      out.enum = values;
      return;
    }
    const words = kept.map((value) => (typeof value === "string" ? value : JSON.stringify(value)));
    const more = values.length - kept.length;
    notes.push(kept.length === 0 ? `One of ${more} values too long to list here.` : `One of: ${words.join(", ")}${more > 0 ? `, and ${more} more` : ""}.`);
  }
}

function requiredOf(node: Node): string[] {
  const required = get(node, "required");
  const fields = fieldsOf(node);
  if (!Array.isArray(required)) return [];
  return [...new Set(required.filter((key): key is string => typeof key === "string" && Object.hasOwn(fields, key)))];
}

export interface ToolArguments {
  parameters: Record<string, ToolParameter>;
  required: string[];
  /** What a tool's description adds when something was left out for all of them. Where even the names are too many none
   * is listed, and the permission check then reads every argument of a call. */
  note: string;
}

export function toolArguments(schema: unknown): ToolArguments {
  const root = isObject(schema) ? schema : {};
  const seen: string[] = [];
  const node = read(root, root, seen);
  const fields = Object.entries(fieldsOf(node));
  for (const [depth, words, ownWords] of TRIES) {
    const brief = depth > 0 && words === 0;
    const shaper = new Shaper(root, words, brief);
    try {
      const parameters = Object.fromEntries(
        fields.map(([key, field]) => {
          const shape = shaper.shape(field, depth, seen, "", ownWords);
          if (!shape.type && !shape.anyOf) shape.type = "string";
          shape.description ||= "No description.";
          return [key, shape as unknown as ToolParameter];
        }),
      );
      if (JSON.stringify(parameters).length > MAX_CHARS) continue;
      return { parameters, required: requiredOf(node), note: brief ? DETAILS_LEFT_OUT : "" };
    } catch (error) {
      if (!(error instanceof TooLarge)) throw error;
    }
  }
  return { parameters: {}, required: [], note: ARGUMENTS_LEFT_OUT };
}

/** Empty where a choice takes anything. */
function kindsTaken(shape: ToolParameter): Kind[] {
  if (shape.type) return [shape.type];
  const kinds = (shape.anyOf ?? []).map((branch) => branch.type);
  return kinds.every((kind) => kind !== undefined) ? [...new Set(kinds)] : [];
}

const takes = (kind: Kind, value: unknown) =>
  kind === "number" ? Number.isFinite(value) : kind === "integer" ? Number.isSafeInteger(value) : value != null && kindOfValue(value) === kind;

/** The arguments of a call with what the model wrote as text turned into the kind the tool takes, however deep: a model may
 * write a list, an object or a number that way, and a validating server refuses text there. */
export function fromText(args: Json, parameters: Record<string, ToolParameter>): { args: Json } | { error: string } {
  try {
    return { args: withFields(args, parameters) };
  } catch (error) {
    if (error instanceof NotJson) return { error: error.message };
    throw error;
  }
}

/** The arguments as the server gets them. A call that can't be read that way is never sent. */
export function sentArgs(args: Json, parameters: Record<string, ToolParameter>): Json {
  const read = fromText(args, parameters);
  return "error" in read ? args : read.args;
}

class NotJson extends Error {}

const withFields = (fields: Json, shapes: Record<string, ToolParameter>): Json =>
  Object.fromEntries(Object.entries(fields).map(([key, value]) => [key, Object.hasOwn(shapes, key) ? withKind(key, value, shapes[key]) : value]));

function withKind(key: string, value: unknown, shape: ToolParameter): unknown {
  const meant = typeof value === "string" ? meantBy(key, value, kindsTaken(shape)) : value;
  const { items, properties, additionalProperties: values } = shape;
  if (Array.isArray(meant) && items) return meant.map((item) => withKind(key, item, items));
  if (isObject(meant) && properties) return withFields(meant, properties);
  if (isObject(meant) && values) return Object.fromEntries(Object.entries(meant).map(([name, item]) => [name, withKind(name, item, values)]));
  return meant;
}

function meantBy(key: string, text: string, allowed: Kind[]): unknown {
  if (allowed.length === 0 || allowed.includes("string")) return text;
  let meant: unknown;
  try {
    meant = JSON.parse(text);
  } catch {
    meant = undefined;
  }
  if (allowed.some((kind) => takes(kind, meant))) return meant;
  if (allowed.includes("array") || allowed.includes("object")) throw new NotJson(`${key} must be JSON (${allowed.join(" or ")})`);
  return text;
}

/** The arguments in one line, for a prompt that lists the tools as text: `{"repo": string, "labels": [string] (optional)}`.
 * Names and values are quoted as JSON, so none of them can begin a line of its own. */
export function shortForm(parameters: Record<string, ToolParameter>, required: string[]): string {
  const entries = Object.entries(parameters);
  for (const depth of [3, 2, 1, 0]) {
    const text = shortFields(entries, required, depth);
    if (text.length <= MAX_SHORT_CHARS) return text;
  }
  const needed = shortFields(entries.filter(([key]) => required.includes(key)), required, 0);
  return needed.length <= MAX_SHORT_CHARS && required.length > 0 ? needed.replace(/\}$/, ", ...}") : "{...}";
}

const shortFields = (entries: [string, ToolParameter][], required: string[], depth: number) =>
  `{${entries.map(([key, shape]) => `${JSON.stringify(key)}: ${short(shape, depth)}${required.includes(key) ? "" : " (optional)"}`).join(", ")}}`;

function short(shape: ToolParameter, depth: number): string {
  if (shape.enum) {
    const values = shape.enum.slice(0, MAX_SHORT_CHOICES).map((value) => JSON.stringify(value));
    return [...values, ...(shape.enum.length > MAX_SHORT_CHOICES ? ["..."] : [])].join(" | ");
  }
  if (shape.anyOf) return shape.anyOf.map((branch) => short(branch, depth)).join(" | ");
  if (depth > 0 && shape.type === "object" && shape.properties) {
    return shortFields(Object.entries(shape.properties), shape.required ?? [], depth - 1);
  }
  if (depth > 0 && shape.type === "object" && shape.additionalProperties) return `{"...": ${short(shape.additionalProperties, depth - 1)}}`;
  if (shape.type === "array" && (shape.items?.type || shape.items?.anyOf)) return `[${short(shape.items, depth)}]`;
  return shape.type ?? "any";
}
