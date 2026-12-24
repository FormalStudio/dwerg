uniform float alpha;
uniform vec4 color;

void main() {
    gl_FragColor = color * (alpha * coverage(here()));
}
