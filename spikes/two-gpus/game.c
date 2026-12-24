// A stand-in for a game: draws 2560x1440 offscreen with Vulkan, two frames in
// flight, and reports frame times.
// game <0x10de|0x8086> <seconds> <passes> <loops> <video MiB> <fps cap, 0 for none> <busy threads>
#include "gpu.h"
#include "vk.h"
#include <pthread.h>

static volatile int stop;
static void *burn(void *a) {
  volatile double x = 1;
  while (!stop) x = x * 1.0000001 + 1e-9;
  return a;
}

static VkShaderModule shader(struct vk *v, const char *path) {
  static uint32_t code[16384];
  FILE *f = fopen(path, "rb");
  if (!f) die(path);
  size_t n = fread(code, 1, sizeof code, f);
  fclose(f);
  VkShaderModuleCreateInfo i = {.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, .codeSize = n, .pCode = code};
  VkShaderModule m;
  VK(vkCreateShaderModule(v->dev, &i, NULL, &m));
  return m;
}

int main(int c, char **a) {
  if (c != 8) return 2;
  int passes = atoi(a[3]), loops = atoi(a[4]), mib = atoi(a[5]), cap = atoi(a[6]), burners = atoi(a[7]), W = 2560, H = 1440;
  double secs = atof(a[2]);
  struct vk v = {0};
  vk_open(&v, strtoul(a[1], NULL, 16), NULL, 0);
  for (int i = 0; i < burners; i++) {
    pthread_t t;
    pthread_create(&t, NULL, burn, NULL);
  }
  int blocks = mib / 64, got = 0;
  VkBuffer *hold = calloc(blocks + 1, sizeof *hold);
  for (; got < blocks; got++) {
    VkBufferCreateInfo bi = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = 64 << 20, .usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT};
    VK(vkCreateBuffer(v.dev, &bi, NULL, &hold[got]));
    VkMemoryRequirements r;
    vkGetBufferMemoryRequirements(v.dev, hold[got], &r);
    VkMemoryAllocateInfo ai = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = r.size, .memoryTypeIndex = vk_type(&v, r.memoryTypeBits, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, 0)};
    VkDeviceMemory m;
    if (vkAllocateMemory(v.dev, &ai, NULL, &m)) break;
    VK(vkBindBufferMemory(v.dev, hold[got], m, 0));
  }
  VkImage img = vk_image(&v, W, H);
  VkImageView view;
  VkImageViewCreateInfo vi = {.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = img, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = VK_FORMAT_B8G8R8A8_UNORM, .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1}};
  VK(vkCreateImageView(v.dev, &vi, NULL, &view));
  struct { int loops; float t; } push = {loops, 0};
  VkPushConstantRange pr = {VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof push};
  VkPipelineLayoutCreateInfo li = {.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, .pushConstantRangeCount = 1, .pPushConstantRanges = &pr};
  VkPipelineLayout lay;
  VK(vkCreatePipelineLayout(v.dev, &li, NULL, &lay));
  VkPipelineShaderStageCreateInfo st[2] = {
      {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_VERTEX_BIT, .module = shader(&v, "load.vert.spv"), .pName = "main"},
      {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_FRAGMENT_BIT, .module = shader(&v, "load.frag.spv"), .pName = "main"}};
  VkPipelineVertexInputStateCreateInfo vis = {.sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
  VkPipelineInputAssemblyStateCreateInfo ia = {.sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO, .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST};
  VkViewport vp = {0, 0, W, H, 0, 1};
  VkRect2D sc = {{0, 0}, {W, H}};
  VkPipelineViewportStateCreateInfo vps = {.sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO, .viewportCount = 1, .pViewports = &vp, .scissorCount = 1, .pScissors = &sc};
  VkPipelineRasterizationStateCreateInfo rs = {.sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO, .lineWidth = 1};
  VkPipelineMultisampleStateCreateInfo ms = {.sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO, .rasterizationSamples = 1};
  VkPipelineColorBlendAttachmentState ba = {.blendEnable = 1, .srcColorBlendFactor = VK_BLEND_FACTOR_SRC_ALPHA, .dstColorBlendFactor = VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA, .srcAlphaBlendFactor = VK_BLEND_FACTOR_ONE, .colorWriteMask = 15};
  VkPipelineColorBlendStateCreateInfo bs = {.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO, .attachmentCount = 1, .pAttachments = &ba};
  VkFormat fmt = VK_FORMAT_B8G8R8A8_UNORM;
  VkPipelineRenderingCreateInfo ri = {.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO, .colorAttachmentCount = 1, .pColorAttachmentFormats = &fmt};
  VkGraphicsPipelineCreateInfo gi = {.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, .pNext = &ri, .stageCount = 2, .pStages = st, .pVertexInputState = &vis, .pInputAssemblyState = &ia, .pViewportState = &vps, .pRasterizationState = &rs, .pMultisampleState = &ms, .pColorBlendState = &bs, .layout = lay};
  VkPipeline pipe;
  VK(vkCreateGraphicsPipelines(v.dev, 0, 1, &gi, NULL, &pipe));
  VkCommandBuffer cmd[2] = {vk_cmd(&v), vk_cmd(&v)};
  VkFence fence[2];
  VkFenceCreateInfo fi = {.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, .flags = VK_FENCE_CREATE_SIGNALED_BIT};
  VK(vkCreateFence(v.dev, &fi, NULL, &fence[0]));
  VK(vkCreateFence(v.dev, &fi, NULL, &fence[1]));
  int max = 200000, n = 0;
  double *ft = malloc(max * sizeof *ft), start = now_ms(), last = 0, next = start;
  for (int i = 0; now_ms() - start < secs * 1000 && n < max; i++) {
    int k = i & 1;
    if (cap) {
      next += 1000. / cap;
      double d = next - now_ms();
      if (d > 0) usleep(d * 1000);
      else next = now_ms();
    }
    VK(vkWaitForFences(v.dev, 1, &fence[k], 1, ~0ull));
    double t = now_ms();
    if (i > 2 && t - start > 2000) ft[n++] = t - last;
    last = t;
    VK(vkResetFences(v.dev, 1, &fence[k]));
    vk_begin(cmd[k]);
    vk_layout(cmd[k], img, i ? VK_IMAGE_LAYOUT_GENERAL : VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_GENERAL);
    for (int b = 0; b < 4 && got; b++) vkCmdFillBuffer(cmd[k], hold[(i * 4 + b) % got], 0, VK_WHOLE_SIZE, i);
    VkRenderingAttachmentInfo at = {.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO, .imageView = view, .imageLayout = VK_IMAGE_LAYOUT_GENERAL, .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_STORE};
    VkRenderingInfo r = {.sType = VK_STRUCTURE_TYPE_RENDERING_INFO, .renderArea = sc, .layerCount = 1, .colorAttachmentCount = 1, .pColorAttachments = &at};
    vkCmdBeginRendering(cmd[k], &r);
    vkCmdBindPipeline(cmd[k], VK_PIPELINE_BIND_POINT_GRAPHICS, pipe);
    push.t = i * .01f;
    vkCmdPushConstants(cmd[k], lay, VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof push, &push);
    for (int p = 0; p < passes; p++) vkCmdDraw(cmd[k], 3, 1, 0, 0);
    vkCmdEndRendering(cmd[k]);
    VK(vkEndCommandBuffer(cmd[k]));
    VkSubmitInfo s = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cmd[k]};
    VK(vkQueueSubmit(v.queue, 1, &s, fence[k]));
  }
  stop = 1;
  double sum = 0;
  for (int i = 0; i < n; i++) sum += ft[i];
  qsort(ft, n, sizeof *ft, cmp_d);
  printf("  game: %.1f fps, frame %.2f/%.2f/%.2f/%.2f ms (median/99%%/99.9%%/worst), %d of %d MiB held\n", n * 1000 / sum, pct(ft, n, .5), pct(ft, n, .99), pct(ft, n, .999), ft[n - 1], got * 64, mib);
  return 0;
}
