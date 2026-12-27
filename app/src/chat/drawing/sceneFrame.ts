import LOOK from "./sceneLook.css?raw";

/** What a page with an `<a-scene>` needs in each of its frames, so that the scene has the same place in all of them.
 * The engine is loaded only when there is a scene to draw. */

/** A scene that fills the window of the chat would leave no room for what is said about it. */
const TALLEST_PX = 560;
const TALLEST_SHARE = 0.7;

export const hasScene = (html: string): boolean => /<a-scene[\s>]/i.test(html);

export const sceneCss = (): string => `html{--scene-most:${Math.round(Math.min(TALLEST_PX, window.innerHeight * TALLEST_SHARE))}px}\n${LOOK}`;
