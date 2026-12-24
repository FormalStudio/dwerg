
void main() {
    vec2 p = gl_FragCoord.xy * 0.5;
    vec3 o = vec3(0.5 * offset, -0.5 * offset, 0.0);
    vec4 beside = at(p + 2.0 * o.xz) + at(p + 2.0 * o.yz) + at(p + 2.0 * o.zx) + at(p + 2.0 * o.zy);
    color = (beside + 2.0 * (at(p + o.xx) + at(p + o.xy) + at(p + o.yx) + at(p + o.yy))) / 12.0;
}
