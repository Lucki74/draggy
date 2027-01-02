/** Puts right what models often get wrong in tags of their own and in a scene. It works on the text, before a page is read,
 * and the draft, the still and the finished page all read what comes out. Scripts are left as they are. */

interface Tag {
  name: string;
  isClosing: boolean;
  from: number;
  to: number;
}
interface Edit {
  from: number;
  to: number;
  text: string;
}

/** Ends a scene that was never closed, for as long as the page is written: more shapes may still come. */
export const MAY_GO_ON = "draggy-more";

/** Comments, and what holds no tags of its own, are passed over as one piece. */
const PIECES = /<!--[^]*?(?:-->|$)|<(script|style|textarea)(?=[\s/>])[^]*?(?:<\/\1>|$)|<(\/?)([a-z][\w-]*)(?:[^<>"']|"[^"]*"|'[^']*')*>/gi;
/** None of these stands in a scene. Where one comes and no more shapes after it, the scene was meant to be over. */
const AFTER_A_SCENE = /^(p|h[1-6]|div|section|article|ul|ol|table|form|button|label|input|select|details|figure|hr|svg|script|style)$/;

const tagsIn = (html: string): Tag[] =>
  [...html.matchAll(PIECES)]
    .filter(([, whole, , name]) => whole ?? name)
    .map(({ 0: text, 1: whole, 2: slash, 3: name, index }) => ({
      name: (whole ?? name).toLowerCase(),
      isClosing: slash === "/",
      from: index,
      to: index + text.length,
    }));

/** Shapes that are never closed would all stand in one another. Each of them ends where the next tag begins. */
function closeShapes(tags: Tag[], end: number): Edit[] {
  const open = new Map<string, number>();
  for (const { name, isClosing } of tags) open.set(name, (open.get(name) ?? 0) + (isClosing ? -1 : 1));
  return tags.flatMap(({ name, isClosing }, index) => {
    if (isClosing || name === "a-entity" || !name.startsWith("a-") || (open.get(name) ?? 0) <= 0) return [];
    const at = tags[index + 1]?.from ?? end;
    return [{ from: at, to: at, text: `</${name}>` }];
  });
}

const VALUES = /"[^"]*"|'[^']*'|=\s*([-+]?[\d.]+(?:[ \t,]+[-+]?[\d.]+)+)(?=[\s/>])/g;
/** position=0 .5 0 without quotes is one number for the browser, and two names. */
const quoteNumbers = (tag: string) => tag.replace(VALUES, (text, numbers?: string) => (numbers ? `="${numbers}"` : text));

const TURN = /(\srotation\s*=\s*)(["'])([^"']*)\2/i;
const ANY_TURN = /\s(?:rotation|turn)\s*=\s*["']([^"']*)["']|\srotation[^"']*to:([^;"']*)/gi;
const numbersOf = (text: string) => (text.match(/[-+]?(?:\d+\.?\d*|\.\d+)/g) ?? []).map(Number);
/** A quarter, half or three quarters of a turn in radians, as they are written with two digits or more. */
const quarters = (value: number) => {
  const count = Math.round(value / (Math.PI / 2));
  return count && Math.abs(count) <= 3 && Math.abs(value - (count * Math.PI) / 2) < 0.0025 ? count : 0;
};
const areRadians = (scene: string) => {
  const turns = [...scene.matchAll(ANY_TURN)].flatMap(([, written, goal]) => numbersOf(written ?? goal)).filter(Boolean);
  return turns.some(quarters) && turns.every((value) => quarters(value) || (Math.abs(value) < 7 && !Number.isInteger(value)));
};
const inDegrees = (tag: string) =>
  tag.replace(TURN, (_, name: string, quote: string, value: string) => `${name}${quote}${value.replace(/[-+]?[\d.]+/g, (number) => (quarters(Number(number)) ? `${quarters(Number(number)) * 90}` : number))}${quote}`);

function mendScene(html: string, tags: Tag[], end: number, isOver: boolean): Edit[] {
  const hasRadians = areRadians(html.slice(tags[0]?.from ?? end, end));
  const rewritten = tags.flatMap(({ from, to, isClosing }): Edit[] => {
    if (isClosing) return [];
    const written = html.slice(from, to);
    const quoted = quoteNumbers(written);
    const text = hasRadians ? inDegrees(quoted) : quoted;
    return text === written ? [] : [{ from, to, text }];
  });
  // While it is written, the tag that closes a shape may still come.
  return isOver ? [...rewritten, ...closeShapes(tags, end)] : rewritten;
}

function mendScenes(html: string, isWriting: boolean): string {
  const tags = tagsIn(html);
  const edits: Edit[] = [];
  for (let index = 0; index < tags.length; index += 1) {
    if (tags[index].name !== "a-scene" || tags[index].isClosing) continue;
    const rest = tags.slice(index + 1);
    const next = rest.findIndex(({ name, isClosing }) => name === "a-scene" && !isClosing);
    // A closing tag behind the start of the next scene belongs to that one.
    const own = next < 0 ? rest : rest.slice(0, next);
    let last = own.findIndex(({ name }) => name === "a-scene");
    if (last < 0) {
      const lastShape = own.findLastIndex(({ name }) => name.startsWith("a-"));
      last = own.findIndex(({ name }, at) => at > lastShape && AFTER_A_SCENE.test(name));
      if (last < 0) last = next;
      if (last >= 0) edits.push({ from: rest[last].from, to: rest[last].from, text: isWriting && next < 0 ? `<!--${MAY_GO_ON}--></a-scene>` : "</a-scene>" });
    }
    const inside = last < 0 ? own : own.slice(0, last);
    edits.push(...mendScene(html, inside, rest[last]?.from ?? html.length, last >= 0 || !isWriting));
    index += inside.length;
  }
  // From the end to the start, so that the places before stay right.
  return edits.sort((a, b) => b.from - a.from || b.to - a.to).reduce((text, edit) => text.slice(0, edit.from) + edit.text + text.slice(edit.to), html);
}

/** A shape written as <a-box /> has nothing inside. HTML would put all that follows into it. */
const closeOwnTags = (html: string) =>
  html.replace(PIECES, (text: string, whole?: string, slash?: string, name?: string) => (!whole && !slash && name?.includes("-") && text.endsWith("/>") ? `${text.slice(0, -2)}></${name}>` : text));

export function mendPage(html: string, isWriting: boolean): string {
  if (!/<[a-z][a-z0-9]*-/i.test(html)) return html;
  const closed = closeOwnTags(html);
  return /<a-scene\b/i.test(closed) ? mendScenes(closed, isWriting) : closed;
}
