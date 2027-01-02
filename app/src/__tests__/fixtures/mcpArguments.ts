/** A schema of `count` arguments, each a list of objects with `fields` fields that hold an object each. */
export function wideSchema(count: number, fields: number) {
  const words = "What this is for, in a sentence of usual length.";
  const field = { type: "object", description: words, properties: { value: { type: "string", description: words } } };
  const item = { type: "object", properties: Object.fromEntries(Array.from({ length: fields }, (_, i) => [`f${i}`, field])) };
  const names = Array.from({ length: count }, (_, i) => `a${i}`);
  return { type: "object", properties: Object.fromEntries(names.map((name) => [name, { type: "array", description: words, items: item }])), required: ["a0"] };
}
