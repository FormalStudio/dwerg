// Two outputs latched on one thread, on one GPU or on two. Latches are planned
// together: over the thread always, over the GPU only when both share it.
// Nothing blocks: a frame's end is the timestamp of its fence.
// pair <pci of output 1> <pci of output 2> <hz 1> <hz 2> <seconds> <damage w> <damage h> <blur 0|1>
#include "gpu.h"
#include <linux/sync_file.h>
#include <sys/ioctl.h>

struct out {
  struct gpu *g;
  int w, h, fd, n, late, hist;
  double period, next, sent, deadline, cpu[32], gpu[32], *took, busy, sw;
  GLuint quad, win[4], tex[4], fbo[4];
};

static double max32(double *v) {
  double m = 0;
  for (int i = 0; i < 32; i++) m = v[i] > m ? v[i] : m;
  return m;
}

static double signalled(int fd) {
  struct sync_fence_info f[16] = {0};
  struct sync_file_info i = {0};
  if (ioctl(fd, SYNC_IOC_FILE_INFO, &i) || i.num_fences > 16) die("SYNC_IOC_FILE_INFO");
  if (i.status != 1) return 0;
  i.sync_fence_info = (uintptr_t)f;
  if (ioctl(fd, SYNC_IOC_FILE_INFO, &i)) die("SYNC_IOC_FILE_INFO");
  double t = 0;
  for (unsigned k = 0; k < i.num_fences; k++) t = f[k].timestamp_ns / 1e6 > t ? f[k].timestamp_ns / 1e6 : t;
  return t;
}

static void setup(struct out *o, struct gpu *g, int w, int h, double hz, double secs) {
  *o = (struct out){.g = g, .w = w, .h = h, .fd = -1, .period = 1000 / hz, .took = malloc(sizeof(double) * (hz * secs + 100))};
  use(g);
  o->quad = program("#version 320 es\nprecision highp float;uniform sampler2D t;uniform vec2 s;out vec4 c;void main(){vec2 u=gl_FragCoord.xy/s,p=1./s;c=(texture(t,u)*4.+texture(t,u+p)+texture(t,u-p)+texture(t,u+vec2(p.x,-p.y))+texture(t,u-vec2(p.x,-p.y)))/8.*.95;}");
  for (int i = 0; i < 4; i++) {
    glGenTextures(1, &o->tex[i]);
    glBindTexture(GL_TEXTURE_2D, o->tex[i]);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, w >> i, h >> i);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    o->fbo[i] = fbo_of(o->tex[i]);
    glGenTextures(1, &o->win[i]);
    glBindTexture(GL_TEXTURE_2D, o->win[i]);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, 1200, 900);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
  }
}

static void draw(struct out *o, int dw, int dh, int blur) {
  double t0 = now_ms();
  use(o->g);
  o->sw += now_ms() - t0;
  glEnable(GL_BLEND);
  glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
  glUseProgram(o->quad);
  GLint s = glGetUniformLocation(o->quad, "s");
  glBindFramebuffer(GL_FRAMEBUFFER, o->fbo[0]);
  glViewport(0, 0, o->w, o->h);
  glEnable(GL_SCISSOR_TEST);
  glScissor(100, 100, dw, dh);
  glClear(GL_COLOR_BUFFER_BIT);
  glUniform2f(s, 1200, 900);
  for (int i = 0; i < 4; i++) {
    glBindTexture(GL_TEXTURE_2D, o->win[i]);
    glDrawArrays(GL_TRIANGLES, 0, 3);
  }
  int chain[][2] = {{0, 1}, {1, 2}, {2, 3}, {3, 2}, {2, 1}, {1, 0}};
  for (int i = 0; blur && i < 6; i++) {
    int d = chain[i][1];
    glBindFramebuffer(GL_FRAMEBUFFER, o->fbo[d]);
    glViewport(0, 0, o->w >> d, o->h >> d);
    glScissor(100 >> d, 100 >> d, dw >> d, dh >> d);
    glUniform2f(s, o->w >> d, o->h >> d);
    glBindTexture(GL_TEXTURE_2D, o->tex[chain[i][0]]);
    glDrawArrays(GL_TRIANGLES, 0, 3);
  }
  glDisable(GL_SCISSOR_TEST);
  o->fd = fence_out(o->g);
  o->sent = t0;
  double c = now_ms() - t0;
  o->busy += c;
  o->cpu[o->hist % 32] = c;
}

static void collect(struct out *o, double start) {
  if (o->fd < 0) return;
  double t = signalled(o->fd);
  if (!t) return;
  close(o->fd);
  o->fd = -1;
  o->gpu[o->hist++ % 32] = t - o->sent;
  if (o->sent - start > 1500) {
    o->took[o->n++] = t - o->sent;
    o->late += t > o->deadline;
  }
}

int main(int c, char **v) {
  if (c != 9) return 2;
  struct gpu g[2];
  EGLint prio = getenv("PRIO") ? EGL_CONTEXT_PRIORITY_HIGH_IMG : 0;
  int same = !strcmp(v[1], v[2]), dw = atoi(v[6]), dh = atoi(v[7]), blur = atoi(v[8]);
  double secs = atof(v[5]);
  gpu_open(&g[0], "first", v[1], prio);
  if (!same) gpu_open(&g[1], "second", v[2], prio);
  struct out o[2];
  setup(&o[0], &g[0], 2560, 1440, atof(v[3]), secs);
  setup(&o[1], &g[!same], 2560, 2880, atof(v[4]), secs);
  double start = now_ms();
  for (int i = 0; i < 2; i++) o[i].next = start + 50 + i * 3;
  while (now_ms() - start < secs * 1000) {
    double latch[2];
    for (int i = 0; i < 2; i++) latch[i] = o[i].next - max32(o[i].gpu) - 1;
    int first = o[0].next > o[1].next, later = !first;
    if (same && o[later].next - o[first].next < max32(o[later].gpu)) latch[first] -= max32(o[later].gpu);
    if (latch[later] < latch[first] + max32(o[first].cpu) && latch[later] > latch[first] - max32(o[later].cpu)) latch[first] -= max32(o[later].cpu);
    collect(&o[0], start), collect(&o[1], start);
    // An output whose last frame is still on its GPU skips deadlines and must
    // not hold the thread from the other one.
    for (int i = 0; i < 2; i++)
      if (o[i].fd >= 0) {
        latch[i] = 1e18;
        if (o[i].next < now_ms()) {
          o[i].next += o[i].period;
          if (now_ms() - start > 1500) o[i].late++;
        }
      }
    int k = latch[1] < latch[0];
    double wait = latch[k] - now_ms();
    if (wait > 0) {
      usleep((wait > .2 ? .2 : wait) * 1000);
      continue;
    }
    o[k].deadline = o[k].next;
    draw(&o[k], dw, dh, blur);
    o[k].next += o[k].period;
  }
  for (int i = 0; i < 2; i++) {
    int n = o[i].n;
    qsort(o[i].took, n, sizeof(double), cmp_d);
    printf("  %s, output %d at %.0f Hz: %d frames, %d missed, start to fence %.2f/%.2f/%.2f ms (median/99%%/worst), thread %.3f ms a frame of which switching context %.3f\n",
           same ? "one GPU" : "two GPUs", i + 1, 1000 / o[i].period, n, o[i].late, pct(o[i].took, n, .5), pct(o[i].took, n, .99), o[i].took[n - 1], o[i].busy / o[i].hist, o[i].sw / o[i].hist);
  }
  return 0;
}
