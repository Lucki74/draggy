/** Shortcuts are written once as "Mod+Shift+P": Mod is Command on macOS and Ctrl elsewhere,
 * for the handler that reads the key and for the label that shows it. */

/** True on macOS, where Ctrl keeps the system's text keys (⌃A, ⌃E, ⌃K) and the app's keys take Command. */
export function onMac(): boolean {
  return typeof navigator !== "undefined" && /Macintosh|Mac OS X/i.test(navigator.userAgent);
}

/** Whether the app's modifier is held: Command alone on macOS, Ctrl or the Windows key elsewhere as before. */
export function modHeld(event: Pick<KeyboardEvent, "ctrlKey" | "metaKey">, mac = onMac()): boolean {
  return mac ? event.metaKey && !event.ctrlKey : event.ctrlKey || event.metaKey;
}

/** The pressed key in lower case. Option on macOS types another character (⌥B is ∫), so there the key's place counts. */
export function pressedKey(event: Pick<KeyboardEvent, "key" | "code" | "altKey">, mac = onMac()): string {
  if (mac && event.altKey && /^Key[A-Z]$/.test(event.code)) return event.code.slice(3).toLowerCase();
  return event.key.toLowerCase();
}

/** The Latin letter of a key. A Cyrillic layout has none and WebKitGTK gives its keys no key code, so there the place counts.
 * Dvorak has signs such as the comma where others have letters, and a sign is no letter. */
export function letterKey(event: Pick<KeyboardEvent, "key" | "code">): string {
  if (/^[\x20-\x7e]$/.test(event.key)) return /[a-z]/i.test(event.key) ? event.key.toLowerCase() : "";
  return /^Key([A-Z])$/.exec(event.code)?.[1].toLowerCase() ?? "";
}

/** What a key stands for in a shortcut: its letter as `letterKey` reads it, or its sign. A Cyrillic layout has a letter on the comma. */
export function shortcutKey(event: Pick<KeyboardEvent, "key" | "code">): string {
  if (event.code === "Comma" && /^[^\x20-\x7e]$/.test(event.key)) return ",";
  return letterKey(event) || event.key;
}

/** Whether a key is Tab, also with Shift, for which WebKitGTK gives a key code and no name. */
export function isTab(event: Pick<KeyboardEvent, "key" | "keyCode">): boolean {
  return event.key === "Tab" || (event.key === "Unidentified" && event.keyCode === 9);
}

/** An IME confirms its candidate with Enter, which WebKit sends as key code 229; that key is the IME's, not the app's. */
export function composing(event: { keyCode: number; isComposing?: boolean; nativeEvent?: { isComposing: boolean } }): boolean {
  return Boolean(event.isComposing || event.nativeEvent?.isComposing) || event.keyCode === 229;
}

const MAC_SYMBOLS: Record<string, string> = { Ctrl: "⌃", Alt: "⌥", Shift: "⇧", Mod: "⌘", Enter: "↩", Tab: "⇥", Del: "⌦" };

/** A shortcut as this system writes it: ⇧⌘P on macOS, in Apple's modifier order, and Ctrl+Shift+P elsewhere. */
export function keyLabel(combo: string, mac = onMac()): string {
  const parts = combo.split("+");
  if (!mac) return parts.map((part) => (part === "Mod" ? "Ctrl" : part)).join("+");
  const key = parts.pop() ?? "";
  const modifiers = ["Ctrl", "Alt", "Shift", "Mod"].filter((name) => parts.includes(name));
  return [...modifiers, key].map((part) => MAC_SYMBOLS[part] ?? part).join("");
}
