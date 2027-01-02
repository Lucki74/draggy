import { escapeHtml } from "../utils";

/** A formula as text with raised and lowered parts. An editor that does not know MathML would keep
 * only its letters, and x² would silently become x2. */

/** Which parts of an element are lowered or raised, after its base. */
const SCRIPTS: Record<string, ("sub" | "sup")[]> = {
  msub: ["sub"],
  msup: ["sup"],
  msubsup: ["sub", "sup"],
  munder: ["sub"],
  mover: ["sup"],
  munderover: ["sub", "sup"],
};
const PLAIN = new Set(["semantics", "mrow", "mstyle", "mpadded", "mi", "mn", "mo", "mtext", "mspace", "mfrac", "msqrt", "mroot", "annotation"]);

/** Accents, braces, binomials and matrices have no honest form on one line. */
const fitsOnLine = (element: Element) =>
  (PLAIN.has(element.localName) || element.localName in SCRIPTS) &&
  !element.hasAttribute("accent") &&
  !element.hasAttribute("accentunder") &&
  !element.hasAttribute("linethickness") &&
  element.getAttribute("stretchy") !== "true";

const ROWS = new Set(["mrow", "mstyle", "mpadded"]);

/** Whether a letter or number touches a fraction, so that 1/2 beside m could be read as 1/(2m). */
function touchesFactor(element: Element): boolean {
  const row = element.parentElement;
  if (!row || !ROWS.has(row.localName)) return false;
  if (row.children.length === 1) return touchesFactor(row);
  return [element.previousElementSibling, element.nextElementSibling].some(
    (beside) => beside !== null && beside.localName !== "mo" && beside.localName !== "mspace",
  );
}

const parts = (element: Element) => [...element.children].map(write).join("");

/** A part that needs brackets once it stands beside a slash, a root or an exponent. */
function grouped(element: Element): string {
  const inner = write(element);
  const only = element.children.length === 1 && element.localName === "mrow" ? element.children[0] : element;
  const isSingle = ["mi", "mn", "mo", "mtext"].includes(only.localName);
  const isFenced = only.firstElementChild?.getAttribute("fence") === "true" && only.lastElementChild?.getAttribute("fence") === "true";
  return isSingle || isFenced || inner === "" ? inner : `(${inner})`;
}

function write(element: Element): string {
  const name = element.localName;
  const [base, second] = element.children;

  if (name in SCRIPTS) {
    const scripts = SCRIPTS[name].map((tag, index) => `<${tag}>${write(element.children[index + 1])}</${tag}>`);
    return grouped(base) + scripts.join("");
  }

  switch (name) {
    case "annotation":
      return "";
    case "mspace":
      return parseFloat(element.getAttribute("width") ?? "") > 0 ? " " : "";
    case "mfrac": {
      const fraction = `${grouped(base)}/${grouped(second)}`;
      return touchesFactor(element) ? `(${fraction})` : fraction;
    }
    case "msqrt":
      return element.children.length === 1 ? `√${grouped(base)}` : `√(${parts(element)})`;
    case "mroot":
      return `<sup>${write(second)}</sup>√${grouped(base)}`;
    case "mi":
    case "mn":
    case "mo":
    case "mtext": {
      // KaTeX marks "sin x" as a function call with a character that has no shape.
      const text = escapeHtml((element.textContent ?? "").replace(/[\u2061-\u2064\u200b]/g, ""));
      const variant = element.getAttribute("mathvariant") ?? "";
      if (variant.startsWith("bold")) return `<b>${text}</b>`;
      return name === "mi" && !variant && text.length === 1 ? `<i>${text}</i>` : text;
    }
    default:
      return base ? parts(element) : escapeHtml(element.textContent ?? "");
  }
}

/** HTML for a formula KaTeX drew. One that needs more than a line keeps its TeX source. */
export function formulaHtml(formula: Element): string {
  const math = formula.querySelector("math");
  if (math && [...math.querySelectorAll("*")].every(fitsOnLine)) return parts(math);
  const tex = formula.querySelector('annotation[encoding="application/x-tex"]')?.textContent ?? formula.textContent ?? "";
  return `<code>${escapeHtml(tex)}</code>`;
}
