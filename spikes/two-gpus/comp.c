// A stand-in for a compositor's frame on one output: background, windows, a
// blur chain over the whole picture, drawn on one GPU and, when the output
// hangs on the other, copied there. Everything is redrawn every frame.
// comp <render pci> <output pci or -> <w> <h> <hz> <seconds> <windows> <normal|high|realtime> [client pci]
// With a client pci one window gets a new buffer from that GPU every frame.
#include "gpu.h"

int main(int c, char **v) {
  if (c < 9) return 2;
  int w = atoi(v[3]), h = atoi(v[4]), wins = atoi(v[7]), cross = strcmp(v[2], "-");
  double hz = atof(v[5]), secs = atof(v[6]), period = 1000 / hz;
  EGLint prio = !strcmp(v[8], "high") ? EGL_CONTEXT_PRIORITY_HIGH_IMG : !strcmp(v[8], "realtime") ? EGL_CONTEXT_PRIORITY_REALTIME_NV : 0;
  struct gpu r, o, k;
  gpu_open(&r, "render", v[1], prio);
  if (prio) {
    EGLint got = 0;
    eglQueryContext(r.dpy, r.ctx, EGL_CONTEXT_PRIORITY_LEVEL_IMG, &got);
    if (got != prio) printf("  comp: asked for priority 0x%x, got 0x%x\n", prio, got);
  }
  if (cross) gpu_open(&o, "output", v[2], prio);
  int cw = 1200, ch = 900;
  struct buf cb, ob;
  GLuint cf = 0, ct = 0, clocal, clf, ot = 0, olf = 0, rf = 0;
  GLenum ctg = GL_TEXTURE_2D, otg = GL_TEXTURE_2D;
  if (c > 9) {
    gpu_open(&k, "client", v[9], 0);
    if (!buf_alloc(&k, &cb, cw, ch, DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR)) die("client buffer");
    cf = fbo_of(buf_tex(&k, &cb, GL_TEXTURE_2D));
  }
  if (cross) {
    use(&r);
    if (!buf_alloc(&r, &ob, w, h, DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR)) die("LINEAR buffer on the rendering GPU");
    rf = fbo_of(buf_tex(&r, &ob, GL_TEXTURE_2D));
    use(&o);
    ot = buf_tex(&o, &ob, otg);
    if (!ot) ot = buf_tex(&o, &ob, otg = GL_TEXTURE_EXTERNAL_OES);
    if (!ot) die("output GPU cannot read it");
    GLuint t;
    glGenTextures(1, &t);
    glBindTexture(GL_TEXTURE_2D, t);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, w, h);
    olf = fbo_of(t);
  }
  use(&r);
  GLuint quad = program("#version 320 es\nprecision highp float;uniform sampler2D t;uniform vec4 rect;uniform float a;out vec4 c;void main(){c=texture(t,(gl_FragCoord.xy-rect.xy)/rect.zw)*a;}");
  GLuint kaw = program("#version 320 es\nprecision highp float;uniform sampler2D t;uniform vec4 rect;out vec4 c;void main(){vec2 u=gl_FragCoord.xy/rect.zw,p=1./rect.zw;c=(texture(t,u)*4.+texture(t,u+p)+texture(t,u-p)+texture(t,u+vec2(p.x,-p.y))+texture(t,u-vec2(p.x,-p.y)))/8.;}");
  GLuint tex[5], fbo[5], win[64];
  for (int i = 0; i < 5; i++) {
    int s = i ? i : 0;
    glGenTextures(1, &tex[i]);
    glBindTexture(GL_TEXTURE_2D, tex[i]);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, w >> s, h >> s);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    fbo[i] = fbo_of(tex[i]);
  }
  for (int i = 0; i < wins; i++) {
    glGenTextures(1, &win[i]);
    glBindTexture(GL_TEXTURE_2D, win[i]);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, cw, ch);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    GLuint f = fbo_of(win[i]);
    glClearColor(i * .1, .5, .3, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glDeleteFramebuffers(1, &f);
  }
  if (c > 9) {
    ct = buf_tex(&r, &cb, ctg);
    if (!ct) ct = buf_tex(&r, &cb, ctg = GL_TEXTURE_EXTERNAL_OES);
    if (!ct) die("compositor cannot read the client's buffer");
    clocal = win[0];
    clf = fbo_of(clocal);
  }
  glEnable(GL_BLEND);
  glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
  int max = hz * secs + 10, n = 0, missed = 0;
  double *lat = malloc(max * sizeof *lat), start = now_ms(), next = start;
  while (n < max && now_ms() - start < secs * 1000) {
    next += period;
    struct timespec ts = {next / 1000, (next - (long)(next / 1000) * 1000.) * 1e6};
    clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &ts, NULL);
    if (c > 9) {
      use(&k);
      glBindFramebuffer(GL_FRAMEBUFFER, cf);
      glClearColor((n & 255) / 255., 0, 0, 1);
      glClear(GL_COLOR_BUFFER_BIT);
      int f = fence_out(&k);
      use(&r);
      if (!fence_in(&r, f)) die("client fence");
      glDisable(GL_BLEND);
      draw_copy(&r, ct, ctg, clf, cw, ch);
      glEnable(GL_BLEND);
    } else if (cross)
      use(&r);
    glBindFramebuffer(GL_FRAMEBUFFER, fbo[0]);
    glViewport(0, 0, w, h);
    glClear(GL_COLOR_BUFFER_BIT);
    glUseProgram(quad);
    glUniform1f(glGetUniformLocation(quad, "a"), .9);
    glEnable(GL_SCISSOR_TEST);
    for (int i = 0; i < wins; i++) {
      int x = (i * 211) % (w > cw ? w - cw : 1), y = (i * 97) % (h - ch);
      glScissor(x, y, cw, ch);
      glUniform4f(glGetUniformLocation(quad, "rect"), x, y, cw, ch);
      glBindTexture(GL_TEXTURE_2D, win[i]);
      glDrawArrays(GL_TRIANGLES, 0, 3);
    }
    glDisable(GL_SCISSOR_TEST);
    glUseProgram(kaw);
    int chain[][2] = {{0, 1}, {1, 2}, {2, 3}, {3, 2}, {2, 1}, {1, 0}};
    for (int i = 0; i < 6; i++) {
      int d = chain[i][1];
      glBindFramebuffer(GL_FRAMEBUFFER, fbo[d]);
      glViewport(0, 0, w >> d, h >> d);
      glUniform4f(glGetUniformLocation(kaw, "rect"), 0, 0, w >> d, h >> d);
      glBindTexture(GL_TEXTURE_2D, tex[chain[i][0]]);
      glDrawArrays(GL_TRIANGLES, 0, 3);
    }
    int done;
    if (cross) {
      draw_copy(&r, tex[0], GL_TEXTURE_2D, rf, w, h);
      int f = fence_out(&r);
      use(&o);
      if (!fence_in(&o, f)) die("output fence");
      draw_copy(&o, ot, otg, olf, w, h);
      done = fence_out(&o);
    } else
      done = fence_out(&r);
    fence_wait(done);
    double t = now_ms();
    if (t - start > 2000) {
      lat[n++] = t - next;
      missed += t - next > period;
    }
    while (next + period < t) next += period, missed += t - start > 2000;
  }
  qsort(lat, n, sizeof *lat, cmp_d);
  printf("  comp %dx%d at %g Hz: %d frames, ready after %.2f/%.2f/%.2f/%.2f ms (median/99%%/99.9%%/worst), %d late or dropped of a %.2f ms period\n", w, h, hz, n,
         pct(lat, n, .5), pct(lat, n, .99), pct(lat, n, .999), lat[n - 1], missed, period);
  return 0;
}
