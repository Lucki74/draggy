import remarkMath from "remark-math";
import type { Processor } from "unified";
import type { Code, Construct, Effects, Extension as SyntaxExtension, State, Token } from "micromark-util-types";
import type { CompileContext, Extension as TreeExtension } from "mdast-util-from-markdown";

/** Math as Markdown syntax: TeX's own marks, \(x\) and \[x\], and a formula between dollar signs. The parser knows what is code, so math
 * marks in a fence, an indented block or a code span stay as the model wrote them. */

declare module "mdast" {
  interface TextData {
    unfinishedCode?: boolean;
  }
}

declare module "micromark-util-types" {
  interface TokenTypeMap {
    texInline: "texInline";
    texDisplay: "texDisplay";
    texBlock: "texBlock";
    dollarMath: "dollarMath";
    unfinishedCode: "unfinishedCode";
    writtenText: "writtenText";
  }
}

const DOLLAR = 36;
const BACKSLASH = 92;
const BACKTICK = 96;
const ROUND = [40, 41] as const;
const SQUARE = [91, 93] as const;

// micromark hands line endings and tabs over as negative codes.
const isLineEnding = (code: Code) => code !== null && code < -2;
const isSpace = (code: Code) => code === -2 || code === -1 || code === 32;

/** Consumes text that may cross lines. micromark finds its lines by their own tokens, so a token
 * that held a line ending itself would shift everything after it. */
function linewise(effects: Effects) {
  let open = false;
  const close = () => {
    if (open) effects.exit("writtenText");
    open = false;
  };
  const take = (code: Code) => {
    if (isLineEnding(code)) {
      close();
      effects.enter("lineEnding");
      effects.consume(code);
      effects.exit("lineEnding");
      return;
    }
    if (!open) effects.enter("writtenText");
    open = true;
    effects.consume(code);
  };
  return { take, close };
}

type MathToken = "texInline" | "texDisplay" | "texBlock";

function mathConstruct(token: MathToken, [opener, closer]: readonly [number, number]): Construct {
  const block = token === "texBlock";
  return {
    name: token,
    // List and quote marks at the start of a line inside a block belong to the formula.
    concrete: block,
    tokenize(effects, ok, nok) {
      const { interrupt } = this;
      const { take, close } = linewise(effects);
      let filled = false;
      let lineIsBlank = false;

      const start: State = (code) => {
        effects.enter(token);
        take(code);
        return opening;
      };
      const opening: State = (code) => {
        if (code !== opener) return nok(code);
        take(code);
        return inside;
      };
      const inside: State = (code) => {
        // TeX has no blank line in a formula, so one left open ends with its paragraph.
        if (code === null || (isLineEnding(code) && lineIsBlank)) return nok(code);
        // Whether a paragraph ends here has to be settled on this line, as for a fence.
        if (interrupt && block && isLineEnding(code)) {
          close();
          effects.exit(token);
          return ok(code);
        }
        if (isLineEnding(code)) lineIsBlank = true;
        else if (!isSpace(code)) lineIsBlank = false;
        take(code);
        if (code === BACKSLASH) return escaped;
        if (!isLineEnding(code) && !isSpace(code)) filled = true;
        return inside;
      };
      const escaped: State = (code) => {
        if (code === opener || (code === closer && !filled)) return nok(code);
        filled = true;
        if (code === null || isLineEnding(code)) return inside(code);
        take(code);
        if (code !== closer) return inside;
        close();
        effects.exit(token);
        return block ? afterBlock : ok;
      };
      const afterBlock: State = (code) => {
        if (code === null || isLineEnding(code)) return ok(code);
        if (!isSpace(code)) return nok(code);
        effects.enter("whitespace");
        effects.consume(code);
        effects.exit("whitespace");
        return afterBlock;
      };
      return start;
    },
  };
}

/** Only a formula holds one of these. */
const TEX_SIGN = /[\\^_{}]/;

/** Whether what stands between two dollar signs is a formula or two prices with words between them. The usual rule: no
 * space inside either sign and no digit after the second. A formula breaks it only when nothing else fits. */
function isFormula(before: string, inner: string, after: string): boolean {
  if (inner.includes("`")) return false;
  // "$5-$10", "$HOME/$USER": the second sign starts something of its own.
  if (/[-\u2013\u2014/,.:]$/.test(inner) && /[\p{L}\d]/u.test(after)) return false;
  if (TEX_SIGN.test(inner)) return !(/\s$/.test(inner) && /[\p{L}\d]/u.test(after));
  const isSpaced = /^\s|\s$/.test(inner);
  // "$ x + y $" and "3$x$", but not the words in "5 $ or 6 $" and "5$, then 10$".
  if (isSpaced || (/\d/.test(before) && /\s/.test(inner)))
    return /^\s*[\p{L}\d(-]/u.test(inner) && /[\p{L}=+*/<>]/u.test(inner) && !/\p{L}{2}/u.test(inner) && !/[\p{L}\d]/u.test(after);
  if (/\d/.test(after)) return false;
  // "$5 to 10$" is an amount, "$5x + 3$" is not.
  return !(/^\d/.test(inner) && /\s/.test(inner) && !/[=+\-*/<>|()[\]]/.test(inner));
}

/** "$x$". The first dollar sign after the opening one decides, so a price never reaches for a formula further on. */
const dollarMath: Construct = {
  name: "dollarMath",
  previous(code) {
    return code !== DOLLAR || this.events[this.events.length - 1][1].type === "characterEscape";
  },
  tokenize(effects, ok, nok) {
    const { take, close } = linewise(effects);
    const before = this.previous;
    const text = (code: Code) => (code === null ? "" : code < 0 ? " " : String.fromCharCode(code));
    let inner = "";

    const start: State = (code) => {
      effects.enter("dollarMath");
      take(code);
      return first;
    };
    const first: State = (code) => (code === DOLLAR ? nok(code) : inside(code));
    const inside: State = (code) => {
      if (code === null) return nok(code);
      take(code);
      if (code === DOLLAR) return after;
      inner += text(code);
      return code === BACKSLASH ? escaped : inside;
    };
    // "\$" is a dollar sign in the formula.
    const escaped: State = (code) => {
      if (code !== DOLLAR && code !== BACKSLASH) return inside(code);
      take(code);
      inner += text(code);
      return inside;
    };
    const after: State = (code) => {
      if (code === DOLLAR || !inner || !isFormula(text(before), inner, text(code))) return nok(code);
      close();
      effects.exit("dollarMath");
      return ok(code);
    };
    return start;
  },
};

/** A code span whose closing backticks have not arrived yet. Its text stays as written until they do. */
const unfinishedCode: Construct = {
  name: "unfinishedCode",
  tokenize(effects, ok, nok) {
    const { take, close } = linewise(effects);
    let size = 0;
    let run = 0;

    const start: State = (code) => {
      effects.enter("unfinishedCode");
      return opening(code);
    };
    const opening: State = (code) => {
      if (code !== BACKTICK) return inside(code);
      size++;
      take(code);
      return opening;
    };
    const inside: State = (code) => {
      if (code === null) {
        close();
        effects.exit("unfinishedCode");
        return ok(code);
      }
      if (code === BACKTICK) {
        run = 0;
        return closing(code);
      }
      take(code);
      return inside;
    };
    const closing: State = (code) => {
      if (code !== BACKTICK) return run === size ? nok(code) : inside(code);
      run++;
      take(code);
      return closing;
    };
    return start;
  },
};

const MATH_SYNTAX: SyntaxExtension = {
  text: { [BACKSLASH]: [mathConstruct("texInline", ROUND), mathConstruct("texDisplay", SQUARE)] },
  flow: { [BACKSLASH]: mathConstruct("texBlock", SQUARE) },
};

function enterMath(tagName: "span" | "div", className: string, markSize = 2) {
  return function (this: CompileContext, token: Token) {
    const value = this.sliceSerialize(token).slice(markSize, -markSize).trim();
    const data = { hName: tagName, hProperties: { className: [className] }, hChildren: [{ type: "text", value }] };
    this.enter({ type: "texMath", value, data } as never, token);
  };
}

function exitNode(this: CompileContext, token: Token) {
  this.exit(token);
}

const MATH_TREE: TreeExtension = {
  enter: {
    texInline: enterMath("span", "math-inline"),
    texDisplay: enterMath("span", "math-display"),
    texBlock: enterMath("div", "math-display"),
  },
  exit: { texInline: exitNode, texDisplay: exitNode, texBlock: exitNode },
};

const UNFINISHED_CODE_TREE: TreeExtension = {
  enter: {
    unfinishedCode(token) {
      this.enter({ type: "text", value: this.sliceSerialize(token), data: { unfinishedCode: true } }, token);
    },
  },
  exit: { unfinishedCode: exitNode },
};

function extend(processor: Processor, syntax: SyntaxExtension, tree: TreeExtension) {
  const data = processor.data();
  (data.micromarkExtensions ??= []).push(syntax);
  (data.fromMarkdownExtensions ??= []).push(tree);
}

export function remarkTexMath(this: Processor) {
  extend(this, MATH_SYNTAX, MATH_TREE);
}

/** `$$` stays with remark-math. Its single dollar pairs any two signs, which turns prices into formulas. */
export function remarkDollarMath(this: Processor) {
  remarkMath.call(this as never, { singleDollarTextMath: false });
  extend(
    this,
    { text: { [DOLLAR]: dollarMath } },
    { enter: { dollarMath: enterMath("span", "math-inline", 1) }, exit: { dollarMath: exitNode } },
  );
}

/** For the block still being written, where an open backtick is most likely code on its way. */
export function remarkUnfinishedCode(this: Processor) {
  extend(this, { text: { [BACKTICK]: unfinishedCode } }, UNFINISHED_CODE_TREE);
}
