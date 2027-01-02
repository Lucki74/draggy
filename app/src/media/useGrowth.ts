import { useLayoutEffect, useRef, type RefObject } from "react";
import { LEAVE_MS, prefersStill } from "./presence";

const GROW_MS = 320;
const EASE_OUT = "cubic-bezier(0.23, 1, 0.32, 1)";

/** What the opener shows of the picture, as a transform and a crop of the picture where it ends up. */
function thumbnailFrame(thumbnail: Element, full: DOMRect): Keyframe {
  const small = thumbnail.getBoundingClientRect();
  // Thumbnails cover their box, so the larger scale is theirs and the rest of the picture is cut away.
  const scale = Math.max(small.width / full.width, small.height / full.height);
  const x = small.left + small.width / 2 - full.left - full.width / 2;
  const y = small.top + small.height / 2 - full.top - full.height / 2;
  const cutX = (full.width - small.width / scale) / 2;
  const cutY = (full.height - small.height / scale) / 2;
  return { transform: `translate(${x}px, ${y}px) scale(${scale})`, clipPath: `inset(${cutY}px ${cutX}px)` };
}

/** Grows the picture out of its thumbnail and shrinks it back. Closed or opened halfway, it turns around where it
 * is. `ready` says the box has its size. The thumbnail is out of sight meanwhile, so one copy is ever seen. */
export function useGrowth(boxRef: RefObject<HTMLElement | null>, opener: HTMLElement | null, ready: boolean, leaving: boolean) {
  const growth = useRef<Animation | null>(null);

  useLayoutEffect(() => {
    const thumbnail = opener?.querySelector("img");
    if (!thumbnail) return;
    // Not visibility, which would keep the opener from taking the focus back.
    thumbnail.style.opacity = "0";
    return () => {
      thumbnail.style.opacity = "";
    };
  }, [opener]);

  useLayoutEffect(() => {
    const box = boxRef.current;
    const thumbnail = opener?.querySelector("img");
    if (!box?.animate || !ready || !thumbnail?.isConnected || prefersStill()) return;
    if (!growth.current || growth.current.playState === "idle") {
      // Grown already: the reader stepped to another picture and came back.
      if (growth.current && !leaving) return;
      const full = box.getBoundingClientRect();
      if (!full.width || !full.height) return;
      const rest = { transform: "none", clipPath: "inset(0)" };
      const animation = box.animate([thumbnailFrame(thumbnail, full), rest], { duration: GROW_MS, easing: EASE_OUT, fill: "both" });
      // At rest it goes, since its crop would cut a picture that is zoomed in.
      animation.onfinish = () => {
        if (animation.playbackRate > 0) animation.cancel();
      };
      if (leaving) animation.currentTime = GROW_MS;
      growth.current = animation;
    }
    growth.current.playbackRate = leaving ? -GROW_MS / LEAVE_MS : 1;
    growth.current.play();
  }, [boxRef, opener, ready, leaving]);
}
