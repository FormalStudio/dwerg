// Times one compute shader per file named, in turns, on the first discrete GPU.   table <taps> <rounds> <a.spv> <b.spv> ...
// cc -O2 table.c -o table -ldl; glslangValidator -V --target-env vulkan1.3 [-DSTORES] table.comp -o <name>.spv
#define VK_NO_PROTOTYPES
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <vulkan/vulkan.h>
#ifdef _WIN32
#include <windows.h>
#define SYM(n) (void *)GetProcAddress(LoadLibraryA("vulkan-1.dll"), n)
#else
#include <dlfcn.h>
#define SYM(n) dlsym(dlopen("libvulkan.so.1", RTLD_NOW), n)
#endif
#define FNS(X) X(EnumeratePhysicalDevices) X(GetPhysicalDeviceProperties) X(GetPhysicalDeviceProperties2) X(GetPhysicalDeviceMemoryProperties) \
  X(CreateDevice) X(GetDeviceQueue) X(CreateBuffer) X(GetBufferMemoryRequirements) X(AllocateMemory) X(BindBufferMemory) X(CreateDescriptorSetLayout) \
  X(CreatePipelineLayout) X(CreateShaderModule) X(CreateComputePipelines) X(CreateDescriptorPool) X(AllocateDescriptorSets) X(UpdateDescriptorSets) \
  X(CreateCommandPool) X(AllocateCommandBuffers) X(BeginCommandBuffer) X(EndCommandBuffer) X(CreateQueryPool) X(CmdResetQueryPool) X(CmdWriteTimestamp) \
  X(CmdBindPipeline) X(CmdBindDescriptorSets) X(CmdPushConstants) X(CmdDispatch) X(CmdPipelineBarrier) X(QueueSubmit) X(QueueWaitIdle) X(GetQueryPoolResults)
#define DECL(n) static PFN_vk##n vk##n;
FNS(DECL)
#define OK(e) do { VkResult r_ = (e); if (r_) { fprintf(stderr, "%s: %d\n", #e, r_); exit(1); } } while (0)
enum { W = 2560, H = 1440, SHADERS = 8 };
static int cmp(const void *a, const void *b) { double x = *(double *)a, y = *(double *)b; return (x > y) - (x < y); }

int main(int argc, char **argv) {
  unsigned push[2] = {W, atoi(argv[1])}, rounds = atoi(argv[2]), n = argc - 3;
  PFN_vkGetInstanceProcAddr get = (PFN_vkGetInstanceProcAddr)SYM("vkGetInstanceProcAddr");
  PFN_vkCreateInstance create = (PFN_vkCreateInstance)get(NULL, "vkCreateInstance");
  VkApplicationInfo app = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .apiVersion = VK_API_VERSION_1_3};
  VkInstance in; OK(create(&(VkInstanceCreateInfo){.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &app}, NULL, &in));
#define LOAD(n) vk##n = (PFN_vk##n)get(in, "vk" #n);
  FNS(LOAD)
  VkPhysicalDevice all[8], gpu = NULL; uint32_t count = 8; vkEnumeratePhysicalDevices(in, &count, all);
  VkPhysicalDeviceDriverProperties driver = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES};
  VkPhysicalDeviceProperties2 props = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2, .pNext = &driver};
  for (uint32_t i = 0; i < count && !gpu; i++) { vkGetPhysicalDeviceProperties2(all[i], &props); if (props.properties.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU) gpu = all[i]; }
  if (!gpu) return fprintf(stderr, "no discrete GPU\n"), 1;
  printf("%s, %s %s, %u taps\n", props.properties.deviceName, driver.driverName, driver.driverInfo, push[1]);
  float one = 1; VkDevice d; VkQueue q;   // family 0 does graphics and compute on every desktop driver
  VkDeviceQueueCreateInfo qi = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueCount = 1, .pQueuePriorities = &one};
  OK(vkCreateDevice(gpu, &(VkDeviceCreateInfo){.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .queueCreateInfoCount = 1, .pQueueCreateInfos = &qi}, NULL, &d));
  vkGetDeviceQueue(d, 0, 0, &q);

  VkBuffer buf; VkMemoryRequirements mr; VkDeviceMemory mem; VkPhysicalDeviceMemoryProperties mp;
  OK(vkCreateBuffer(d, &(VkBufferCreateInfo){.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = W * H * 4, .usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT}, NULL, &buf));
  vkGetBufferMemoryRequirements(d, buf, &mr); vkGetPhysicalDeviceMemoryProperties(gpu, &mp);
  uint32_t type = 0; while (!(mr.memoryTypeBits >> type & 1) || !(mp.memoryTypes[type].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)) type++;
  OK(vkAllocateMemory(d, &(VkMemoryAllocateInfo){.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = mr.size, .memoryTypeIndex = type}, NULL, &mem));
  OK(vkBindBufferMemory(d, buf, mem, 0));

  VkDescriptorSetLayoutBinding b = {.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, .descriptorCount = 1, .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT};
  VkDescriptorSetLayout sl; VkPipelineLayout pl; VkDescriptorPool dp; VkDescriptorSet set;
  OK(vkCreateDescriptorSetLayout(d, &(VkDescriptorSetLayoutCreateInfo){.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, .bindingCount = 1, .pBindings = &b}, NULL, &sl));
  VkPushConstantRange pr = {VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof push};
  OK(vkCreatePipelineLayout(d, &(VkPipelineLayoutCreateInfo){.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, .setLayoutCount = 1, .pSetLayouts = &sl, .pushConstantRangeCount = 1, .pPushConstantRanges = &pr}, NULL, &pl));
  VkDescriptorPoolSize ps = {VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1};
  OK(vkCreateDescriptorPool(d, &(VkDescriptorPoolCreateInfo){.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, .maxSets = 1, .poolSizeCount = 1, .pPoolSizes = &ps}, NULL, &dp));
  OK(vkAllocateDescriptorSets(d, &(VkDescriptorSetAllocateInfo){.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO, .descriptorPool = dp, .descriptorSetCount = 1, .pSetLayouts = &sl}, &set));
  vkUpdateDescriptorSets(d, 1, &(VkWriteDescriptorSet){.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set, .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, .pBufferInfo = &(VkDescriptorBufferInfo){buf, 0, VK_WHOLE_SIZE}}, 0, NULL);

  VkPipeline pipe[SHADERS];
  for (unsigned i = 0; i < n; i++) {
    static uint32_t code[1 << 18]; FILE *f = fopen(argv[3 + i], "rb"); if (!f) return perror(argv[3 + i]), 1;
    size_t len = fread(code, 1, sizeof code, f); fclose(f);
    VkShaderModule m; OK(vkCreateShaderModule(d, &(VkShaderModuleCreateInfo){.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, .codeSize = len, .pCode = code}, NULL, &m));
    VkComputePipelineCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO, .layout = pl,
      .stage = {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_COMPUTE_BIT, .module = m, .pName = "main"}};
    OK(vkCreateComputePipelines(d, NULL, 1, &ci, NULL, &pipe[i]));
  }
  VkCommandPool cp; VkCommandBuffer c; VkQueryPool qp;
  OK(vkCreateCommandPool(d, &(VkCommandPoolCreateInfo){.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT}, NULL, &cp));
  OK(vkAllocateCommandBuffers(d, &(VkCommandBufferAllocateInfo){.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = cp, .commandBufferCount = 1}, &c));
  OK(vkCreateQueryPool(d, &(VkQueryPoolCreateInfo){.sType = VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO, .queryType = VK_QUERY_TYPE_TIMESTAMP, .queryCount = SHADERS + 1}, NULL, &qp));
  double *ms = calloc(n * rounds, sizeof *ms);
  for (unsigned r = 0; r < rounds; r++) {
    OK(vkBeginCommandBuffer(c, &(VkCommandBufferBeginInfo){.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO}));
    vkCmdResetQueryPool(c, qp, 0, SHADERS + 1);
    vkCmdBindDescriptorSets(c, VK_PIPELINE_BIND_POINT_COMPUTE, pl, 0, 1, &set, 0, NULL);
    vkCmdPushConstants(c, pl, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof push, push);
    vkCmdWriteTimestamp(c, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, qp, 0);
    for (unsigned i = 0; i < n; i++) {
      VkMemoryBarrier mb = {.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER, .srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT, .dstAccessMask = VK_ACCESS_SHADER_WRITE_BIT};
      vkCmdBindPipeline(c, VK_PIPELINE_BIND_POINT_COMPUTE, pipe[i]); vkCmdDispatch(c, W / 8, H / 8, 1);
      vkCmdPipelineBarrier(c, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 1, &mb, 0, NULL, 0, NULL);
      vkCmdWriteTimestamp(c, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, qp, i + 1);
    }
    OK(vkEndCommandBuffer(c));
    OK(vkQueueSubmit(q, 1, &(VkSubmitInfo){.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &c}, NULL)); vkQueueWaitIdle(q);
    uint64_t t[SHADERS + 1]; OK(vkGetQueryPoolResults(d, qp, 0, n + 1, sizeof t, t, 8, VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WAIT_BIT));
    for (unsigned i = 0; i < n; i++) ms[i * rounds + r] = (t[i + 1] - t[i]) * props.properties.limits.timestampPeriod / 1e6;
  }
  for (unsigned i = 0; i < n; i++) { double *m = ms + i * rounds; qsort(m, rounds, sizeof *m, cmp); printf("%-16s median %.3f ms, 10%% %.3f, 90%% %.3f\n", argv[3 + i], m[rounds / 2], m[rounds / 10], m[rounds * 9 / 10]); }
}
