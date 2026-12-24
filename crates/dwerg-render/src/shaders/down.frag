
void main() {
    vec2 p = gl_FragCoord.xy * 2.0;
    vec2 o = vec2(offset, -offset);
    color = (4.0 * at(p) + at(p + o.xx) + at(p + o.xy) + at(p + o.yx) + at(p + o.yy)) / 8.0;
}
