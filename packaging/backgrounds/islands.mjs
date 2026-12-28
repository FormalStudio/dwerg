// SPDX-License-Identifier: MIT
// node islands.mjs caldera|strait|dunes light|dark [width]
import { spawnSync } from "node:child_process";

const [scene, hour, width = "5120"] = process.argv.slice(2);
const night = hour === "dark", w = Number(width), h = Math.round(w / 1.6);
const { abs, sin, cos, exp, floor, hypot, min, max, round } = Math;
const clamp = x => min(1, max(0, x));
const smooth = x => x * x * (3 - 2 * x);
const step = (a, b, x) => smooth(clamp((x - a) / (b - a)));
const mix = (a, b, f) => a + f * (b - a);
const blend = (a, b, f) => [mix(a[0], b[0], f), mix(a[1], b[1], f), mix(a[2], b[2], f)];
const rgb = n => [n >> 16, (n >> 8) & 255, n & 255];
const inks = (light, dark) => (night ? dark : light).map(rgb);
function hash(i) {
    i = Math.imul(i ^ (i >>> 16), 0x7feb352d);
    i = Math.imul(i ^ (i >>> 15), 0x846ca68b);
    return ((i ^ (i >>> 16)) >>> 0) / 4294967296;
}
function noise(x) {
    const n = floor(x);
    return mix(hash(n), hash(n + 1), smooth(x - n)) - 0.5;
}
function ridge(x, id) {
    let v = 0;
    for (let i = 0; i < 10; i++) v += noise(id * 2567 + x * 7 * 2 ** i) * 0.58 ** i;
    return v;
}
const disc = (base, ink, d, radius) => blend(base, ink, step(radius + 1 / h, radius - 1 / h, d));
const [zenith, horizon, glow, sun, far, near, fog] = inks(
    [0x6799ba, 0xffe6bc, 0xffb464, 0xfffce4, 0xaf7872, 0x103044, 0xffdda4],
    [0x040a24, 0x637ec4, 0x8cdfeb, 0xeaeee2, 0x38477f, 0x050b1b, 0x4daea8]);
function caldera(x) {
    const ridges = Array.from({length: 9}, (_, i) => {
        const t = i / 8;
        const shoulder = i % 2 ? x : 1 - x;
        const peak = i === 0 ? 0.24 * exp(-abs(x - 0.43) * 10) : 0;
        return 0.53 + 0.425 * t - shoulder ** 2 * (0.15 + 0.24 * t) - peak
            + (0.06 + t * 0.025) * ridge(x, i + 41) + 0.03 * sin(x * 13 + i * 5);
    });
    return y => {
        const d = hypot((x - 0.655) * 1.6, y - 0.342);
        let c = blend(zenith, horizon, step(-0.15, 0.55, y));
        c = blend(c, glow, 0.8 * exp(-4.3 * d));
        c = disc(c, sun, d, 0.065);
        for (let i = 0; i < ridges.length; i++) {
            const z = y - ridges[i];
            if (z < -1 / h) continue;
            const t = i / 8;
            let face = blend(far, near, t ** 0.72);
            const haze = (0.12 + 0.49 * step(0, 0.14, z)) * (1 - t) * (0.6 + 0.8 * exp(-3 * d));
            face = blend(face, fog, haze);
            c = blend(c, face, step(-1 / h, 1 / h, z));
        }
        return c;
    };
}

const [sky, air, discInk, sea, deep, land, headland] = inks(
    [0x62bbc9, 0xffefcd, 0xfffcde, 0x5bc3c6, 0x096988, 0x42828f, 0x0d435b],
    [0x211948, 0xff8461, 0xffdf8a, 0xac5372, 0x231442, 0x643659, 0x120f2c]);
function strait(x) {
    const dx = (x - 0.36) * 1.6;
    const cliffs = Array.from({length: 5}, (_, i) => {
        const right = i % 2 === 0;
        const tip = (right ? x : 1 - x) - [0.46, 0.72, 0.57, 0.83, 0.73][i];
        const foot = 0.556 + i * i * 0.024 - 0.06 * tip + 0.03 * (i === 0 ? tip : 0);
        const top = foot - max(0, tip) ** 0.7 * (0.35 + i * 0.12) * (1 + 0.29 * ridge(x, i + 18));
        return [top, foot, blend(land, headland, i / 4)];
    });
    return y => {
        const d = hypot(dx, y - 0.406);
        let c = blend(sky, air, step(-0.12, 0.59, y));
        c = blend(c, discInk, 0.36 * exp(-d * 4));
        c = disc(c, discInk, d, 0.094);
        const z = y - 0.55;
        if (z > 0) {
            const wave = noise(y * 550 + 4 * sin(x * 21)) + noise(y * 1430 + x * 18);
            c = blend(sea, deep, clamp(z * 2 + wave * 0.045));
            const width = 0.052 + 0.032 * sin(y * 785) + 0.044 * wave;
            const shine = step(width + 0.008, width, abs(dx + 0.032 * wave));
            c = blend(c, discInk, (shine * 0.76 + 0.23 * exp(-dx * dx * 8)) * exp(-z * 4));
        }
        for (const [top, foot, ink] of cliffs) {
            if (top < foot && y > top) {
                const edge = step(0, 1 / h, y - top);
                const shade = y < foot ? 1 : 0.42 * step(foot + (foot - top) * 0.75, foot, y);
                c = blend(c, ink, edge * shade);
            }
        }
        return c;
    };
}

const [high, low, sand, slope, shade, edge] = inks(
    [0x8ecad8, 0xffedc3, 0xffce81, 0xd86939, 0x803148, 0xffefac],
    [0x150f30, 0xf48669, 0xe84e52, 0x641c49, 0x100d2b, 0xffaa61]);
function dunes(x) {
    const crests = Array.from({length: 7}, (_, i) => {
        const a = x * (4.2 + i * 0.45) + i * 2.44;
        return [0.41 + i * 0.089 + (0.07 + 0.018 * i) * cos(a) + 0.03 * sin(a * 1.6), sin(a)];
    });
    return y => {
        let c = blend(high, low, step(-0.16, 0.46, y));
        for (let i = 0; i < crests.length; i++) {
            const [at, tilt] = crests[i], z = y - at;
            if (z < -1 / h) continue;
            const light = step(-0.5, 0.95, tilt + 0.42 - 2.3 * z);
            const base = blend(slope, shade, step(0.1, 1, i / 6 + z));
            const face = blend(base, sand, (0.15 + 0.85 * light) * exp(-z * 6));
            const rim = (0.23 + 0.2 * light) * exp(-max(0, z) * 450);
            c = blend(c, blend(face, edge, rim), step(-1 / h, 1 / h, z));
        }
        return c;
    };
}

const draw = {caldera, strait, dunes}[scene];
if (!draw || !["light", "dark"].includes(hour)) throw Error("expected a scene and light or dark");
const data = Buffer.alloc(w * h * 3);
for (let i = 0; i < w; i++) {
    const column = draw((i + 0.5) / w);
    for (let j = 0; j < h; j++) {
        const c = column((j + 0.5) / h);
        let p = (i + j * w) * 3;
        const offset = ((i * 3 + j * 5) % 8 - 3.5) / 8;
        for (const v of c) data[p++] = min(255, max(0, round(v + offset)));
    }
}
const args = ["-size", w + "x" + h, "-depth", "8", "rgb:-", "-strip", "-define", "webp:lossless=true",
    "-quality", "74", scene + "-" + hour + ".webp"];
const result = spawnSync("magick", args, { input: data, stdio: ["pipe", "ignore", "inherit"] });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
