// Shared by probe.c and comp.c: one EGL context per render node, buffers by
// modifier, and native fences that cross between the two drivers.
#define _GNU_SOURCE
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl32.h>
#include <GLES2/gl2ext.h>
#include <drm_fourcc.h>
#include <errno.h>
#include <fcntl.h>
#include <gbm.h>
#include <xf86drm.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#ifndef EGL_CONTEXT_PRIORITY_REALTIME_NV
#define EGL_CONTEXT_PRIORITY_REALTIME_NV 0x3357
#endif

static PFNEGLCREATEIMAGEKHRPROC p_create_image;
static PFNEGLDESTROYIMAGEKHRPROC p_destroy_image;
static PFNGLEGLIMAGETARGETTEXTURE2DOESPROC p_tex_image;
static PFNEGLCREATESYNCKHRPROC p_create_sync;
static PFNEGLDESTROYSYNCKHRPROC p_destroy_sync;
static PFNEGLWAITSYNCKHRPROC p_wait_sync;
static PFNEGLDUPNATIVEFENCEFDANDROIDPROC p_dup_fence;
static PFNEGLQUERYDMABUFMODIFIERSEXTPROC p_query_mods;

struct gpu {
  const char *name;
  int fd;
  struct gbm_device *gbm;
  EGLDisplay dpy;
  EGLContext ctx;
  GLuint vao, copy, copy_ext;
};

struct buf {
  struct gbm_bo *bo;
  int w, h;
  uint32_t format;
  uint64_t mod;
};

static double now_ms(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

static void die(const char *what) {
  fprintf(stderr, "%s: errno %s, egl 0x%x\n", what, strerror(errno), eglGetError());
  exit(1);
}

static void use(struct gpu *g) {
  if (!eglMakeCurrent(g->dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, g->ctx)) die("eglMakeCurrent");
}

static GLuint program(const char *fs) {
  const char *vs = "#version 320 es\nvoid main(){vec2 p=vec2(gl_VertexID&1,gl_VertexID>>1)*4.-1.;gl_Position=vec4(p,0,1);}";
  GLuint p = glCreateProgram();
  const char *src[2] = {vs, fs};
  GLenum kind[2] = {GL_VERTEX_SHADER, GL_FRAGMENT_SHADER};
  for (int i = 0; i < 2; i++) {
    GLuint s = glCreateShader(kind[i]);
    glShaderSource(s, 1, &src[i], NULL);
    glCompileShader(s);
    GLint ok;
    glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
    if (!ok) {
      char log[2000];
      glGetShaderInfoLog(s, sizeof log, NULL, log);
      fprintf(stderr, "%s\n", log);
      exit(1);
    }
    glAttachShader(p, s);
  }
  glLinkProgram(p);
  return p;
}

// `pci` is the address in /dev/dri/by-path: card numbers change per boot.
static void gpu_open(struct gpu *g, const char *name, const char *pci, EGLint priority) {
  char path[128];
  snprintf(path, sizeof path, "/dev/dri/by-path/pci-%s-render", pci);
  g->name = name;
  if ((g->fd = open(path, O_RDWR | O_CLOEXEC)) < 0) die(path);
  if (!(g->gbm = gbm_create_device(g->fd))) die("gbm_create_device");
  g->dpy = eglGetPlatformDisplay(EGL_PLATFORM_GBM_KHR, g->gbm, NULL);
  if (!eglInitialize(g->dpy, NULL, NULL)) die("eglInitialize");
  eglBindAPI(EGL_OPENGL_ES_API);
  EGLint attrs[] = {EGL_CONTEXT_MAJOR_VERSION, 3, EGL_CONTEXT_MINOR_VERSION, 2,
                    priority ? EGL_CONTEXT_PRIORITY_LEVEL_IMG : EGL_NONE, priority, EGL_NONE};
  g->ctx = eglCreateContext(g->dpy, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attrs);
  if (!g->ctx) die("eglCreateContext");
  use(g);
  if (!p_create_image) {
    p_create_image = (void *)eglGetProcAddress("eglCreateImageKHR");
    p_destroy_image = (void *)eglGetProcAddress("eglDestroyImageKHR");
    p_tex_image = (void *)eglGetProcAddress("glEGLImageTargetTexture2DOES");
    p_create_sync = (void *)eglGetProcAddress("eglCreateSyncKHR");
    p_destroy_sync = (void *)eglGetProcAddress("eglDestroySyncKHR");
    p_wait_sync = (void *)eglGetProcAddress("eglWaitSyncKHR");
    p_dup_fence = (void *)eglGetProcAddress("eglDupNativeFenceFDANDROID");
    p_query_mods = (void *)eglGetProcAddress("eglQueryDmaBufModifiersEXT");
  }
  glGenVertexArrays(1, &g->vao);
  glBindVertexArray(g->vao);
  g->copy = program("#version 320 es\nprecision highp float;uniform sampler2D t;out vec4 c;void main(){c=texelFetch(t,ivec2(gl_FragCoord.xy),0);}");
  g->copy_ext = program("#version 320 es\n#extension GL_OES_EGL_image_external_essl3:require\nprecision highp float;uniform samplerExternalOES t;out vec4 c;void main(){c=texelFetch(t,ivec2(gl_FragCoord.xy),0);}");
}

static int buf_alloc(struct gpu *g, struct buf *b, int w, int h, uint32_t format, uint64_t mod) {
  b->bo = gbm_bo_create_with_modifiers2(g->gbm, w, h, format, &mod, 1, GBM_BO_USE_RENDERING | (getenv("SCANOUT") ? GBM_BO_USE_SCANOUT : 0));
  if (!b->bo) return 0;
  b->w = w, b->h = h, b->format = format, b->mod = gbm_bo_get_modifier(b->bo);
  return 1;
}

// A texture on `g` over a buffer from either GPU; 0 when the driver refuses.
static GLuint buf_tex(struct gpu *g, struct buf *b, GLenum target) {
  static const EGLint fd_k[] = {EGL_DMA_BUF_PLANE0_FD_EXT, EGL_DMA_BUF_PLANE1_FD_EXT, EGL_DMA_BUF_PLANE2_FD_EXT, EGL_DMA_BUF_PLANE3_FD_EXT};
  static const EGLint off_k[] = {EGL_DMA_BUF_PLANE0_OFFSET_EXT, EGL_DMA_BUF_PLANE1_OFFSET_EXT, EGL_DMA_BUF_PLANE2_OFFSET_EXT, EGL_DMA_BUF_PLANE3_OFFSET_EXT};
  static const EGLint pitch_k[] = {EGL_DMA_BUF_PLANE0_PITCH_EXT, EGL_DMA_BUF_PLANE1_PITCH_EXT, EGL_DMA_BUF_PLANE2_PITCH_EXT, EGL_DMA_BUF_PLANE3_PITCH_EXT};
  static const EGLint lo_k[] = {EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT, EGL_DMA_BUF_PLANE1_MODIFIER_LO_EXT, EGL_DMA_BUF_PLANE2_MODIFIER_LO_EXT, EGL_DMA_BUF_PLANE3_MODIFIER_LO_EXT};
  static const EGLint hi_k[] = {EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT, EGL_DMA_BUF_PLANE1_MODIFIER_HI_EXT, EGL_DMA_BUF_PLANE2_MODIFIER_HI_EXT, EGL_DMA_BUF_PLANE3_MODIFIER_HI_EXT};
  EGLint a[64];
  int n = 0, fds[4], planes = gbm_bo_get_plane_count(b->bo);
  a[n++] = EGL_WIDTH, a[n++] = b->w, a[n++] = EGL_HEIGHT, a[n++] = b->h;
  a[n++] = EGL_LINUX_DRM_FOURCC_EXT, a[n++] = b->format;
  for (int i = 0; i < planes; i++) {
    fds[i] = gbm_bo_get_fd_for_plane(b->bo, i);
    a[n++] = fd_k[i], a[n++] = fds[i];
    a[n++] = off_k[i], a[n++] = gbm_bo_get_offset(b->bo, i);
    a[n++] = pitch_k[i], a[n++] = gbm_bo_get_stride_for_plane(b->bo, i);
    a[n++] = lo_k[i], a[n++] = b->mod & 0xffffffff;
    a[n++] = hi_k[i], a[n++] = b->mod >> 32;
  }
  a[n] = EGL_NONE;
  EGLImageKHR img = p_create_image(g->dpy, EGL_NO_CONTEXT, EGL_LINUX_DMA_BUF_EXT, NULL, a);
  for (int i = 0; i < planes; i++) close(fds[i]);
  if (!img) {
    eglGetError();
    return 0;
  }
  GLuint t;
  while (glGetError()) {}
  glGenTextures(1, &t);
  glBindTexture(target, t);
  p_tex_image(target, img);
  glTexParameteri(target, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
  glTexParameteri(target, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
  p_destroy_image(g->dpy, img);
  if (glGetError()) {
    glDeleteTextures(1, &t);
    return 0;
  }
  return t;
}

static GLuint fbo_of(GLuint tex) {
  GLuint f;
  glGenFramebuffers(1, &f);
  glBindFramebuffer(GL_FRAMEBUFFER, f);
  glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
  if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) {
    glDeleteFramebuffers(1, &f);
    return 0;
  }
  return f;
}

static void draw_copy(struct gpu *g, GLuint tex, GLenum target, GLuint fbo, int w, int h) {
  glBindFramebuffer(GL_FRAMEBUFFER, fbo);
  glViewport(0, 0, w, h);
  glUseProgram(target == GL_TEXTURE_2D ? g->copy : g->copy_ext);
  glActiveTexture(GL_TEXTURE0);
  glBindTexture(target, tex);
  glDrawArrays(GL_TRIANGLES, 0, 3);
}

static int fence_out(struct gpu *g) {
  EGLSyncKHR s = p_create_sync(g->dpy, EGL_SYNC_NATIVE_FENCE_ANDROID, NULL);
  if (!s) die("create fence");
  glFlush();
  int fd = p_dup_fence(g->dpy, s);
  p_destroy_sync(g->dpy, s);
  if (fd < 0) die("dup fence");
  return fd;
}

// Queues a wait on the GPU and takes the fd. 0 when the driver refuses it.
static int fence_in(struct gpu *g, int fd) {
  EGLint a[] = {EGL_SYNC_NATIVE_FENCE_FD_ANDROID, fd, EGL_NONE};
  EGLSyncKHR s = p_create_sync(g->dpy, EGL_SYNC_NATIVE_FENCE_ANDROID, a);
  if (!s) {
    close(fd);
    return 0;
  }
  int ok = p_wait_sync(g->dpy, s, 0) == EGL_TRUE;
  p_destroy_sync(g->dpy, s);
  return ok;
}

static void fence_wait(int fd) {
  struct pollfd p = {fd, POLLIN, 0};
  if (poll(&p, 1, 5000) <= 0) die("fence did not signal");
  close(fd);
}

static int cmp_d(const void *a, const void *b) {
  double x = *(double *)a, y = *(double *)b;
  return (x > y) - (x < y);
}

static double pct(double *v, int n, double p) { return v[(int)((n - 1) * p)]; }
