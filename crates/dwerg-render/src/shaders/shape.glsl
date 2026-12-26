precision highp float;

// Mesa makes a shader of its own for each value that a uniform has in the condition of a branch. One that moves would have it
// compile in every frame, so branches are only on what has a few values: `clips`, `which` and `soft`.

uniform vec4 turn;
uniform vec2 shift;
uniform vec4 box;
uniform vec4 radius;
uniform vec4 inner;
uniform vec4 inner_radius;
uniform vec2 fade;
uniform float clips;
// 1 for a clip that takes away its corners only, and 0 for one that ends at its sides.
uniform vec3 open;
uniform vec4 clip_0;
uniform vec4 clip_0_radius;
uniform vec4 clip_1;
uniform vec4 clip_1_radius;
uniform vec4 clip_2;
uniform vec4 clip_2_radius;

// The middle of this pixel, from the upper left corner of the element. It comes from gl_FragCoord and not from a
// varying: a varying differs in its last bits with the rectangle that is drawn, and a partial redraw has to give the
// bytes of a full one.
vec2 here() {
    return vec2(dot(turn.xy, gl_FragCoord.xy), dot(turn.zw, gl_FragCoord.xy)) + shift;
}

// How much of the pixel around p is in a rectangle (left, top, right, bottom) with round corners (from the upper left
// one, clockwise).
float covered(vec2 p, vec4 rect, vec4 radii) {
    vec2 sides = clamp(min(p + 0.5, rect.zw) - max(p - 0.5, rect.xy), 0.0, 1.0);
    vec2 middle = (rect.xy + rect.zw) * 0.5;
    vec2 q = p - middle;
    float r = q.x < 0.0 ? (q.y < 0.0 ? radii.x : radii.w) : (q.y < 0.0 ? radii.y : radii.z);
    vec2 d = abs(q) - (rect.zw - rect.xy) * 0.5 + r;
    if (d.x <= 0.0 || d.y <= 0.0) {
        return sides.x * sides.y;
    }
    // The area of a pixel that a straight edge along the circle leaves. By the distance alone, as it is mostly done, a
    // ring is a tenth wider on the diagonal.
    float away = length(d);
    vec2 n = d / away;
    float a = max(n.x, n.y), b = max(min(n.x, n.y), 0.001);
    float t = r - away + 0.5 * (a + b);
    float left = a + b - t;
    float area = t < b ? t * t / (2.0 * a * b) : t < a ? (t - 0.5 * b) / a : 1.0 - left * left / (2.0 * a * b);
    area = t <= 0.0 ? 0.0 : left <= 0.0 ? 1.0 : area;
    return min(sides.x * sides.y, area);
}

// How much of the pixel a clip leaves.
float cut(vec2 p, vec4 rect, vec4 radii, float open) {
    vec2 sides = clamp(min(p + 0.5, rect.zw) - max(p - 0.5, rect.xy), 0.0, 1.0);
    return covered(p, rect, radii) + open * (1.0 - sides.x * sides.y);
}

// The least of all shapes and not their product, which would make an edge that two of them share too thin.
float coverage(vec2 p) {
    float c = covered(p, box, radius) - covered(p, inner, inner_radius);
    if (clips > 0.5) c = min(c, cut(p, clip_0, clip_0_radius, open.x));
    if (clips > 1.5) c = min(c, cut(p, clip_1, clip_1_radius, open.y));
    if (clips > 2.5) c = min(c, cut(p, clip_2, clip_2_radius, open.z));
    c = max(c, 0.0);
    c *= max(clamp((p.x - box.x) * fade.x, 0.0, 1.0), 1.0 - sign(fade.x));
    c *= max(clamp((box.z - p.x) * fade.y, 0.0, 1.0), 1.0 - sign(fade.y));
    return c;
}

float bayer2(vec2 at) {
    vec2 cell = floor(at);
    return fract(cell.x * 0.5 + cell.y * cell.y * 0.75);
}

// A Bayer matrix of 8 by 8, from 0 to 63/64. All of it is exact in a float.
float bayer8(vec2 at) {
    return bayer2(at) + bayer2(at * 0.5) * 0.25 + bayer2(at * 0.25) * 0.0625;
}

// A blur has finer steps than the screen. Keep the pattern on the display as the picture moves under it.
float dither() {
    return bayer8(mod(floor(gl_FragCoord.xy), 8.0)) - 0.4921875;
}
