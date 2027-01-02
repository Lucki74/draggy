/** Fills `{name}` placeholders in a translated sentence. Values are plain text, since bidi isolate marks
 * would show as boxes in the UI. */
export function fill(template: string, values: Record<string, string>): string {
  return template.replace(/\{(\w+)\}/g, (_, key: string) => values[key] ?? "");
}

/** "ChatGPT or Claude", in the reader's language. */
export function either(names: string[], language: string): string {
  return new Intl.ListFormat(language, { type: "disjunction" }).format(names);
}

/** A count in the plural form the app's language takes for it. */
export function counted(n: number, one: string, other: string): string {
  const form = new Intl.PluralRules(document.documentElement.lang || "en").select(n);
  return fill(form === "one" ? one : other, { n: String(n) });
}
