/* 只用 1.0 就有的东西，照着每一版旧头文件各编译一次。 / Uses 1.0 features only and is built once
   against every older header. */
#include <stddef.h>
#include "bamboo_plugin.h"

#define EXPORT __attribute__((visibility("default")))

static BambooStatus on_event(BambooEventHeader *event, uint64_t user) {
    const BambooBlockBreak *block = (const BambooBlockBreak *)event;
    if (event->kind != BAMBOO_BLOCK_BREAK || event->size < sizeof *block || user != 7)
        return BAMBOO_INVALID;
    if (block->previous == 3) event->flags |= BAMBOO_CANCELLED;
    return BAMBOO_OK;
}
static BambooStatus on_load(const BambooHostTable *host, const BambooLoadInfo *info) {
    if (host->size < sizeof *host || info->size < sizeof *info) return BAMBOO_TOO_OLD;
    return host->listen(BAMBOO_BLOCK_BREAK, BAMBOO_NORMAL, 0, on_event, 7);
}
static BambooStatus nothing(void) { return BAMBOO_OK; }

EXPORT const BambooPluginDescriptor *bamboo_plugin_v1(void) {
    static const BambooPluginDescriptor descriptor = {
        sizeof descriptor, BAMBOO_ABI_MAJOR, BAMBOO_ABI_MINOR, on_load, nothing, nothing};
    return &descriptor;
}
