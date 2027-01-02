import ReactMarkdown from "react-markdown";
import { MARKDOWN_COMPONENTS, REHYPE_PLUGINS, REMARK_PLUGINS } from "../../chat/markdown";
import { AttachedPicture } from "../../chat/MediaLink";
import { VideoTurnCard } from "../../chat/VideoAttachment";
import { MediaProvider } from "../../media/MediaProvider";
import { videoItem, type MediaItem } from "../../media/mediaItem";
import { ChatMediaContext } from "../../media/openMedia";
import { translations } from "../../translations";
import type { VideoRef } from "../../types";

const t = (key: string) => translations.en[key] || key;
const svg = (body: string, size = 'width="1600" height="1000"') =>
  `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1600 1000" ${size}>${body}</svg>`)}`;

const HARBOUR = svg(
  '<defs><linearGradient id="sky" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#28415f"/><stop offset="1" stop-color="#e8a56a"/></linearGradient></defs><rect width="1600" height="1000" fill="url(#sky)"/><circle cx="1130" cy="560" r="80" fill="#fbe3b2"/><path d="M0 640h1600v360H0z" fill="#1d3247"/><path d="M0 650l260-190 210 150 260-250 330 290z" fill="#22303d"/><path d="M700 790h330l-60 80H760zM850 780V520l150 260z" fill="#f1ece2"/>',
);
const PLANE = svg(
  '<rect width="1600" height="1000" fill="#f4f6f8"/><g fill="#2f5d8c"><path d="M760 170c20-60 60-60 80 0v230l480 230v90l-480-130v190l130 90v60l-170-40-170 40v-60l130-90V590L280 720v-90l480-230z"/></g>',
  "",
);

/** One second of a quiet tone, so the player has something real to play. */
function tone(): string {
  const rate = 8000;
  const samples = String.fromCharCode(...Array.from({ length: rate }, (_, at) => 128 + Math.round(30 * Math.sin((at * 2 * Math.PI * 440) / rate))));
  const number = (value: number, bytes: number) => Array.from({ length: bytes }, (_, at) => String.fromCharCode((value >> (8 * at)) & 255)).join("");
  const format = number(16, 4) + number(1, 2) + number(1, 2) + number(rate, 4) + number(rate, 4) + number(1, 2) + number(8, 2);
  return `data:audio/wav;base64,${btoa(`RIFF${number(36 + rate, 4)}WAVEfmt ${format}data${number(rate, 4)}${samples}`)}`;
}

const inProject = (kind: MediaItem["kind"], name: string, dataUrl: string): MediaItem => ({
  kind,
  name,
  source: { from: "project", workspaceId: "gallery", path: `/plans/${name}`, dataUrl },
});
// Not in the store, so opening it shows what an unplayable file looks like.
const LOST: VideoRef = { kind: "video", hash: "0".repeat(64), name: "take-off.mp4", meta: null };
const PHOTO: MediaItem = { kind: "image", name: "harbour.png", source: { from: "inline", dataUrl: HARBOUR } };
const CHAT = [PHOTO, videoItem(LOST), inProject("image", "plane.svg", PLANE), inProject("audio", "radio-check.wav", tone())];
const ANSWER = "I drew the glider in [plane.svg](plane.svg) and cut the radio call out as [radio-check.wav](radio-check.wav).\n\n![Glider, seen from above](plane.svg)";

/** Every way a chat shows media: a sent picture and video, links in an answer and a picture placed in it. */
export function MediaPreview() {
  return (
    <MediaProvider workspaceId="gallery" notify={() => {}}>
      <ChatMediaContext.Provider value={() => CHAT}>
        <div className="mx-auto max-w-[var(--chat-column)] space-y-6 p-6">
          <div className="flex justify-end gap-2">
            <AttachedPicture item={PHOTO} className="h-40 w-40" />
            <VideoTurnCard video={LOST} t={t} />
          </div>
          <div className="markdown-body leading-6">
            <ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={MARKDOWN_COMPONENTS}>
              {ANSWER}
            </ReactMarkdown>
          </div>
        </div>
      </ChatMediaContext.Provider>
    </MediaProvider>
  );
}
