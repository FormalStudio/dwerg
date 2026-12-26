// SPDX-License-Identifier: MIT
// node render.mjs light 3840 2400 loom-light.webp
// node render.mjs dark 3024 1964 loom-dark.png
import { spawnSync } from "node:child_process";

const [hour, width, height, output] = process.argv.slice(2);
const w = Number(width), h = Number(height);
if (!["light", "dark"].includes(hour) || !Number.isInteger(w) || !Number.isInteger(h) ||
    w < 1 || h < 1 || !/\.(webp|png)$/.test(output)) {
    throw Error("usage: node render.mjs light|dark width height output.webp|output.png");
}
const night = hour === "dark";
const { abs, cos, exp, max, min, round, sin, sqrt } = Math;
const mix = (a, b, t) => a + (b - a) * t;
const clamp = t => max(0, min(1, t));
const ease = t => t * t * (3 - 2 * t);
const step = (a, b, t) => ease(clamp((t - a) / (b - a)));
const rgb = hex => [hex >> 16, (hex >> 8) & 255, hex & 255];
const colour = (day, evening) => rgb(night ? evening : day);
const blend = (a, b, t) => [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)];

function gradient(stops) {
    const colours = stops.map(([at, day, evening]) => [at, colour(day, evening)]);
    return t => {
        let i = 1;
        while (i < colours.length - 1 && t > colours[i][0]) i++;
        const [u, start] = colours[i - 1], [v, end] = colours[i];
        const amount = clamp((t - u) / (v - u));
        return blend(start, end, mix(amount, ease(amount), 0.34));
    };
}

const sky = gradient([
    [-0.25, 0x5387a2, 0x091530], [0.14, 0x94c9cc, 0x103044],
    [0.50, 0xf5ebca, 0x306475], [0.96, 0xffbb79, 0xc17a54],
]);
const teal = gradient([
    [-0.25, 0x4ab392, 0x128191], [0.05, 0xb4eac3, 0x40ceb1], [0.22, 0x49ceac, 0x08a4a8],
    [0.53, 0x1295a0, 0x027285], [1, 0x125882, 0x0d2757],
]);
const copper = gradient([
    [-0.30, 0xffb565, 0xf49849], [0.14, 0xf97248, 0xca474a],
    [0.63, 0xd54759, 0x911d58], [1, 0x86295d, 0x451943],
]);
const cream = rgb(0xffe6bc), reflected = rgb(0xb85c38);
const cool = { dye: teal, rim: colour(0xfcffd7, 0x71ffe3), shade: colour(0x062b50, 0x030921) };
const warm = { dye: copper, rim: colour(0xffedb5, 0xffb064), shade: colour(0x561948, 0x160a2a) };

const folds = Array.from({ length: 26 }, (_, index) => {
    const t = index / 25, angle = -0.7 + t * 0.85;
    return {
        t, x: 0.78 - 0.46 * t, y: 1.02 + 0.35 * t, cos: cos(angle), sin: sin(angle),
        major: 1.25 - 0.42 * t, minor: 0.5 - 0.054 * t, gap: 0.018 + (1 - t) ** 2 * 0.066,
        along: 0, depth: 0,
    };
});

function fan(base, x, y, paper) {
    // All folds below the first opaque one are hidden. The rest can still cast a shadow.
    let first = 0;
    for (let i = folds.length - 1; i >= 0; i--) {
        const f = folds[i];
        const dx = (x - f.x) * 1.6, dy = y - f.y;
        const u = (dx * f.cos + dy * f.sin) / f.major, v = (dy * f.cos - dx * f.sin) / f.minor;
        f.along = u;
        f.depth = (1 - sqrt(u * u + v * v)) * f.minor;
        if (f.depth >= 0.8 / h) {
            first = i;
            break;
        }
    }

    const { rim, shade, dye } = paper;
    let cast = paper === warm && !night ? blend(reflected, shade, step(0.76, 0.625, x)) : shade;
    let transmission = 1;
    for (let i = first; i < folds.length; i++) {
        const { depth, along, gap, t } = folds[i];
        if (depth < -0.38) continue;
        if (depth < 0) {
            transmission *= 1 - (0.55 * exp(depth / (gap * 0.32)) + 0.022 * exp(depth / 0.085));
            if (depth < -0.8 / h) continue;
        }
        if (transmission < 1) base = blend(base, cast, 1 - transmission);
        transmission = 1;
        cast = shade;

        const position = (paper === warm ? -0.15 : 0.08) + t * 0.81 + 0.36 * along;
        const light = exp(-(((along + 0.3 + t * 0.20) * 2.65) ** 2));
        const d = max(depth, 0);
        let face = blend(dye(position), rim, 0.39 * light + 0.19 * exp(-d / 0.034));
        face = blend(face, shade, 0.35 * step(0, 0.56, d) + 0.45 * step(0.32, 0.85, abs(along)));
        face = blend(face, rim, 0.62 * exp(-d * 920) + 0.11 * exp(-d * 175));
        base = blend(base, face, step(-0.8 / h, 0.8 / h, depth));
    }
    return blend(base, cast, 1 - transmission);
}

function loom(x, y) {
    let light = sky(y * 0.58 + 0.35 * x);
    if (!night) light = blend(light, cream, 0.66 * step(0.19, 0.42, y) * step(0.48, 0.22, x));
    const back = fan(light, x, y + 0.05, cool);
    return fan(back, 1 - x + 0.08, y - 0.23, warm);
}

const bayer = (x, y) => ((x * 2 + y * y * 3) % 4) / 4;
const grain = Array.from({ length: 64 }, (_, i) => {
    const x = i % 8, y = i >> 3;
    return bayer(x, y) + bayer(x >> 1, y >> 1) / 4 + bayer(x >> 2, y >> 2) / 16 - 63 / 128;
});

// Keep the full precision for a 16-bit print. A lossy encoder would smooth the dither away again.
const print = output.endsWith(".png");
const pixels = Buffer.alloc(w * h * 6);
for (let row = 0, p = 0; row < h; row++) {
    for (let column = 0; column < w; column++) {
        const sample = loom((column + 0.5) / w, (row + 0.5) / h);
        const offset = print ? 0 : grain[(row % 8) * 8 + column % 8];
        for (const channel of sample) {
            pixels.writeUInt16BE(round(clamp((channel + offset) / 255) * 65535), p);
            p += 2;
        }
    }
}
const args = ["-size", w + "x" + h, "-depth", "16", "-endian", "MSB", "rgb:-", "-strip"];
if (!print) args.push("-depth", "8", "-define", "webp:lossless=true", "-quality", "93");
const result = spawnSync("magick", [...args, output], { input: pixels, stdio: ["pipe", "ignore", "inherit"] });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
