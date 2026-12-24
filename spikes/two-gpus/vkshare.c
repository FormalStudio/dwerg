// The direction EGL cannot do on NVIDIA: Vulkan copies into and out of a LINEAR
// buffer of the Intel GPU, the buffer taken as a VkBuffer, so any pitch goes.
// vkshare <pci of the Intel> [queue family of the NVIDIA, 1 is copies only] [soak buffers, intel|flushed|nvidia]
#include "gpu.h"
#include "vk.h"
#include <linux/dma-buf.h>
#include <sys/ioctl.h>

static struct gpu I;
static struct vk V;
static uint32_t import_types = ~0u;
enum { N = 240 };

static VkBuffer import(struct buf *b, VkDeviceSize *size) {
  int fd = gbm_bo_get_fd(b->bo);
  *size = lseek(fd, 0, SEEK_END);
  VkExternalMemoryBufferCreateInfo x = {.sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO, .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT};
  VkBufferCreateInfo i = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .pNext = &x, .size = *size, .usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT};
  VkBuffer buf;
  VK(vkCreateBuffer(V.dev, &i, NULL, &buf));
  VkMemoryRequirements r;
  vkGetBufferMemoryRequirements(V.dev, buf, &r);
  PFN_vkGetMemoryFdPropertiesKHR props = (void *)vkGetDeviceProcAddr(V.dev, "vkGetMemoryFdPropertiesKHR");
  VkMemoryFdPropertiesKHR p = {.sType = VK_STRUCTURE_TYPE_MEMORY_FD_PROPERTIES_KHR};
  VK(props(V.dev, VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, fd, &p));
  VkImportMemoryFdInfoKHR im = {.sType = VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR, .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, .fd = fd};
  VkMemoryAllocateInfo a = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .pNext = &im, .allocationSize = *size, .memoryTypeIndex = vk_type(&V, r.memoryTypeBits & p.memoryTypeBits & import_types, 0, 0)};
  static int told;
  for (uint32_t t = 0; !told && t < V.mem.memoryTypeCount; t++) printf("  memory type %u: flags 0x%x%s%s\n", t, V.mem.memoryTypes[t].propertyFlags, p.memoryTypeBits >> t & 1 ? ", takes the dmabuf" : "", a.memoryTypeIndex == t ? ", used" : "");
  told = 1;
  VkDeviceMemory m;
  VK(vkAllocateMemory(V.dev, &a, NULL, &m));
  VK(vkBindBufferMemory(V.dev, buf, m, 0));
  return buf;
}

// The shared buffer the other way round: system memory of the NVIDIA driver,
// imported by the Intel.
static VkBuffer lend(struct buf *b, int w, int h, VkMemoryPropertyFlags want, VkMemoryPropertyFlags not) {
  int stride = w * 4;
  VkExternalMemoryBufferCreateInfo x = {.sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO, .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT};
  VkBufferCreateInfo i = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .pNext = &x, .size = stride * h, .usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT};
  VkBuffer buf;
  VK(vkCreateBuffer(V.dev, &i, NULL, &buf));
  VkMemoryRequirements r;
  vkGetBufferMemoryRequirements(V.dev, buf, &r);
  VkExportMemoryAllocateInfo e = {.sType = VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO, .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT};
  VkMemoryAllocateInfo a = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .pNext = &e, .allocationSize = r.size, .memoryTypeIndex = vk_type(&V, r.memoryTypeBits, want, not)};
  VkDeviceMemory m;
  VK(vkAllocateMemory(V.dev, &a, NULL, &m));
  VK(vkBindBufferMemory(V.dev, buf, m, 0));
  PFN_vkGetMemoryFdKHR get = (void *)vkGetDeviceProcAddr(V.dev, "vkGetMemoryFdKHR");
  VkMemoryGetFdInfoKHR gi = {.sType = VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR, .memory = m, .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT};
  int fd;
  VK(get(V.dev, &gi, &fd));
  struct gbm_import_fd_modifier_data d = {.width = w, .height = h, .format = DRM_FORMAT_XRGB8888, .num_fds = 1, .fds = {fd}, .strides = {stride}, .modifier = DRM_FORMAT_MOD_LINEAR};
  *b = (struct buf){.bo = gbm_bo_import(I.gbm, GBM_BO_IMPORT_FD_MODIFIER, &d, GBM_BO_USE_RENDERING), .w = w, .h = h, .format = DRM_FORMAT_XRGB8888, .mod = DRM_FORMAT_MOD_LINEAR};
  close(fd);
  if (!b->bo) die("intel does not import nvidia's buffer");
  return buf;
}

// Flushes the CPU's cache lines of a buffer through the kernel.
static void cpu_sync(struct buf *b) {
  int fd = gbm_bo_get_fd(b->bo);
  struct dma_buf_sync s = {DMA_BUF_SYNC_START | DMA_BUF_SYNC_RW};
  if (ioctl(fd, DMA_BUF_IOCTL_SYNC, &s)) die("sync start");
  s.flags = DMA_BUF_SYNC_END | DMA_BUF_SYNC_RW;
  if (ioctl(fd, DMA_BUF_IOCTL_SYNC, &s)) die("sync end");
  close(fd);
}

// Which half loses pixels, and when: fresh buffers, then the same ones reused.
// Expected values are per frame, so a stale line shows as an old frame or zero.
static void soak(int FRESH, const char *how) {
  int tally[2] = {0};
  enum { W = 2560, H = 2880, REUSE = 25 };
  VkDeviceSize sz = W * H * 4;
  VkBufferCreateInfo bi = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = sz, .usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT};
  VkBuffer host;
  VK(vkCreateBuffer(V.dev, &bi, NULL, &host));
  VkMemoryRequirements r;
  vkGetBufferMemoryRequirements(V.dev, host, &r);
  VkMemoryAllocateInfo ai = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = r.size, .memoryTypeIndex = vk_type(&V, r.memoryTypeBits, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT | VK_MEMORY_PROPERTY_HOST_CACHED_BIT, 0)};
  VkDeviceMemory m;
  uint32_t *map, *px = malloc(sz);
  VK(vkAllocateMemory(V.dev, &ai, NULL, &m));
  VK(vkBindBufferMemory(V.dev, host, m, 0));
  VK(vkMapMemory(V.dev, m, 0, VK_WHOLE_SIZE, 0, (void **)&map));
  VkCommandBuffer cmd = vk_cmd(&V);
  GLuint p = program("#version 320 es\nprecision highp float;precision highp int;uniform int f;out vec4 c;void main(){ivec2 p=ivec2(gl_FragCoord.xy);c=vec4(f,p.x&255,p.y&255,255)/255.;}");
  GLuint local, lf;
  glGenTextures(1, &local);
  glBindTexture(GL_TEXTURE_2D, local);
  glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, W, H);
  lf = fbo_of(local);
  for (int dir = 0; dir < 2; dir++)
    for (int a = 0; a < FRESH; a++) {
      struct buf b;
      VkDeviceSize s;
      VkBuffer vb;
      if (!strcmp(how, "nvidia"))
        vb = lend(&b, W, H, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT, VK_MEMORY_PROPERTY_HOST_CACHED_BIT | VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
      else {
        if (!buf_alloc(&I, &b, W, H, DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR)) die("alloc");
        vb = import(&b, &s);
        if (!strcmp(how, "flushed")) cpu_sync(&b);
      }
      GLuint t = buf_tex(&I, &b, GL_TEXTURE_2D), f = fbo_of(t);
      for (int k = 0; k < REUSE; k++) {
        int seed = (a * REUSE + k) % 255 + 1, bad = 0;
        uint32_t sample = 0;
        if (dir) {
          for (int y = 0; y < H; y++)
            for (int x = 0; x < W; x++) map[y * W + x] = 0xff000000 | seed << 16 | (x & 255) << 8 | (y & 255);
        } else {
          glBindFramebuffer(GL_FRAMEBUFFER, f);
          glViewport(0, 0, W, H);
          glUseProgram(p);
          glUniform1i(glGetUniformLocation(p, "f"), seed);
          glDrawArrays(GL_TRIANGLES, 0, 3);
          if (getenv("FINISH")) glFinish();
          else fence_wait(fence_out(&I));
        }
        VkBufferCopy cp = {.size = sz};
        vk_begin(cmd);
        vkCmdCopyBuffer(cmd, dir ? host : vb, dir ? vb : host, 1, &cp);
        VkMemoryBarrier mb = {.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER, .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask = VK_ACCESS_HOST_READ_BIT};
        vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, 0, 1, &mb, 0, NULL, 0, NULL);
        VK(vkEndCommandBuffer(cmd));
        VkSubmitInfo sub = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cmd};
        VK(vkQueueSubmit(V.queue, 1, &sub, 0));
        VK(vkQueueWaitIdle(V.queue));
        uint32_t *got = map;
        if (dir) {
          draw_copy(&I, t, GL_TEXTURE_2D, lf, W, H);
          glReadPixels(0, 0, W, H, GL_RGBA, GL_UNSIGNED_BYTE, px);
          got = px;
        }
        for (int y = 0; y < H; y++)
          for (int x = 0; x < W; x++) {
            uint32_t e = dir ? (uint32_t)(seed | (x & 255) << 8 | (y & 255) << 16) : (uint32_t)(seed << 16 | (x & 255) << 8 | (y & 255));
            if ((got[y * W + x] & 0xffffff) != e) sample = got[y * W + x], bad++;
          }
        if (bad) tally[dir]++;
        if (bad && tally[dir] < 4) printf("%s: buffer %d, use %d: %d pixels wrong, last one %08x in frame %d\n", dir ? "nvidia writes, intel reads" : "intel writes, nvidia reads", a, k, bad, sample, seed);
      }
      glDeleteFramebuffers(1, &f);
      glDeleteTextures(1, &t);
      vkDestroyBuffer(V.dev, vb, NULL);
      gbm_bo_destroy(b.bo);
    }
  printf("soak %s: %d buffers, %d uses each, wrong frames: %d intel writes, %d nvidia writes\n", how, FRESH, REUSE, tally[0], tally[1]);
}

int main(int c, char **v) {
  const char *ext[] = {"VK_KHR_external_memory_fd", "VK_EXT_external_memory_dma_buf", "VK_KHR_external_semaphore_fd"};
  gpu_open(&I, "intel", v[1], 0);
  V.family = c > 2 ? atoi(v[2]) : 0;
  vk_open(&V, 0x10de, ext, 3);
  if (getenv("TYPES")) import_types = strtoul(getenv("TYPES"), NULL, 0);
  if (c > 4) return soak(atoi(v[3]), v[4]), 0;
  PFN_vkGetSemaphoreFdKHR get_fd = (void *)vkGetDeviceProcAddr(V.dev, "vkGetSemaphoreFdKHR");
  int sizes[][2] = {{300, 100}, {37, 41}, {8, 8}, {1201, 33}, {2560, 1440}, {2560, 1600}, {2560, 2880}};
  VkExportSemaphoreCreateInfo ex = {.sType = VK_STRUCTURE_TYPE_EXPORT_SEMAPHORE_CREATE_INFO, .handleTypes = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT};
  VkSemaphoreCreateInfo si = {.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, .pNext = &ex};
  VkSemaphore sem;
  VK(vkCreateSemaphore(V.dev, &si, NULL, &sem));
  VkCommandBuffer cmd = vk_cmd(&V);
  for (unsigned z = 0; z < sizeof sizes / sizeof *sizes; z++) {
    int w = sizes[z][0], h = sizes[z][1];
    struct buf from, to;
    if (!buf_alloc(&I, &from, w, h, DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR) || !buf_alloc(&I, &to, w, h, DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR)) die("alloc");
    VkDeviceSize s;
    VkBuffer vf = import(&from, &s), vt = import(&to, &s);
    VkImage img = vk_image(&V, w, h);
    GLuint tf = buf_tex(&I, &from, GL_TEXTURE_2D), ff = fbo_of(tf), tt = buf_tex(&I, &to, GL_TEXTURE_2D);
    GLuint local, lf;
    glGenTextures(1, &local);
    glBindTexture(GL_TEXTURE_2D, local);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, w, h);
    lf = fbo_of(local);
    GLuint pat = program("#version 320 es\nprecision highp float;precision highp int;out vec4 c;void main(){ivec2 p=ivec2(gl_FragCoord.xy);int v=p.x*7+p.y*4099;c=vec4(v&255,(v>>8)&255,(p.x^p.y)&255,255)/255.;}");
    glBindFramebuffer(GL_FRAMEBUFFER, ff);
    glViewport(0, 0, w, h);
    glUseProgram(pat);
    glDrawArrays(GL_TRIANGLES, 0, 3);
    glFinish();
    VkBufferImageCopy rf = {.bufferRowLength = gbm_bo_get_stride(from.bo) / 4, .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, .imageExtent = {w, h, 1}}, rt = rf;
    rt.bufferRowLength = gbm_bo_get_stride(to.bo) / 4;
    vk_begin(cmd);
    vk_layout(cmd, img, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_GENERAL);
    vkCmdCopyBufferToImage(cmd, vf, img, VK_IMAGE_LAYOUT_GENERAL, 1, &rf);
    vk_layout(cmd, img, VK_IMAGE_LAYOUT_GENERAL, VK_IMAGE_LAYOUT_GENERAL);
    vkCmdCopyImageToBuffer(cmd, img, VK_IMAGE_LAYOUT_GENERAL, vt, 1, &rt);
    VK(vkEndCommandBuffer(cmd));
    VkSubmitInfo sub = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cmd};
    VK(vkQueueSubmit(V.queue, 1, &sub, 0));
    VK(vkQueueWaitIdle(V.queue));
    draw_copy(&I, tt, GL_TEXTURE_2D, lf, w, h);
    uint8_t *px = malloc(w * h * 4);
    glReadPixels(0, 0, w, h, GL_RGBA, GL_UNSIGNED_BYTE, px);
    int bad = 0;
    for (int y = 0; y < h; y++)
      for (int x = 0; x < w; x++) {
        int e = x * 7 + y * 4099;
        uint8_t *p = px + (y * w + x) * 4;
        bad += p[0] != (e & 255) || p[1] != ((e >> 8) & 255) || p[2] != ((x ^ y) & 255);
      }
    free(px);
    printf("intel to nvidia to intel by Vulkan buffer copies, %dx%d pitch %u: %s\n", w, h, gbm_bo_get_stride(from.bo), bad ? "WRONG" : "ok"), bad ? printf("  %d pixels\n", bad) : 0;
    if (w < 2560) continue;
    for (int dir = 0; dir < (V.family ? 1 : 2); dir++) {
      double half[N], whole[N], busy[N], next = now_ms();
      int stale = 0;
      for (int i = 0; i < N; i++) {
        next += 1000. / 120;
        double d = next - now_ms();
        if (d > 0) usleep(d * 1000);
        VkClearColorValue col = {.float32 = {0, 0, (i & 255) / 255.f, 1}};
        VkImageSubresourceRange all = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        double t0 = now_ms();
        int fd;
        vk_begin(cmd);
        if (dir) {
          vkCmdClearColorImage(cmd, img, VK_IMAGE_LAYOUT_GENERAL, &col, 1, &all);
          vk_layout(cmd, img, VK_IMAGE_LAYOUT_GENERAL, VK_IMAGE_LAYOUT_GENERAL);
          vkCmdCopyImageToBuffer(cmd, img, VK_IMAGE_LAYOUT_GENERAL, vt, 1, &rt);
        } else
          vkCmdCopyBufferToImage(cmd, vf, img, VK_IMAGE_LAYOUT_GENERAL, 1, &rf);
        VK(vkEndCommandBuffer(cmd));
        sub.signalSemaphoreCount = 1, sub.pSignalSemaphores = &sem;
        VK(vkQueueSubmit(V.queue, 1, &sub, 0));
        VkSemaphoreGetFdInfoKHR gi = {.sType = VK_STRUCTURE_TYPE_SEMAPHORE_GET_FD_INFO_KHR, .semaphore = sem, .handleType = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT};
        VK(get_fd(V.dev, &gi, &fd));
        int keep = dup(fd), done = -1;
        if (dir) {
          if (!fence_in(&I, fd)) die("intel refuses the fence");
          draw_copy(&I, tt, GL_TEXTURE_2D, lf, w, h);
          done = fence_out(&I);
        } else
          close(fd);
        busy[i] = now_ms() - t0;
        if (keep >= 0) fence_wait(keep);
        half[i] = now_ms() - t0;
        if (done >= 0) fence_wait(done);
        whole[i] = now_ms() - t0;
        if (dir) {
          uint8_t p[4];
          glReadPixels(w / 2, h - 2, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, p);
          stale += p[2] != (i & 255);
        }
        VK(vkQueueWaitIdle(V.queue));
      }
      qsort(half, N, sizeof *half, cmp_d), qsort(whole, N, sizeof *whole, cmp_d), qsort(busy, N, sizeof *busy, cmp_d);
      printf("%s %dx%d: nvidia half %.2f/%.2f, whole %.2f/%.2f/%.2f ms (median/99%%/worst), thread busy %.2f/%.2f, %d stale\n", dir ? "nvidia to intel" : "intel to nvidia, nvidia's half only", w, h,
             pct(half, N, .5), pct(half, N, .99), pct(whole, N, .5), pct(whole, N, .99), whole[N - 1], pct(busy, N, .5), pct(busy, N, .99), stale);
    }
  }
  return 0;
}
