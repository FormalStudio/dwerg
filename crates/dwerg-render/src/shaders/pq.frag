#version 100
//_DEFINES_
#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif
precision highp float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
uniform float alpha;
uniform float white_nits;
uniform float code_step;
varying vec2 v_coords;

float dither();

void main() {
    vec3 srgb = texture2D(tex, v_coords).rgb;
    vec3 linear = mix(srgb / 12.92, pow((srgb + 0.055) / 1.055, vec3(2.4)), step(vec3(0.04045), srgb));

    // D65 sRGB to BT.2020. Each column gives one source primary in the new space.
    vec3 wide = mat3(0.627403896, 0.069097289, 0.016391439,
                     0.329283038, 0.919540395, 0.088013308,
                     0.043313066, 0.011362316, 0.895595253) * linear;

    // ST 2084 takes absolute light relative to 10,000 cd/m². White stays well inside its range.
    vec3 l = pow(wide * (white_nits / 10000.0), vec3(2610.0 / 16384.0));
    vec3 pq = pow((3424.0 / 4096.0 + (2413.0 / 128.0) * l) / (1.0 + (2392.0 / 128.0) * l), vec3(2523.0 / 32.0));
    gl_FragColor = vec4(pq + dither() * code_step, 1.0) * alpha;
}
