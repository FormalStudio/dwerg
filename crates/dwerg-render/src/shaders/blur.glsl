#version 300 es
precision highp float;

uniform sampler2D tex;
// The size of a texel, and the first and last middle of one that is in use.
uniform vec2 texel;
uniform vec4 limits;
uniform float offset;
out vec4 color;

vec4 at(vec2 p) {
    return texture(tex, clamp(p, limits.xy, limits.zw) * texel);
}
