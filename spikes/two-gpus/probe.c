// What the two GPUs of a laptop can share, and what a copy between them costs.
// probe <pci of GPU a> <pci of GPU b> share|copy|fence|soak; SOAK=<buffers of 25 frames each>, FLUSH=1 drops
// a new buffer from the processor's cache before its first read, SCANOUT=1 asks for a buffer a display could take
#include "gpu.h"
#include <immintrin.h>
#include <sys/mman.h>

static struct gpu G[2];
static const char *PATTERN = "#version 320 es\nprecision highp float;precision highp int;uniform int seed;out vec4 c;void main(){ivec2 p=ivec2(gl_FragCoord.xy);int v=p.x*7+p.y*4099+seed;c=vec4(v&255,(v>>8)&255,(p.x^p.y)&255,255)/255.;}";

static int check(int w, int h, int seed, uint8_t *px) {
  int bad = 0;
  for (int y = 0; y < h; y++)
    for (int x = 0; x < w; x++, px += 4) {
      int v = x * 7 + y * 4099 + seed;
      bad += px[0] != (v & 255) || px[1] != ((v >> 8) & 255) || px[2] != ((x ^ y) & 255);
    }
  return bad;
}

static int read_check(struct gpu *g, GLuint tex, GLenum target, int w, int h, int seed) {
  GLuint t;
  glGenTextures(1, &t);
  glBindTexture(GL_TEXTURE_2D, t);
  glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, w, h);
  GLuint f = fbo_of(t);
  draw_copy(g, tex, target, f, w, h);
  uint8_t *px = malloc(w * h * 4);
  glReadPixels(0, 0, w, h, GL_RGBA, GL_UNSIGNED_BYTE, px);
  int bad = check(w, h, seed, px);
  free(px);
  glDeleteFramebuffers(1, &f);
  glDeleteTextures(1, &t);
  return bad;
}

static int mods(struct gpu *g, uint64_t *m, EGLBoolean *ext) {
  EGLint n = 0;
  p_query_mods(g->dpy, DRM_FORMAT_XRGB8888, 128, m, ext, &n);
  return n;
}

static void share(void) {
  uint64_t m[2][128];
  EGLBoolean ext[2][128];
  int n[2];
  GLuint pat[2];
  for (int i = 0; i < 2; i++) {
    use(&G[i]);
    pat[i] = program(PATTERN);
    n[i] = mods(&G[i], m[i], ext[i]);
    printf("%s: %d modifiers for XR24, %s\n", G[i].name, n[i], glGetString(GL_RENDERER));
  }
  int sizes[][2] = {{2560, 1440}, {2560, 1600}, {2560, 2880}, {300, 100}, {37, 41}, {8, 8}, {1201, 33}};
  for (int s = 0; s < 2; s++) {
    struct gpu *a = &G[s], *b = &G[!s];
    for (int i = 0; i < n[s]; i++) {
      int listed = 0;
      for (int k = 0; k < n[!s]; k++) listed |= m[!s][k] == m[s][i];
      char *name = drmGetFormatModifierName(m[s][i]);
      printf("%s to %s %s%s, %s: ", a->name, b->name, name ? name : "?", ext[s][i] ? " (sample only)" : "", listed ? "both list it" : "one lists it");
      free(name);
      for (unsigned z = 0; z < sizeof sizes / sizeof *sizes; z++) {
        int w = sizes[z][0], h = sizes[z][1];
        struct buf buf;
        printf("%dx%d ", w, h);
        use(a);
        if (!buf_alloc(a, &buf, w, h, DRM_FORMAT_XRGB8888, m[s][i])) {
          printf("no alloc; ");
          continue;
        }
        GLuint t = buf_tex(a, &buf, GL_TEXTURE_2D), f = t ? fbo_of(t) : 0;
        if (!f) {
          printf("own GPU cannot draw; ");
          gbm_bo_destroy(buf.bo);
          continue;
        }
        glViewport(0, 0, w, h);
        glUseProgram(pat[s]);
        glUniform1i(glGetUniformLocation(pat[s], "seed"), i);
        glDrawArrays(GL_TRIANGLES, 0, 3);
        glFinish();
        use(b);
        GLenum target = GL_TEXTURE_2D;
        GLuint u = buf_tex(b, &buf, target);
        if (!u) u = buf_tex(b, &buf, target = GL_TEXTURE_EXTERNAL_OES);
        if (!u)
          printf("no import");
        else {
          int bad = read_check(b, u, target, w, h, i);
          printf("%s%s", bad ? "WRONG" : "ok", target == GL_TEXTURE_2D ? "" : " ext");
          GLuint fb = target == GL_TEXTURE_2D ? fbo_of(u) : 0;
          if (fb) {
            glViewport(0, 0, w, h);
            glUseProgram(pat[!s]);
            glUniform1i(glGetUniformLocation(pat[!s], "seed"), i + 99);
            glDrawArrays(GL_TRIANGLES, 0, 3);
            glFinish();
            use(a);
            printf(" draw-into %s", read_check(a, t, GL_TEXTURE_2D, w, h, i + 99) ? "WRONG" : "ok");
          }
        }
        printf(" pitch %u; ", gbm_bo_get_stride(buf.bo));
        use(a);
        glDeleteFramebuffers(1, &f);
        glDeleteTextures(1, &t);
        gbm_bo_destroy(buf.bo);
      }
      printf("\n");
    }
  }
}

static GLuint local(int w, int h, GLuint *f) {
  GLuint t;
  glGenTextures(1, &t);
  glBindTexture(GL_TEXTURE_2D, t);
  glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, w, h);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
  *f = fbo_of(t);
  return t;
}

enum { N = 240 };

static void report(const char *dir, const char *how, int w, int h, double *cpu, double *a, double *t) {
  qsort(cpu, N, sizeof *cpu, cmp_d), qsort(a, N, sizeof *a, cmp_d), qsort(t, N, sizeof *t, cmp_d);
  printf("%s %-26s %dx%d: source half %.2f/%.2f, whole %.2f/%.2f/%.2f ms (median/99%%/worst), thread busy %.2f/%.2f\n", dir, how, w, h,
         pct(a, N, .5), pct(a, N, .99), pct(t, N, .5), pct(t, N, .99), t[N - 1], pct(cpu, N, .5), pct(cpu, N, .99));
  fflush(stdout);
}

static void pace(double *next) {
  *next += 1000. / 120;
  double d = *next - now_ms();
  if (d > 0) usleep(d * 1000);
}

// Copies of a frame drawn on `a` into a buffer of `b`, 120 a second.
static void copies(int s, int w, int h) {
  struct gpu *a = &G[s], *b = &G[!s];
  char dir[64];
  snprintf(dir, sizeof dir, "%s to %s", a->name, b->name);
  double cpu[N], half[N], whole[N];
  GLuint fa, fb;
  use(b);
  local(w, h, &fb);
  use(a);
  GLuint ta = local(w, h, &fa);
  glClearColor(.2, .4, .6, 1);
  glClear(GL_COLOR_BUFFER_BIT);
  for (int owner = 0; owner < 2; owner++) {
    struct buf buf;
    use(owner ? b : a);
    if (!buf_alloc(owner ? b : a, &buf, w, h, DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR)) {
      printf("%s: no LINEAR buffer on %s\n", dir, (owner ? b : a)->name);
      continue;
    }
    use(a);
    GLuint sa = buf_tex(a, &buf, GL_TEXTURE_2D), sf = sa ? fbo_of(sa) : 0;
    use(b);
    GLenum target = GL_TEXTURE_2D;
    GLuint sb = buf_tex(b, &buf, target);
    if (!sb) sb = buf_tex(b, &buf, target = GL_TEXTURE_EXTERNAL_OES);
    if (!sf || !sb) {
      printf("%s: LINEAR buffer of %s: %s\n", dir, (owner ? b : a)->name, sf ? "target cannot read it" : "source cannot draw into it");
      gbm_bo_destroy(buf.bo);
      continue;
    }
    double next = now_ms();
    for (int i = 0; i < N; i++) {
      pace(&next);
      use(a);
      double t0 = now_ms();
      draw_copy(a, ta, GL_TEXTURE_2D, sf, w, h);
      int f1 = fence_out(a), f1b = dup(f1);
      use(b);
      if (!fence_in(b, f1)) die("target refuses the fence");
      draw_copy(b, sb, target, fb, w, h);
      int f2 = fence_out(b);
      cpu[i] = now_ms() - t0;
      fence_wait(f1b);
      half[i] = now_ms() - t0;
      fence_wait(f2);
      whole[i] = now_ms() - t0;
    }
    report(dir, owner ? "LINEAR buffer of target" : "LINEAR buffer of source", w, h, cpu, half, whole);
    gbm_bo_destroy(buf.bo);
  }
  uint8_t *px = malloc(w * h * 4);
  use(b);
  GLuint up, uf;
  up = local(w, h, &uf);
  double next = now_ms();
  for (int i = 0; i < N; i++) {
    pace(&next);
    use(a);
    double t0 = now_ms();
    glBindFramebuffer(GL_FRAMEBUFFER, fa);
    glReadPixels(0, 0, w, h, GL_RGBA, GL_UNSIGNED_BYTE, px);
    half[i] = now_ms() - t0;
    use(b);
    glBindTexture(GL_TEXTURE_2D, up);
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, w, h, GL_RGBA, GL_UNSIGNED_BYTE, px);
    draw_copy(b, up, GL_TEXTURE_2D, fb, w, h);
    int f = fence_out(b);
    cpu[i] = now_ms() - t0;
    fence_wait(f);
    whole[i] = now_ms() - t0;
  }
  report(dir, "read back and upload", w, h, cpu, half, whole);
  free(px);
}

// A slow frame on `a`, copied by `b` with and without waiting on its fence.
static void fences(void) {
  const char *slow = "#version 320 es\nprecision highp float;uniform int seed;uniform int loops;out vec4 c;void main(){float x=gl_FragCoord.x;for(int i=0;i<loops;i++)x=sin(x+float(i));c=vec4(float(seed)/255.,x*.0001,0,1);}";
  for (int s = 0; s < 2; s++) {
    struct gpu *a = &G[s], *b = &G[!s];
    for (int owner = 0; owner < 2; owner++) {
      struct buf buf;
      use(owner ? b : a);
      if (!buf_alloc(owner ? b : a, &buf, 2560, 1440, DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR)) continue;
      use(a);
      GLuint ta = buf_tex(a, &buf, GL_TEXTURE_2D), fa = ta ? fbo_of(ta) : 0, p = program(slow);
      use(b);
      GLenum target = GL_TEXTURE_2D;
      GLuint tb = buf_tex(b, &buf, target), f;
      if (!tb) tb = buf_tex(b, &buf, target = GL_TEXTURE_EXTERNAL_OES);
      if (!fa || !tb) {
        printf("%s to %s, buffer of %s: not usable\n", a->name, b->name, (owner ? b : a)->name);
        continue;
      }
      local(2560, 1440, &f);
      for (int wait = 1; wait >= 0; wait--) {
        int wrong = 0;
        double busy = 0, gpu = 0;
        for (int i = 1; i <= 60; i++) {
          use(a);
          glBindFramebuffer(GL_FRAMEBUFFER, fa);
          glViewport(0, 0, 2560, 1440);
          glUseProgram(p);
          glUniform1i(glGetUniformLocation(p, "seed"), i);
          glUniform1i(glGetUniformLocation(p, "loops"), s ? 1500 : 150);
          double t0 = now_ms();
          glDrawArrays(GL_TRIANGLES, 0, 3);
          int fd = fence_out(a), keep = dup(fd);
          use(b);
          if (wait) {
            if (!fence_in(b, fd)) die("target refuses the fence");
          } else
            close(fd);
          draw_copy(b, tb, target, f, 2560, 1440);
          int done = fence_out(b);
          busy += now_ms() - t0;
          fence_wait(done);
          uint8_t px[4];
          glReadPixels(1280, 1430, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, px);
          wrong += px[0] != i;
          fence_wait(keep);
          gpu += now_ms() - t0;
        }
        printf("%s to %s, buffer of %s, %s: %d of 60 frames stale, thread busy %.2f ms of a %.1f ms frame\n", a->name, b->name,
               (owner ? b : a)->name, wait ? "GPU waits on the fence" : "no wait", wrong, busy / 60, gpu / 60);
      }
    }
  }
}

// Frames of the first GPU read by the second through EGL, buffers fresh and reused.
static void soak(void) {
  enum { USES = 25, W = 2560, H = 2880 };
  double flush = 0;
  int bufs_bad = 0, wrong = 0, bufs = getenv("SOAK") ? atoi(getenv("SOAK")) : 14;
  GLuint pat, f;
  use(&G[0]);
  pat = program(PATTERN);
  use(&G[1]);
  local(W, H, &f);
  uint8_t *px = malloc(W * H * 4);
  for (int a = 0; a < bufs; a++) {
    struct buf b;
    use(&G[0]);
    if (!buf_alloc(&G[0], &b, W, H, DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR)) die("alloc");
    int raw = gbm_bo_get_fd(b.bo);
    GLuint t = buf_tex(&G[0], &b, GL_TEXTURE_2D), sf = fbo_of(t);
    use(&G[1]);
    GLuint u = buf_tex(&G[1], &b, GL_TEXTURE_EXTERNAL_OES);
    int hurt = 0;
    for (int k = 0; k < USES; k++) {
      int seed = a * USES + k;
      use(&G[0]);
      glBindFramebuffer(GL_FRAMEBUFFER, sf);
      glViewport(0, 0, W, H);
      glUseProgram(pat);
      glUniform1i(glGetUniformLocation(pat, "seed"), seed);
      glDrawArrays(GL_TRIANGLES, 0, 3);
      int fd = fence_out(&G[0]);
      if (getenv("FLUSH") && !k) {
        // DMA_BUF_IOCTL_SYNC does nothing here: i915 counts the buffer as coherent.
        glFinish();
        double at = now_ms();
        size_t size = lseek(raw, 0, SEEK_END);
        char *m = mmap(NULL, size, PROT_READ, MAP_SHARED, raw, 0);
        if (m == MAP_FAILED) die("mmap");
        for (size_t o = 0; o < size; o += 64) _mm_clflushopt(m + o);
        _mm_mfence();
        munmap(m, size);
        flush += now_ms() - at;
      }
      use(&G[1]);
      if (!fence_in(&G[1], fd)) die("fence");
      draw_copy(&G[1], u, GL_TEXTURE_EXTERNAL_OES, f, W, H);
      glReadPixels(0, 0, W, H, GL_RGBA, GL_UNSIGNED_BYTE, px);
      int bad = check(W, H, seed, px);
      if (bad) wrong++, hurt = 1;
      if (bad && wrong < 40) printf("  buffer %d, use %d: %d pixels wrong\n", a, k, bad);
    }
    bufs_bad += hurt;
    glDeleteTextures(1, &u);
    use(&G[0]);
    glDeleteFramebuffers(1, &sf);
    glDeleteTextures(1, &t);
    close(raw);
    gbm_bo_destroy(b.bo);
  }
  printf("soak through EGL: %d of %d frames wrong, in %d of %d buffers, flush %.2f ms a buffer\n", wrong, bufs * USES, bufs_bad, bufs, flush / bufs);
}

int main(int c, char **v) {
  if (c != 4) return fprintf(stderr, "probe <pci a> <pci b> share|copy|fence|soak\n"), 2;
  gpu_open(&G[0], "intel", v[1], 0);
  gpu_open(&G[1], "nvidia", v[2], 0);
  if (!strcmp(v[3], "share")) share();
  if (!strcmp(v[3], "fence")) fences();
  if (!strcmp(v[3], "soak")) soak();
  if (!strcmp(v[3], "copy"))
    for (int s = 0; s < 2; s++) {
      copies(s, 2560, 1440);
      copies(s, 2560, 1600);
      copies(s, 2560, 2880);
    }
  return 0;
}
