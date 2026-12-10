#ifndef BAMBOO_PLUGIN_H
#define BAMBOO_PLUGIN_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define BAMBOO_ABI_MAJOR ((uint16_t)0)
#define BAMBOO_ABI_MINOR ((uint16_t)2)
typedef int32_t BambooStatus;
#define BAMBOO_OK ((BambooStatus)0)
#define BAMBOO_PANICKED ((BambooStatus)1)
#define BAMBOO_NO_CONTEXT ((BambooStatus)2)
#define BAMBOO_NOT_OWNED ((BambooStatus)3)
#define BAMBOO_NOT_FOUND ((BambooStatus)4)
#define BAMBOO_INVALID ((BambooStatus)5)
#define BAMBOO_TOO_OLD ((BambooStatus)6)
#define BAMBOO_UNAVAILABLE ((BambooStatus)7)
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
#define BAMBOO_BUCKET_FILL ((uint16_t)6)
typedef struct BambooBucketFill {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
    int32_t item;
    uint8_t hand;
} BambooBucketFill;
#define BAMBOO_BUCKET_EMPTY ((uint16_t)7)
typedef struct BambooBucketEmpty {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
    int32_t item;
    uint8_t hand;
} BambooBucketEmpty;
#define BAMBOO_USE_BLOCK ((uint16_t)8)
typedef struct BambooUseBlock {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t face;
    uint8_t hand;
    int32_t item;
} BambooUseBlock;
#define BAMBOO_USE_AIR ((uint16_t)9)
typedef struct BambooUseAir {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t hand;
    int32_t item;
} BambooUseAir;
#define BAMBOO_USE_ENTITY ((uint16_t)10)
typedef struct BambooUseEntity {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t entity;
    uint8_t hand;
    int32_t item;
} BambooUseEntity;
#define BAMBOO_SIGN_EDIT ((uint16_t)11)
typedef struct BambooSignEdit {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t side;
    BambooStr first;
    BambooStr second;
    BambooStr third;
    BambooStr fourth;
} BambooSignEdit;
typedef BambooStatus (*BambooListenerFn)(BambooEventHeader * event, uint64_t user);
typedef BambooStatus (*BambooLogFn)(uint8_t level, BambooStr text);
typedef BambooStatus (*BambooListenFn)(uint16_t kind, uint8_t priority, uint8_t flags, BambooListenerFn call, uint64_t user);
typedef struct BambooUuid {
    uint64_t high;
    uint64_t low;
} BambooUuid;
typedef struct BambooPlayerInfo {
    BambooUuid uuid;
    BambooHandle dimension;
    double x;
    double y;
    double z;
    uint8_t game_mode;
} BambooPlayerInfo;
typedef struct BambooTextBuffer {
    uint8_t * ptr;
    size_t capacity;
    size_t len;
} BambooTextBuffer;
typedef BambooStatus (*BambooCommandFn)(BambooHandle sender, BambooStr arguments, uint64_t user);
typedef BambooStatus (*BambooTaskFn)(BambooHandle player, uint64_t user);
typedef struct BambooTask {
    BambooTaskFn call;
    BambooTaskFn retired;
    uint64_t user;
} BambooTask;
typedef BambooStatus (*BambooRegisterCommandFn)(BambooStr name, uint8_t level, BambooCommandFn call, uint64_t user);
typedef BambooStatus (*BambooPlayerInfoFn)(BambooHandle player, BambooPlayerInfo * out);
typedef BambooStatus (*BambooPlayerNameFn)(BambooHandle player, BambooTextBuffer * out);
typedef BambooStatus (*BambooMessageFn)(BambooHandle player, BambooStr text, uint8_t json);
typedef BambooStatus (*BambooBlockReadFn)(BambooHandle dim, BambooBlockPos pos, BambooHandle * out);
typedef BambooStatus (*BambooBlockWriteFn)(BambooHandle dim, BambooBlockPos pos, BambooHandle state);
typedef BambooStatus (*BambooBlockFindFn)(BambooStr name, BambooHandle * out);
typedef BambooStatus (*BambooBlockNameFn)(BambooHandle state, BambooTextBuffer * out);
typedef BambooStatus (*BambooTickFn)(int64_t * out);
typedef BambooStatus (*BambooRunGlobalFn)(uint32_t delay, BambooTask task);
typedef BambooStatus (*BambooRunAtFn)(BambooHandle dim, int32_t chunk_x, int32_t chunk_z, uint32_t delay, BambooTask task);
typedef BambooStatus (*BambooRunOnPlayerFn)(BambooUuid uuid, uint32_t delay, BambooTask task);
typedef struct BambooItem {
    int32_t id;
    int32_t count;
} BambooItem;
typedef BambooStatus (*BambooInventorySlotFn)(BambooHandle player, int32_t slot, BambooItem * out);
typedef BambooStatus (*BambooSetInventorySlotFn)(BambooHandle player, int32_t slot, BambooItem value);
typedef struct BambooHostTable {
    uint32_t size;
    uint16_t abi_minor;
    BambooLogFn log;
    BambooListenFn listen;
    BambooRegisterCommandFn command;
    BambooPlayerInfoFn player_info;
    BambooPlayerNameFn player_name;
    BambooMessageFn message;
    BambooBlockReadFn read_block;
    BambooBlockWriteFn write_block;
    BambooBlockFindFn find_block;
    BambooBlockNameFn block_name;
    BambooTickFn game_tick;
    BambooRunGlobalFn run_global;
    BambooRunAtFn run_at;
    BambooRunOnPlayerFn run_on_player;
    BambooInventorySlotFn inventory_slot;
    BambooSetInventorySlotFn set_inventory_slot;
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
