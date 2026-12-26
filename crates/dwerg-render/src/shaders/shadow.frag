uniform float alpha;
uniform vec4 color;
uniform vec4 caster;
uniform vec4 caster_radius;
uniform float sigma;
// 0 for a line without blur, and 1 for all others.
uniform float soft;

vec4 erf4(vec4 x) {
    vec4 s = sign(x), a = abs(x);
    vec4 t = 1.0 + (0.278393 + (0.230389 + (0.000972 + 0.078108 * a) * a) * a) * a;
    t *= t;
    return s - s / (t * t);
}

float corner(float r, float depth) {
    float up = max(r - depth, 0.0);
    return r - sqrt(max(r * r - up * up, 0.0));
}

// A rectangle blurred by a Gaussian. Across a row that is a difference of two erf. Down the rows it is a sum of eight
// bands, each with its exact weight, so straight edges have no error and only the corners are sampled.
float shadow(vec2 p) {
    float reach = 3.0 * sigma;
    float top = max(caster.y, p.y - reach), bottom = min(caster.w, p.y + reach);
    if (bottom <= top) return 0.0;
    float band = (bottom - top) / 8.0;
    float k = 0.70710678 / sigma;
    float sum = 0.0;
    float before = erf4(vec4((top - p.y) * k)).x;
    for (int i = 0; i < 8; i++) {
        float y = top + (float(i) + 0.5) * band;
        float above = y - caster.y, below = caster.w - y;
        float left = caster.x + max(corner(caster_radius.x, above), corner(caster_radius.w, below));
        float right = caster.z - max(corner(caster_radius.y, above), corner(caster_radius.z, below));
        vec4 e = erf4(vec4((right - p.x) * k, (left - p.x) * k, (y + 0.5 * band - p.y) * k, 0.0));
        sum += max(e.x - e.y, 0.0) * (e.z - before);
        before = e.z;
    }
    return sum * 0.25;
}

void main() {
    vec2 p = here();
    // `box` is what casts it: nothing is drawn where that is whole, and all of it under the edge of a round corner.
    float c = covered(p, box, radius) < 1.0 ? 1.0 : 0.0;
    if (clips > 0.5) c = min(c, cut(p, clip_0, clip_0_radius, open.x));
    if (clips > 1.5) c = min(c, cut(p, clip_1, clip_1_radius, open.y));
    if (clips > 2.5) c = min(c, cut(p, clip_2, clip_2_radius, open.z));
    c *= soft > 0.5 ? shadow(p) : covered(p, caster, caster_radius);
    gl_FragColor = color * (alpha * c);
}
