import { createContext } from "react";

/** Whether the message a reply answers asks for code. Plain HTML is then an example to read or copy, and not drawn. */
export const AsksForCodeContext = createContext(false);

/** Only the start of a message is read: what follows is mostly pasted text. */
const READ_CHARS = 4000;

/** "Use HTML" alone asks for a drawing, so the word by itself is none of these. In the languages of the app. */
const CODE_WORDS = [
  // A tag or a block of code in the question itself.
  "</?[a-z][\\w-]*(?:\\s[^<>]*)?>|```",
  "(?:html|css|source|the|example|sample)[- ]code|code (?:snippet|block|example|sample)s?|as code|snippets?|markup|boilerplate|html (?:tag|element|attribute|syntax)s?",
  "(?:give|show|send|write|need|want|see|get)(?: me| us)?(?: the| some| a)? code",
  "(?:how (?:do|does|can|could|would|should|to)|what (?:is|are|does)|explain|teach|learn) [^.!?\\n]{0,120}html",
  "copy[- ](?:and[- ])?paste|paste|to copy|(?:my|our) (?:web ?site|web ?page|site|blog)",
  "code (?:html|source)|extraits? de code|balises?|(?:donne|montre|écris|veux|voir)(?:[- ]moi)? (?:le|du|un) code|(?:comment|explique|apprends?)(?:[- ]moi)? [^.!?\\n]{0,120}html|copier|coller|(?:mon|notre) (?:site|blog)",
  "código (?:html|fuente)|etiquetas? html|(?:dame|muéstrame|escribe|quiero|ver) (?:el |un )?código|(?:cómo|explica|explícame|aprender) [^.!?\\n]{0,120}html|copiar|pegar|(?:mi|nuestro|nuestra) (?:sitio|web|página|blog)",
  "(?:html|исходн\\p{L}+)[- ]код\\p{L}*|код\\p{L}* html|тег\\p{L}*|(?:дай|покажи|напиши|нужен)(?:те)?(?: мне)? код|(?:как|объясни\\p{L}*|научи\\p{L}*) [^.!?\\n]{0,120}html|скопир\\p{L}+|вставить|(?:мо|наш)\\p{L}* (?:сайт|блог)\\p{L}*",
];
const ASKS_FOR_CODE = new RegExp(`(?<![\\p{L}\\d])(?:${CODE_WORDS.join("|")})(?![\\p{L}\\d])`, "iu");

export const asksForCode = (message: string): boolean => ASKS_FOR_CODE.test(message.slice(0, READ_CHARS));
