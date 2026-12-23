import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import ts from "typescript";

/** Reads the settings pages' own source, so search lists every row there is, shown or not.
 * Only the names of translations are kept; the words come from translations.ts. */

export interface SettingEntry {
  page: string;
  kind: "page" | "group" | "row";
  /** Translation key of the name. A page's name is in pages.ts, so it has none here. */
  label?: string;
  /** Translation key of the card the row sits in. */
  group?: string;
  description?: string;
  /** Translation keys of the choices, buttons and notes inside it. */
  contents: string[];
}

/** Rows that are a notice or an empty list, not something to look for. */
const NOT_SETTINGS = new Set(["searxngRemoved", "noModelsFound", "noProjectsYet", "memoryTopic", "updateEngineAvailable"]);

/** Text inside more settings than this ("Cancel", "Remove") says nothing about any one of them. */
const COMMON = 3;

type Value = string | undefined | Value[] | { [key: string]: Value } | Translated;
/** Text made by t(): the keys it can come from. */
class Translated {
  readonly keys: string[];
  constructor(keys: string[]) {
    this.keys = keys;
  }
}

type TranslateCall = ts.CallExpression & { readonly expression: ts.Identifier };

type Component = { fn: ts.FunctionLikeDeclaration; module: Module };

interface Module {
  file: string;
  source: ts.SourceFile;
  functions: Map<string, ts.FunctionLikeDeclaration>;
  constants: Map<string, ts.Expression>;
  imports: Map<string, { from: string; name: string }>;
  /** Components under a second name: `export default Name` or `memo(Name)`. */
  aliases: Map<string, string>;
}

interface Scope {
  module: Module;
  names: Map<string, Value>;
  locals: Map<string, ts.Expression>;
  page: string;
  group?: string;
  /** Whose contents the text met now belongs to. */
  into: SettingEntry;
}

const isFunction = (node: ts.Node | undefined): node is ts.ArrowFunction | ts.FunctionExpression =>
  node !== undefined && (ts.isArrowFunction(node) || ts.isFunctionExpression(node));

/** The component inside `memo(...)` or `forwardRef(...)`, or the expression as it is. */
const unwrapped = (node: ts.Expression): ts.Expression =>
  ts.isCallExpression(node) && /(^|\.)(memo|forwardRef)$/.test(node.expression.getText()) && node.arguments[0] ? unwrapped(node.arguments[0]) : node;

/** `unreadable` lists the rows whose name is built with t() in a way this cannot follow. */
export function readSettingsRows(entryFile: string): { entries: SettingEntry[]; files: string[]; unreadable: string[] } {
  const modules = new Map<string, Module>();
  const entries: SettingEntry[] = [];
  const unreadable = new Set<string>();
  const open: ts.Node[] = [];

  function load(file: string): Module {
    const known = modules.get(file);
    if (known) return known;
    const source = ts.createSourceFile(file, readFileSync(file, "utf8"), ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
    const module: Module = { file, source, functions: new Map(), constants: new Map(), imports: new Map(), aliases: new Map() };
    modules.set(file, module);
    const name = (as: string, expression: ts.Expression) => {
      const inner = unwrapped(expression);
      if (isFunction(inner)) module.functions.set(as, inner);
      else if (ts.isIdentifier(inner)) module.aliases.set(as, inner.text);
      return isFunction(inner) || inner !== expression;
    };
    for (const statement of source.statements) {
      if (ts.isFunctionDeclaration(statement)) {
        const isDefault = statement.modifiers?.some((modifier) => modifier.kind === ts.SyntaxKind.DefaultKeyword);
        if (isDefault) module.functions.set("default", statement);
        if (statement.name) module.functions.set(statement.name.text, statement);
      } else if (ts.isVariableStatement(statement)) {
        for (const declaration of statement.declarationList.declarations) {
          if (!ts.isIdentifier(declaration.name) || !declaration.initializer) continue;
          if (!name(declaration.name.text, declaration.initializer)) module.constants.set(declaration.name.text, declaration.initializer);
        }
      } else if (ts.isImportDeclaration(statement) && ts.isStringLiteral(statement.moduleSpecifier)) {
        const from = resolve(file, statement.moduleSpecifier.text);
        const clause = statement.importClause;
        if (!from || !clause || clause.isTypeOnly) continue;
        if (clause.name) module.imports.set(clause.name.text, { from, name: "default" });
        if (clause.namedBindings && ts.isNamedImports(clause.namedBindings))
          for (const element of clause.namedBindings.elements)
            module.imports.set(element.name.text, { from, name: (element.propertyName ?? element.name).text });
      } else if (ts.isExportAssignment(statement)) {
        name("default", statement.expression);
      } else if (ts.isExportDeclaration(statement) && statement.moduleSpecifier && ts.isStringLiteral(statement.moduleSpecifier)) {
        const from = resolve(file, statement.moduleSpecifier.text);
        if (from && statement.exportClause && ts.isNamedExports(statement.exportClause))
          for (const element of statement.exportClause.elements)
            module.imports.set(element.name.text, { from, name: (element.propertyName ?? element.name).text });
      }
    }
    return module;
  }

  function resolve(file: string, specifier: string): string | null {
    if (!specifier.startsWith(".")) return null;
    const base = path.resolve(path.dirname(file), specifier);
    return [`${base}.tsx`, `${base}.ts`, path.join(base, "index.tsx"), path.join(base, "index.ts")].find((candidate) => existsSync(candidate)) ?? null;
  }

  function findFunction(module: Module, name: string): Component | null {
    const own = module.functions.get(name);
    if (own) return { fn: own, module };
    const alias = module.aliases.get(name);
    if (alias && alias !== name) return findFunction(module, alias);
    const imported = module.imports.get(name);
    return imported ? findFunction(load(imported.from), imported.name) : null;
  }

  /** What an expression is worth when that can be read without running anything. */
  function evaluate(node: ts.Expression | undefined, scope: Scope, depth = 0): Value {
    if (!node || depth > 24) return undefined;
    const next = (expression: ts.Expression | undefined) => evaluate(expression, scope, depth + 1);
    if (ts.isStringLiteralLike(node)) return node.text;
    if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node) || ts.isSatisfiesExpression(node) || ts.isNonNullExpression(node))
      return next(node.expression);
    if (ts.isIdentifier(node)) {
      if (scope.names.has(node.text)) return scope.names.get(node.text);
      const local = scope.locals.get(node.text);
      if (local) return next(local);
      return constant(scope.module, node.text, depth);
    }
    if (ts.isArrayLiteralExpression(node)) return node.elements.map((element) => next(element));
    if (ts.isObjectLiteralExpression(node)) {
      const properties: { [key: string]: Value } = {};
      for (const property of node.properties)
        if (ts.isPropertyAssignment(property)) properties[property.name.getText().replace(/["']/g, "")] = next(property.initializer);
      return properties;
    }
    if (ts.isPropertyAccessExpression(node)) return member(next(node.expression), node.name.text);
    if (ts.isElementAccessExpression(node)) {
      const key = next(node.argumentExpression);
      return typeof key === "string" ? member(next(node.expression), key) : undefined;
    }
    const keys = keysOf(node, scope, depth);
    return keys.length ? new Translated(keys) : undefined;
  }

  function constant(module: Module, name: string, depth: number): Value {
    const own = module.constants.get(name);
    if (own) return evaluate(own, emptyScope(module), depth + 1);
    const imported = module.imports.get(name);
    return imported ? constant(load(imported.from), imported.name, depth) : undefined;
  }

  const member = (value: Value, key: string): Value =>
    value && typeof value === "object" && !Array.isArray(value) && !(value instanceof Translated) ? value[key] : undefined;

  const isTranslateCall = (node: ts.Node): node is TranslateCall =>
    ts.isCallExpression(node) && ts.isIdentifier(node.expression) && node.expression.text === "t" && node.arguments.length === 1;

  /** Every translation key an expression can show, in source order. */
  function keysOf(node: ts.Node, scope: Scope, depth = 0): string[] {
    const keys: string[] = [];
    const visit = (child: ts.Node) => {
      if (isTranslateCall(child)) {
        const argument = child.arguments[0];
        const choices = ts.isConditionalExpression(argument) ? [argument.whenTrue, argument.whenFalse] : [argument];
        for (const choice of choices) {
          const key = evaluate(choice, scope, depth + 1);
          if (typeof key === "string") keys.push(key);
        }
        return;
      }
      if (ts.isIdentifier(child) && !ts.isPropertyAccessExpression(child.parent)) {
        const value = depth > 24 ? undefined : evaluate(child, scope, depth + 1);
        if (value instanceof Translated) keys.push(...value.keys);
        return;
      }
      ts.forEachChild(child, visit);
    };
    visit(node);
    return [...new Set(keys)];
  }

  const emptyScope = (module: Module): Scope => ({
    module,
    names: new Map(),
    locals: new Map(),
    page: "",
    into: { page: "", kind: "page", contents: [] },
  });

  function attribute(element: ts.JsxOpeningLikeElement, name: string): ts.Expression | undefined {
    for (const property of element.attributes.properties) {
      if (!ts.isJsxAttribute(property) || property.name.getText() !== name) continue;
      const value = property.initializer;
      if (value && ts.isJsxExpression(value)) return value.expression;
      if (value && ts.isStringLiteral(value)) return value;
    }
    return undefined;
  }

  /** The names a row can have. None when it is the user's own data, like a model or a project. */
  function labelsOf(element: ts.JsxOpeningLikeElement, attributeName: string, scope: Scope): string[] {
    const expression = attribute(element, attributeName);
    return expression ? [...new Set(namesIn(expression, scope))].filter((key) => !NOT_SETTINGS.has(key)) : [];
  }

  function namesIn(expression: ts.Expression, scope: Scope): string[] {
    if (ts.isParenthesizedExpression(expression)) return namesIn(expression.expression, scope);
    if (ts.isConditionalExpression(expression)) return [...namesIn(expression.whenTrue, scope), ...namesIn(expression.whenFalse, scope)];
    const keys = keysOf(expression, scope);
    if (!keys.length && saysText(expression, scope)) {
      const { line } = scope.module.source.getLineAndCharacterOfPosition(expression.getStart());
      unreadable.add(`${scope.module.file}:${line + 1}`);
    }
    // "Everything: Daily limit" is one name in front of another; the last one says what the row sets.
    return isTranslateCall(expression) ? keys : keys.slice(-1);
  }

  /** Whether a name is built with t(), here or in the constant it comes from. */
  function saysText(expression: ts.Expression, scope: Scope): boolean {
    const local = ts.isIdentifier(expression) ? scope.locals.get(expression.text) : undefined;
    return /\bt\(/.test((local ?? expression).getText());
  }

  /** Only a fixed sentence describes a setting. A status line says what is happening now. */
  function descriptionOf(element: ts.JsxOpeningLikeElement, scope: Scope): string | undefined {
    const expression = attribute(element, "description");
    if (!expression) return undefined;
    const keys = keysOf(expression, scope);
    return isTranslateCall(expression) ? keys[0] : keys.find((key) => /(Hint|Help)$/.test(key));
  }

  function add(entry: SettingEntry): SettingEntry {
    const same = entries.find((other) => other.page === entry.page && other.kind !== "page" && other.label === entry.label);
    if (!same) {
      entries.push(entry);
      return entry;
    }
    // A card named after its only row is that row.
    if (entry.kind === "row") same.kind = "row";
    same.group ??= entry.group;
    same.description ??= entry.description;
    return same;
  }

  function walkElement(element: ts.JsxOpeningLikeElement, children: readonly ts.Node[], scope: Scope) {
    const tag = element.tagName.getText();
    if (/Dialog$/.test(tag)) return;

    let inner = scope;
    if (tag === "Page") {
      scope.into.description ??= descriptionOf(element, scope);
    } else if (tag === "Group") {
      for (const label of labelsOf(element, "title", scope)) {
        const entry = add({ page: scope.page, kind: "group", label, group: scope.group, description: descriptionOf(element, scope), contents: [] });
        inner = { ...scope, group: label, into: entry };
      }
    } else if (tag === "Row" || (/^[a-z]/.test(tag) && attribute(element, "data-setting"))) {
      for (const label of labelsOf(element, tag === "Row" ? "label" : "data-setting", scope)) {
        const group = scope.group === label ? undefined : scope.group;
        const entry = add({ page: scope.page, kind: "row", label, group, description: descriptionOf(element, scope), contents: [] });
        inner = { ...scope, into: entry };
      }
    } else if (/^[A-Z]/.test(tag)) {
      const component = findFunction(scope.module, tag);
      if (component && !/[\\/]app[\\/]src[\\/](ui|settings[\\/]Controls)[\\/.]/.test(component.module.file)) {
        const props = new Map<string, Value>();
        for (const property of element.attributes.properties)
          if (ts.isJsxAttribute(property)) props.set(property.name.getText(), evaluate(attribute(element, property.name.getText()), scope));
        enter(component, props, scope);
      }
    }

    for (const property of element.attributes.properties)
      if (ts.isJsxAttribute(property) && !/^(on[A-Z]|label$|title$|description$|key$)/.test(property.name.getText()) && property.initializer)
        walk(property.initializer, inner);
    for (const child of children) walk(child, inner);
  }

  /** Walks a component or a helper with what it was given, once per place it is used. */
  function enter({ fn, module }: Component, given: Map<string, Value> | Value[], scope: Scope) {
    if (!fn.body || open.includes(fn)) return;
    const names = new Map<string, Value>();
    fn.parameters.forEach((parameter, index) => {
      if (Array.isArray(given)) {
        if (ts.isIdentifier(parameter.name)) names.set(parameter.name.text, given[index]);
      } else if (index === 0 && ts.isObjectBindingPattern(parameter.name)) {
        for (const element of parameter.name.elements)
          if (ts.isIdentifier(element.name)) names.set(element.name.text, given.get((element.propertyName ?? element.name).getText()));
      }
    });
    const locals = new Map(module === scope.module && Array.isArray(given) ? scope.locals : []);
    if (module === scope.module && Array.isArray(given)) for (const [name, value] of scope.names) if (!names.has(name)) names.set(name, value);
    open.push(fn);
    walk(fn.body, { ...scope, module, names, locals });
    open.pop();
  }

  function walk(node: ts.Node, scope: Scope): void {
    if (ts.isJsxElement(node)) return walkElement(node.openingElement, node.children, scope);
    if (ts.isJsxSelfClosingElement(node)) return walkElement(node, [], scope);
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) {
      scope.locals.set(node.name.text, node.initializer);
      if (isFunction(node.initializer)) return;
    }
    // A handler or an effect runs later, so its words are not on the page.
    if (ts.isFunctionDeclaration(node) || ts.isFunctionExpression(node)) return;
    if (ts.isCallExpression(node)) return walkCall(node, scope);
    ts.forEachChild(node, (child) => walk(child, scope));
  }

  function walkCall(node: ts.CallExpression, scope: Scope): void {
    if (isTranslateCall(node)) {
      scope.into.contents.push(...keysOf(node, scope));
      return;
    }
    const callee = node.expression;
    if (ts.isIdentifier(callee)) {
      if (/^use[A-Z]|^set[A-Z]/.test(callee.text)) return;
      const local = scope.locals.get(callee.text);
      const target = isFunction(local) ? { fn: local, module: scope.module } : findFunction(scope.module, callee.text);
      if (target) return enter(target, node.arguments.map((argument) => evaluate(argument, scope)), scope);
    }
    if (ts.isPropertyAccessExpression(callee) && callee.name.text === "map" && isFunction(node.arguments[0])) {
      const list = evaluate(callee.expression, scope);
      const each = { fn: node.arguments[0], module: scope.module };
      for (const item of Array.isArray(list) && list.length ? list : [undefined]) enter(each, [item], scope);
      return walk(callee.expression, scope);
    }
    ts.forEachChild(node, (child) => walk(child, scope));
  }

  const settingsPage = load(entryFile);
  const visitPages = (node: ts.Node) => {
    if (
      ts.isBinaryExpression(node) &&
      node.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken &&
      ts.isBinaryExpression(node.left) &&
      node.left.left.getText() === "tab" &&
      ts.isStringLiteral(node.left.right)
    ) {
      const page = node.left.right.text;
      const entry: SettingEntry = { page, kind: "page", contents: [] };
      entries.push(entry);
      return walk(node.right, { ...emptyScope(settingsPage), page, into: entry });
    }
    ts.forEachChild(node, visitPages);
  };
  visitPages(settingsPage.source);

  const uses = new Map<string, number>();
  for (const entry of entries) {
    entry.contents = [...new Set(entry.contents)].filter((key) => key !== entry.label && key !== entry.description);
    for (const key of entry.contents) uses.set(key, (uses.get(key) ?? 0) + 1);
  }
  for (const entry of entries) entry.contents = entry.contents.filter((key) => (uses.get(key) ?? 0) <= COMMON);
  return { entries, files: [...modules.keys()], unreadable: [...unreadable] };
}
