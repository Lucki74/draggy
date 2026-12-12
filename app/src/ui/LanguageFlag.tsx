import { useId } from "react";
import type { Language } from "../types";

/** A small flag for each app language. Drawn here, since Windows has no flag emoji. */
export function LanguageFlag({ language }: { language: Language }) {
  const clip = useId();
  return (
    <svg
      aria-hidden="true"
      viewBox={language === "en" ? "0 0 60 30" : "0 0 3 2"}
      preserveAspectRatio="xMidYMid slice"
      className="h-3 w-[1.125rem] flex-shrink-0 rounded-[2px] shadow-[0_0_0_1px_var(--rule-control)]"
    >
      {language === "en" && (
        <>
          <clipPath id={clip}>
            <path d="M30,15 h30 v15 z v15 h-30 z h-30 v-15 z v-15 h30 z" />
          </clipPath>
          <rect width="60" height="30" fill="#012169" />
          <path d="M0,0 L60,30 M60,0 L0,30" stroke="#fff" strokeWidth="6" />
          <path d="M0,0 L60,30 M60,0 L0,30" clipPath={`url(#${clip})`} stroke="#C8102E" strokeWidth="4" />
          <path d="M30,0 v30 M0,15 h60" stroke="#fff" strokeWidth="10" />
          <path d="M30,0 v30 M0,15 h60" stroke="#C8102E" strokeWidth="6" />
        </>
      )}
      {language === "fr" && (
        <>
          <rect width="1" height="2" fill="#002654" />
          <rect x="1" width="1" height="2" fill="#fff" />
          <rect x="2" width="1" height="2" fill="#CE1126" />
        </>
      )}
      {language === "es" && (
        <>
          <rect width="3" height="2" fill="#AA151B" />
          <rect y="0.5" width="3" height="1" fill="#F1BF00" />
        </>
      )}
      {language === "ru" && (
        <>
          <rect width="3" height="2" fill="#fff" />
          <rect y="0.667" width="3" height="0.667" fill="#0039A6" />
          <rect y="1.333" width="3" height="0.667" fill="#D52B1E" />
        </>
      )}
    </svg>
  );
}
