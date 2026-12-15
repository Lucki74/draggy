import type { AnchorHTMLAttributes } from "react";
import { openExternal } from "../platform/externalLinks";

/** A link that opens in the system browser. No script sends new-window links there any more, so each one
 * goes through the opener itself. */
export function ExternalLink({ href, onClick, ...rest }: AnchorHTMLAttributes<HTMLAnchorElement> & { href: string }) {
  return (
    <a
      {...rest}
      href={href}
      rel="noreferrer"
      onClick={(event) => {
        onClick?.(event);
        event.preventDefault();
        openExternal(href);
      }}
    />
  );
}
export default ExternalLink;
