uniform float alpha;
uniform vec4 color;
uniform float light;
uniform sampler2D behind;
uniform float brightness;
uniform float blurred;
uniform vec4 map;
uniform vec2 map_shift;
uniform vec4 limits;

float bayer2(vec2 at) {
    vec2 cell = floor(at);
    return fract(cell.x * 0.5 + cell.y * cell.y * 0.75);
}

// A Bayer matrix of 8 by 8, from 0 to 63/64. All of it is exact in a float.
float bayer8(vec2 at) {
    return bayer2(at) + bayer2(at * 0.5) * 0.25 + bayer2(at * 0.25) * 0.0625;
}

void main() {
    vec2 p = here();
    vec2 at = vec2(dot(map.xy, p), dot(map.zw, p)) + map_shift;
    vec3 back = min(texture2D(behind, clamp(at, limits.xy, limits.zw)).rgb * brightness, 1.0);
    float left = (1.0 - color.a) * blurred;
    // A blur has finer steps than the screen, and in a large dark one those of the screen are bands. Less than half a step
    // either way, by the pixel alone, so a colour the screen has stays as it is.
    float dither = (bayer8(mod(floor(gl_FragCoord.xy), 8.0)) - 0.4921875) / 255.0;
    gl_FragColor = vec4((color.rgb + back * left) * light + dither, color.a + left) * (alpha * coverage(p));
}
