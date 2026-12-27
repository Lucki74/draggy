// @vitest-environment jsdom
import { describe, expect, it, onTestFinished } from "vitest";
import { sanitizeHtml } from "../chat/htmlPreview";

// A file preview is put into the app's own page, so all of it has to be cleaned, however it is nested.

const PARTS = `<iframe srcdoc="<p>in a frame</p>"></iframe><script>x()</script><center><p onclick="x()">x</p></center>`;
const UNWANTED = "iframe, script, center, object, embed, [srcdoc], [onclick], [onerror], [onsubmit]";
const MODES = [false, true].flatMap((isWriting) => [false, true].map((allowStyles) => [isWriting, allowStyles] as const));

/** What the app's page holds once the preview is put into it. */
function shown(html: string, isWriting = false, allowStyles = false): HTMLDivElement {
  const page = document.createElement("div");
  page.innerHTML = sanitizeHtml(html, isWriting, allowStyles);
  return page;
}

describe("a file preview is cleaned all the way down", () => {
  it("inside an element it does not keep", () => {
    for (const [isWriting, allowStyles] of MODES) {
      const page = shown(`<center><font><img src="x" onerror="x()"></font>${PARTS}</center>`, isWriting, allowStyles);
      expect(page.querySelector(UNWANTED)).toBeNull();
      expect(page.querySelector("p")?.textContent).toBe("x");
      expect(page.querySelectorAll(".ember-caret")).toHaveLength(isWriting ? 1 : 0);
    }
  });

  const FIELD_NAMES = [
    "children", "childNodes", "attributes", "tagName", "firstChild", "lastElementChild", "classList", "content",
    "remove", "removeAttribute", "replaceWith", "append", "appendChild", "querySelectorAll", "matches", "innerHTML",
  ];

  it.each(FIELD_NAMES)("in a form with a field named %s", (name) => {
    // As in a browser: a form answers with its own field before the DOM's member. jsdom leaves that out.
    let owner: object = Element.prototype;
    while (!Object.hasOwn(owner, name) && Object.getPrototypeOf(owner)) owner = Object.getPrototypeOf(owner);
    const member = Object.getOwnPropertyDescriptor(owner, name);
    onTestFinished(() => void Reflect.deleteProperty(HTMLFormElement.prototype, name));
    Object.defineProperty(HTMLFormElement.prototype, name, {
      configurable: true,
      get(this: HTMLFormElement) {
        const fields = this.querySelectorAll(`[name="${name}"], img[id="${name}"]`);
        if (fields.length) return fields.length > 1 ? fields : fields[0];
        return member?.get ? member.get.call(this) : member?.value;
      },
    });
    const radio = `<input type="radio" name="${name}">`;
    for (const field of [`<input name="${name}">`, radio + radio, `<img id="${name}">`]) {
      for (const [isWriting, allowStyles] of MODES) {
        const page = shown(`<form onsubmit="x()">${field}<div>${field}</div>${PARTS}</form>`, isWriting, allowStyles);
        expect(page.querySelector(UNWANTED)).toBeNull();
        expect(page.querySelector("p")?.textContent).toBe("x");
        expect(page.querySelectorAll(".ember-caret")).toHaveLength(isWriting ? 1 : 0);
      }
    }
  });

  it.each(["body", "head", "createElement"])("in a page with a picture or a form named %s", (name) => {
    // The same for a document, which answers with a named picture or form. The first call comes before the stand-in.
    sanitizeHtml("<p>x</p>", true, true);
    const proto: object = Object.getPrototypeOf(new DOMParser().parseFromString("", "text/html"));
    const own = Object.getOwnPropertyDescriptor(proto, name);
    let owner = proto;
    while (!Object.hasOwn(owner, name)) owner = Object.getPrototypeOf(owner);
    const member = Object.getOwnPropertyDescriptor(owner, name)!;
    onTestFinished(() => {
      if (own) Object.defineProperty(proto, name, own);
      else Reflect.deleteProperty(proto, name);
    });
    Object.defineProperty(proto, name, {
      configurable: true,
      get(this: Document) {
        const named = this instanceof Document && this !== document && this.querySelector(`img[name="${name}"], form[name="${name}"]`);
        if (named) return named;
        return member.get ? member.get.call(this) : member.value;
      },
    });
    for (const named of [`<img name="${name}">`, `<form name="${name}"></form>`]) {
      const page = shown(`<style>p{color:red}</style>${named}${PARTS}`, true, true);
      expect(page.querySelector(UNWANTED)).toBeNull();
      expect(page.querySelector("p")?.textContent).toBe("x");
      expect(page.querySelector("style")).not.toBeNull();
    }
  });

  it.each(["@import;", "expression()", "javascript:", "data:", "vbscript:"])(
    "when taking %s out of a style would close it early",
    (part) => {
      const page = shown(`<style></st${part}yle><iframe srcdoc="<p>in a frame</p>"></iframe></style><p>x</p>`, false, true);
      expect(page.querySelector(UNWANTED)).toBeNull();
      expect(page.querySelector("p")?.textContent).toBe("x");
    },
  );

  it("when a browser writes < and > in an attribute as they are, as older ones do", () => {
    const markup = Object.getOwnPropertyDescriptor(Element.prototype, "innerHTML")!;
    onTestFinished(() => void Object.defineProperty(Element.prototype, "innerHTML", markup));
    Object.defineProperty(Element.prototype, "innerHTML", {
      ...markup,
      get(this: Element) {
        const written = markup.get!.call(this) as string;
        return written.replace(/="[^"]*"/g, (value) => value.replace(/&lt;/g, "<").replace(/&gt;/g, ">"));
      },
    });
    for (const [isWriting, allowStyles] of MODES) {
      for (const tag of ["textarea", "title", "style", "xmp", "noscript"]) {
        for (const [root, inside] of [["svg", "foreignObject"], ["svg", "desc"], ["math", "mtext"]]) {
          const field = `<${tag}><a title="</${tag}><iframe srcdoc='x'></iframe>">b</a></${tag}>`;
          const page = shown(`<${root}><${inside}><p>a</p></${inside}>${field}</${root}><p>x</p>`, isWriting, allowStyles);
          expect(page.querySelector(UNWANTED), `${inside} ${tag}`).toBeNull();
        }
      }
    }
  });

  it("and keeps blank lines at the start of a text, a drawing and ordinary styles", () => {
    const page = shown(`<style>p{color:red}</style><pre>\n\nx</pre><svg><path d="M0 0"></path></svg><p>x</p>`, false, true);
    expect(page.querySelector("pre")?.textContent).toBe("\nx");
    expect(page.querySelector("path")?.getAttribute("d")).toBe("M0 0");
    expect(page.querySelector("style")?.textContent).toContain("p{color:red}");
  });
});
