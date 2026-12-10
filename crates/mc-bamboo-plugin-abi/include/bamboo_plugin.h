#ifndef BAMBOO_PLUGIN_H
#define BAMBOO_PLUGIN_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define BAMBOO_ABI_MAJOR ((uint16_t)0)
#define BAMBOO_ABI_MINOR ((uint16_t)0)
typedef int32_t BambooStatus;
#define BAMBOO_OK ((BambooStatus)0)
#define BAMBOO_PANICKED ((BambooStatus)1)
#define BAMBOO_NO_CONTEXT ((BambooStatus)2)
#define BAMBOO_NOT_OWNED ((BambooStatus)3)
#define BAMBOO_NOT_FOUND ((BambooStatus)4)
#define BAMBOO_INVALID ((BambooStatus)5)
#define BAMBOO_TOO_OLD ((BambooStatus)6)
typedef uint64_t BambooHandle;
typedef struct BambooStr {
    const uint8_t * ptr;
    size_t len;
} BambooStr;
typedef struct BambooBytes {
    const uint8_t * ptr;
    size_t len;
} BambooBytes;
typedef struct BambooEventHeader {
    uint32_t size;
    uint16_t kind;
    uint16_t flags;
} BambooEventHeader;
#define BAMBOO_PLAYER_JOIN ((uint16_t)0)
#define BAMBOO_PLAYER_QUIT ((uint16_t)1)
#define BAMBOO_PLAYER_CHAT ((uint16_t)2)
#define BAMBOO_PLAYER_COMMAND ((uint16_t)3)
#define BAMBOO_BLOCK_BREAK ((uint16_t)4)
#define BAMBOO_BLOCK_PLACE ((uint16_t)5)
#define BAMBOO_CANCELLED ((uint16_t)1)
#define BAMBOO_IGNORE_CANCELLED ((uint8_t)1)
#define BAMBOO_LOWEST ((uint8_t)0)
#define BAMBOO_LOW ((uint8_t)1)
#define BAMBOO_NORMAL ((uint8_t)2)
#define BAMBOO_HIGH ((uint8_t)3)
#define BAMBOO_HIGHEST ((uint8_t)4)
#define BAMBOO_MONITOR ((uint8_t)5)
#define BAMBOO_LOG_ERROR ((uint8_t)0)
#define BAMBOO_LOG_WARN ((uint8_t)1)
#define BAMBOO_LOG_INFO ((uint8_t)2)
#define BAMBOO_LOG_DEBUG ((uint8_t)3)
#define BAMBOO_LOG_TRACE ((uint8_t)4)
typedef struct BambooBlockPos {
    int32_t x;
    int32_t y;
    int32_t z;
} BambooBlockPos;
typedef struct BambooPlayerJoin {
    BambooEventHeader header;
    BambooHandle player;
} BambooPlayerJoin;
typedef struct BambooPlayerQuit {
    BambooEventHeader header;
    BambooHandle player;
} BambooPlayerQuit;
typedef struct BambooPlayerChat {
    BambooEventHeader header;
    BambooHandle player;
    BambooStr text;
} BambooPlayerChat;
typedef struct BambooPlayerCommand {
    BambooEventHeader header;
    BambooHandle player;
    BambooStr text;
} BambooPlayerCommand;
typedef struct BambooBlockBreak {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
} BambooBlockBreak;
typedef struct BambooBlockPlace {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle placed;
} BambooBlockPlace;
typedef BambooStatus (*BambooListenerFn)(BambooEventHeader * event, uint64_t user);
typedef void (*BambooLogFn)(uint8_t level, BambooStr text);
typedef BambooStatus (*BambooListenFn)(uint16_t kind, uint8_t priority, uint8_t flags, BambooListenerFn call, uint64_t user);
typedef struct BambooHostTable {
    uint32_t size;
    uint16_t abi_minor;
    BambooLogFn log;
    BambooListenFn listen;
} BambooHostTable;
typedef struct BambooLoadInfo {
    uint32_t size;
    BambooStr plugin_dir;
} BambooLoadInfo;
typedef BambooStatus (*BambooLoadFn)(const BambooHostTable * host, const BambooLoadInfo * info);
typedef BambooStatus (*BambooLifecycleFn)(void);
typedef struct BambooPluginDescriptor {
    uint32_t size;
    uint16_t abi_major;
    uint16_t abi_minor;
    BambooLoadFn on_load;
    BambooLifecycleFn on_enable;
    BambooLifecycleFn on_disable;
} BambooPluginDescriptor;
typedef const BambooPluginDescriptor * (*BambooEntryFn)(void);

const BambooPluginDescriptor *bamboo_plugin_v1(void);

#ifdef __cplusplus
}
#endif
#endif
