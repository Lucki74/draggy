// Escaping shared by the build's page parts.

/**
 * For text that goes into an attribute, the <title> or a <meta>. Locale strings are written in raw, so a
 * quote or an ampersand in a translation must not end the attribute early. Escape once, at the point of use.
 */
export const escapeAttr = (text) =>
  String(text).replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
