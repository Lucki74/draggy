/** Pixel effects painted behind the composer when the thinking level changes. */

type RGB = [number, number, number];
type Pt = [number, number];

export interface BackdropOrigin {
    x: number;
    y: number;
}

export interface EffortBackdrop {
    /** Plays the effect for a change between two level indexes, 0 for Off to 4 for Max. */
    play(from: number, to: number, origin: BackdropOrigin): void;
    resize(): void;
    destroy(): void;
}

interface Particle {
    kind: "mote" | "fire" | "ember" | "smoke" | "ash";
    x: number;
    y: number;
    vx: number;
    vy: number;
    l: number;
    L: number;
    s: number;
    g?: number;
    fr?: number;
    ph?: number;
    delay?: number;
}

interface Ripple { k: "ripple"; t0: number; dur: number; r: number; ox: number; oy: number }
interface Stars { k: "stars"; t0: number; dur: number; pts: Pt[]; links: Pt[] }
interface Storm { k: "storm"; t0: number; dur: number; main: Pt[]; br: Pt[][] }
type Effect = Ripple | Stars | Storm;

interface Dragon {
    t0: number;
    dur: number;
    x: number;
    y: number;
    ph: number;
    T: number;
    pitch: number;
    legs: number;
    head: number;
    jaw: number;
    bt: number;
    snout?: Pt;
    ha: number;
}

type Code = "D" | "B" | "L" | "H" | "X";
type Shade = Code | "O" | "M";

/** How long each level's effect lasts, in ms. */
export const BACKDROP_MS = { low: 900, medium: 2300, high: 1500, max: 6500 } as const;

const DW = 156;
const DH = 104;
const HX = 56;
const HY = 54;
const S = 2;
const P = 3;
const FRAME_MS = 40;
const CODE: Record<Code, RGB> = { D: [0, 0, 255], B: [255, 0, 0], L: [0, 255, 0], H: [255, 255, 0], X: [0, 255, 255] };
const KEYS = Object.keys(CODE) as Code[];
const BAYER = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5].map((v) => (v + 0.5) / 16);

const bay = (x: number, y: number) => BAYER[(((y % 4) + 4) % 4) * 4 + (((x % 4) + 4) % 4)];
const lerp = (a: number, b: number, t: number) => a + (b - a) * t;
const rand = (a: number, b: number) => a + Math.random() * (b - a);
const ease = (q: number) => (q < 0.5 ? 2 * q * q : 1 - (-2 * q + 2) ** 2 / 2);
const mix = (a: RGB, b: RGB, t: number): RGB => [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)];
const hex = (c: RGB) => "#" + c.map((v) => Math.round(Math.max(0, Math.min(255, v))).toString(16).padStart(2, "0")).join("");
const cc = (k: Code) => `rgb(${CODE[k].join(",")})`;

/** Reads a CSS colour in hex or rgb() form; anything else falls back to vermilion. */
export function parseColor(value: string): RGB {
    const v = value.trim();
    const short = /^#([0-9a-f])([0-9a-f])([0-9a-f])$/i.exec(v);
    if (short) return [1, 2, 3].map((i) => parseInt(short[i] + short[i], 16)) as RGB;
    const long = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})/i.exec(v);
    if (long) return [1, 2, 3].map((i) => parseInt(long[i], 16)) as RGB;
    const fn = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)/i.exec(v);
    if (fn) return [Number(fn[1]), Number(fn[2]), Number(fn[3])];
    return [213, 94, 0];
}

function palette(base: RGB, dark: boolean) {
    const W: RGB = [255, 255, 255];
    const K: RGB = [0, 0, 0];
    const hot = dark ? mix(base, W, 0.85) : mix(base, W, 0.55);
    const p = {
        O: hex(dark ? mix(base, K, 0.72) : mix(base, K, 0.62)),
        D: hex(mix(base, K, 0.42)),
        M: hex(mix(base, K, 0.25)),
        B: hex(base),
        L: hex(mix(base, W, 0.38)),
        X: hex(mix(base, W, 0.7)),
        H: hex(hot),
        Y: hex(mix(base, W, 0.95)),
        ash: dark ? "#8d939a" : "#8a8f96",
        smoke: dark ? "#5b6066" : "#b9bdc2",
    };
    return { ...p, flame: [p.M, p.B, p.L, p.H, p.Y] };
}

/** Effect colours. The pale tones vanish on a light composer, so light mode steps each one down the ramp. */
function inkOf(p: ReturnType<typeof palette>, dark: boolean): ReturnType<typeof palette> {
    if (dark) return p;
    return { ...p, Y: p.D, H: p.M, L: p.B, X: p.B, smoke: p.ash, flame: [p.L, p.B, p.B, p.M, p.D] };
}

/** Midpoint displacement: a jagged path from one point to another. */
function bolt(x0: number, y0: number, x1: number, y1: number, d: number): Pt[] {
    let pts: Pt[] = [[x0, y0], [x1, y1]];
    for (let it = 0; it < 6; it++) {
        const next: Pt[] = [pts[0]];
        for (let i = 0; i < pts.length - 1; i++) {
            const a = pts[i];
            const b = pts[i + 1];
            const len = Math.hypot(b[0] - a[0], b[1] - a[1]) || 1;
            const off = rand(-1, 1) * d;
            next.push([(a[0] + b[0]) / 2 + (-(b[1] - a[1]) / len) * off, (a[1] + b[1]) / 2 + ((b[0] - a[0]) / len) * off], b);
        }
        pts = next;
        d *= 0.55;
    }
    return pts;
}

/** The dragon is drawn on a small offscreen canvas in code colours, then shaded cell by cell. */
function createRig(o: CanvasRenderingContext2D) {
    const poly = (pts: Pt[], k: Code) => {
        o.fillStyle = cc(k);
        o.beginPath();
        o.moveTo(pts[0][0], pts[0][1]);
        for (let i = 1; i < pts.length; i++) o.lineTo(pts[i][0], pts[i][1]);
        o.closePath();
        o.fill();
    };
    const disc = (x: number, y: number, r: number, k: Code) => {
        o.fillStyle = cc(k);
        o.beginPath();
        o.arc(x, y, Math.max(0.6, r), 0, 7);
        o.fill();
    };
    const tube = (pts: Pt[], ws: number[], k: Code, off = 0, rs = 1) => {
        for (let i = 0; i < pts.length - 1; i++) {
            const [x1, y1] = pts[i];
            const [x2, y2] = pts[i + 1];
            const n = Math.max(1, Math.ceil(Math.hypot(x2 - x1, y2 - y1)));
            const a = Math.atan2(y2 - y1, x2 - x1);
            const nx = -Math.sin(a);
            const ny = Math.cos(a);
            for (let j = 0; j <= n; j++) {
                const t = j / n;
                const w = lerp(ws[i], ws[i + 1], t);
                disc(lerp(x1, x2, t) + nx * w * off, lerp(y1, y2, t) + ny * w * off, (w / 2) * rs, k);
            }
        }
    };
    const limb = (x: number, y: number, a1: number, l1: number, a2: number, l2: number, w: number, k: Code, claw: Code) => {
        const kx = x + Math.cos(a1) * l1;
        const ky = y + Math.sin(a1) * l1;
        const fx = kx + Math.cos(a2) * l2;
        const fy = ky + Math.sin(a2) * l2;
        tube([[x, y], [kx, ky], [fx, fy]], [w, w * 0.75, w * 0.55], k);
        for (let c = -1; c <= 1; c++) {
            const a = a2 - 0.9 + c * 0.45;
            o.strokeStyle = cc(claw);
            o.lineWidth = 1;
            o.beginPath();
            o.moveTo(fx, fy);
            o.lineTo(fx + Math.cos(a) * 3.2, fy + Math.sin(a) * 3.2);
            o.stroke();
        }
    };
    const wing = (f: number, fold: number, mem: Code, bone: Code) => {
        const e: Pt = [5, -(15 * f + 3)];
        const t1: Pt = [-12 * fold, -(27 * f + 4)];
        const t2: Pt = [-25 * fold, -(19 * f + 1)];
        const t3: Pt = [-32 * fold, -(7 * f - 5)];
        const t4: Pt = [-26 * fold, 4 - 2 * f];
        o.fillStyle = cc(mem);
        o.beginPath();
        o.moveTo(0, 0);
        o.lineTo(e[0], e[1]);
        o.lineTo(t1[0], t1[1]);
        o.quadraticCurveTo((t1[0] + t2[0]) / 2 + 2, (t1[1] + t2[1]) / 2 + 4, t2[0], t2[1]);
        o.quadraticCurveTo((t2[0] + t3[0]) / 2 + 3, (t2[1] + t3[1]) / 2 + 3, t3[0], t3[1]);
        o.quadraticCurveTo((t3[0] + t4[0]) / 2 + 3, (t3[1] + t4[1]) / 2, t4[0], t4[1]);
        o.lineTo(-10, 5);
        o.closePath();
        o.fill();
        o.strokeStyle = cc(bone);
        o.lineCap = "round";
        o.lineWidth = 2.4;
        o.beginPath();
        o.moveTo(0, 0);
        o.lineTo(e[0], e[1]);
        o.stroke();
        o.lineWidth = 1.1;
        for (const t of [t1, t2, t3, t4]) {
            o.beginPath();
            o.moveTo(e[0], e[1]);
            o.lineTo(t[0], t[1]);
            o.stroke();
        }
        o.fillStyle = cc("L");
        o.fillRect(e[0] - 1, e[1] - 2, 2, 2);
    };

    return (d: Dragon) => {
        o.setTransform(1, 0, 0, 1, 0, 0);
        o.clearRect(0, 0, DW, DH);
        const { pitch, ph, T, jaw, legs, head } = d;
        const f = Math.sin(ph) > 0 ? Math.sin(ph) : Math.sin(ph) * 0.8;
        const fold = 0.82 + 0.18 * Math.cos(ph - 0.6);
        const breathe = Math.sin(T * 2.2) * 0.5 + jaw * 0.8;
        const hip: Pt = [HX, HY];
        const sh: Pt = [HX + Math.cos(pitch) * 24, HY + Math.sin(pitch) * 24];
        const tail: Pt[] = [hip];
        let a = pitch + Math.PI;
        for (let i = 0; i < 15; i++) {
            a += (i === 0 ? 0.1 : 0.045) + 0.13 * Math.sin(T * 3.1 - i * 0.48) * (0.35 + i / 15) + 0.03 * Math.sin(ph - 1.5);
            const p = tail[tail.length - 1];
            tail.push([p[0] + Math.cos(a) * 3.3, p[1] + Math.sin(a) * 3.3]);
        }
        const neck: Pt[] = [sh];
        a = pitch - 0.62;
        for (let i = 0; i < 7; i++) {
            a += 0.07 + 0.06 * Math.sin(ph - 1.3 - i * 0.45) * (1 - jaw * 0.6);
            const p = neck[neck.length - 1];
            neck.push([p[0] + Math.cos(a) * 3.1, p[1] + Math.sin(a) * 3.1]);
        }
        const ne = neck[neck.length - 1];
        const ha = lerp(a, head, 0.8);
        const torso: Pt[] = [hip, [lerp(hip[0], sh[0], 0.5), lerp(hip[1], sh[1], 0.5) + 0.6], sh];
        const tailR = tail.slice().reverse();
        const tw = tailR.map((_, i) => lerp(1.4, 9.5, Math.pow(i / (tailR.length - 1), 1.6)));
        const neckW = neck.slice(1).map((_, i) => lerp(7.6, 5.6, i / 6));
        const spine = [...tailR, ...torso.slice(1), ...neck.slice(1)];
        const sw = [...tw, 11 + breathe, 8.6 + breathe * 0.6, ...neckW];

        o.setTransform(1, 0, 0, 1, sh[0] + 2, sh[1] - 3);
        o.rotate(pitch);
        o.scale(0.84, 0.84);
        wing(f * 0.92, fold, "D", "D");
        o.setTransform(1, 0, 0, 1, 0, 0);
        limb(hip[0] + 2, hip[1] + 2, pitch + lerp(2.35, 1.35, legs) + 0.12 * Math.sin(T * 2 + 1), 8, pitch + lerp(2.95, 1.95, legs), 7, 4.2, "D", "D");
        limb(sh[0] - 3, sh[1] + 3, pitch + lerp(1.95, 1.55, legs) + 0.15 * Math.sin(T * 2.4 + 2), 6, pitch + lerp(0.9, 1.25, legs), 5, 3.2, "D", "D");
        tube(spine, sw, "B");
        tube([...torso, ...neck.slice(1)], [10, 11 + breathe, 8.6, ...neckW], "L", 0.26, 0.5);
        for (let i = 0; i < spine.length - 1; i += 2) {
            const [x1, y1] = spine[i];
            const [x2, y2] = spine[i + 1];
            const aa = Math.atan2(y2 - y1, x2 - x1);
            const ux = Math.sin(aa);
            const uy = -Math.cos(aa);
            const r = (sw[i] / 2) * 0.85;
            const h = lerp(2, 4, Math.min(1, sw[i] / 10));
            const bx = x1 + ux * r;
            const by = y1 + uy * r;
            poly([
                [bx - Math.cos(aa) * 1.8, by - Math.sin(aa) * 1.8],
                [bx + ux * h - Math.cos(aa) * 2.2, by + uy * h - Math.sin(aa) * 2.2],
                [bx + Math.cos(aa) * 1.8, by + Math.sin(aa) * 1.8],
            ], "D");
        }
        const tip = tail[tail.length - 1];
        const before = tail[tail.length - 2];
        o.setTransform(1, 0, 0, 1, tip[0], tip[1]);
        o.rotate(Math.atan2(tip[1] - before[1], tip[0] - before[0]));
        poly([[-1, 0], [4, -4], [7, 0], [4, 4]], "D");

        o.setTransform(1, 0, 0, 1, ne[0], ne[1]);
        o.rotate(ha);
        if (jaw > 0.12) poly([[5, 3], [26, 1.5], [24, 3 + jaw * 8]], "H");
        o.save();
        o.translate(4, 3);
        o.rotate(jaw * 0.42);
        poly([[-2, -1], [12, -1.5], [20, -0.5], [17, 2], [2, 3.5]], "B");
        o.fillStyle = cc("L");
        for (let x = 6; x < 18; x += 3) o.fillRect(x, -2, 1, 1);
        o.restore();
        poly([[-4, -4], [4, -8], [13, -7], [21, -4], [27, -1], [27, 2], [19, 2.5], [7, 4], [-2, 3]], "B");
        poly([[2, -6], [-11, -15], [-7, -13.5], [0, -4]], "D");
        poly([[7, -7], [-1, -18], [2, -17], [10, -7]], "D");
        poly([[-2, 2], [-8, 5], [0, 4]], "D");
        o.fillStyle = cc("X");
        o.fillRect(12, -4.5, 3, 2);
        o.fillStyle = cc("D");
        o.fillRect(10, -6.5, 6, 1);
        o.fillRect(24, -1.5, 1, 1);
        if (jaw < 0.3) {
            o.fillStyle = cc("L");
            o.fillRect(19, 2, 1, 2);
            o.fillRect(15, 2.5, 1, 2);
        }
        const mx = 26;
        const my = 2 + jaw * 2.5;
        const snout: Pt = [ne[0] + Math.cos(ha) * mx - Math.sin(ha) * my, ne[1] + Math.sin(ha) * mx + Math.cos(ha) * my];
        o.setTransform(1, 0, 0, 1, 0, 0);
        limb(hip[0], hip[1] + 3, pitch + lerp(2.25, 1.25, legs) + 0.12 * Math.sin(T * 2), 8.5, pitch + lerp(2.85, 1.85, legs) + 0.1 * Math.sin(T * 2 - 0.6), 7.5, 4.8, "B", "L");
        limb(sh[0] - 4, sh[1] + 4, pitch + lerp(1.85, 1.45, legs) + 0.15 * Math.sin(T * 2.4), 6.5, pitch + lerp(0.8, 1.15, legs) + 0.12 * Math.sin(T * 2.4 - 0.7), 5.5, 3.6, "B", "L");
        o.setTransform(1, 0, 0, 1, sh[0], sh[1]);
        o.rotate(pitch);
        wing(f, fold, "B", "D");
        o.setTransform(1, 0, 0, 1, 0, 0);

        const img = o.getImageData(0, 0, DW, DH).data;
        const grid: (Code | null)[] = new Array<Code | null>(DW * DH).fill(null);
        for (let i = 0; i < DW * DH; i++) {
            if (img[i * 4 + 3] < 120) continue;
            let best: Code = "B";
            let bd = Infinity;
            for (const k of KEYS) {
                const c = CODE[k];
                const dd = (img[i * 4] - c[0]) ** 2 + (img[i * 4 + 1] - c[1]) ** 2 + (img[i * 4 + 2] - c[2]) ** 2;
                if (dd < bd) {
                    bd = dd;
                    best = k;
                }
            }
            grid[i] = best;
        }
        const at = (x: number, y: number) => (x < 0 || y < 0 || x >= DW || y >= DH ? null : grid[y * DW + x]);
        const out: (Shade | null)[] = grid.slice();
        for (let y = 0; y < DH; y++) {
            for (let x = 0; x < DW; x++) {
                const k = at(x, y);
                const i = y * DW + x;
                if (!k) {
                    if (at(x - 1, y) || at(x + 1, y) || at(x, y - 1) || at(x, y + 1)) out[i] = "O";
                } else if (k === "B") {
                    if (!at(x, y - 1) || !at(x, y - 2)) out[i] = "L";
                    else if (!at(x, y + 1) || !at(x, y + 2)) out[i] = "M";
                    else if ((x + y) & 1 && !at(x, y + 3)) out[i] = "M";
                } else if (k === "L") {
                    if (!at(x, y - 1)) out[i] = "X";
                } else if (k === "D") {
                    if (!at(x, y - 1) && (x + y) & 1) out[i] = "M";
                }
            }
        }
        return { grid: out, snout, ha };
    };
}

/** Starts the effects engine on a canvas; returns a no-op engine where 2D canvas is missing. */
export function createEffortBackdrop(canvas: HTMLCanvasElement, theme: () => { base: string; dark: boolean }): EffortBackdrop {
    const ctx = canvas.getContext("2d");
    const off = document.createElement("canvas");
    off.width = DW;
    off.height = DH;
    const o = off.getContext("2d", { willReadFrequently: true });
    if (!ctx || !o) return { play() {}, resize() {}, destroy() {} };
    const paint = createRig(o);

    let W = 0;
    let H = 0;
    let dpr = 1;
    let parts: Particle[] = [];
    let fx: Effect[] = [];
    let dragon: Dragon | null = null;
    let raf = 0;
    let last = 0;
    let glow = 0;
    let glowT = 0;
    let gx = 26;
    let gy = 0;
    let dark = true;
    let base: RGB = [213, 94, 0];
    let pal = palette(base, dark);
    let ink = inkOf(pal, dark);

    const resize = () => {
        const r = canvas.getBoundingClientRect();
        dpr = window.devicePixelRatio || 1;
        W = r.width;
        H = r.height;
        canvas.width = Math.round(W * dpr);
        canvas.height = Math.round(H * dpr);
    };

    const cellLine = (x0: number, y0: number, x1: number, y1: number, c: number, prog: number, dash: boolean, fade: number) => {
        const n = Math.max(1, Math.ceil(Math.hypot(x1 - x0, y1 - y0) / c));
        const m = Math.floor(n * prog);
        for (let i = 0; i <= m; i++) {
            if (dash && i % 2) continue;
            const x = Math.round(lerp(x0, x1, i / n) / c);
            const y = Math.round(lerp(y0, y1, i / n) / c);
            if (fade > bay(x, y)) ctx.fillRect(x * c, y * c, c, c);
        }
    };

    const motes = (n: number, spread: number) => {
        for (let i = 0; i < n; i++) {
            parts.push({ kind: "mote", x: gx + rand(-8, spread), y: gy + rand(-10, 18), vx: rand(0.1, 0.6), vy: -rand(0.5, 1.3), ph: rand(0, 6), l: rand(26, 46) | 0, L: 46, s: Math.random() < 0.35 ? 3 : 2 });
        }
    };

    const makeStars = (now: number): Stars => {
        const n = 7;
        const pts: Pt[] = [];
        for (let i = 0; i < n; i++) {
            pts.push([W * (0.14 + (0.78 * i) / (n - 1)) + rand(-14, 14), H * (0.14 + 0.5 * (0.5 + 0.5 * Math.sin(i * 2.1 + rand(-0.4, 0.4))))]);
        }
        const links: Pt[] = [];
        for (let i = 0; i < n - 1; i++) links.push([i, i + 1]);
        links.push([1, 4], [3, 6]);
        return { k: "stars", t0: now, dur: BACKDROP_MS.medium, pts, links };
    };

    const makeStorm = (now: number): Storm => {
        const sx = gx + 4;
        const sy = gy - 16;
        const ex = W * rand(0.62, 0.9);
        const ey = rand(14, 40);
        const main = bolt(sx, sy, ex, ey, Math.min(46, H * 0.3));
        const br: Pt[][] = [];
        for (let k = 0; k < 3; k++) {
            const [bx, by] = main[(rand(0.25, 0.8) * main.length) | 0];
            const a = Math.atan2(ey - sy, ex - sx) + rand(0.4, 0.9) * (Math.random() < 0.5 ? 1 : -1);
            const l = rand(50, 110);
            br.push(bolt(bx, by, bx + Math.cos(a) * l, by + Math.sin(a) * l, 18));
        }
        for (let i = 0; i < 14; i++) {
            const a = rand(0, 6.28);
            const sp = rand(1.5, 4);
            parts.push({ kind: "fire", x: ex, y: ey, vx: Math.cos(a) * sp, vy: Math.sin(a) * sp, fr: 0.9, g: 0.08, l: rand(8, 14) | 0, L: 14, s: 2, delay: 3 });
        }
        return { k: "storm", t0: now, dur: BACKDROP_MS.high, main, br };
    };

    const drawStars = (e: Stars, t: number) => {
        const el = t - e.t0;
        const out = el > e.dur - 600 ? Math.max(0, (e.dur - el) / 600) : 1;
        const c = 2;
        ctx.globalAlpha = dark ? 0.9 : 1;
        e.links.forEach(([a, b], j) => {
            const st = j >= e.pts.length - 1 ? Math.max(a, b) * 150 + 260 : b * 150 + 40;
            const p = Math.min(1, Math.max(0, (el - st) / 220));
            if (p <= 0) return;
            const [x0, y0] = e.pts[a];
            const [x1, y1] = e.pts[b];
            ctx.fillStyle = ink.B;
            cellLine(x0, y0, x1, y1, c, p, true, out * 0.85);
            if (p < 1) {
                ctx.fillStyle = ink.Y;
                ctx.fillRect(Math.round(lerp(x0, x1, p) / c) * c - 1, Math.round(lerp(y0, y1, p) / c) * c - 1, 4, 4);
            }
        });
        e.pts.forEach(([x, y], i) => {
            const p = (el - i * 150) / 160;
            if (p <= 0) return;
            const tw = 0.5 + 0.5 * Math.sin(el * 0.012 + i * 1.9);
            const arm = Math.round(p < 1 ? p * 4 : 2 + tw * 2);
            const X = Math.round(x / c) * c;
            const Y = Math.round(y / c) * c;
            if (out < 1 && out < bay(X / c, Y / c)) return;
            ctx.fillStyle = ink.Y;
            ctx.fillRect(X - 1, Y - 1, 4, 4);
            for (let k = 2; k <= arm + 1; k++) {
                ctx.fillStyle = k > arm ? ink.L : ink.H;
                ctx.fillRect(X + k * c - 1, Y, c, c);
                ctx.fillRect(X - k * c, Y, c, c);
                ctx.fillRect(X, Y + k * c - 1, c, c);
                ctx.fillRect(X, Y - k * c, c, c);
            }
            if (p >= 1 && p < 1.6) {
                ctx.fillStyle = ink.L;
                const r = Math.round((p - 1) * 12);
                for (let q = 0; q < 8; q++) {
                    const aa = (q * Math.PI) / 4;
                    ctx.fillRect(X + Math.round((Math.cos(aa) * r) / c) * c, Y + Math.round((Math.sin(aa) * r) / c) * c, c, c);
                }
            }
        });
    };

    const drawStorm = (e: Storm, t: number) => {
        const el = t - e.t0;
        const c = 2;
        const on = el < 90 || (el > 150 && el < 270) || (el > 330 && el < 620);
        if (el < 270 && on) {
            ctx.globalAlpha = dark ? 0.35 : 0.45;
            ctx.fillStyle = ink.X;
            for (let y = 0; y * c < H; y += 2) for (let x = 0; x * c < W; x += 2) if (bay(x / 2, y / 2) < 0.22 * (1 - el / 270)) ctx.fillRect(x * c, y * c, c, c);
        }
        if (!on && el < 620) return;
        const after = el >= 620 ? (el - 620) / (e.dur - 620) : 0;
        const core = on ? ink.Y : after < 0.35 ? ink.H : after < 0.6 ? ink.L : after < 0.85 ? ink.B : ink.M;
        const halo = on ? ink.L : ink.B;
        const fade = on ? 1 : 1 - after;
        const paths: [Pt[], number][] = [[e.main, 1], ...e.br.map((b): [Pt[], number] => [b, 0.7])];
        for (const [pts, wt] of paths) {
            const n = Math.max(2, Math.floor(pts.length * Math.min(1, el / 70)));
            for (let i = 0; i < n - 1; i++) {
                const [x0, y0] = pts[i];
                const [x1, y1] = pts[i + 1];
                ctx.globalAlpha = 1;
                ctx.fillStyle = halo;
                const m = Math.max(1, Math.ceil(Math.hypot(x1 - x0, y1 - y0) / c));
                for (let j = 0; j <= m; j++) {
                    const x = Math.round(lerp(x0, x1, j / m) / c);
                    const y = Math.round(lerp(y0, y1, j / m) / c);
                    if (fade * wt * 0.6 > bay(x, y)) {
                        ctx.fillRect(x * c, (y - 1) * c, c, c);
                        ctx.fillRect(x * c, (y + 1) * c, c, c);
                    }
                }
                ctx.fillStyle = core;
                cellLine(x0, y0, x1, y1, c, 1, false, fade * (wt < 1 ? 0.9 : 1.01));
            }
        }
    };

    const drawRipple = (e: Ripple, t: number) => {
        const q = (t - e.t0) / e.dur;
        const r = 12 + ease(q) * e.r;
        ctx.globalAlpha = dark ? 0.75 : 1;
        for (let k = 0; k < 4; k++) {
            const rr = r - k * P;
            if (rr < 2) continue;
            const v = (1 - q) * (1 - k / 4.2);
            const col = k === 0 ? ink.H : k < 2 ? ink.L : ink.B;
            const n = Math.ceil(((2 * Math.PI * rr) / P) * 1.2);
            for (let j = 0; j < n; j++) {
                const a = (2 * Math.PI * j) / n;
                const cx = Math.round((e.ox + Math.cos(a) * rr) / P);
                const cy = Math.round((e.oy + Math.sin(a) * rr) / P);
                if (v > bay(cx, cy)) {
                    ctx.fillStyle = col;
                    ctx.fillRect(cx * P, cy * P, P, P);
                }
            }
        }
    };

    /** A turbulent dithered cone along the head's aim. */
    const drawFlame = (d: Dragon, t: number) => {
        const b = d.bt;
        if (b <= 0 || b >= 1 || !d.snout) return;
        const T = t / 1000;
        const c = 2;
        const ox = d.x + d.snout[0] * S;
        const oy = d.y + d.snout[1] * S;
        const maxL = Math.min(W * 0.62, 400);
        const len = maxL * ease(Math.min(1, b / 0.16));
        const u0 = b > 0.82 ? ease((b - 0.82) / 0.18) * len : 0;
        const ca = Math.cos(d.ha);
        const sa = Math.sin(d.ha);
        const gr = ctx.createRadialGradient(ox, oy, 2, ox + ca * len * 0.3, oy + sa * len * 0.3, Math.max(3, len * 0.55));
        gr.addColorStop(0, `rgba(${base.join(",")},${dark ? 0.28 : 0.3})`);
        gr.addColorStop(1, `rgba(${base.join(",")},0)`);
        ctx.globalAlpha = 1;
        ctx.fillStyle = gr;
        ctx.fillRect(0, 0, W, H);
        const seen = new Set<number>();
        for (let u = u0; u < len; u += 1.6) {
            const r = 2.2 + u * 0.17 + 2.2 * Math.sin(u * 0.08 - T * 13) + 1.4 * Math.sin(u * 0.21 + T * 21);
            const wv = Math.sin(u * 0.045 - T * 8) * u * 0.05 + Math.sin(u * 0.12 - T * 17) * u * 0.018;
            const rise = -u * u * 0.00022;
            for (let v = -r - 3; v <= r + 3; v += 1.6) {
                const dv = Math.abs(v - wv) / r;
                if (dv > 1.15) continue;
                const turb = 0.72 + 0.28 * Math.sin(u * 0.33 - T * 28 + v * 0.55) * Math.cos(u * 0.13 + v * 0.9 - T * 11);
                const tipf = 1 - Math.pow((u - u0) / (len - u0 + 1), 2.4) * 0.95;
                const neck = Math.min(1, (u - u0 + 4) / 10);
                const I = Math.max(0, 1 - dv) ** 0.75 * tipf * turb * neck * (u0 > 0 ? Math.min(1, (u - u0) / 40) : 1);
                const cx = Math.round((ox + ca * u - sa * v) / c);
                const cy = Math.round((oy + sa * u + ca * v + rise) / c);
                const key = cx * 9973 + cy;
                if (seen.has(key)) continue;
                seen.add(key);
                const lv = I * 5.2 - (dv > 1 ? 1 : 0);
                const i = Math.floor(lv);
                const q = lv - i > bay(cx, cy) ? i : i - 1;
                if (q < 0) continue;
                ctx.globalAlpha = q === 0 ? 0.75 : 1;
                ctx.fillStyle = ink.flame[Math.min(4, q)];
                ctx.fillRect(cx * c, cy * c, c, c);
            }
        }
        if (Math.random() < 0.9) {
            const u = len * rand(0.55, 1);
            parts.push({ kind: "smoke", x: ox + ca * u, y: oy + sa * u, vx: rand(-0.3, 0.6), vy: -rand(0.4, 1.1), l: rand(18, 30) | 0, L: 30, s: 4 });
        }
        if (Math.random() < 0.8) {
            const u = len * rand(0.2, 0.9);
            parts.push({ kind: "ember", x: ox + ca * u + rand(-6, 6), y: oy + sa * u + rand(-6, 6), vx: ca * rand(1, 3), vy: -rand(0.5, 1.6), g: 0.02, l: rand(10, 18) | 0, L: 18, s: 2 });
        }
    };

    const step = (t: number) => {
        fx = fx.filter((e) => t < e.t0 + e.dur);
        glow += (glowT - glow) * 0.06;
        parts = parts.filter((p) => {
            if (p.delay) {
                p.delay--;
                return true;
            }
            if (p.kind === "mote") {
                p.ph = (p.ph ?? 0) + 0.22;
                p.x += p.vx + Math.sin(p.ph) * 0.45;
                p.y += p.vy;
                p.vy *= 0.995;
            } else if (p.kind === "smoke") {
                p.x += p.vx;
                p.y += p.vy;
                p.s = 4 + (1 - p.l / p.L) * 8;
            } else {
                p.x += p.vx;
                p.y += p.vy;
                p.vy += p.g ?? 0;
                p.vx *= p.fr ?? 1;
                p.vy *= p.fr ?? 1;
            }
            return --p.l > 0;
        });
        const d = dragon;
        if (!d) return;
        const p = (t - d.t0) / d.dur;
        if (p >= 1) {
            dragon = null;
            glowT = 0;
            return;
        }
        if (p < 0) return;
        const hx = W * 0.12;
        const hy = -H * 0.02;
        let x: number;
        let y: number;
        let hover = 0;
        if (p < 0.28) {
            const q = ease(p / 0.28);
            x = -330 + (hx + 330) * q;
            y = H * 0.62 + (hy - H * 0.62) * q - Math.sin(q * Math.PI) * 18;
        } else if (p < 0.74) {
            const q = (p - 0.28) / 0.46;
            hover = 1;
            x = hx + Math.sin(q * Math.PI * 2) * 6 + q * 14;
            y = hy + Math.sin(q * Math.PI * 3) * 3;
        } else {
            const q = ease((p - 0.74) / 0.26);
            x = hx + 14 + (W + 80 - hx) * q;
            y = hy - (hy + 200) * q * q;
        }
        d.bt = p > 0.36 && p < 0.7 ? (p - 0.36) / 0.34 : 0;
        const breath = d.bt > 0 && d.bt < 0.9;
        const windup = p > 0.31 && p < 0.36;
        d.ph += hover ? (breath ? 0.24 : 0.29) : 0.4;
        d.T = (t - d.t0) / 1000;
        const tp = p < 0.28 ? -0.18 + 0.12 * Math.sin(p * 20) : hover ? -0.55 : -0.32;
        const th = windup ? -0.35 : breath ? 0.3 + 0.05 * Math.sin(d.T * 3) : d.pitch * 0.25;
        d.pitch += (tp - d.pitch) * 0.09;
        d.legs += (hover - d.legs) * 0.08;
        d.head += (th - d.head) * (windup ? 0.25 : 0.16);
        d.jaw += ((breath ? 1 : windup ? 0.25 : 0) - d.jaw) * 0.3;
        const lift = -Math.cos(d.ph) * (hover ? 4 : 3);
        const recoil = breath ? Math.sin(d.T * 30) * 0.6 : 0;
        d.x = Math.round((x - recoil * S) / S) * S;
        d.y = Math.round((y + lift * S) / S) * S;
        if (Math.random() < (hover ? 0.4 : 0.25)) {
            parts.push({ kind: "ember", x: d.x + rand(30, 90) * S, y: d.y + rand(55, 70) * S, vx: rand(-0.8, 0.2), vy: rand(0.3, 0.9), g: 0.025, l: rand(12, 20) | 0, L: 20, s: 2 });
        }
    };

    const draw = (t: number) => {
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        ctx.imageSmoothingEnabled = false;
        ctx.clearRect(0, 0, W, H);
        if (glow > 0.01) {
            const gr = ctx.createRadialGradient(W * 0.35, H * 0.4, 10, W * 0.35, H * 0.4, Math.max(11, W * 0.7));
            gr.addColorStop(0, `rgba(${base.join(",")},${(dark ? 0.2 : 0.22) * glow})`);
            gr.addColorStop(1, `rgba(${base.join(",")},0)`);
            ctx.globalAlpha = 1;
            ctx.fillStyle = gr;
            ctx.fillRect(0, 0, W, H);
        }
        for (const e of fx) {
            if (e.k === "stars") drawStars(e, t);
            else if (e.k === "storm") drawStorm(e, t);
            else drawRipple(e, t);
        }
        for (const p of parts) {
            if (p.delay) continue;
            const r = p.l / p.L;
            if (p.kind === "smoke") {
                const s = Math.round(p.s / 2) * 2;
                const X = Math.round(p.x / 2);
                const Y = Math.round(p.y / 2);
                ctx.globalAlpha = r * (dark ? 0.5 : 0.6);
                ctx.fillStyle = ink.smoke;
                for (let yy = 0; yy < s; yy += 2) for (let xx = 0; xx < s; xx += 2) if (bay(X + xx / 2, Y + yy / 2) < 0.55) ctx.fillRect(X * 2 + xx - s / 2, Y * 2 + yy - s / 2, 2, 2);
                continue;
            }
            if (p.kind === "mote") {
                const ph = p.ph ?? 0;
                ctx.globalAlpha = Math.min(1, r * 2) * (0.55 + 0.45 * Math.sin(ph * 1.7));
                ctx.fillStyle = Math.sin(ph * 1.7) > 0.6 ? ink.Y : ink.L;
            } else if (p.kind === "fire") {
                ctx.globalAlpha = Math.min(1, r * 1.6);
                ctx.fillStyle = r > 0.6 ? ink.Y : r > 0.35 ? ink.H : ink.L;
            } else if (p.kind === "ember") {
                ctx.globalAlpha = Math.min(1, r * 1.5);
                ctx.fillStyle = r > 0.6 ? ink.Y : ink.H;
            } else {
                ctx.globalAlpha = Math.min(1, p.l / 6) * 0.8;
                ctx.fillStyle = ink.ash;
            }
            ctx.fillRect(Math.round(p.x / S) * S, Math.round(p.y / S) * S, p.s, p.s);
        }
        ctx.globalAlpha = 1;
        if (dragon && t >= dragon.t0) {
            const r = paint(dragon);
            dragon.snout = r.snout;
            dragon.ha = r.ha;
            for (let y = 0; y < DH; y++) {
                for (let x = 0; x < DW; x++) {
                    const k = r.grid[y * DW + x];
                    if (k) {
                        ctx.fillStyle = pal[k];
                        ctx.fillRect(dragon.x + x * S, dragon.y + y * S, S, S);
                    }
                }
            }
            drawFlame(dragon, t);
        }
    };

    const loop = (t: number) => {
        raf = 0;
        if (t - last >= FRAME_MS) {
            last = t;
            step(t);
            draw(t);
        }
        if (dragon || parts.length || fx.length || glow > 0.01) raf = requestAnimationFrame(loop);
        else {
            ctx.setTransform(1, 0, 0, 1, 0, 0);
            ctx.clearRect(0, 0, canvas.width, canvas.height);
        }
    };

    const play = (from: number, to: number, origin: BackdropOrigin) => {
        if (to === from) return;
        resize();
        const th = theme();
        base = parseColor(th.base);
        dark = th.dark;
        pal = palette(base, dark);
        ink = inkOf(pal, dark);
        gx = origin.x;
        gy = origin.y;
        const now = performance.now();
        if (to > from) {
            if (to === 1) {
                motes(14, 40);
                fx.push({ k: "ripple", t0: now, dur: BACKDROP_MS.low, r: 110, ox: gx, oy: gy });
            } else if (to === 2) fx.push(makeStars(now));
            else if (to === 3) fx.push(makeStorm(now));
            else if (to === 4) {
                glowT = 1;
                dragon = { t0: now + 300, dur: BACKDROP_MS.max - 300, x: -400, y: 0, ph: 0, T: 0, pitch: -0.18, legs: 0, head: 0, jaw: 0, bt: 0, ha: 0 };
            }
        } else {
            dragon = null;
            glowT = 0;
            fx = [];
            parts = parts.filter((p) => p.kind === "mote");
            for (let i = 0; i < (from - to) * 10; i++) {
                parts.push({ kind: "ash", x: gx + rand(-10, W * (0.1 + from * 0.1)), y: gy + rand(-H * 0.4, 10), vx: rand(-0.3, 0.3), vy: rand(0.3, 0.9), g: 0.08, l: rand(10, 16) | 0, L: 16, s: 3 });
            }
        }
        if (!raf) raf = requestAnimationFrame(loop);
    };

    return {
        play,
        resize,
        destroy() {
            if (raf) cancelAnimationFrame(raf);
            raf = 0;
            parts = [];
            fx = [];
            dragon = null;
        },
    };
}
