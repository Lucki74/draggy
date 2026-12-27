import { ARRIVAL, colorOf, farToNear, fillOf, isRising, isSeen, linesOf, solidityOf, uncoveredAlong } from "./appearance";
import { LIMITS } from "./limits";
import type { Light } from "./light";
import { buildMesh, type Mesh, NUMBERS_PER_VERTEX } from "./meshes";
import { clamp, compose, easeOut, isMirrored, type Matrix, moveBy, multiply, ORIGIN, positionOf, type Vector } from "./numbers";
import { FRAGMENT_SHADER, PASS, type Pass, VERTEX_SHADER } from "./shaders";
import { halfSizeOf, isOneLayer, isShown, orbitOf, type Shape, showsFrontOnly } from "./shape";
import type { Stage } from "./stage";

/** Draws a scene with WebGL 2: shapes with soft shadows, the floor under them, orbits and halos. */

/** What of a picture belongs to the show and not to a shape. */
export interface Scenery {
  camera: { radius: number; center: Vector; view: Matrix };
  light: Light;
  /** From 0 to 1: how far the light has come on, the floor has run outwards, and how strong its lines are. */
  lit: number;
  floorRun: number;
  floorLines: number;
  accent: Vector;
  floorColor: Vector;
}

const SHADOW_SIZE = 1024;
const FLOAT = 4;
const QUARTER_TURN = -Math.PI / 2;
const FLOOR_STEPS = [0.1, 0.25, 0.5, 1, 2, 5, 10, 20, 50];
const MOST_FLOOR_CELLS = 14;
/** In milliseconds. */
const NET_CHANGES = 300;
/** Where the processor stands in for a graphics card, many shapes can take seconds. After so many it looks at the time. */
const SHAPES_PER_LOOK = 50;
const PATIENCE = 500;

interface KeptMesh {
  vertexArray: WebGLVertexArrayObject;
  buffers: WebGLBuffer[];
  corners: number;
  lowest: number;
  height: number;
  rows?: number[][];
  /** The last picture it was in. */
  picture: number;
}

const heightsOf = ({ vertices }: Mesh) => {
  let lowest = Infinity;
  let highest = -Infinity;
  for (let i = 1; i < vertices.length; i += NUMBERS_PER_VERTEX) {
    lowest = Math.min(lowest, vertices[i]);
    highest = Math.max(highest, vertices[i]);
  }
  return { lowest, height: highest - lowest || 1 };
};

function buildProgram(gl: WebGL2RenderingContext): WebGLProgram | null {
  const program = gl.createProgram();
  const sources: [number, string][] = [[gl.VERTEX_SHADER, VERTEX_SHADER], [gl.FRAGMENT_SHADER, FRAGMENT_SHADER]];
  for (const [kind, source] of sources) {
    const shader = gl.createShader(kind);
    if (!shader) return null;
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  ["place", "direction", "net"].forEach((name, index) => gl.bindAttribLocation(program, index, name));
  gl.linkProgram(program);
  return gl.getProgramParameter(program, gl.LINK_STATUS) ? program : null;
}

function depthTexture(gl: WebGL2RenderingContext, size: number): WebGLTexture {
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texStorage2D(gl.TEXTURE_2D, 1, gl.DEPTH_COMPONENT24, size, size);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  return texture;
}

function shadowTarget(gl: WebGL2RenderingContext, shadows: WebGLTexture): WebGLFramebuffer {
  const target = gl.createFramebuffer();
  gl.bindFramebuffer(gl.FRAMEBUFFER, target);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, shadows, 0);
  gl.drawBuffers([gl.NONE]);
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  return target;
}

/** The place, the direction and the net of every corner, as buildMesh lays them out. */
function describeVertices(gl: WebGL2RenderingContext): void {
  [[3, 0], [3, 3], [2, 6]].forEach(([size, offset], index) => {
    gl.enableVertexAttribArray(index);
    gl.vertexAttribPointer(index, size, gl.FLOAT, false, NUMBERS_PER_VERTEX * FLOAT, offset * FLOAT);
  });
}

/** Meshes on the graphics card. Shapes with the same numbers share one. */
class MeshStore {
  /** Counts the pictures, to know which meshes the last ones did without. */
  picture = 0;
  private readonly gl: WebGL2RenderingContext;
  private readonly kept = new Map<string, KeptMesh>();
  private readonly names = new WeakMap<number[], string>();

  constructor(gl: WebGL2RenderingContext) {
    this.gl = gl;
  }

  meshOf(shape: Shape & { mesh: NonNullable<Shape["mesh"]> }, detail: number): KeptMesh {
    const key = `${detail}:${this.nameOf(shape)}`;
    let mesh = this.kept.get(key);
    if (!mesh) {
      mesh = this.upload(buildMesh(shape, detail));
      this.kept.set(key, mesh);
      if (this.kept.size > LIMITS.keptMeshes) this.makeRoom();
    } else if (shape.land && mesh.rows !== shape.land.rows) {
      // Other numbers for the same surface: the same buffer is filled again.
      const built = buildMesh(shape, detail);
      this.gl.bindBuffer(this.gl.ARRAY_BUFFER, mesh.buffers[0]);
      this.gl.bufferSubData(this.gl.ARRAY_BUFFER, 0, new Float32Array(built.vertices));
      Object.assign(mesh, heightsOf(built));
    }
    mesh.rows = shape.land?.rows;
    mesh.picture = this.picture;
    return mesh;
  }

  /** Written once for each list of numbers: a pipe has hundreds of them. */
  private nameOf({ mesh, measures, key }: Shape): string {
    const known = this.names.get(measures);
    if (known) return known;
    const name = `${mesh}:${mesh === "land" ? key : ""}:${measures}`;
    this.names.set(measures, name);
    return name;
  }

  private upload(mesh: Mesh): KeptMesh {
    const { gl } = this;
    const vertexArray = gl.createVertexArray();
    gl.bindVertexArray(vertexArray);
    const buffers = [gl.createBuffer(), gl.createBuffer()];
    gl.bindBuffer(gl.ARRAY_BUFFER, buffers[0]);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(mesh.vertices), gl.STATIC_DRAW);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, buffers[1]);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint32Array(mesh.triangles), gl.STATIC_DRAW);
    describeVertices(gl);
    return { vertexArray, buffers, corners: mesh.triangles.length, picture: this.picture, ...heightsOf(mesh) };
  }

  private makeRoom(): void {
    for (const [key, mesh] of this.kept) {
      if (mesh.picture >= this.picture - 1) continue;
      this.drop(mesh);
      this.kept.delete(key);
      return;
    }
  }

  private drop({ vertexArray, buffers }: KeptMesh): void {
    this.gl.deleteVertexArray(vertexArray);
    for (const buffer of buffers) this.gl.deleteBuffer(buffer);
  }

  release(): void {
    for (const mesh of this.kept.values()) this.drop(mesh);
    this.kept.clear();
  }
}

/** A flat square whose net can have any number of lines: the floor, an orbit, a halo. */
class Square {
  private readonly gl: WebGL2RenderingContext;
  private readonly vertexArray: WebGLVertexArrayObject;
  private readonly buffer: WebGLBuffer;
  private cells = 0;
  private start = 0;

  constructor(gl: WebGL2RenderingContext) {
    this.gl = gl;
    this.vertexArray = gl.createVertexArray();
    this.buffer = gl.createBuffer();
    gl.bindVertexArray(this.vertexArray);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
    describeVertices(gl);
  }

  /** The net runs from `start` over the whole square, with `cells` lines to each side of its middle. */
  draw(cells: number, isCentered = true): void {
    const { gl } = this;
    const start = isCentered ? 0 : 0.5;
    gl.bindVertexArray(this.vertexArray);
    if (this.cells !== cells || this.start !== start) {
      this.cells = cells;
      this.start = start;
      const corners = [[-1, -1], [1, -1], [-1, 1], [1, 1]].flatMap(([x, y]) => [x / 2, y / 2, 0, 0, 0, 1, x * cells + start, y * cells + start]);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(corners), gl.DYNAMIC_DRAW);
    }
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  release(): void {
    this.gl.deleteVertexArray(this.vertexArray);
    this.gl.deleteBuffer(this.buffer);
  }
}

export interface WebglPainter {
  /** Says whether it was done in time. It looks at the time when the last picture was slow, and when there are many more shapes. */
  paint(stage: Stage, scenery: Scenery, wasSlow: boolean): boolean;
  /** Gives everything back to the graphics card. A window has only sixteen contexts. */
  release(): void;
}

export function createWebglPainter(gl: WebGL2RenderingContext, patience = PATIENCE): WebglPainter | null {
  const program = buildProgram(gl);
  if (!program) return null;
  gl.useProgram(program);
  const meshes = new MeshStore(gl);
  const square = new Square(gl);
  const shadows = depthTexture(gl, SHADOW_SIZE);
  /** Stands in for the shadows while they are drawn: a texture may not be read and written at once. */
  const noShadows = depthTexture(gl, 1);
  const target = shadowTarget(gl, shadows);

  const locations = new Map<string, WebGLUniformLocation | null>();
  const at = (name: string) => {
    if (!locations.has(name)) locations.set(name, gl.getUniformLocation(program, name));
    return locations.get(name) ?? null;
  };

  let watch = { isOn: false, shapes: 0, begun: 0, isLate: false };
  /** So many shapes need no look at the time. */
  let trusted = SHAPES_PER_LOOK;
  const { performance } = window;
  const onePoint = new Uint8Array(4);
  const look = () => {
    // Orders to a card are done at some time later. Before it can tell a point, it has drawn all there is so far.
    gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, onePoint);
    // The first shape of all has waited for the shaders as well.
    if (watch.shapes === 1 && meshes.picture === 1) watch.begun = performance.now();
    watch.isLate = performance.now() - watch.begun > patience;
  };

  const setPicture = (stage: Stage, { light, lit, accent }: Scenery) => {
    gl.uniform1i(at("shadows"), 0);
    gl.uniform3fv(at("eye"), stage.eye);
    gl.uniform3fv(at("sun"), light.sun);
    gl.uniform3fv(at("sunColor"), light.sunColor);
    gl.uniform3fv(at("accent"), accent);
    gl.uniformMatrix4fv(at("sunView"), false, light.sunView);
    gl.uniform1f(at("lit"), lit);
    gl.uniform1f(at("night"), light.night);
    gl.uniform1f(at("daylight"), light.daylight);
    gl.uniform1f(at("lampReach"), light.lampReach);
    gl.uniform1i(at("lampCount"), light.lamps.length);
    if (!light.lamps.length) return;
    gl.uniform4fv(at("lamps[0]"), light.lamps.flatMap(({ place, power }) => [...place, power]));
    gl.uniform3fv(at("lampColors[0]"), light.lamps.flatMap(({ color }) => color));
  };

  const setForm = (shape: Shape, mesh: KeptMesh, clock: number) => {
    gl.uniformMatrix4fv(at("model"), false, shape.fullMatrix);
    if (shape.land) {
      gl.uniform1f(at("risen"), Math.max(0.001, shape.risen));
      gl.uniform2f(at("frontShares"), linesOf(shape, clock), 1.01);
      gl.uniform1f(at("frontGlow"), 0);
      return;
    }
    const axis = uncoveredAlong(shape);
    const half = halfSizeOf(shape)[axis];
    const [start, length] = axis === 1 ? [mesh.lowest, mesh.height] : [-half, 2 * half];
    gl.uniform1f(at("risen"), 0);
    gl.uniform4f(at("front"), Number(axis === 0), Number(axis === 1), Number(axis === 2), start);
    gl.uniform1f(at("frontScale"), 1 / length);
    gl.uniform2f(at("frontShares"), linesOf(shape, clock), fillOf(shape, clock) || -1);
    gl.uniform1f(at("frontGlow"), shape.isFlat || axis !== 1 ? 0.3 : 1);
  };

  const setLook = (shape: Shape, stage: Stage) => {
    const { palette, room } = stage;
    const color = colorOf(shape, stage);
    gl.uniform3fv(at("color"), color);
    gl.uniform1f(at("glowing"), Number(shape.isGlowing));
    gl.uniform1f(at("opacity"), solidityOf(shape, stage));
    gl.uniform3f(at("horizon"), room.center[0], room.center[2], shape.isGround ? room.radius * 1.7 : 0);
    const { field } = shape;
    const colors = shape.land && field ? field.colors : [];
    gl.uniform2f(at("climb"), field && colors.length > 1 ? field.size[1] * shape.scale[1] : 0, shape.fullMatrix[13]);
    if (colors.length < 2) return;
    const top = palette.toneOf(colors[colors.length - 1]);
    const middle = colors.length > 2 ? palette.toneOf(colors[colors.length >> 1]) : color.map((value, index) => (value + top[index]) / 2);
    gl.uniform3fv(at("colorTop"), top);
    gl.uniform3fv(at("colorMiddle"), middle);
  };

  const drawShapes = (shapes: Shape[], pass: Pass, stage: Stage) => {
    gl.uniform1i(at("pass"), pass);
    for (const shape of shapes) {
      if (watch.isLate) return;
      if (!isShown(shape)) continue;
      const mesh = meshes.meshOf(shape, stage.detail);
      gl.bindVertexArray(mesh.vertexArray);
      setForm(shape, mesh, stage.clock);
      if (pass !== PASS.shadow) {
        setLook(shape, stage);
        // Where two faces lie in one plane, the later shape of the page is seen.
        gl.polygonOffset(0, -3 * shape.order);
      }
      const isFront = pass === PASS.faces && showsFrontOnly(shape, solidityOf(shape, stage) < 1);
      if (isFront) {
        gl.enable(gl.CULL_FACE);
        gl.cullFace(isMirrored(shape.fullMatrix) ? gl.FRONT : gl.BACK);
      }
      gl.drawElements(gl.TRIANGLES, mesh.corners, gl.UNSIGNED_INT, 0);
      if (isFront) gl.disable(gl.CULL_FACE);
      if (!watch.isOn || pass === PASS.shadow) continue;
      watch.shapes += 1;
      if (watch.shapes % SHAPES_PER_LOOK === 1) look();
    }
  };

  const drawShadows = (shapes: Shape[], stage: Stage, { light }: Scenery) => {
    gl.bindTexture(gl.TEXTURE_2D, noShadows);
    gl.bindFramebuffer(gl.FRAMEBUFFER, target);
    gl.viewport(0, 0, SHADOW_SIZE, SHADOW_SIZE);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.uniformMatrix4fv(at("projection"), false, light.sunView);
    drawShapes(shapes.filter((shape) => !shape.isGlowing && solidityOf(shape, stage) > 0.6 && shape.kind !== "plane"), PASS.shadow, stage);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  };

  /** The width of the net now and before, and when it changed. */
  let net = { step: 0, before: 0, changedAt: -Infinity };
  const drawFloor = (stage: Stage, scenery: Scenery) => {
    const radius = Math.max(scenery.camera.radius * 2.1, 3);
    const step = FLOOR_STEPS.find((size) => radius / size < MOST_FLOOR_CELLS) ?? 100;
    if (step !== net.step) net = { step, before: net.step, changedAt: net.step && !stage.isStill ? stage.clock : -Infinity };
    // One net fades into the other.
    const share = clamp((stage.clock - net.changedAt) / NET_CHANGES);
    const { lit, floorLines } = scenery;
    drawNet(stage, scenery, radius, step, floorLines * share, stage.room.standsOnFloor ? lit : scenery.light.lamps.length ? 0 : lit * 0.6);
    if (share === 1) return;
    drawNet(stage, scenery, radius, net.before, floorLines * (1 - share), 0);
    stage.wake();
  };
  const drawNet = ({ room }: Stage, { camera, floorRun, floorColor }: Scenery, radius: number, step: number, lines: number, pool: number) => {
    // It stands on whole steps, so its lines do not swim when the middle moves.
    const onStep = (value: number) => Math.round(value / step) * step;
    const [x, z] = [onStep(camera.center[0]), onStep(camera.center[2])];
    gl.uniform1i(at("pass"), PASS.floor);
    gl.uniform1f(at("risen"), 0);
    gl.uniformMatrix4fv(at("model"), false, compose([x, room.floor - 0.004, z], [QUARTER_TURN, 0, 0], [2 * radius, 2 * radius, 1]));
    gl.uniform3fv(at("color"), floorColor);
    gl.uniform4f(at("ground"), x, z, radius, easeOut(floorRun) * 1.4);
    gl.uniform3f(at("groundShares"), lines, pool, 1 - floorRun);
    gl.uniform2f(at("pictureSize"), gl.drawingBufferWidth, gl.drawingBufferHeight);
    gl.polygonOffset(2, 64);
    square.draw(radius / step);
  };

  /** What goes round something draws its way first, and the way stays. */
  const drawOrbits = (shapes: Shape[], stage: Stage, lit: number) => {
    gl.uniform1i(at("pass"), PASS.orbit);
    gl.uniform1f(at("risen"), 0);
    for (const shape of shapes) {
      const orbit = orbitOf(shape);
      if (!orbit) continue;
      const { center, radius } = orbit;
      const [x, y, z] = center.position;
      const around = moveBy([x, y + shape.position[1], z]);
      const flat = compose(ORIGIN, [QUARTER_TURN, 0, 0], [radius * 2.2, radius * 2.2, 1]);
      gl.uniformMatrix4fv(at("model"), false, multiply(center.parent ? multiply(center.parent.matrix, around) : around, flat));
      gl.uniform3fv(at("color"), colorOf(shape, stage));
      const angle = center.yaw - Math.atan2(shape.position[2], shape.position[0]);
      gl.uniform4f(at("orbit"), easeOut((stage.clock - shape.bornAt) / 900), 0.75, lit, angle);
      square.draw(1.1);
    }
  };

  /** A soft light round what glows, always facing the eye. */
  const drawHalos = (shapes: Shape[], stage: Stage, { camera, lit }: Scenery) => {
    gl.uniform1i(at("pass"), PASS.halo);
    gl.uniform1f(at("risen"), 0);
    const { view } = camera;
    for (const shape of shapes) {
      if (!shape.isGlowing || fillOf(shape, stage.clock) <= 0.9) continue;
      const matrix = shape.fullMatrix;
      const size = Math.hypot(matrix[0], matrix[1], matrix[2]) * (shape.kind === "sphere" ? 3.6 : 3);
      const [right, up] = [0, 1].map((row) => [view[row] * size, view[row + 4] * size, view[row + 8] * size, 0]);
      gl.uniformMatrix4fv(at("model"), false, [...right, ...up, view[2], view[6], view[10], 0, ...positionOf(matrix), 1]);
      gl.uniform3fv(at("color"), colorOf(shape, stage));
      gl.uniform1f(at("opacity"), (0.2 + 0.55 * lit) * shape.opacity);
      square.draw(0.5, false);
    }
  };

  const paint = (stage: Stage, scenery: Scenery, wasSlow: boolean): boolean => {
    const { clock, eye } = stage;
    meshes.picture += 1;
    const shapes = [...stage.shapes.values()].filter((shape) => isSeen(shape, stage));
    watch = { isOn: wasSlow || shapes.length > trusted, shapes: 0, begun: performance.now(), isLate: false };
    setPicture(stage, scenery);
    gl.enable(gl.DEPTH_TEST);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    gl.disable(gl.POLYGON_OFFSET_FILL);
    const areMoving = shapes.some((shape) => clock - shape.bornAt < ARRIVAL || isRising(shape));
    if (scenery.lit > 0 && (stage.areShadowsOld || areMoving)) {
      stage.areShadowsOld = false;
      drawShadows(shapes, stage, scenery);
    }

    gl.bindTexture(gl.TEXTURE_2D, shadows);
    gl.viewport(0, 0, gl.drawingBufferWidth, gl.drawingBufferHeight);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.uniformMatrix4fv(at("projection"), false, stage.projection);
    gl.enable(gl.POLYGON_OFFSET_FILL);
    const hasFaces = (shape: Shape) => shape.kind === "land" || fillOf(shape, clock) > 0;
    drawShapes(shapes.filter((shape) => solidityOf(shape, stage) === 1 && hasFaces(shape)), PASS.faces, stage);

    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    gl.depthMask(false);
    drawFloor(stage, scenery);
    gl.polygonOffset(0, 0);
    drawOrbits(shapes, stage, scenery.lit);
    drawShapes(shapes.filter((shape) => clock - shape.bornAt < 1000 && shape.kind !== "land"), PASS.lines, stage);
    const clear = shapes.filter((shape) => solidityOf(shape, stage) < 1 && fillOf(shape, clock) > 0);
    for (const shape of farToNear(clear, eye)) {
      gl.depthMask(!isOneLayer(shape));
      drawShapes([shape], PASS.faces, stage);
    }
    gl.depthMask(false);
    gl.polygonOffset(0, 0);
    drawHalos(shapes, stage, scenery);
    gl.depthMask(true);
    if (watch.shapes > 1) look();
    if (watch.isOn && !watch.isLate) trusted = Math.max(trusted, 2 * shapes.length);
    return !watch.isLate;
  };

  return {
    paint,
    release() {
      meshes.release();
      square.release();
      gl.deleteFramebuffer(target);
      gl.deleteTexture(shadows);
      gl.deleteTexture(noShadows);
      gl.deleteProgram(program);
      // A lost context keeps its picture memory until the engine tidies up. So it is made small first.
      gl.canvas.width = gl.canvas.height = 1;
      gl.getExtension("WEBGL_lose_context")?.loseContext();
    },
  };
}
