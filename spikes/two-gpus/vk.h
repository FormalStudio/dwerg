// The smallest Vulkan 1.3 device: one queue, by PCI vendor and queue family.
#include <vulkan/vulkan.h>

#define VK(x) do { VkResult r_ = (x); if (r_) { fprintf(stderr, "%s: %d\n", #x, r_); exit(1); } } while (0)

struct vk {
  VkInstance inst;
  VkPhysicalDevice phys;
  VkDevice dev;
  VkQueue queue;
  VkCommandPool pool;
  VkPhysicalDeviceMemoryProperties mem;
  uint32_t family;
};

static void vk_open(struct vk *v, uint32_t vendor, const char **ext, int n_ext) {
  VkApplicationInfo app = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .apiVersion = VK_API_VERSION_1_3};
  VkInstanceCreateInfo ii = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &app};
  VK(vkCreateInstance(&ii, NULL, &v->inst));
  VkPhysicalDevice all[8];
  uint32_t n = 8;
  vkEnumeratePhysicalDevices(v->inst, &n, all);
  for (uint32_t i = 0; i < n; i++) {
    VkPhysicalDeviceProperties p;
    vkGetPhysicalDeviceProperties(all[i], &p);
    if (p.vendorID == vendor) v->phys = all[i];
  }
  if (!v->phys) fprintf(stderr, "no such GPU\n"), exit(1);
  float prio = 1;
  VkDeviceQueueCreateInfo qi = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueFamilyIndex = v->family, .queueCount = 1, .pQueuePriorities = &prio};
  VkPhysicalDeviceVulkan13Features f13 = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES, .dynamicRendering = 1, .synchronization2 = 1};
  VkDeviceCreateInfo di = {.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .pNext = &f13, .queueCreateInfoCount = 1, .pQueueCreateInfos = &qi, .enabledExtensionCount = n_ext, .ppEnabledExtensionNames = ext};
  VK(vkCreateDevice(v->phys, &di, NULL, &v->dev));
  vkGetDeviceQueue(v->dev, v->family, 0, &v->queue);
  VkCommandPoolCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, .queueFamilyIndex = v->family, .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT};
  VK(vkCreateCommandPool(v->dev, &ci, NULL, &v->pool));
  vkGetPhysicalDeviceMemoryProperties(v->phys, &v->mem);
}

static uint32_t vk_type(struct vk *v, uint32_t bits, VkMemoryPropertyFlags want, VkMemoryPropertyFlags not) {
  for (uint32_t i = 0; i < v->mem.memoryTypeCount; i++) {
    VkMemoryPropertyFlags f = v->mem.memoryTypes[i].propertyFlags;
    if (bits >> i & 1 && (f & want) == want && !(f & not)) return i;
  }
  fprintf(stderr, "no memory type\n");
  exit(1);
}

static VkCommandBuffer vk_cmd(struct vk *v) {
  VkCommandBuffer c;
  VkCommandBufferAllocateInfo i = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = v->pool, .commandBufferCount = 1};
  VK(vkAllocateCommandBuffers(v->dev, &i, &c));
  return c;
}

static void vk_begin(VkCommandBuffer c) {
  VkCommandBufferBeginInfo b = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
  VK(vkBeginCommandBuffer(c, &b));
}

static VkImage vk_image(struct vk *v, int w, int h) {
  VkImageCreateInfo i = {.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .imageType = VK_IMAGE_TYPE_2D, .format = VK_FORMAT_B8G8R8A8_UNORM,
                         .extent = {w, h, 1}, .mipLevels = 1, .arrayLayers = 1, .samples = 1,
                         .usage = VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT};
  VkImage img;
  VK(vkCreateImage(v->dev, &i, NULL, &img));
  VkMemoryRequirements r;
  vkGetImageMemoryRequirements(v->dev, img, &r);
  VkMemoryAllocateInfo a = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = r.size, .memoryTypeIndex = vk_type(v, r.memoryTypeBits, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, 0)};
  VkDeviceMemory m;
  VK(vkAllocateMemory(v->dev, &a, NULL, &m));
  VK(vkBindImageMemory(v->dev, img, m, 0));
  return img;
}

static void vk_layout(VkCommandBuffer c, VkImage img, VkImageLayout from, VkImageLayout to) {
  VkImageMemoryBarrier b = {.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, .srcAccessMask = VK_ACCESS_MEMORY_WRITE_BIT, .dstAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT,
                            .oldLayout = from, .newLayout = to, .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .image = img, .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1}};
  vkCmdPipelineBarrier(c, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 0, NULL, 0, NULL, 1, &b);
}
