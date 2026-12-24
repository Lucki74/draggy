import type { Processor } from "unified";
import type { Code, Construct, Effects, Extension as SyntaxExtension, State, Token } from "micromark-util-types";
import type { CompileContext, Extension as TreeExtension } from "mdast-util-from-markdown";

/** TeX's own math marks, \(x\) and \[x\], as Markdown syntax. The parser knows what is code, so math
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
    unfinishedCode: "unfinishedCode";
    writtenText: "writtenText";
  }
}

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

function enterMath(tagName: "span" | "div", className: string) {
  return function (this: CompileContext, token: Token) {
    const value = this.sliceSerialize(token).slice(2, -2).trim();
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

/** For the block still being written, where an open backtick is most likely code on its way. */
export function remarkUnfinishedCode(this: Processor) {
  extend(this, { text: { [BACKTICK]: unfinishedCode } }, UNFINISHED_CODE_TREE);
}
