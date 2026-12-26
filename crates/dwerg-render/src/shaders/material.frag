uniform float alpha;
uniform vec4 color;
uniform float light;
uniform sampler2D behind;
uniform float brightness;
uniform float blurred;
uniform vec4 map;
uniform vec2 map_shift;
uniform vec4 limits;

void main() {
    vec2 p = here();
    vec2 at = vec2(dot(map.xy, p), dot(map.zw, p)) + map_shift;
    vec3 back = min(texture2D(behind, clamp(at, limits.xy, limits.zw)).rgb * brightness, 1.0);
    float left = (1.0 - color.a) * blurred;
    gl_FragColor = vec4((color.rgb + back * left) * light + dither() / 255.0, color.a + left) * (alpha * coverage(p));
}
