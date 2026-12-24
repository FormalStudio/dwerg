#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
uniform float light;
uniform vec4 map;
uniform vec2 map_shift;
uniform vec4 limits;

// The same picture at half its size or less, or blurred, and how much of it shows.
uniform sampler2D second;
uniform vec4 second_map;
uniform vec2 second_shift;
uniform vec4 second_limits;
uniform float second_light;
uniform float second_share;

void main() {
    vec2 p = here();
    vec4 color = vec4(0.0);
    if (second_share < 1.0) {
        vec2 at = vec2(dot(map.xy, p), dot(map.zw, p)) + map_shift;
        color = texture2D(tex, clamp(at, limits.xy, limits.zw));
    }
    if (second_share > 0.0) {
        vec2 at = vec2(dot(second_map.xy, p), dot(second_map.zw, p)) + second_shift;
        vec4 other = texture2D(second, clamp(at, second_limits.xy, second_limits.zw));
        color = mix(color, vec4(min(other.rgb * second_light, other.a), other.a), second_share);
    }
#if defined(NO_ALPHA)
    color.a = 1.0;
#endif
    gl_FragColor = vec4(color.rgb * light, color.a) * (alpha * coverage(p));
}
