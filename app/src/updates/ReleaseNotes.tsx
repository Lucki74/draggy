import ReactMarkdown from "react-markdown";
import { MARKDOWN_COMPONENTS, REHYPE_PLUGINS, REMARK_PLUGINS } from "../chat/markdown";

/** What changed in the build on offer, as the release's own Markdown. */
export function ReleaseNotes({ notes, t }: { notes: string; t: (key: string) => string }) {
  return (
    <section aria-label={t("whatsNew")}>
      <h3 className="text-xs font-medium text-text-secondary">{t("whatsNew")}</h3>
      <div className="mt-1.5 text-[0.8125rem] leading-relaxed text-text-secondary [&_li+li]:mt-1 [&_p]:font-medium [&_p]:text-text-primary [&_p+ul]:mt-1 [&_ul]:list-disc [&_ul]:ps-[18px] [&_ul+p]:mt-3">
        <ReactMarkdown remarkPlugins={REMARK_PLUGINS as never} rehypePlugins={REHYPE_PLUGINS} components={MARKDOWN_COMPONENTS as never}>
          {notes.trim()}
        </ReactMarkdown>
      </div>
    </section>
  );
}
