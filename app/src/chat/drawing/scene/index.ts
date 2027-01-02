import { veilWalls } from "./appearance";
import { aim, type CameraState, createCamera, followRoom } from "./camera";
import { createPalette } from "./colors";
import { createHand, type Hand } from "./hand";
import { createLabels } from "./labels";
import { lightOf } from "./light";
import { EMPTY, OWN } from "./marks";
import { followControls, isAnyRunning, isBehindControls } from "./motion";
import { placeShapes, standOnGround } from "./placing";
import { createPointing } from "./pointing";
import { createReader } from "./reading";
import { measureRoom } from "./rooms";
import { createShow, motionSpeed, shareOf } from "./show";
import { isDrawn } from "./shape";
import { skyLook } from "./sky";
import { createStage } from "./stage";
import { createSurface } from "./surface";

/** 3D from markup: `<a-scene>` with `<a-box>`, `<a-sphere>` and the others inside, in A-Frame's names. It reads elements and
 * never runs anything from them, so the app uses it on a draft, tag by tag. The finished page uses the same. */

/** Where a scene is, as plain JSON, so that another copy of it can go on from there. */
export interface SceneState extends CameraState {
  drift: number;
  lit: number;
  /** The shapes that have arrived. */
  keys: string[];
}

export interface SceneOptions {
  /** An empty element that gets the picture, or the `<a-scene>` itself. */
  host: HTMLElement;
  /** Inside this element the colours of the reply are looked up. */
  colours?: HTMLElement;
  isStill: boolean;
  /** Whether the light comes on softly, also when nothing else moves. */
  lightComes?: boolean;
  /** Where another copy of this scene was left. */
  state?: SceneState | null;
  /** Tests draw at times of their own, and give a picture any time it needs. In milliseconds. */
  requestFrame?: (draw: (time: number) => void) => void;
  patience?: number;
}

export interface Scene {
  /** Reads the elements of an `<a-scene>`. `isWriting` while its text still arrives. */
  read(element: Element, isWriting: boolean): void;
  /** Milliseconds until the last shape has arrived. */
  waiting(): number;
  state(): SceneState;
  /** Stops where it is. Another copy goes on. */
  hold(): void;
  /** Shows what another copy showed last, and waits, for that one still lies over it. */
  takeOver(state: SceneState): void;
  /** Goes on, and the light comes on. */
  begin(): void;
  /** Shows it complete and at rest at once, for a reply that is only opened again. */
  stand(): void;
  /** Lets people turn it and click on it. */
  listen(): void;
  /** The theme has changed. */
  repaint(): void;
  end(): void;
}

const ROOM_LOOK = "position:absolute;inset:0;overflow:hidden;border-radius:inherit;touch-action:pan-y;cursor:grab;outline-offset:-2px";
const LABELS_LOOK = "position:absolute;inset:0;pointer-events:none;font-size:.8125rem;line-height:1.3;color:var(--text)";
/** One that is only scrolled past opens no context. */
const LONGER_THAN_PASSING = 200;
const LONGEST_DESCRIPTION = 2000;
/** In milliseconds. A longer time between two pictures is a pause, or a computer that is much too slow. */
const LONGEST_PICTURE = 400;
/** A slider or a switch of the page may move something in the scene. What people write in other fields does not. */
const CONTROL_EVENTS = ["input", "change"];

export function createScene({ host, colours = host, isStill, lightComes = !isStill, state: from = null, requestFrame, patience }: SceneOptions): Scene {
  const { ownerDocument: document } = host;
  const view = document.defaultView as Window & typeof globalThis;
  const schedule = requestFrame ?? view.requestAnimationFrame.bind(view);
  const [room, layer, probe] = ["div", "div", "i"].map((name) => {
    const element = document.createElement(name);
    element.setAttribute(OWN, "");
    return element;
  });
  room.style.cssText = ROOM_LOOK;
  layer.style.cssText = LABELS_LOOK;
  layer.setAttribute("aria-hidden", "true");
  probe.style.display = "none";
  if (view.getComputedStyle(host).position === "static") host.style.position = "relative";
  room.append(layer);
  /** A script that writes the inside of its scene anew takes these out, or leaves a copy of them behind. */
  const putIn = () => {
    for (const child of [...host.children]) if (child.getAttribute(OWN) === "" && child !== room && child !== probe) child.remove();
    if (probe.parentNode !== colours) colours.append(probe);
    if (room.parentNode !== host) host.append(room);
  };
  putIn();

  let isAsked = false;
  let isSeen = true;
  let hasReported = false;
  let isStopped = false;
  let isWaiting = false;
  /** Something changed while nobody could see it. */
  let isMissed = true;
  /** The time of the last picture, or 0 when it came to rest or out of view after it. */
  let timeBefore = 0;
  let slowPictures = 0;
  let pace = 0.07;
  let daylight: number | null = null;
  let isPlaced = false;

  /** Runs while it has come back into view and may only be scrolled past. */
  let passing: number | null = null;
  const isDrawing = () => isSeen && passing === null;

  const wake = () => {
    if (!isDrawing()) isMissed = true;
    if (isAsked || !isDrawing() || isStopped) return;
    isAsked = true;
    schedule((time) => {
      isAsked = false;
      step(time);
    });
  };

  const followPage = () => {
    if (isBehindControls(stage)) wake();
  };

  const stage = createStage({ view, palette: createPalette(view, probe), isStill, wake });
  const camera = createCamera(isStill);
  const show = createShow(stage, camera, lightComes);
  const reader = createReader(stage);
  const surface = createSurface(stage, room, patience);
  const labels = createLabels(stage, layer);
  let hand: Hand | null = null;

  const draw = (isMoving: boolean) => {
    [stage.width, stage.height] = [room.clientWidth, room.clientHeight];
    if (!stage.width || !stage.height) return;
    placeShapes(stage);
    const seen = aim(camera, stage, pace);
    const isVeiling = veilWalls(stage, pace);
    const light = lightOf(stage, daylight);
    daylight = light.daylight;
    const { palette } = stage;
    surface.paint(
      {
        camera: { radius: camera.radius, center: camera.center ?? stage.room.center, view: seen },
        light,
        lit: motionSpeed(show),
        floorRun: show.floorRun,
        floorLines: show.floorLines,
        accent: palette.toneOf("var(--accent)"),
        floorColor: palette.toneOf(sky.text ?? "var(--text)"),
      },
      isMoving,
      slowPictures > 0,
    );
    labels.update(isMoving || isVeiling);
  };

  /** The first time there is something to see, the camera stands right at once. */
  const placeCamera = () => {
    if (isPlaced) return;
    isPlaced = stage.room.slices.length > 0;
    camera.center = stage.room.center;
    camera.radius = stage.room.radius;
    camera.fit = null;
  };

  const runMotions = (seconds: number): boolean => {
    if (isStill || show.lit <= 0) return false;
    if (!isAnyRunning(stage)) return false;
    stage.motionClock += seconds * 1000 * motionSpeed(show);
    standOnGround(stage, stage.motionClock);
    return true;
  };

  const step = (time: number) => {
    if (isStopped) return;
    if (!isDrawing()) {
      isMissed = true;
      return;
    }
    if (isWaiting) return draw(false);
    const since = timeBefore ? time - timeBefore : 0;
    slowPictures = since > LONGEST_PICTURE ? slowPictures + 1 : 0;
    // After a pause the show goes on where it was. When pictures are slow it keeps its pace all the same.
    const seconds = (since && slowPictures !== 1 ? Math.min(since, LONGEST_PICTURE) : 16) / 1000;
    timeBefore = time;
    stage.clock += seconds * 1000;
    pace = shareOf(seconds, show.isComplete() ? 9 : 4.3);

    const isFollowing = followControls(stage, shareOf(seconds, 20));
    if (isFollowing) measureRoom(stage);
    placeCamera();
    const isCameraMoving = followRoom(camera, stage, shareOf(seconds, show.isComplete() ? 7 : 3.4));
    const isShowRunning = show.step(seconds);
    // Nobody sees a turn of seven pictures as one.
    if (isShowRunning && slowPictures > 2 && show.isComplete()) settle();
    const isCoasting = hand?.coast(seconds) ?? false;
    const isMoving = [isFollowing, isCameraMoving, isShowRunning, isCoasting, runMotions(seconds), hand?.isHolding()].some(Boolean);
    draw(isMoving);
    if (isMoving) wake();
    else if (!isAsked) timeBefore = 0;
  };

  /** Another copy of this scene stood here before. Nobody should see where one ends and the other begins. */
  const goOnFrom = ({ yaw, pitch, radius, center, fit, drift, lit, keys }: SceneState) => {
    Object.assign(camera, { yaw, pitch, radius, center, fit });
    isPlaced = center !== null;
    show.goOnFrom(lit, drift);
    reader.keep(keys);
  };

  const settle = () => {
    show.settle();
    camera.spin = camera.tilt = 0;
    if (stage.room.slices.length) {
      camera.center = stage.room.center;
      camera.radius = stage.room.radius;
    }
    camera.fit = null;
    isPlaced = stage.room.slices.length > 0;
  };
  /** Out of view its picture stays and its context goes back. */
  const leave = () => {
    if (show.isComplete()) settle();
    if (!surface.holdsContext()) {
      isMissed = true;
      return;
    }
    draw(false);
    surface.rest();
  };
  const comeBack = () => {
    passing = null;
    if (!isMissed) return;
    isMissed = false;
    wake();
  };

  let sky = skyLook(stage);
  const paintSky = () => {
    sky = skyLook(stage);
    room.style.background = stage.sky;
    for (const [name, value] of Object.entries(sky.variables)) {
      if (value) room.style.setProperty(name, value);
      else room.style.removeProperty(name);
    }
  };

  const stopPassing = () => {
    if (passing !== null) view.clearTimeout(passing);
    passing = null;
  };
  const visibility = new view.IntersectionObserver((entries) => {
    const isNowSeen = entries[entries.length - 1].isIntersecting;
    hasReported = true;
    if (isStopped) return;
    // A page may arrive out of view and have drawn itself before it heard of that.
    if (isNowSeen === isSeen) {
      if (!isNowSeen && surface.holdsContext()) leave();
      return;
    }
    isSeen = isNowSeen;
    stopPassing();
    if (!isSeen) {
      leave();
      return;
    }
    timeBefore = 0;
    if (surface.isResting()) passing = view.setTimeout(comeBack, LONGER_THAN_PASSING);
    else comeBack();
  });
  visibility.observe(room);
  const size = new view.ResizeObserver(wake);
  size.observe(room);
  let scale: MediaQueryList | null = null;
  const forgetScale = () => scale?.removeEventListener("change", changeScale);
  /** On another screen, or when the app is zoomed, the same size needs other points. */
  const watchScale = () => {
    forgetScale();
    scale = view.matchMedia(`(resolution: ${view.devicePixelRatio}dppx)`);
    scale.addEventListener("change", changeScale);
  };
  const changeScale = () => {
    isMissed = true;
    wake();
    watchScale();
  };
  watchScale();

  /** Read again each time, for a script may change it. Once people can turn the scene the attribute is gone. */
  let title = "";
  const readTitle = () => {
    title = host.getAttribute("title") ?? title;
    return title;
  };
  const markEmpty = () => {
    const isEmpty = ![...stage.shapes.values()].some((shape) => isDrawn(shape) || shape.kind === "bars" || shape.kind === "text");
    if (!isEmpty) host.removeAttribute(EMPTY);
    // Written only when it changes, for the page watches its scenes and would read them again without end.
    else if (host.getAttribute(EMPTY) !== readTitle()) host.setAttribute(EMPTY, title);
  };
  const describe = () => {
    const names = new Set([...stage.shapes.values()].map((shape) => shape.label || shape.title).filter(Boolean));
    const description = [readTitle(), [...names].join("; ")].filter(Boolean).join(". ") || "3D";
    room.setAttribute("aria-label", description.slice(0, LONGEST_DESCRIPTION));
  };

  const scene: Scene = {
    read(element, isWriting) {
      putIn();
      reader.read(element, isWriting);
      show.isWhole = !isWriting;
      paintSky();
      // What a slider holds is in its place from the first picture on.
      followControls(stage, 0);
      measureRoom(stage);
      if (!isWriting) markEmpty();
      if (hand) describe();
      wake();
    },
    // Out of view nothing arrives, and nobody waits for it.
    waiting: () => (isSeen ? Math.max(0, reader.lastBirth() + 800 - stage.clock) : 0),
    state: () => ({
      yaw: camera.yaw,
      pitch: camera.pitch,
      radius: camera.radius,
      center: camera.center,
      fit: camera.fit,
      drift: show.drift,
      lit: show.lit,
      keys: [...stage.shapes.keys()],
    }),
    hold() {
      isStopped = true;
    },
    takeOver(state) {
      goOnFrom(state);
      isWaiting = true;
      // Drawn at once: the app shows this copy now.
      draw(false);
    },
    begin() {
      isWaiting = false;
      show.complete();
      if (hasReported && !isSeen) leave();
      else wake();
    },
    stand() {
      settle();
      wake();
    },
    listen() {
      if (hand) return;
      if (!hasReported) isSeen = false;
      const pointing = createPointing(stage);
      const touch = () => {
        show.isTouched = true;
      };
      hand = createHand(room, stage, camera, labels, pointing, touch);
      room.tabIndex = 0;
      room.setAttribute("role", "img");
      describe();
      host.removeAttribute("title");
      for (const type of CONTROL_EVENTS) document.addEventListener(type, followPage);
    },
    repaint() {
      stage.palette.forget();
      paintSky();
      stage.areShadowsOld = true;
      wake();
    },
    end() {
      isStopped = true;
      stopPassing();
      visibility.disconnect();
      size.disconnect();
      forgetScale();
      for (const type of CONTROL_EVENTS) document.removeEventListener(type, followPage);
      surface.release();
      room.remove();
      probe.remove();
    },
  };
  if (from) goOnFrom(from);
  return scene;
}
