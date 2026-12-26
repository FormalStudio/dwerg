// A game's window on a real screen: fullscreen on one display, drawn on one
// GPU, and what the compositor says became of each frame (wp_presentation).
// window <0x10de|0x8086> <part of the display's name, e.g. HDMI-A-1> <seconds> <fifo|mailbox|immediate> <passes> <loops> <fps cap, 0 none> [windowed|<width>x<height>]
#include "gpu.h"
#include "vk.h"
#include "presentation-time.h"
#include <SDL3/SDL.h>
#include <SDL3/SDL_vulkan.h>
#include <pthread.h>

enum { MAX = 100000 };
static double shown[MAX], sent[MAX], lag[MAX];
static FILE *answers;  // CLICKS in the environment: when the frame that answers a click reached the screen
static char flash[MAX];
static int n_shown, dropped, zero_copy, vsync;
static uint32_t refresh_ns;
static volatile int stop;
static struct wl_display *dpy;
static struct wl_event_queue *queue;
static struct wp_presentation *pres;

static void sync_output(void *d, struct wp_presentation_feedback *f, struct wl_output *o) {}
static void presented(void *d, struct wp_presentation_feedback *f, uint32_t hi, uint32_t lo, uint32_t ns, uint32_t refresh, uint32_t shi, uint32_t slo, uint32_t flags) {
  double t = (((uint64_t)hi << 32) + lo) * 1e3 + ns / 1e6;
  if (answers && flash[(double *)d - sent]) fprintf(answers, "%.3f\n", t), fflush(answers);
  if (n_shown < MAX) lag[n_shown] = t - *(double *)d, shown[n_shown++] = t;
  zero_copy += !!(flags & WP_PRESENTATION_FEEDBACK_KIND_ZERO_COPY);
  vsync += !!(flags & WP_PRESENTATION_FEEDBACK_KIND_VSYNC);
  refresh_ns = refresh;
  wp_presentation_feedback_destroy(f);
}
static void discarded(void *d, struct wp_presentation_feedback *f) {
  dropped++;
  wp_presentation_feedback_destroy(f);
}
static const struct wp_presentation_feedback_listener fb = {sync_output, presented, discarded};
static void clock_id(void *d, struct wp_presentation *p, uint32_t id) {}
static const struct wp_presentation_listener pl = {clock_id};
static void global(void *d, struct wl_registry *r, uint32_t name, const char *iface, uint32_t v) {
  if (!strcmp(iface, "wp_presentation")) {
    pres = wl_registry_bind(r, name, &wp_presentation_interface, 1);
    wp_presentation_add_listener(pres, &pl, NULL);
  }
}
static void gone(void *d, struct wl_registry *r, uint32_t name) {}
static const struct wl_registry_listener rl = {global, gone};

static void *listen(void *a) {
  while (!stop) {
    struct timespec t = {0, 100000000};
    if (wl_display_dispatch_queue_timeout(dpy, queue, &t) < 0) break;
  }
  return a;
}

static VkShaderModule shader(struct vk *v, const char *path) {
  static uint32_t code[16384];
  FILE *f = fopen(path, "rb");
  if (!f) die(path);
  VkShaderModuleCreateInfo i = {.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, .codeSize = fread(code, 1, sizeof code, f), .pCode = code};
  fclose(f);
  VkShaderModule m;
  VK(vkCreateShaderModule(v->dev, &i, NULL, &m));
  return m;
}

int main(int c, char **a) {
  if (c < 8) return 2;
  int passes = atoi(a[5]), loops = atoi(a[6]), cap = atoi(a[7]);
  double secs = atof(a[3]);
  if (getenv("CLICKS")) answers = fopen(getenv("CLICKS"), "w");
  SDL_SetHint(SDL_HINT_MOUSE_FOCUS_CLICKTHROUGH, "1");
  if (!SDL_Init(SDL_INIT_VIDEO)) return fprintf(stderr, "SDL: %s\n", SDL_GetError()), 1;
  int nd;
  SDL_DisplayID *ds = SDL_GetDisplays(&nd);
  int which = -1;
  for (int i = 0; i < nd; i++)
    if (strstr(SDL_GetDisplayName(ds[i]), a[2])) which = i;
  if (which < 0) return fprintf(stderr, "no display named %s\n", a[2]), 1;
  const SDL_DisplayMode *dm = SDL_GetDesktopDisplayMode(ds[which]);
  int full = c < 9, own_w = 1280, own_h = 800;
  if (!full) sscanf(a[8], "%dx%d", &own_w, &own_h);
  SDL_Window *w = SDL_CreateWindow("dwerg game", full ? dm->w : own_w, full ? dm->h : own_h, SDL_WINDOW_VULKAN | SDL_WINDOW_HIGH_PIXEL_DENSITY);
  SDL_SetWindowPosition(w, SDL_WINDOWPOS_CENTERED_DISPLAY(ds[which]), SDL_WINDOWPOS_CENTERED_DISPLAY(ds[which]));
  if (full) SDL_SetWindowFullscreen(w, true);
  SDL_SyncWindow(w);
  uint32_t ne;
  const char *const *ie = SDL_Vulkan_GetInstanceExtensions(&ne);
  const char *de[] = {"VK_KHR_swapchain"};
  struct vk v = {.inst_ext = ie, .n_inst_ext = ne};
  vk_open(&v, strtoul(a[1], NULL, 16), de, 1);
  VkSurfaceKHR surf;
  if (!SDL_Vulkan_CreateSurface(w, v.inst, NULL, &surf)) return fprintf(stderr, "surface: %s\n", SDL_GetError()), 1;
  VkBool32 can = 0;
  vkGetPhysicalDeviceSurfaceSupportKHR(v.phys, 0, surf, &can);
  if (!can) return fprintf(stderr, "this GPU cannot present here\n"), 1;
  struct wl_surface *ws = NULL;
  dpy = SDL_GetPointerProperty(SDL_GetWindowProperties(w), SDL_PROP_WINDOW_WAYLAND_DISPLAY_POINTER, NULL);
  if (dpy) {
    ws = SDL_GetPointerProperty(SDL_GetWindowProperties(w), SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER, NULL);
    queue = wl_display_create_queue(dpy);
    struct wl_display *wrap = wl_proxy_create_wrapper(dpy);
    wl_proxy_set_queue((struct wl_proxy *)wrap, queue);
    struct wl_registry *reg = wl_display_get_registry(wrap);
    wl_registry_add_listener(reg, &rl, NULL);
    wl_display_roundtrip_queue(dpy, queue);
    pthread_t th;
    if (pres) pthread_create(&th, NULL, listen, NULL);
  }
  int W, H;
  SDL_GetWindowSizeInPixels(w, &W, &H);
  VkSurfaceCapabilitiesKHR cap_s;
  VK(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(v.phys, surf, &cap_s));
  VkSurfaceFormatKHR fmts[64];
  uint32_t nf = 64;
  vkGetPhysicalDeviceSurfaceFormatsKHR(v.phys, surf, &nf, fmts);
  VkSurfaceFormatKHR sf = fmts[0];
  for (uint32_t i = 0; i < nf; i++)
    if (fmts[i].format == VK_FORMAT_B8G8R8A8_UNORM && fmts[i].colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR) sf = fmts[i];
  VkPresentModeKHR mode = !strcmp(a[4], "immediate") ? VK_PRESENT_MODE_IMMEDIATE_KHR : !strcmp(a[4], "mailbox") ? VK_PRESENT_MODE_MAILBOX_KHR : VK_PRESENT_MODE_FIFO_KHR;
  VkPresentModeKHR modes[16];
  uint32_t nm = 16, has = 0;
  vkGetPhysicalDeviceSurfacePresentModesKHR(v.phys, surf, &nm, modes);
  for (uint32_t i = 0; i < nm; i++) has |= modes[i] == mode;
  if (!has) printf("  window: %s is not offered, using fifo\n", a[4]), mode = VK_PRESENT_MODE_FIFO_KHR;
  VkSwapchainCreateInfoKHR sci = {.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR, .surface = surf, .minImageCount = cap_s.minImageCount > 3 ? cap_s.minImageCount : 3, .imageFormat = sf.format, .imageColorSpace = sf.colorSpace, .imageExtent = {W, H}, .imageArrayLayers = 1, .imageUsage = VK_IMAGE_USAGE_TRANSFER_DST_BIT, .preTransform = cap_s.currentTransform, .compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR, .presentMode = mode, .clipped = 1};
  if (!(cap_s.supportedCompositeAlpha & VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR)) sci.compositeAlpha = VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR;
  VkSwapchainKHR sc;
  VK(vkCreateSwapchainKHR(v.dev, &sci, NULL, &sc));
  VkImage imgs[16];
  uint32_t ni = 16;
  VK(vkGetSwapchainImagesKHR(v.dev, sc, &ni, imgs));
  VkImage off = vk_image(&v, W, H);
  VkImageView view;
  VkImageViewCreateInfo vi = {.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = off, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = VK_FORMAT_B8G8R8A8_UNORM, .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1}};
  VK(vkCreateImageView(v.dev, &vi, NULL, &view));
  struct { int loops; float t; } push = {loops, 0};
  VkPipelineLayout lay;
  VkPipeline pipe = vk_pipeline(&v, shader(&v, "load.vert.spv"), shader(&v, "load.frag.spv"), W, H, sizeof push, &lay);
  enum { F = 2 };
  VkCommandBuffer cmd[F] = {vk_cmd(&v), vk_cmd(&v)};
  VkFence fence[F];
  VkSemaphore got[F], done[16];
  VkFenceCreateInfo fi = {.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, .flags = VK_FENCE_CREATE_SIGNALED_BIT};
  VkSemaphoreCreateInfo si = {.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
  for (int i = 0; i < F; i++) {
    VK(vkCreateFence(v.dev, &fi, NULL, &fence[i]));
    VK(vkCreateSemaphore(v.dev, &si, NULL, &got[i]));
  }
  for (uint32_t i = 0; i < ni; i++) VK(vkCreateSemaphore(v.dev, &si, NULL, &done[i]));
  static double ft[MAX];
  int n = 0;
  double start = now_ms(), last = 0, next = start, lit = 0;
  for (int i = 0; now_ms() - start < secs * 1000 && i < MAX; i++) {
    int k = i % F;
    if (cap) {
      next += 1000. / cap;
      double d = next - now_ms();
      if (d > 0) usleep(d * 1000);
      else next = now_ms();
    }
    VK(vkWaitForFences(v.dev, 1, &fence[k], 1, ~0ull));
    SDL_Event e;
    // The answer stays for 30 ms, or an uncapped game would replace it before it is shown.
    while (SDL_PollEvent(&e)) if (e.type == SDL_EVENT_MOUSE_BUTTON_DOWN) lit = now_ms() + 30;
    flash[i] = now_ms() < lit;
    uint32_t im;
    VkResult r = vkAcquireNextImageKHR(v.dev, sc, 2000000000, got[k], 0, &im);
    if (r != VK_SUCCESS && r != VK_SUBOPTIMAL_KHR) {
      printf("  window: acquire says %d after %d frames\n", r, i);
      break;
    }
    double t = now_ms();
    if (t - start > 2000 && last) ft[n++] = t - last;
    last = t;
    VK(vkResetFences(v.dev, 1, &fence[k]));
    vk_begin(cmd[k]);
    vk_layout(cmd[k], off, i ? VK_IMAGE_LAYOUT_GENERAL : VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_GENERAL);
    VkRenderingAttachmentInfo at = {.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO, .imageView = view, .imageLayout = VK_IMAGE_LAYOUT_GENERAL, .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_STORE};
    VkRenderingInfo ri = {.sType = VK_STRUCTURE_TYPE_RENDERING_INFO, .renderArea = {{0, 0}, {W, H}}, .layerCount = 1, .colorAttachmentCount = 1, .pColorAttachments = &at};
    vkCmdBeginRendering(cmd[k], &ri);
    vkCmdBindPipeline(cmd[k], VK_PIPELINE_BIND_POINT_GRAPHICS, pipe);
    push.t = i * .01f;
    vkCmdPushConstants(cmd[k], lay, VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof push, &push);
    for (int p = 0; p < passes; p++) vkCmdDraw(cmd[k], 3, 1, 0, 0);
    vkCmdEndRendering(cmd[k]);
    vk_layout(cmd[k], off, VK_IMAGE_LAYOUT_GENERAL, VK_IMAGE_LAYOUT_GENERAL);
    vk_layout(cmd[k], imgs[im], VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
    VkImageBlit bl = {.srcSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, .srcOffsets = {{0}, {W, H, 1}}, .dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, .dstOffsets = {{0}, {W, H, 1}}};
    vkCmdBlitImage(cmd[k], off, VK_IMAGE_LAYOUT_GENERAL, imgs[im], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &bl, VK_FILTER_NEAREST);
    if (flash[i]) {
      vk_layout(cmd[k], imgs[im], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
      VkClearColorValue white = {.float32 = {1, 1, 1, 1}};
      VkImageSubresourceRange all = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
      vkCmdClearColorImage(cmd[k], imgs[im], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &white, 1, &all);
    }
    vk_layout(cmd[k], imgs[im], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_PRESENT_SRC_KHR);
    VK(vkEndCommandBuffer(cmd[k]));
    VkPipelineStageFlags stage = VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
    VkSubmitInfo s = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .waitSemaphoreCount = 1, .pWaitSemaphores = &got[k], .pWaitDstStageMask = &stage, .commandBufferCount = 1, .pCommandBuffers = &cmd[k], .signalSemaphoreCount = 1, .pSignalSemaphores = &done[im]};
    VK(vkQueueSubmit(v.queue, 1, &s, fence[k]));
    if (pres && t - start > 2000) {
      sent[i] = t;
      struct wp_presentation_feedback *f = wp_presentation_feedback(pres, ws);
      wp_presentation_feedback_add_listener(f, &fb, &sent[i]);
    }
    VkPresentInfoKHR pi = {.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR, .waitSemaphoreCount = 1, .pWaitSemaphores = &done[im], .swapchainCount = 1, .pSwapchains = &sc, .pImageIndices = &im};
    r = vkQueuePresentKHR(v.queue, &pi);
    if (r < 0) {
      printf("  window: present says %d after %d frames\n", r, i);
      break;
    }
  }
  usleep(200000);
  stop = 1;
  double sum = 0;
  for (int i = 0; i < n; i++) sum += ft[i];
  if (!n) return 1;
  qsort(ft, n, sizeof *ft, cmp_d);
  printf("  window %s %dx%d on display %d (%s, %.0f Hz) by %s, %s: %.1f fps, frame %.2f/%.2f/%.2f ms (median/99%%/worst)\n", SDL_GetCurrentVideoDriver(), W, H, which, SDL_GetDisplayName(ds[which]), dm->refresh_rate, a[1], a[4], n * 1000 / sum, pct(ft, n, .5), pct(ft, n, .99), ft[n - 1]);
  if (n_shown > 2) {
    int g = n_shown - 1;
    for (int i = 0; i < g; i++) shown[i] = shown[i + 1] - shown[i];
    qsort(shown, g, sizeof *shown, cmp_d), qsort(lag, n_shown, sizeof *lag, cmp_d);
    printf("    shown %d, discarded %d, zero copy %d, vsync %d, refresh %.2f ms; between shown %.2f/%.2f/%.2f ms, start to screen %.2f/%.2f ms\n", n_shown, dropped, zero_copy, vsync, refresh_ns / 1e6, pct(shown, g, .5), pct(shown, g, .99), shown[g - 1], pct(lag, n_shown, .5), pct(lag, n_shown, .99));
  }
  return 0;
}
