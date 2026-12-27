import { LIMITS } from "./limits";

/** What the graphics card runs for every corner and every point. All shapes share one program. */

/** Which part of a picture is being drawn. The numbers stand in the shader as well. */
export const PASS = { faces: 0, floor: 1, halo: 2, shadow: 3, lines: 4, orbit: 5 } as const;
export type Pass = (typeof PASS)[keyof typeof PASS];

export const VERTEX_SHADER = `#version 300 es
in vec3 place;
in vec3 direction;
in vec2 net;
uniform mat4 model, projection, sunView;
uniform vec4 front; // the axis along which it is uncovered, and where that begins
uniform float frontScale;
uniform float risen; // rows of a surface that stand, 0 for every other shape
out vec3 vWorld, vNormal, vFilling;
out vec2 vNet;
out float vAlong;
out vec4 vSun;
void main() {
  vec3 at = place;
  if (risen > 0.) at.y *= smoothstep(0., 1., (risen - net.y) * .7);
  vec4 world = model * vec4(at, 1.);
  vWorld = world.xyz;
  vNormal = transpose(inverse(mat3(model))) * direction;
  vFilling = mat3(model) * front.xyz;
  vNet = net;
  vAlong = risen > 0. ? net.y - risen + 1. : (dot(place, front.xyz) - front.w) * frontScale;
  vSun = sunView * world;
  gl_Position = projection * world;
}`;

const HEAD = `#version 300 es
precision highp float;
precision highp int;
in vec3 vWorld, vNormal, vFilling;
in vec2 vNet;
in float vAlong;
in vec4 vSun;
out vec4 result;
uniform int pass, lampCount;
uniform vec3 eye, sun, sunColor, accent;
uniform vec4 lamps[${LIMITS.lamps}]; // place and power
uniform vec3 lampColors[${LIMITS.lamps}];
uniform highp sampler2DShadow shadows;
uniform float lit, daylight, lampReach, night;
uniform vec3 color, colorMiddle, colorTop;
uniform vec2 frontShares; // how far its lines and its faces have come
uniform float frontGlow, glowing, opacity;
uniform vec2 climb; // height over which the colours of a surface change, and where it starts
uniform vec3 horizon; // where a ground fades: middle x and z, distance
uniform vec4 ground; // middle x and z, radius, and how far its lines have run
uniform vec3 groundShares; // lines, pool of light, running front
uniform vec2 pictureSize;
uniform vec4 orbit; // share drawn, strength, light, angle of the shape
`;

/** Lines where the net has whole numbers, one point wide at every distance. */
const NET = `
float lineAt(vec2 net) {
  vec2 away = abs(fract(net - .5) - .5) / max(fwidth(net), vec2(1e-5));
  return 1. - min(min(away.x, away.y), 1.);
}`;

/** Soft shadows: twelve places round the point, turned by another angle for each point. */
const SUNLIT = `
float sunlit() {
  vec3 at = vSun.xyz / vSun.w * .5 + .5;
  if (any(greaterThan(abs(at - .5), vec3(.5)))) return 1.;
  float sum = 0.;
  for (int i = 0; i < 12; i++) {
    float away = sqrt(float(i) + .5) * .0011;
    float angle = float(i) * 2.4 + fract(sin(dot(gl_FragCoord.xy, vec2(12.9, 78.2))) * 43758.5) * 6.28;
    sum += texture(shadows, vec3(at.xy + away * vec2(cos(angle), sin(angle)), at.z - .0022));
  }
  return sum / 12.;
}`;

/** The way round something: a thin ring, bright just behind the shape. */
const ORBIT = `
void drawOrbit() {
  float away = length(vNet);
  float line = 1. - min(abs(away - 1.) / fwidth(away) / 1.1, 1.);
  float behind = mod(orbit.w - atan(-vNet.y, vNet.x), 6.2832) / 6.2832;
  float tail = pow(1. - behind, 5.) * orbit.z + (1. - orbit.z) * exp(-abs(behind - orbit.x) * 18.) * step(orbit.x, .999);
  line *= step(behind, orbit.x) * mix(night > 0. ? .26 : .5, 1., tail);
  if (line < .01) discard;
  result = night > 0. ? vec4(mix(color, vec3(.8), .35) * line * orbit.y, line * orbit.y * .6) : vec4(color * .6 * line * orbit.y, line * orbit.y);
}`;

const HALO = `
void drawHalo() {
  float share = pow(max(0., 1. - length(vNet - .5) * 2.), 2.6) * opacity;
  result = night > 0. ? vec4(color * share, 0.) : vec4(color * share * .55, share * .55);
}`;

/** The floor: lines that run outwards, later the pool of light with the shadows in it. It ends softly at the edges. */
const FLOOR = `
void drawFloor() {
  float away = length(vWorld.xz - ground.xy) / ground.z;
  float line = lineAt(vNet) * groundShares.x * smoothstep(ground.w, ground.w - .25, away) * (1. - smoothstep(.35, 1., away));
  float head = exp(-abs(away - ground.w + .12) * 14.) * lineAt(vNet) * groundShares.z * groundShares.x;
  float pool = groundShares.y * (1. - smoothstep(.1, 1., away));
  float shade = mix(1., sunlit(), groundShares.y);
  result = vec4(color * line * .24 + accent * head + color * pool * .1 * shade, 0.);
  result.a = max(result.r, max(result.g, result.b)) * .5 + pool * (1. - shade) * .55;
  vec2 edge = min(gl_FragCoord.xy, pictureSize - gl_FragCoord.xy) / pictureSize.y;
  result *= smoothstep(0., .16, min(edge.x, edge.y));
}`;

const LINES = `
void drawLines() {
  float line = lineAt(vNet) * step(vAlong, frontShares.x) * step(frontShares.y, vAlong);
  float tip = exp(-abs(vAlong - frontShares.x) * 9.) * step(frontShares.x, 1.05);
  float share = line * (.5 + .5 * tip);
  if (share < .01) discard;
  result = vec4(mix(mix(color, vec3(1), .45), accent, tip) * share, share);
}`;

const FACES = `
/** The colour before any light falls on it. The cut sides of a surface are earth. */
vec3 ownColor(vec3 normal) {
  float up = climb.x > 0. ? clamp((vWorld.y - climb.y) / climb.x, 0., 1.) : 0.;
  vec3 own = pow(up < .5 ? mix(color, colorMiddle, up * 2.) : mix(colorMiddle, colorTop, up * 2. - 1.), vec3(2.2));
  return climb.x > 0. && abs(normal.y) < 1e-3 ? own * .12 + vec3(.085, .068, .055) : own;
}

vec3 lampLight(vec3 own, vec3 normal, vec3 toEye) {
  vec3 sum = vec3(0);
  for (int i = 0; i < lampCount; i++) {
    vec3 way = lamps[i].xyz - vWorld;
    float away = length(way);
    way /= away;
    float shine = pow(max(dot(normal, normalize(way + toEye)), 0.), 32.) * .05;
    sum += (own * max(dot(normal, way) * .92 + .08, 0.) + shine) * lampColors[i] * lamps[i].w * lit / (1. + pow(away / lampReach, 2.));
  }
  return sum;
}

/** A dark thing on a dark page gets a little light from all sides and at its rim. */
vec3 nightLight(vec3 own, vec3 normal, float rim) {
  float dark = 1. - smoothstep(0., .05, max(own.r, max(own.g, own.b)));
  return night * dark * (vec3(.014, .016, .021) * (1.4 + normal.y + .7 * normal.x) + vec3(.05, .056, .07) * rim * rim);
}

void drawFaces() {
  float edge = horizon.z > 0. ? 1. - smoothstep(horizon.z, horizon.z * 2.6, length(vWorld.xz - horizon.xy)) : 1.;
  if (vAlong > frontShares.y || edge < .004) discard;
  vec3 normal = normalize(vNormal), toEye = normalize(eye - vWorld);
  if (dot(normal, toEye) < 0.) normal = -normal;
  vec3 own = ownColor(normal);
  float shade = lit > 0. ? sunlit() : 1.;
  float facing = max(dot(normal, toEye), 0.), rim = 1. - facing;
  float falls = max(dot(normal, sun), 0.) * shade * lit * daylight;
  float shine = pow(max(dot(normal, normalize(sun + toEye)), 0.), 48.) * shade * lit * daylight;
  vec3 around = mix(vec3(.17, .16, .17), vec3(.34, .37, .42), normal.y * .5 + .5) * mix(1.15, .8, lit) * mix(.45, 1., daylight);
  vec3 light = own * (around + falls * sunColor) + shine * .11 * sunColor;
  light += lampLight(own, normal, toEye);
  light += own * pow(rim, 3.) * .35 * mix(.4, 1., lit);
  light = mix(light, mix(own * own * 1.1, own * 1.5 + .22, facing * facing), glowing * mix(.6, 1., lit));
  light += nightLight(own, normal, rim);
  float front = 0.;
  if (frontGlow > 0. && frontShares.y > 0. && frontShares.y < 1.05) {
    // A face that lies in the front would glow as a whole. Only what stands across it does.
    float lies = dot(normal, normalize(vFilling));
    front = exp(-abs(vAlong - frontShares.y) * 11.) * frontGlow * (1. - lies * lies);
  }
  light += pow(accent, vec3(2.2)) * front * 1.6;
  light = light / (1. + max(max(light.r, light.g), light.b) * .38) * 1.1;
  // A little noise, or a slow change of colour would show steps.
  float noise = fract(52.9829 * fract(dot(gl_FragCoord.xy, vec2(.06711, .00584)))) - .5;
  result = vec4(pow(light, vec3(1. / 2.2)) + noise / 170., 1.) * opacity * edge;
}`;

const MAIN = `
void main() {
  if (pass == ${PASS.orbit}) drawOrbit();
  else if (pass == ${PASS.halo}) drawHalo();
  else if (pass == ${PASS.floor}) drawFloor();
  else if (pass == ${PASS.lines}) drawLines();
  else if (pass == ${PASS.faces}) drawFaces();
  else if (vAlong > frontShares.y) discard;
}`;

export const FRAGMENT_SHADER = HEAD + NET + SUNLIT + ORBIT + HALO + FLOOR + LINES + FACES + MAIN;
