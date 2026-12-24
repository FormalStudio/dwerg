#version 450
layout(push_constant) uniform P { int loops; float t; };
layout(location = 0) out vec4 c;
void main() {
  float x = gl_FragCoord.x * .01 + t, y = gl_FragCoord.y * .01;
  for (int i = 0; i < loops; i++) { x = sin(x + y); y = cos(y * 1.1 + x); }
  c = vec4(x, y, t, .3);
}
