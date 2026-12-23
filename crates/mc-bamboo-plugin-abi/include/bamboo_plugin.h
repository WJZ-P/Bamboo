#ifndef BAMBOO_PLUGIN_H
#define BAMBOO_PLUGIN_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define BAMBOO_ABI_MAJOR ((uint16_t)1)
#define BAMBOO_ABI_MINOR ((uint16_t)4)
typedef int32_t BambooStatus;
#define BAMBOO_OK ((BambooStatus)0)
#define BAMBOO_PANICKED ((BambooStatus)1)
#define BAMBOO_NO_CONTEXT ((BambooStatus)2)
#define BAMBOO_NOT_OWNED ((BambooStatus)3)
#define BAMBOO_NOT_FOUND ((BambooStatus)4)
#define BAMBOO_INVALID ((BambooStatus)5)
#define BAMBOO_TOO_OLD ((BambooStatus)6)
#define BAMBOO_UNAVAILABLE ((BambooStatus)7)
#define BAMBOO_REFUSED ((BambooStatus)8)
#define BAMBOO_TOO_SMALL ((BambooStatus)9)
#define BAMBOO_BUSY ((BambooStatus)10)
#define BAMBOO_GONE ((BambooStatus)11)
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
typedef struct BambooLocation {
    BambooHandle dimension;
    double x;
    double y;
    double z;
} BambooLocation;
typedef struct BambooUuid {
    uint64_t high;
    uint64_t low;
} BambooUuid;
typedef struct BambooDataTarget {
    BambooHandle owner;
    BambooBlockPos pos;
    uint8_t kind;
} BambooDataTarget;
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
    BambooDataTarget target;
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
#define BAMBOO_MOVE_BLOCK ((uint16_t)12)
typedef struct BambooMoveBlock {
    BambooEventHeader header;
    BambooHandle player;
    BambooLocation from;
    BambooLocation to;
} BambooMoveBlock;
#define BAMBOO_MOVE_CHUNK ((uint16_t)13)
typedef struct BambooMoveChunk {
    BambooEventHeader header;
    BambooHandle player;
    BambooLocation from;
    BambooLocation to;
} BambooMoveChunk;
#define BAMBOO_PLAYER_TELEPORT ((uint16_t)14)
typedef struct BambooPlayerTeleport {
    BambooEventHeader header;
    BambooHandle player;
    BambooLocation from;
    BambooLocation to;
    uint32_t cause;
    uint32_t reserved;
} BambooPlayerTeleport;
#define BAMBOO_CHANGE_DIMENSION ((uint16_t)15)
typedef struct BambooChangeDimension {
    BambooEventHeader header;
    BambooHandle player;
    BambooLocation from;
    BambooLocation to;
} BambooChangeDimension;
#define BAMBOO_PLAYER_RESPAWN ((uint16_t)16)
typedef struct BambooPlayerRespawn {
    BambooEventHeader header;
    BambooHandle player;
    BambooLocation location;
} BambooPlayerRespawn;
#define BAMBOO_CHANGE_GAME_MODE ((uint16_t)17)
typedef struct BambooChangeGameMode {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t previous;
    uint8_t proposed;
} BambooChangeGameMode;
#define BAMBOO_PLAYER_DEATH ((uint16_t)18)
typedef struct BambooPlayerDeath {
    BambooEventHeader header;
    BambooHandle player;
    int32_t damage_type;
    BambooHandle attacker;
    BambooUuid attacker_uuid;
} BambooPlayerDeath;
#define BAMBOO_PLAYER_HURT ((uint16_t)19)
typedef struct BambooPlayerHurt {
    BambooEventHeader header;
    BambooHandle player;
    int32_t damage_type;
    float amount;
} BambooPlayerHurt;
#define BAMBOO_FOOD_CHANGE ((uint16_t)20)
typedef struct BambooFoodChange {
    BambooEventHeader header;
    BambooHandle player;
    int32_t previous;
    int32_t proposed;
    float previous_saturation;
    float saturation;
} BambooFoodChange;
#define BAMBOO_EXPERIENCE_CHANGE ((uint16_t)21)
typedef struct BambooExperienceChange {
    BambooEventHeader header;
    BambooHandle player;
    int32_t old_level;
    float old_progress;
    int32_t level;
    float progress;
    int32_t old_total;
    int32_t total;
} BambooExperienceChange;
#define BAMBOO_INVENTORY_CLICK ((uint16_t)22)
typedef struct BambooInventoryClick {
    BambooEventHeader header;
    BambooHandle player;
    int32_t container;
    int32_t slot;
    int32_t button;
    int32_t input;
} BambooInventoryClick;
#define BAMBOO_CONTAINER_OPEN ((uint16_t)23)
typedef struct BambooContainerOpen {
    BambooEventHeader header;
    BambooHandle player;
    int32_t menu_type;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t container;
    BambooHandle entity;
} BambooContainerOpen;
#define BAMBOO_CONTAINER_CLOSE ((uint16_t)24)
typedef struct BambooContainerClose {
    BambooEventHeader header;
    BambooHandle player;
    int32_t container;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint32_t reserved;
    BambooHandle entity;
} BambooContainerClose;
#define BAMBOO_ITEM_DROP ((uint16_t)25)
typedef struct BambooItemDrop {
    BambooEventHeader header;
    BambooHandle player;
    int32_t item;
    int32_t count;
} BambooItemDrop;
#define BAMBOO_ITEM_PICKUP ((uint16_t)26)
typedef struct BambooItemPickup {
    BambooEventHeader header;
    BambooHandle player;
    int32_t entity;
    int32_t item;
    int32_t count;
} BambooItemPickup;
typedef BambooStatus (*BambooListenerFn)(BambooEventHeader * event, uint64_t user);
typedef BambooStatus (*BambooLogFn)(uint8_t level, BambooStr text);
typedef BambooStatus (*BambooListenFn)(uint16_t kind, uint8_t priority, uint8_t flags, BambooListenerFn call, uint64_t user);
typedef struct BambooEntitySubject {
    BambooHandle entity;
    BambooUuid uuid;
    int32_t entity_type;
    BambooLocation location;
} BambooEntitySubject;
#define BAMBOO_ENTITY_SPAWN ((uint16_t)27)
typedef struct BambooEntitySpawn {
    BambooEventHeader header;
    BambooHandle player;
    BambooEntitySubject subject;
    uint8_t reason;
} BambooEntitySpawn;
#define BAMBOO_ENTITY_REMOVE ((uint16_t)28)
typedef struct BambooEntityRemove {
    BambooEventHeader header;
    BambooHandle player;
    BambooEntitySubject subject;
    uint8_t reason;
} BambooEntityRemove;
#define BAMBOO_ENTITY_HURT ((uint16_t)29)
typedef struct BambooEntityHurt {
    BambooEventHeader header;
    BambooHandle player;
    BambooEntitySubject subject;
    int32_t damage_type;
    float amount;
    BambooHandle attacker;
    BambooUuid attacker_uuid;
} BambooEntityHurt;
#define BAMBOO_ENTITY_DEATH ((uint16_t)30)
typedef struct BambooEntityDeath {
    BambooEventHeader header;
    BambooHandle player;
    BambooEntitySubject subject;
    int32_t damage_type;
    BambooHandle attacker;
    BambooUuid attacker_uuid;
} BambooEntityDeath;
#define BAMBOO_PLAYER_ATTACK_ENTITY ((uint16_t)31)
typedef struct BambooPlayerAttackEntity {
    BambooEventHeader header;
    BambooHandle player;
    BambooEntitySubject subject;
} BambooPlayerAttackEntity;
#define BAMBOO_SPAWN_OTHER ((uint8_t)0)
#define BAMBOO_SPAWN_NATURAL ((uint8_t)1)
#define BAMBOO_SPAWN_SPAWNER ((uint8_t)2)
#define BAMBOO_SPAWN_BREEDING ((uint8_t)3)
#define BAMBOO_SPAWN_SPAWN_EGG ((uint8_t)4)
#define BAMBOO_SPAWN_CONVERSION ((uint8_t)5)
#define BAMBOO_SPAWN_SUMMON ((uint8_t)6)
#define BAMBOO_SPAWN_COMMAND ((uint8_t)7)
#define BAMBOO_SPAWN_DROP ((uint8_t)8)
#define BAMBOO_SPAWN_PROJECTILE ((uint8_t)9)
#define BAMBOO_REMOVE_OTHER ((uint8_t)0)
#define BAMBOO_REMOVE_DEATH ((uint8_t)1)
#define BAMBOO_REMOVE_DESPAWN ((uint8_t)2)
#define BAMBOO_REMOVE_BUCKET ((uint8_t)3)
#define BAMBOO_REMOVE_MERGE ((uint8_t)4)
#define BAMBOO_REMOVE_CONVERSION ((uint8_t)5)
#define BAMBOO_REMOVE_COMMAND ((uint8_t)6)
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
typedef struct BambooFood {
    int32_t level;
    float saturation;
} BambooFood;
typedef struct BambooExperience {
    int32_t level;
    int32_t total;
    float progress;
} BambooExperience;
typedef struct BambooMobEffect {
    int32_t id;
    int32_t duration;
    uint8_t amplifier;
    uint8_t ambient;
    uint8_t particles;
    uint8_t icon;
} BambooMobEffect;
typedef struct BambooItem {
    int32_t id;
    int32_t count;
} BambooItem;
typedef BambooStatus (*BambooHealthFn)(BambooHandle player, float * out);
typedef BambooStatus (*BambooSetHealthFn)(BambooHandle player, float value);
typedef BambooStatus (*BambooFoodFn)(BambooHandle player, BambooFood * out);
typedef BambooStatus (*BambooSetFoodFn)(BambooHandle player, BambooFood value);
typedef BambooStatus (*BambooExperienceFn)(BambooHandle player, BambooExperience * out);
typedef BambooStatus (*BambooSetExperienceFn)(BambooHandle player, BambooExperience value);
typedef BambooStatus (*BambooSetGameModeFn)(BambooHandle player, uint8_t mode);
typedef BambooStatus (*BambooEffectFn)(BambooHandle player, int32_t effect, BambooMobEffect * out);
typedef BambooStatus (*BambooAddEffectFn)(BambooHandle player, BambooMobEffect value);
typedef BambooStatus (*BambooRemoveEffectFn)(BambooHandle player, int32_t effect);
typedef BambooStatus (*BambooKickFn)(BambooHandle player, BambooStr reason);
typedef BambooStatus (*BambooTitleFn)(BambooHandle player, BambooStr title, BambooStr subtitle);
typedef BambooStatus (*BambooActionBarFn)(BambooHandle player, BambooStr message);
typedef BambooStatus (*BambooSoundFn)(BambooHandle player, int32_t sound, float volume, float pitch);
typedef BambooStatus (*BambooParticlesFn)(BambooHandle player, BambooStr options, int32_t count);
typedef BambooStatus (*BambooInventorySlotFn)(BambooHandle player, int32_t slot, BambooItem * out);
typedef BambooStatus (*BambooSetInventorySlotFn)(BambooHandle player, int32_t slot, BambooItem value);
typedef BambooStatus (*BambooRequestTeleportFn)(BambooHandle player, BambooLocation location, float yaw, float pitch, BambooTask task);
typedef struct BambooVelocity {
    double x;
    double y;
    double z;
} BambooVelocity;
typedef BambooStatus (*BambooRunOnEntityFn)(BambooUuid uuid, uint32_t delay, BambooTask task);
typedef BambooStatus (*BambooEntityByUuidFn)(BambooUuid uuid, BambooHandle * out);
typedef BambooStatus (*BambooEntityByIdFn)(int32_t id, BambooHandle * out);
typedef BambooStatus (*BambooEntitySubjectFn)(BambooHandle entity, BambooEntitySubject * out);
typedef BambooStatus (*BambooEntityVelocityFn)(BambooHandle entity, BambooVelocity * out);
typedef BambooStatus (*BambooSetEntityVelocityFn)(BambooHandle entity, BambooVelocity value);
typedef BambooStatus (*BambooSetEntityPositionFn)(BambooHandle entity, BambooLocation location);
typedef BambooStatus (*BambooSetEntityTypeFn)(BambooHandle entity, int32_t kind);
typedef BambooStatus (*BambooEntityHealthFn)(BambooHandle entity, float * out);
typedef BambooStatus (*BambooSetEntityHealthFn)(BambooHandle entity, float value);
typedef BambooStatus (*BambooEntityNameFn)(BambooHandle entity, BambooTextBuffer * out);
typedef BambooStatus (*BambooSetEntityNameFn)(BambooHandle entity, BambooStr value);
typedef BambooStatus (*BambooEntityTagsFn)(BambooHandle entity, BambooTextBuffer * out);
typedef BambooStatus (*BambooSetEntityTagFn)(BambooHandle entity, BambooStr name, uint8_t present);
typedef BambooStatus (*BambooSpawnEntityFn)(int32_t kind, BambooLocation location, BambooHandle * out);
typedef BambooStatus (*BambooRemoveEntityFn)(BambooHandle entity);
typedef BambooStatus (*BambooRideEntityFn)(BambooHandle entity, BambooHandle vehicle);
typedef BambooStatus (*BambooIslandRandomFn)(uint64_t * out);
typedef BambooStatus (*BambooIslandValueFn)(uint64_t slot, BambooTextBuffer * out);
typedef BambooStatus (*BambooSetIslandValueFn)(uint64_t slot, BambooStr value);
#define BAMBOO_DATA_PLAYER ((uint8_t)1)
#define BAMBOO_DATA_ENTITY ((uint8_t)2)
#define BAMBOO_DATA_CHUNK ((uint8_t)3)
#define BAMBOO_DATA_BLOCK_ENTITY ((uint8_t)4)
#define BAMBOO_DATA_ITEM ((uint8_t)5)
typedef BambooStatus (*BambooItemFromSlotFn)(BambooDataTarget target, int32_t slot, BambooHandle * out);
typedef BambooStatus (*BambooItemToSlotFn)(BambooDataTarget target, int32_t slot, BambooHandle item);
typedef BambooStatus (*BambooItemNewFn)(BambooItem value, BambooHandle * out);
typedef BambooStatus (*BambooItemInfoFn)(BambooHandle item, BambooItem * out);
typedef BambooStatus (*BambooItemCountFn)(BambooHandle item, int32_t count);
typedef BambooStatus (*BambooItemEncodeFn)(BambooHandle item, BambooTextBuffer * out);
typedef BambooStatus (*BambooItemDecodeFn)(BambooBytes bytes, BambooHandle * out);
typedef BambooStatus (*BambooItemComponentFn)(BambooHandle item, BambooStr name, BambooTextBuffer * out);
typedef BambooStatus (*BambooSetItemComponentFn)(BambooHandle item, BambooStr name, BambooBytes bytes);
typedef BambooStatus (*BambooPersistentGetFn)(BambooDataTarget target, BambooStr key, uint8_t kind, BambooTextBuffer * out);
typedef BambooStatus (*BambooPersistentSetFn)(BambooDataTarget target, BambooStr key, uint8_t kind, BambooBytes bytes);
typedef BambooStatus (*BambooPersistentRemoveFn)(BambooDataTarget target, BambooStr key);
typedef BambooStatus (*BambooPersistentHasFn)(BambooDataTarget target, BambooStr key, uint8_t * out);
typedef BambooStatus (*BambooPersistentKeysFn)(BambooDataTarget target, BambooTextBuffer * out);
#define BAMBOO_CHUNK_DELIVERED ((uint16_t)32)
typedef struct BambooChunkDelivered {
    BambooEventHeader header;
    BambooHandle dimension;
    uint32_t island;
    int32_t x;
    int32_t z;
    uint64_t generation;
} BambooChunkDelivered;
#define BAMBOO_CHUNK_RECLAIMED ((uint16_t)33)
typedef struct BambooChunkReclaimed {
    BambooEventHeader header;
    BambooHandle dimension;
    uint32_t island;
    int32_t x;
    int32_t z;
    uint64_t generation;
} BambooChunkReclaimed;
#define BAMBOO_WEATHER_CHANGE ((uint16_t)34)
typedef struct BambooWeatherChange {
    BambooEventHeader header;
    BambooHandle dimension;
    uint8_t previous;
    uint8_t weather;
} BambooWeatherChange;
#define BAMBOO_TIME_JUMP ((uint16_t)35)
typedef struct BambooTimeJump {
    BambooEventHeader header;
    BambooHandle dimension;
    int64_t previous;
    int64_t time;
} BambooTimeJump;
#define BAMBOO_WORLD_SAVE ((uint16_t)36)
typedef struct BambooWorldSave {
    BambooEventHeader header;
    int64_t game_tick;
    uint8_t reason;
    uint8_t flush;
} BambooWorldSave;
#define BAMBOO_DATAPACK_RELOAD ((uint16_t)37)
typedef struct BambooDatapackReload {
    BambooEventHeader header;
    uint64_t previous;
    uint64_t generation;
} BambooDatapackReload;
#define BAMBOO_WEATHER_CLEAR ((uint8_t)0)
#define BAMBOO_WEATHER_RAIN ((uint8_t)1)
#define BAMBOO_WEATHER_THUNDER ((uint8_t)2)
#define BAMBOO_SAVE_AUTO ((uint8_t)0)
#define BAMBOO_SAVE_COMMAND ((uint8_t)1)
#define BAMBOO_SAVE_SHUTDOWN ((uint8_t)2)
typedef struct BambooByteBuffer {
    uint8_t * ptr;
    size_t capacity;
    size_t len;
} BambooByteBuffer;
#define BAMBOO_HEIGHT_WORLD_SURFACE ((uint8_t)0)
#define BAMBOO_HEIGHT_OCEAN_FLOOR ((uint8_t)1)
#define BAMBOO_HEIGHT_MOTION_BLOCKING ((uint8_t)2)
#define BAMBOO_HEIGHT_MOTION_BLOCKING_NO_LEAVES ((uint8_t)3)
typedef BambooStatus (*BambooReadBlockEntityFn)(BambooHandle dim, BambooBlockPos pos, BambooByteBuffer * out);
typedef BambooStatus (*BambooWriteBlockEntityFn)(BambooHandle dim, BambooBlockPos pos, BambooBytes value);
typedef BambooStatus (*BambooContainerSlotFn)(BambooHandle dim, BambooBlockPos pos, int32_t slot, BambooItem * out);
typedef BambooStatus (*BambooSetContainerSlotFn)(BambooHandle dim, BambooBlockPos pos, int32_t slot, BambooItem value);
typedef BambooStatus (*BambooBiomeFn)(BambooHandle dim, BambooBlockPos pos, uint32_t * out);
typedef BambooStatus (*BambooHeightmapFn)(BambooHandle dim, int32_t x, int32_t z, uint8_t kind, int32_t * out);
#define BAMBOO_COMMAND_SENDER ((uint8_t)0)
#define BAMBOO_COMMAND_WORLD ((uint8_t)1)
#define BAMBOO_ARG_LITERAL ((uint8_t)0)
#define BAMBOO_ARG_BOOL ((uint8_t)1)
#define BAMBOO_ARG_INTEGER ((uint8_t)2)
#define BAMBOO_ARG_LONG ((uint8_t)3)
#define BAMBOO_ARG_FLOAT ((uint8_t)4)
#define BAMBOO_ARG_DOUBLE ((uint8_t)5)
#define BAMBOO_ARG_WORD ((uint8_t)6)
#define BAMBOO_ARG_QUOTED ((uint8_t)7)
#define BAMBOO_ARG_GREEDY ((uint8_t)8)
#define BAMBOO_ARG_BLOCK_POS ((uint8_t)9)
#define BAMBOO_ARG_ENTITY ((uint8_t)10)
#define BAMBOO_ARG_PLAYER ((uint8_t)11)
#define BAMBOO_ARG_VEC3 ((uint8_t)12)
#define BAMBOO_ARG_IDENTIFIER ((uint8_t)13)
#define BAMBOO_SELECT_SINGLE ((uint8_t)1)
#define BAMBOO_TARGET_PLAYER ((uint8_t)1)
#define BAMBOO_COMMAND_ROOT ((uint32_t)4294967295)
typedef struct BambooCommandTarget {
    BambooHandle handle;
    BambooHandle dimension;
    uint8_t flags;
} BambooCommandTarget;
typedef struct BambooCommandArgument {
    BambooStr name;
    uint8_t kind;
    int64_t integer;
    double number;
    BambooStr text;
    BambooLocation location;
    const BambooCommandTarget * targets;
    size_t target_count;
} BambooCommandArgument;
typedef struct BambooCommandArguments {
    const BambooCommandArgument * ptr;
    size_t len;
} BambooCommandArguments;
typedef BambooStatus (*BambooParsedCommandFn)(BambooHandle sender, BambooCommandArguments arguments, uint64_t user);
typedef struct BambooSuggestionRequest {
    BambooStr player;
    BambooUuid uuid;
    uint8_t level;
    BambooStr input;
    uint32_t cursor;
    BambooStr remaining;
    BambooCommandArguments arguments;
} BambooSuggestionRequest;
typedef BambooStatus (*BambooSuggestionAddFn)(uint8_t * output, BambooStr text);
typedef BambooStatus (*BambooSuggestionFn)(const BambooSuggestionRequest * request, BambooSuggestionAddFn add, uint8_t * output, uint64_t user);
typedef struct BambooCommandTreeNode {
    uint32_t parent;
    BambooStr name;
    uint8_t kind;
    uint8_t level;
    uint8_t flags;
    int64_t min;
    int64_t max;
    BambooParsedCommandFn execute;
    BambooSuggestionFn suggest;
    uint64_t user;
    uint64_t suggest_user;
} BambooCommandTreeNode;
typedef BambooStatus (*BambooRegisterCommandTreeFn)(uint8_t scope, const BambooCommandTreeNode * nodes, size_t count);
typedef BambooStatus (*BambooRunExclusiveFn)(uint32_t delay, BambooTask task);
typedef struct BambooWorldStats {
    uint64_t players;
    uint64_t entities;
    uint64_t chunks;
} BambooWorldStats;
typedef BambooStatus (*BambooAcquireChunkTicketFn)(BambooHandle dim, int32_t chunk_x, int32_t chunk_z, BambooHandle * out);
typedef BambooStatus (*BambooReleaseChunkTicketFn)(BambooHandle ticket);
typedef BambooStatus (*BambooWorldStatsFn)(BambooWorldStats * out);
typedef BambooStatus (*BambooChatReplaceFn)(BambooStr content, uint8_t json);
typedef BambooStatus (*BambooChatDecorateFn)(BambooStr chat_type, BambooStr sender_json, BambooStr target_json);
#define BAMBOO_SCORE_READ_OBJECTIVE ((uint8_t)0)
#define BAMBOO_SCORE_READ_SCORE ((uint8_t)1)
#define BAMBOO_SCORE_READ_DISPLAY ((uint8_t)2)
#define BAMBOO_SCORE_READ_TEAM ((uint8_t)3)
#define BAMBOO_SCORE_READ_MEMBERSHIP ((uint8_t)4)
#define BAMBOO_SCORE_OBJECTIVE_ADD ((uint8_t)0)
#define BAMBOO_SCORE_OBJECTIVE_REMOVE ((uint8_t)1)
#define BAMBOO_SCORE_OBJECTIVE_TITLE ((uint8_t)2)
#define BAMBOO_SCORE_SET ((uint8_t)3)
#define BAMBOO_SCORE_RESET ((uint8_t)4)
#define BAMBOO_SCORE_DISPLAY ((uint8_t)5)
#define BAMBOO_TEAM_ADD ((uint8_t)6)
#define BAMBOO_TEAM_REMOVE ((uint8_t)7)
#define BAMBOO_TEAM_JOIN ((uint8_t)8)
#define BAMBOO_TEAM_LEAVE ((uint8_t)9)
#define BAMBOO_TEAM_TITLE ((uint8_t)10)
#define BAMBOO_TEAM_PREFIX ((uint8_t)11)
#define BAMBOO_TEAM_SUFFIX ((uint8_t)12)
#define BAMBOO_TEAM_COLOR ((uint8_t)13)
#define BAMBOO_TEAM_FRIENDLY_FIRE ((uint8_t)14)
#define BAMBOO_TEAM_VISIBILITY ((uint8_t)15)
typedef BambooStatus (*BambooScoreboardReadFn)(uint8_t query, BambooStr id, BambooStr argument, uint8_t slot, BambooTextBuffer * out);
typedef BambooStatus (*BambooScoreboardWriteFn)(uint8_t operation, BambooStr id, BambooStr argument, int32_t number, BambooStr component);
typedef BambooStatus (*BambooTabHeaderFooterFn)(BambooHandle player, BambooStr header, BambooStr footer);
typedef BambooStatus (*BambooTabDisplayNameFn)(BambooHandle player, BambooStr name);
#define BAMBOO_BOSS_CREATE ((uint8_t)0)
#define BAMBOO_BOSS_REMOVE ((uint8_t)1)
#define BAMBOO_BOSS_TITLE ((uint8_t)2)
#define BAMBOO_BOSS_PROGRESS ((uint8_t)3)
#define BAMBOO_BOSS_COLOR ((uint8_t)4)
#define BAMBOO_BOSS_STYLE ((uint8_t)5)
#define BAMBOO_BOSS_ADD_VIEWER ((uint8_t)6)
#define BAMBOO_BOSS_REMOVE_VIEWER ((uint8_t)7)
typedef BambooStatus (*BambooBossBarReadFn)(BambooStr id, BambooTextBuffer * out);
typedef BambooStatus (*BambooBossBarWriteFn)(uint8_t operation, BambooStr id, uint32_t value, BambooHandle player, BambooStr title);
typedef BambooStatus (*BambooChatDecorateInlineFn)(BambooStr definition, BambooStr sender, BambooStr target);
typedef struct BambooPermissionSubject {
    BambooHandle player;
    BambooUuid uuid;
    BambooStr name;
    uint8_t level;
    BambooHandle dimension;
} BambooPermissionSubject;
typedef BambooStatus (*BambooPermissionProviderFn)(const BambooPermissionSubject * subject, BambooStr node, uint64_t user, uint8_t * out);
typedef BambooStatus (*BambooPermissionNodeFn)(BambooStr node, uint8_t level);
typedef BambooStatus (*BambooRegisterPermissionProviderFn)(BambooPermissionProviderFn provider, uint64_t user);
typedef BambooStatus (*BambooHasPermissionFn)(BambooHandle player, BambooStr node, uint8_t * out);
typedef BambooStatus (*BambooRegisterPermissionTreeFn)(uint8_t scope, const BambooCommandTreeNode * nodes, const BambooStr * names, size_t count);
typedef BambooStatus (*BambooRegisterChannelFn)(BambooStr channel);
typedef BambooStatus (*BambooSendPayloadFn)(BambooHandle player, BambooStr channel, BambooBytes data);
typedef BambooStatus (*BambooPlayerChannelFn)(BambooHandle player, BambooStr channel, uint8_t * out);
typedef BambooStatus (*BambooRunAsyncFn)(BambooTask task);
typedef BambooStatus (*BambooEventBlocksFn)(BambooBlockPos * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooSetEventBlocksFn)(const BambooBlockPos * blocks, uint32_t count);
typedef BambooStatus (*BambooEventAmountFn)(int32_t * out);
typedef BambooStatus (*BambooSetEventAmountFn)(int32_t value);
typedef BambooStatus (*BambooEventItemsFn)(BambooItem * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooSetEventItemsFn)(const BambooItem * items, uint32_t count);
#define BAMBOO_REGISTRY_ITEM ((uint8_t)1)
#define BAMBOO_REGISTRY_BLOCK ((uint8_t)2)
#define BAMBOO_REGISTRY_ENTITY_TYPE ((uint8_t)3)
#define BAMBOO_REGISTRY_EFFECT ((uint8_t)4)
#define BAMBOO_REGISTRY_SOUND ((uint8_t)5)
#define BAMBOO_REGISTRY_BIOME ((uint8_t)6)
#define BAMBOO_CONTEXT_GLOBAL ((uint8_t)1)
#define BAMBOO_CONTEXT_ISLAND ((uint8_t)2)
#define BAMBOO_CONTEXT_WORLD ((uint8_t)3)
#define BAMBOO_CONTEXT_SUBJECT ((uint8_t)4)
#define BAMBOO_CONTEXT_ENTITY ((uint8_t)5)
#define BAMBOO_CONTEXT_BLOCKS ((uint8_t)6)
#define BAMBOO_CONTEXT_PLACING ((uint8_t)7)
typedef struct BambooArea {
    BambooHandle dimension;
    BambooBlockPos min;
    BambooBlockPos max;
} BambooArea;
typedef struct BambooSlotEdit {
    BambooHandle expected;
    BambooHandle replacement;
    int32_t slot;
} BambooSlotEdit;
typedef BambooStatus (*BambooContextKindFn)(uint8_t * out);
typedef BambooStatus (*BambooOwnsChunkFn)(BambooHandle dimension, int32_t x, int32_t z, uint8_t * out);
typedef BambooStatus (*BambooPlayersInFn)(BambooArea area, BambooHandle * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooRegistryIdFn)(uint8_t kind, BambooStr key, int32_t * out);
typedef BambooStatus (*BambooRegistryKeyFn)(uint8_t kind, int32_t id, BambooTextBuffer * out);
typedef BambooStatus (*BambooInTagFn)(uint8_t kind, int32_t id, BambooStr tag, uint8_t * out);
typedef BambooStatus (*BambooParseStateFn)(BambooStr input, BambooHandle * out);
typedef BambooStatus (*BambooFormatStateFn)(BambooHandle state, BambooTextBuffer * out);
typedef BambooStatus (*BambooSnapshotBlocksFn)(BambooArea area, BambooHandle * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooItemMatchesFn)(BambooHandle a, BambooHandle b, uint8_t ignore_count, uint8_t * out);
typedef BambooStatus (*BambooCommitSlotsFn)(BambooDataTarget target, const BambooSlotEdit * edits, uint32_t count, int32_t * conflict);
#define BAMBOO_TASK_GLOBAL ((uint8_t)1)
#define BAMBOO_TASK_CHUNK ((uint8_t)2)
#define BAMBOO_TASK_PLAYER ((uint8_t)3)
#define BAMBOO_TASK_ENTITY ((uint8_t)4)
typedef struct BambooTaskPlan {
    BambooHandle dimension;
    BambooUuid uuid;
    int32_t chunk_x;
    int32_t chunk_z;
    uint32_t delay;
    uint32_t period;
    uint8_t kind;
} BambooTaskPlan;
typedef BambooStatus (*BambooScheduleFn)(BambooTaskPlan plan, BambooTask task, BambooHandle * out);
typedef BambooStatus (*BambooCancelTaskFn)(BambooHandle id, uint8_t * cancelled);
typedef BambooStatus (*BambooShowDialogFn)(BambooHandle player, BambooStr json);
typedef BambooStatus (*BambooEntityAiFn)(BambooHandle entity, uint8_t * enabled);
typedef BambooStatus (*BambooSetEntityAiFn)(BambooHandle entity, uint8_t enabled);
typedef BambooStatus (*BambooOpenChestFn)(BambooHandle player, BambooStr title, const BambooHandle * slots, uint32_t count, uint64_t user, int32_t * out);
typedef BambooStatus (*BambooChestUserFn)(BambooHandle player, int32_t container, uint64_t * out);
typedef BambooStatus (*BambooFinishChestFn)(BambooHandle player, int32_t container, BambooStr command);
#define BAMBOO_ATTACK_TARGET_NONE ((uint8_t)0)
#define BAMBOO_ATTACK_TARGET_PLAYER ((uint8_t)1)
#define BAMBOO_ATTACK_TARGET_MOB ((uint8_t)2)
typedef struct BambooAttackTarget {
    BambooHandle entity;
    BambooUuid uuid;
    uint8_t kind;
} BambooAttackTarget;
typedef BambooStatus (*BambooEntityTargetFn)(BambooHandle entity, BambooAttackTarget * out);
typedef BambooStatus (*BambooSetEntityTargetFn)(BambooHandle entity, BambooUuid target);
typedef BambooStatus (*BambooClearEntityTargetFn)(BambooHandle entity);
#define BAMBOO_ENTITY_TYPE_ANY ((int32_t)-1)
typedef BambooStatus (*BambooEntitiesInFn)(BambooArea area, int32_t entity_type, BambooEntitySubject * out, uint32_t capacity, uint32_t * count);
typedef struct BambooEntityHit {
    BambooEntitySubject subject;
    BambooLocation point;
    double distance;
} BambooEntityHit;
typedef BambooStatus (*BambooRaycastEntityFn)(BambooLocation from, BambooLocation to, BambooHandle exclude, BambooEntityHit * out);
#define BAMBOO_REGISTRY_ATTRIBUTE ((uint8_t)7)
#define BAMBOO_REGISTRY_DAMAGE_TYPE ((uint8_t)8)
#define BAMBOO_MODIFIER_ADD ((uint8_t)0)
#define BAMBOO_MODIFIER_MULTIPLY_BASE ((uint8_t)1)
#define BAMBOO_MODIFIER_MULTIPLY_TOTAL ((uint8_t)2)
#define BAMBOO_MOB_PERSISTENT ((uint32_t)1)
#define BAMBOO_MOB_CAN_PICK_UP_LOOT ((uint32_t)2)
#define BAMBOO_MOB_SILENT ((uint32_t)4)
#define BAMBOO_MOB_NO_GRAVITY ((uint32_t)8)
#define BAMBOO_MOB_INVULNERABLE ((uint32_t)16)
#define BAMBOO_MOB_GLOWING ((uint32_t)32)
#define BAMBOO_EQUIP_MAIN_HAND ((int32_t)98)
#define BAMBOO_EQUIP_OFF_HAND ((int32_t)99)
#define BAMBOO_EQUIP_FEET ((int32_t)100)
#define BAMBOO_EQUIP_LEGS ((int32_t)101)
#define BAMBOO_EQUIP_CHEST ((int32_t)102)
#define BAMBOO_EQUIP_HEAD ((int32_t)103)
#define BAMBOO_EQUIP_BODY ((int32_t)105)
#define BAMBOO_EQUIP_SADDLE ((int32_t)106)
typedef struct BambooAttributeInfo {
    double base;
    double value;
    double default_base;
    double min;
    double max;
    uint32_t modifiers;
} BambooAttributeInfo;
typedef struct BambooAttributeModifier {
    double amount;
    uint8_t operation;
} BambooAttributeModifier;
typedef struct BambooEntityBounds {
    double min_x;
    double min_y;
    double min_z;
    double max_x;
    double max_y;
    double max_z;
} BambooEntityBounds;
typedef struct BambooDamageInfo {
    int32_t damage_type;
    BambooHandle attacker;
    BambooHandle direct;
    BambooUuid attacker_uuid;
    float original;
    uint8_t attacker_is_player;
    uint8_t editable;
} BambooDamageInfo;
typedef BambooStatus (*BambooAttributeFn)(BambooDataTarget target, int32_t attribute, BambooAttributeInfo * out);
typedef BambooStatus (*BambooSetAttributeBaseFn)(BambooDataTarget target, int32_t attribute, double base);
typedef BambooStatus (*BambooResetAttributeBaseFn)(BambooDataTarget target, int32_t attribute);
typedef BambooStatus (*BambooAttributeModifierFn)(BambooDataTarget target, int32_t attribute, BambooStr key, BambooAttributeModifier * out);
typedef BambooStatus (*BambooSetAttributeModifierFn)(BambooDataTarget target, int32_t attribute, BambooStr key, BambooAttributeModifier modifier);
typedef BambooStatus (*BambooRemoveAttributeModifierFn)(BambooDataTarget target, int32_t attribute, BambooStr key);
typedef BambooStatus (*BambooClearAttributeModifiersFn)(BambooDataTarget target, int32_t attribute, uint32_t * out);
typedef BambooStatus (*BambooEquipmentDropChanceFn)(BambooHandle entity, int32_t slot, float * out);
typedef BambooStatus (*BambooSetEquipmentDropChanceFn)(BambooHandle entity, int32_t slot, float chance);
typedef BambooStatus (*BambooResetEquipmentDropChanceFn)(BambooHandle entity, int32_t slot);
typedef BambooStatus (*BambooMobFlagsFn)(BambooHandle entity, uint32_t * out);
typedef BambooStatus (*BambooSetMobFlagFn)(BambooHandle entity, uint32_t flag, uint8_t enabled);
typedef BambooStatus (*BambooAirSupplyFn)(BambooDataTarget target, int32_t * out);
typedef BambooStatus (*BambooSetAirSupplyFn)(BambooDataTarget target, int32_t value);
typedef BambooStatus (*BambooFreezeTicksFn)(BambooDataTarget target, int32_t * out);
typedef BambooStatus (*BambooSetFreezeTicksFn)(BambooDataTarget target, int32_t value);
typedef BambooStatus (*BambooFireTicksFn)(BambooDataTarget target, int32_t * out);
typedef BambooStatus (*BambooSetFireTicksFn)(BambooDataTarget target, int32_t value);
typedef BambooStatus (*BambooDamageCooldownFn)(BambooDataTarget target, int32_t * out);
typedef BambooStatus (*BambooSetDamageCooldownFn)(BambooDataTarget target, int32_t value);
typedef BambooStatus (*BambooAbsorptionFn)(BambooDataTarget target, float * out);
typedef BambooStatus (*BambooSetAbsorptionFn)(BambooDataTarget target, float value);
typedef BambooStatus (*BambooFallDistanceFn)(BambooDataTarget target, double * out);
typedef BambooStatus (*BambooSetFallDistanceFn)(BambooDataTarget target, double value);
typedef BambooStatus (*BambooIsGroundedFn)(BambooDataTarget target, uint8_t * out);
typedef BambooStatus (*BambooHurtTicksFn)(BambooDataTarget target, int32_t * out);
typedef BambooStatus (*BambooLastDamageFn)(BambooDataTarget target, float * out);
typedef BambooStatus (*BambooEyeLocationFn)(BambooDataTarget target, BambooLocation * out);
typedef BambooStatus (*BambooEntityBoundsFn)(BambooDataTarget target, BambooEntityBounds * out);
typedef BambooStatus (*BambooPlayerExhaustionFn)(BambooHandle player, float * out);
typedef BambooStatus (*BambooSetPlayerExhaustionFn)(BambooHandle player, float value);
typedef BambooStatus (*BambooEventDamageFn)(float * out);
typedef BambooStatus (*BambooSetEventDamageFn)(float value);
typedef BambooStatus (*BambooDamageSourceFn)(BambooDamageInfo * out);
#define BAMBOO_NAV_IDLE ((uint8_t)0)
#define BAMBOO_NAV_MOVING ((uint8_t)1)
#define BAMBOO_NAV_ARRIVED ((uint8_t)2)
#define BAMBOO_NAV_STUCK ((uint8_t)3)
#define BAMBOO_NAV_STOPPED ((uint8_t)4)
#define BAMBOO_NAV_TIMEOUT ((uint8_t)5)
#define BAMBOO_NAV_PAUSED ((uint8_t)6)
typedef struct BambooNavigationInfo {
    BambooLocation target;
    double speed;
    uint32_t nodes;
    uint32_t next;
    uint32_t remaining;
    int32_t reach;
    uint8_t state;
} BambooNavigationInfo;
typedef struct BambooGoalInfo {
    uint64_t user;
    uint32_t interval;
    uint8_t priority;
    uint8_t enabled;
    uint8_t running;
} BambooGoalInfo;
typedef struct BambooClockInfo {
    int64_t ticks;
    float fraction;
    float rate;
    uint8_t paused;
} BambooClockInfo;
typedef struct BambooWeatherInfo {
    int32_t rain_time;
    int32_t thunder_time;
    int32_t clear_time;
    float rain_level;
    float thunder_level;
    uint8_t kind;
} BambooWeatherInfo;
typedef struct BambooBorderInfo {
    double x;
    double z;
    double size;
    double target;
    int64_t remaining;
    double damage;
    double buffer;
    int32_t warning_blocks;
    int32_t warning_seconds;
} BambooBorderInfo;
typedef struct BambooAccountInfo {
    int64_t balance;
    uint64_t revision;
} BambooAccountInfo;
typedef BambooStatus (*BambooCanNavigateToFn)(BambooHandle entity, BambooLocation point, int32_t reach, uint8_t * out);
typedef BambooStatus (*BambooNavigateToFn)(BambooHandle entity, BambooLocation point, double speed, int32_t reach, uint32_t timeout, uint32_t * out);
typedef BambooStatus (*BambooNavigationFn)(BambooHandle entity, BambooNavigationInfo * out);
typedef BambooStatus (*BambooNavigationNodeFn)(BambooHandle entity, uint32_t index, BambooBlockPos * out);
typedef BambooStatus (*BambooStopNavigationFn)(BambooHandle entity);
typedef BambooStatus (*BambooPauseNavigationFn)(BambooHandle entity);
typedef BambooStatus (*BambooResumeNavigationFn)(BambooHandle entity);
typedef BambooStatus (*BambooSetNavigationSpeedFn)(BambooHandle entity, double speed);
typedef BambooStatus (*BambooSetHomeFn)(BambooHandle entity, BambooLocation point);
typedef BambooStatus (*BambooHomeFn)(BambooHandle entity, BambooLocation * out);
typedef BambooStatus (*BambooClearHomeFn)(BambooHandle entity);
typedef BambooStatus (*BambooReturnHomeFn)(BambooHandle entity, double speed, int32_t reach, uint32_t timeout, uint32_t * out);
typedef BambooStatus (*BambooLookAtFn)(BambooHandle entity, BambooLocation point);
typedef BambooStatus (*BambooMobJumpFn)(BambooHandle entity);
typedef BambooStatus (*BambooAddGoalFn)(BambooHandle entity, uint8_t priority, uint32_t interval, BambooTask task);
typedef BambooStatus (*BambooGoalFn)(BambooHandle entity, uint64_t user, BambooGoalInfo * out);
typedef BambooStatus (*BambooSetGoalEnabledFn)(BambooHandle entity, uint64_t user, uint8_t enabled);
typedef BambooStatus (*BambooSetGoalPriorityFn)(BambooHandle entity, uint64_t user, uint8_t priority);
typedef BambooStatus (*BambooRemoveGoalFn)(BambooHandle entity, uint64_t user);
typedef BambooStatus (*BambooGoalCountFn)(BambooHandle entity, uint32_t * out);
typedef BambooStatus (*BambooClearGoalsFn)(BambooHandle entity, uint32_t * out);
typedef BambooStatus (*BambooWorldClockFn)(BambooHandle dim, BambooClockInfo * out);
typedef BambooStatus (*BambooSetWorldTimeFn)(BambooHandle dim, int64_t ticks);
typedef BambooStatus (*BambooAddWorldTimeFn)(BambooHandle dim, int64_t ticks);
typedef BambooStatus (*BambooSetClockRateFn)(BambooHandle dim, float rate);
typedef BambooStatus (*BambooSetClockPausedFn)(BambooHandle dim, uint8_t paused);
typedef BambooStatus (*BambooWorldWeatherFn)(BambooHandle dim, BambooWeatherInfo * out);
typedef BambooStatus (*BambooSetWeatherFn)(BambooHandle dim, uint8_t kind, int32_t duration);
typedef BambooStatus (*BambooWorldBorderFn)(BambooHandle dim, BambooBorderInfo * out);
typedef BambooStatus (*BambooSetBorderCenterFn)(BambooHandle dim, double x, double z);
typedef BambooStatus (*BambooSetBorderSizeFn)(BambooHandle dim, double size, int32_t ticks);
typedef BambooStatus (*BambooSetBorderDamageFn)(BambooHandle dim, double damage, double buffer);
typedef BambooStatus (*BambooSetBorderWarningFn)(BambooHandle dim, int32_t blocks, int32_t seconds);
typedef BambooStatus (*BambooHideFromFn)(BambooHandle viewer, BambooDataTarget target);
typedef BambooStatus (*BambooShowToFn)(BambooHandle viewer, BambooDataTarget target);
typedef BambooStatus (*BambooIsHiddenFromFn)(BambooHandle viewer, BambooDataTarget target, uint8_t * out);
typedef BambooStatus (*BambooIsHiddenByMeFn)(BambooHandle viewer, BambooDataTarget target, uint8_t * out);
typedef BambooStatus (*BambooHiddenCountFn)(BambooHandle viewer, uint32_t * out);
typedef BambooStatus (*BambooClearHiddenFn)(BambooHandle viewer, uint32_t * out);
typedef BambooStatus (*BambooPluginCountFn)(uint32_t * out);
typedef BambooStatus (*BambooPluginIdFn)(uint32_t index, BambooTextBuffer * out);
typedef BambooStatus (*BambooPluginEnabledFn)(BambooStr plugin, uint8_t * out);
typedef BambooStatus (*BambooRegisterServiceFn)(BambooStr name, uint32_t version);
typedef BambooStatus (*BambooUnregisterServiceFn)(BambooStr name);
typedef BambooStatus (*BambooServiceProviderFn)(BambooStr name, BambooTextBuffer * out);
typedef BambooStatus (*BambooServiceVersionFn)(BambooStr name, uint32_t * out);
typedef BambooStatus (*BambooServiceRequestFn)(BambooStr name, uint32_t version, BambooStr data, uint32_t ttl, uint64_t * out);
typedef BambooStatus (*BambooServiceNextFn)(BambooStr name, uint64_t * out);
typedef BambooStatus (*BambooServiceSenderFn)(uint64_t request, BambooTextBuffer * out);
typedef BambooStatus (*BambooServicePayloadFn)(uint64_t request, BambooTextBuffer * out);
typedef BambooStatus (*BambooServiceReplyFn)(uint64_t request, BambooStr data);
typedef BambooStatus (*BambooServiceResponseFn)(uint64_t request, BambooTextBuffer * out);
typedef BambooStatus (*BambooServiceCancelFn)(uint64_t request);
typedef BambooStatus (*BambooServicePendingFn)(BambooStr name, uint32_t * out);
typedef BambooStatus (*BambooOpenCurrencyFn)(BambooStr name, uint8_t decimals);
typedef BambooStatus (*BambooCurrencyProviderFn)(BambooStr name, BambooTextBuffer * out);
typedef BambooStatus (*BambooCurrencyDecimalsFn)(BambooStr name, uint8_t * out);
typedef BambooStatus (*BambooAccountFn)(BambooStr name, BambooUuid player, BambooAccountInfo * out);
typedef BambooStatus (*BambooBalanceFn)(BambooStr name, BambooUuid player, int64_t * out);
typedef BambooStatus (*BambooCanAffordFn)(BambooStr name, BambooUuid player, int64_t amount, uint8_t * out);
typedef BambooStatus (*BambooDepositFn)(BambooStr name, BambooUuid player, int64_t amount, uint64_t reference, uint64_t * out);
typedef BambooStatus (*BambooWithdrawFn)(BambooStr name, BambooUuid player, int64_t amount, uint64_t reference, uint64_t * out);
typedef BambooStatus (*BambooTransferFn)(BambooStr name, BambooUuid from, BambooUuid to, int64_t amount, uint64_t reference, uint64_t * out);
typedef BambooStatus (*BambooTransactionIdFn)(BambooStr name, uint64_t reference, uint64_t * out);
typedef BambooStatus (*BambooCurrencyAccountsFn)(BambooStr name, uint32_t * out);
typedef BambooStatus (*BambooCurrencySupplyFn)(BambooStr name, int64_t * out);
#define BAMBOO_BLOCK_UNCHANGED ((uint64_t)18446744073709551615ULL)
#define BAMBOO_VIEW_SNEAKING ((uint32_t)1)
#define BAMBOO_VIEW_SPRINTING ((uint32_t)2)
#define BAMBOO_VIEW_GLIDING ((uint32_t)4)
#define BAMBOO_VIEW_FLYING ((uint32_t)8)
#define BAMBOO_VIEW_SWIMMING ((uint32_t)16)
#define BAMBOO_VIEW_ON_GROUND ((uint32_t)32)
#define BAMBOO_VIEW_USING_ITEM ((uint32_t)64)
#define BAMBOO_VIEW_SLEEPING ((uint32_t)128)
typedef struct BambooPlayerView {
    float yaw;
    float pitch;
    int32_t selected_slot;
    uint32_t flags;
    BambooVelocity velocity;
    int32_t latency_ms;
    float eye_height;
} BambooPlayerView;
#define BAMBOO_PLAYER_TEXT_LANGUAGE ((uint8_t)1)
#define BAMBOO_PLAYER_TEXT_ADDRESS ((uint8_t)2)
#define BAMBOO_PLAYER_TEXT_HOST ((uint8_t)3)
#define BAMBOO_PLAYER_TEXT_BRAND ((uint8_t)4)
typedef struct BambooPlayerRef {
    BambooUuid uuid;
    BambooHandle player;
    uint32_t hidden;
    uint32_t reserved;
} BambooPlayerRef;
typedef struct BambooSpawnPoint {
    BambooLocation at;
    float yaw;
    float pitch;
} BambooSpawnPoint;
#define BAMBOO_HIDE_BODY ((uint32_t)1)
#define BAMBOO_HIDE_LISTED ((uint32_t)2)
#define BAMBOO_HIDE_PHYSICAL ((uint32_t)4)
#define BAMBOO_HIDE_ANNOUNCED ((uint32_t)8)
#define BAMBOO_PART_INVENTORY ((uint32_t)1)
#define BAMBOO_PART_ENDER_CHEST ((uint32_t)2)
#define BAMBOO_PART_EXPERIENCE ((uint32_t)4)
#define BAMBOO_PART_HEALTH ((uint32_t)8)
#define BAMBOO_PART_EFFECTS ((uint32_t)16)
#define BAMBOO_PART_GAME_MODE ((uint32_t)32)
#define BAMBOO_PART_ATTRIBUTES ((uint32_t)64)
#define BAMBOO_PART_LOCATION ((uint32_t)128)
#define BAMBOO_PART_ALL ((uint32_t)255)
#define BAMBOO_DATA_PLAYER_FILE ((uint8_t)6)
#define BAMBOO_DATA_UUID ((uint8_t)7)
#define BAMBOO_TEAM_COLLISION ((uint8_t)16)
#define BAMBOO_TEAM_SEE_INVISIBLE ((uint8_t)17)
#define BAMBOO_NAME_TAG_ALWAYS ((uint8_t)0)
#define BAMBOO_NAME_TAG_NEVER ((uint8_t)1)
#define BAMBOO_NAME_TAG_OTHER_TEAMS ((uint8_t)2)
#define BAMBOO_NAME_TAG_OWN_TEAM ((uint8_t)3)
#define BAMBOO_NAME_TAG_KEEP ((uint8_t)255)
typedef struct BambooNameTag {
    uint32_t size;
    uint32_t reserved;
    BambooStr prefix;
    BambooStr suffix;
    int32_t color;
    uint8_t visibility;
    uint8_t collision;
    uint8_t see_invisible;
    uint8_t reserved2;
} BambooNameTag;
typedef BambooStatus (*BambooPlayerViewFn)(BambooHandle player, BambooPlayerView * out, uint32_t size);
typedef BambooStatus (*BambooPlayerTextFn)(BambooHandle player, uint8_t what, BambooTextBuffer * out);
typedef BambooStatus (*BambooOnlinePlayersFn)(BambooPlayerRef * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooFindPlayerFn)(BambooStr name, BambooPlayerRef * out);
typedef BambooStatus (*BambooPlayerByUuidFn)(BambooUuid uuid, BambooPlayerRef * out);
typedef BambooStatus (*BambooKnownNameFn)(BambooUuid uuid, BambooTextBuffer * out);
typedef BambooStatus (*BambooSetHeldSlotFn)(BambooHandle player, int32_t slot);
typedef BambooStatus (*BambooSetFlightFn)(BambooHandle player, uint8_t allowed, uint8_t flying, float speed);
typedef BambooStatus (*BambooRespawnFn)(BambooHandle player, const BambooLocation * at);
typedef BambooStatus (*BambooEffectsFn)(BambooDataTarget target, BambooMobEffect * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooCapturePlayerFn)(BambooHandle player, uint32_t parts, BambooTextBuffer * data);
typedef BambooStatus (*BambooRestorePlayerFn)(BambooHandle player, BambooBytes data, uint32_t parts, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
typedef BambooStatus (*BambooPlayerSpawnFn)(BambooHandle player, BambooSpawnPoint * out);
typedef BambooStatus (*BambooSetPlayerSpawnFn)(BambooHandle player, const BambooSpawnPoint * at, uint8_t forced);
typedef BambooStatus (*BambooSetHiddenFn)(BambooHandle player, uint32_t what);
typedef BambooStatus (*BambooSetSeesHiddenFn)(BambooHandle viewer, uint8_t sees);
typedef BambooStatus (*BambooSetNameTagFn)(BambooHandle player, const BambooNameTag * tag);
typedef BambooStatus (*BambooSetTabOrderFn)(BambooHandle player, int32_t order);
typedef BambooStatus (*BambooOpenPlayerFn)(BambooUuid uuid, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
typedef BambooStatus (*BambooClosePlayerFn)(BambooHandle data, uint8_t save);
#define BAMBOO_PARTICLE_FORCE ((uint32_t)1)
#define BAMBOO_SOURCE_MASTER ((uint8_t)0)
#define BAMBOO_SOURCE_MUSIC ((uint8_t)1)
#define BAMBOO_SOURCE_RECORDS ((uint8_t)2)
#define BAMBOO_SOURCE_WEATHER ((uint8_t)3)
#define BAMBOO_SOURCE_BLOCKS ((uint8_t)4)
#define BAMBOO_SOURCE_HOSTILE ((uint8_t)5)
#define BAMBOO_SOURCE_NEUTRAL ((uint8_t)6)
#define BAMBOO_SOURCE_PLAYERS ((uint8_t)7)
#define BAMBOO_SOURCE_AMBIENT ((uint8_t)8)
#define BAMBOO_SOURCE_VOICE ((uint8_t)9)
#define BAMBOO_SOURCE_UI ((uint8_t)10)
typedef struct BambooParticlePoint {
    double x;
    double y;
    double z;
    float dx;
    float dy;
    float dz;
    float speed;
    int32_t count;
    int32_t reserved;
} BambooParticlePoint;
typedef struct BambooBlockWrite {
    BambooBlockPos pos;
    uint32_t reserved;
    BambooHandle state;
} BambooBlockWrite;
typedef BambooStatus (*BambooTitleJsonFn)(BambooHandle player, BambooStr title, BambooStr subtitle, int32_t fade_in, int32_t stay, int32_t fade_out);
typedef BambooStatus (*BambooClearTitleFn)(BambooHandle player, uint8_t reset);
typedef BambooStatus (*BambooActionBarJsonFn)(BambooHandle player, BambooStr text);
typedef BambooStatus (*BambooKickJsonFn)(BambooHandle player, BambooStr reason);
typedef BambooStatus (*BambooSetSidebarFn)(BambooHandle player, BambooStr title, const BambooStr * lines, uint32_t count);
typedef BambooStatus (*BambooShowExperienceFn)(BambooHandle player, int32_t level, float progress);
typedef BambooStatus (*BambooShowBlocksFn)(BambooHandle player, BambooHandle dim, const BambooBlockWrite * cells, uint32_t count);
typedef BambooStatus (*BambooParticlesAtFn)(BambooHandle dim, BambooStr options, const BambooParticlePoint * points, uint32_t count, const BambooHandle * viewers, uint32_t viewer_count, uint32_t flags);
typedef BambooStatus (*BambooSoundAtFn)(BambooLocation at, BambooStr sound, uint8_t source, float volume, float pitch, const BambooHandle * viewers, uint32_t viewer_count);
typedef BambooStatus (*BambooSendResourcePackFn)(BambooHandle player, BambooUuid id, BambooStr url, BambooStr sha1, uint8_t required, BambooStr prompt);
typedef BambooStatus (*BambooRemoveResourcePackFn)(BambooHandle player, BambooUuid id);
#define BAMBOO_DAMAGE_FROM ((uint32_t)1)
#define BAMBOO_DAMAGE_NO_KNOCKBACK ((uint32_t)2)
#define BAMBOO_DAMAGE_IGNORE_COOLDOWN ((uint32_t)4)
typedef struct BambooDamageSpec {
    uint32_t size;
    int32_t damage_type;
    BambooHandle attacker;
    BambooHandle direct;
    double x;
    double y;
    double z;
    uint32_t flags;
    uint32_t reserved;
} BambooDamageSpec;
#define BAMBOO_RAY_COLLIDER ((uint32_t)0)
#define BAMBOO_RAY_OUTLINE ((uint32_t)1)
#define BAMBOO_RAY_FLUIDS ((uint32_t)2)
typedef struct BambooBlockHit {
    BambooBlockPos pos;
    int32_t face;
    double x;
    double y;
    double z;
    BambooHandle state;
    double distance;
} BambooBlockHit;
#define BAMBOO_TELEPORT_VEHICLE ((uint32_t)1)
#define BAMBOO_TELEPORT_LEASHED ((uint32_t)2)
#define BAMBOO_TELEPORT_SAFE ((uint32_t)4)
typedef BambooStatus (*BambooSpawnEntityDataFn)(int32_t kind, BambooLocation at, float yaw, float pitch, BambooBytes nbt, BambooHandle * out);
typedef BambooStatus (*BambooEntityDataFn)(BambooHandle entity, BambooTextBuffer * out);
typedef BambooStatus (*BambooMergeEntityDataFn)(BambooHandle entity, BambooBytes nbt);
typedef BambooStatus (*BambooSetEntityRotationFn)(BambooHandle entity, float yaw, float pitch, float head_yaw);
typedef BambooStatus (*BambooDamageFn)(BambooDataTarget target, float amount, const BambooDamageSpec * spec, float * dealt);
typedef BambooStatus (*BambooPushFn)(BambooDataTarget target, BambooVelocity by);
typedef BambooStatus (*BambooRaycastBlockFn)(BambooLocation from, BambooLocation to, uint32_t flags, BambooBlockHit * out);
typedef BambooStatus (*BambooIsFreeFn)(BambooDataTarget body, BambooLocation at, uint8_t * out);
typedef BambooStatus (*BambooTeleportFn)(BambooDataTarget who, BambooLocation to, float yaw, float pitch, uint32_t flags, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
typedef BambooStatus (*BambooMountFn)(BambooDataTarget rider, BambooHandle vehicle);
typedef BambooStatus (*BambooVehicleOfFn)(BambooDataTarget rider, BambooHandle * out);
typedef BambooStatus (*BambooPassengersOfFn)(BambooHandle vehicle, BambooDataTarget * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooLeashedByFn)(BambooDataTarget holder, BambooHandle * out, uint32_t capacity, uint32_t * count);
#define BAMBOO_GIVE_ALL_OR_NOTHING ((uint8_t)1)
#define BAMBOO_GIVE_DROP_REST ((uint8_t)2)
#define BAMBOO_TAKE_ALL_OR_NOTHING ((uint8_t)1)
typedef BambooStatus (*BambooGiveItemFn)(BambooDataTarget target, BambooHandle item, int32_t count, uint8_t flags, int32_t * left);
typedef BambooStatus (*BambooTakeItemsFn)(BambooDataTarget target, BambooHandle sample, int32_t count, uint8_t flags, int32_t * taken);
typedef BambooStatus (*BambooCountItemsFn)(BambooDataTarget target, BambooHandle sample, int32_t * count, int32_t * room);
typedef BambooStatus (*BambooDropItemFn)(BambooLocation at, BambooHandle item, const BambooVelocity * velocity, const BambooUuid * owner, BambooHandle * out);
typedef BambooStatus (*BambooSetCooldownFn)(BambooHandle player, BambooStr group, int32_t ticks);
typedef BambooStatus (*BambooCooldownFn)(BambooHandle player, BambooStr group, int32_t * left);
typedef BambooStatus (*BambooGiveExperienceFn)(BambooHandle player, int32_t points);
typedef BambooStatus (*BambooDamageItemFn)(BambooHandle player, int32_t slot, int32_t amount);
typedef BambooStatus (*BambooRollLootFn)(BambooStr table, BambooLocation at, BambooHandle killer, BambooHandle tool, uint64_t seed, BambooHandle * items, uint32_t capacity, uint32_t * count);
#define BAMBOO_DEATH_KEEP_ITEMS ((uint32_t)1)
#define BAMBOO_DEATH_KEEP_EXPERIENCE ((uint32_t)2)
#define BAMBOO_DEATH_VANISH_ITEMS ((uint32_t)4)
#define BAMBOO_DEATH_RESPAWN_NOW ((uint32_t)8)
typedef BambooStatus (*BambooEventWeaponFn)(BambooHandle * item);
typedef BambooStatus (*BambooEventItemCopyFn)(uint32_t index, BambooHandle * item);
typedef BambooStatus (*BambooSetEventItemCopiesFn)(const BambooHandle * items, uint32_t count);
typedef BambooStatus (*BambooEventGridFn)(uint32_t index, BambooHandle * item);
typedef BambooStatus (*BambooSetEventResultFn)(BambooHandle item);
typedef BambooStatus (*BambooSetEventSignLinesFn)(const BambooStr * lines, uint32_t count);
typedef BambooStatus (*BambooSetEventVectorFn)(double x, double y, double z);
typedef BambooStatus (*BambooSetDeathOutcomeFn)(uint32_t flags);
typedef BambooStatus (*BambooChatRecipientsFn)(const BambooHandle * players, uint32_t count);
typedef BambooStatus (*BambooChatContentFn)(BambooStr json);
typedef BambooStatus (*BambooSetEventTextFn)(BambooStr json);
typedef BambooStatus (*BambooDenyLoginJsonFn)(BambooStr json);
#define BAMBOO_SLOT_LOCKED ((uint8_t)0)
#define BAMBOO_SLOT_TAKE ((uint8_t)1)
#define BAMBOO_SLOT_PLACE ((uint8_t)2)
#define BAMBOO_SLOT_FREE ((uint8_t)3)
typedef struct BambooWindowSlot {
    BambooHandle item;
    uint8_t rule;
    uint8_t reserved;
    uint16_t reserved2;
    uint32_t reserved3;
} BambooWindowSlot;
typedef struct BambooWindowEdit {
    int32_t slot;
    uint8_t rule;
    uint8_t reserved;
    uint16_t reserved2;
    BambooHandle item;
} BambooWindowEdit;
#define BAMBOO_WINDOW_CHEST ((uint8_t)0)
#define BAMBOO_WINDOW_HOPPER ((uint8_t)1)
#define BAMBOO_WINDOW_DISPENSER ((uint8_t)2)
#define BAMBOO_WINDOW_ANVIL ((uint8_t)3)
#define BAMBOO_WINDOW_LOCK_INVENTORY ((uint8_t)1)
#define BAMBOO_WINDOW_REPORT_INVENTORY ((uint8_t)2)
#define BAMBOO_WINDOW_SETTLE_ON_CLOSE ((uint8_t)4)
typedef struct BambooWindowSpec {
    uint32_t size;
    uint32_t reserved;
    BambooStr title;
    uint8_t kind;
    uint8_t flags;
    uint16_t reserved2;
    uint32_t count;
    const BambooWindowSlot * slots;
    uint64_t user;
} BambooWindowSpec;
typedef struct BambooOffer {
    BambooHandle first;
    BambooHandle second;
    BambooHandle result;
    int32_t max_uses;
    int32_t experience;
} BambooOffer;
typedef BambooStatus (*BambooOpenWindowFn)(BambooHandle player, const BambooWindowSpec * spec, int32_t * window);
typedef BambooStatus (*BambooWindowItemFn)(BambooHandle player, int32_t window, int32_t slot, BambooHandle * item);
typedef BambooStatus (*BambooSetWindowSlotsFn)(BambooHandle player, int32_t window, const BambooWindowEdit * edits, uint32_t count);
typedef BambooStatus (*BambooWindowTextFn)(BambooHandle player, int32_t window, BambooTextBuffer * out);
typedef BambooStatus (*BambooCloseWindowFn)(BambooHandle player, int32_t window);
typedef BambooStatus (*BambooOpenMerchantFn)(BambooHandle player, BambooStr title, const BambooOffer * offers, uint32_t count, uint64_t user, int32_t * window);
#define BAMBOO_EDIT_QUIET ((uint32_t)0)
#define BAMBOO_EDIT_NEIGHBORS ((uint32_t)1)
#define BAMBOO_EDIT_SHAPES ((uint32_t)2)
#define BAMBOO_EDIT_CALLBACKS ((uint32_t)4)
#define BAMBOO_EDIT_ALL ((uint32_t)7)
typedef struct BambooDimensionInfo {
    int32_t min_y;
    int32_t height;
    int32_t sea_level;
    uint8_t has_ceiling;
    uint8_t has_skylight;
    uint16_t reserved;
    double coordinate_scale;
    int32_t difficulty;
    uint32_t reserved2;
    int64_t seed;
} BambooDimensionInfo;
#define BAMBOO_BLOCK_IS_AIR ((uint32_t)1)
#define BAMBOO_BLOCK_IS_SOLID ((uint32_t)2)
#define BAMBOO_BLOCK_IS_FULL ((uint32_t)4)
#define BAMBOO_BLOCK_IS_REPLACEABLE ((uint32_t)8)
#define BAMBOO_BLOCK_IS_FLUID ((uint32_t)16)
#define BAMBOO_BLOCK_IS_WATERLOGGED ((uint32_t)32)
#define BAMBOO_BLOCK_HAS_ENTITY ((uint32_t)64)
#define BAMBOO_BLOCK_NEEDS_SUPPORT ((uint32_t)128)
#define BAMBOO_BLOCK_FALLS ((uint32_t)256)
#define BAMBOO_BLOCK_HURTS ((uint32_t)512)
typedef struct BambooBlockInfo {
    uint32_t flags;
    int32_t block;
    BambooHandle first_state;
    uint32_t state_count;
    int32_t map_color;
    int32_t light;
    float hardness;
    float blast_resistance;
    uint32_t reserved;
} BambooBlockInfo;
typedef struct BambooStructureInfo {
    BambooBlockPos extent;
    uint32_t reserved;
    uint64_t blocks;
    uint32_t block_entities;
    uint32_t entities;
    int32_t data_version;
    uint32_t reserved2;
} BambooStructureInfo;
#define BAMBOO_CAPTURE_ENTITIES ((uint32_t)1)
#define BAMBOO_PLACE_CLEAR_ENTITIES ((uint32_t)1)
#define BAMBOO_PLACE_ENTITIES ((uint32_t)2)
#define BAMBOO_PLACE_SKIP_AIR ((uint32_t)4)
#define BAMBOO_PLACE_NOW ((uint32_t)8)
#define BAMBOO_PLACE_CLIP ((uint32_t)16)
typedef struct BambooPlaceSpec {
    uint32_t size;
    uint32_t reserved;
    BambooHandle dimension;
    BambooBlockPos at;
    uint8_t rotation;
    uint8_t mirror;
    uint16_t reserved2;
    uint32_t edit;
    uint32_t flags;
    BambooBlockPos clip_min;
    BambooBlockPos clip_max;
} BambooPlaceSpec;
typedef struct BambooChunkTicket {
    BambooHandle ticket;
    BambooHandle dimension;
    int32_t x;
    int32_t z;
    int32_t radius;
    uint8_t level;
    uint8_t persist;
    uint16_t reserved;
} BambooChunkTicket;
#define BAMBOO_TICKET_LOAD ((uint8_t)0)
#define BAMBOO_TICKET_BLOCKS ((uint8_t)1)
#define BAMBOO_TICKET_ENTITIES ((uint8_t)2)
#define BAMBOO_WATCH_CROSSING ((uint32_t)1)
#define BAMBOO_WATCH_ASK ((uint32_t)2)
#define BAMBOO_WATCH_LISTEN_ONLY ((uint32_t)4)
typedef struct BambooServerMetrics {
    double tps;
    double mean_mspt;
    double peak_mspt;
    double target_tps;
    uint32_t players;
    uint32_t max_players;
    uint32_t islands;
    uint32_t reserved;
    int64_t uptime_ticks;
    uint32_t stale;
    uint32_t reserved2;
} BambooServerMetrics;
typedef struct BambooSectionView {
    const BambooHandle * palette;
    uint32_t palette_count;
    uint32_t bits;
    const uint64_t * data;
    uint32_t data_count;
    uint32_t reserved;
} BambooSectionView;
typedef struct BambooBlockEntityView {
    BambooBlockPos pos;
    int32_t kind;
    BambooBytes nbt;
} BambooBlockEntityView;
typedef struct BambooChunkView {
    uint32_t size;
    int32_t x;
    int32_t z;
    int32_t min_section;
    const BambooSectionView * sections;
    uint32_t section_count;
    uint32_t block_entity_count;
    const int32_t * heightmaps;
    const BambooBlockEntityView * block_entities;
    uint32_t entity_count;
    uint32_t reserved;
} BambooChunkView;
typedef BambooStatus (*BambooChunkViewFn)(const BambooChunkView * view, uint64_t user);
typedef BambooStatus (*BambooMergeFn)(uint64_t slot, BambooStr kept, BambooStr dropped, BambooTextBuffer * out, uint64_t user);
#define BAMBOO_READ_FROM_DISK ((uint32_t)1)
#define BAMBOO_READ_GENERATE ((uint32_t)2)
typedef BambooStatus (*BambooDimensionKeyFn)(BambooHandle dim, BambooTextBuffer * out);
typedef BambooStatus (*BambooFindDimensionFn)(BambooStr key, BambooHandle * out);
typedef BambooStatus (*BambooDimensionsFn)(BambooHandle * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooDimensionInfoFn)(BambooHandle dim, BambooDimensionInfo * out, uint32_t size);
typedef BambooStatus (*BambooGameRuleFn)(BambooHandle dim, BambooStr name, BambooTextBuffer * out);
typedef BambooStatus (*BambooSetGameRuleFn)(BambooHandle dim, BambooStr name, BambooStr value);
typedef BambooStatus (*BambooWorldSpawnFn)(BambooSpawnPoint * out);
typedef BambooStatus (*BambooSetWorldSpawnFn)(BambooSpawnPoint at);
typedef BambooStatus (*BambooBlockInfoFn)(BambooHandle state, BambooBlockInfo * out, uint32_t size);
typedef BambooStatus (*BambooTurnStateFn)(BambooHandle state, uint8_t rotation, uint8_t mirror, BambooHandle * out);
typedef BambooStatus (*BambooBlockEntitiesInFn)(BambooArea area, BambooBlockPos * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooFillBlocksFn)(BambooArea area, BambooHandle state, const BambooHandle * only, uint32_t only_count, uint32_t edit, uint32_t * changed);
typedef BambooStatus (*BambooWriteAreaFn)(BambooArea area, const BambooHandle * states, uint32_t count, uint32_t edit, uint32_t * changed);
typedef BambooStatus (*BambooWriteBlocksFn)(BambooHandle dim, const BambooBlockWrite * cells, uint32_t count, uint32_t edit, uint32_t * written);
typedef BambooStatus (*BambooCaptureStructureFn)(BambooArea area, uint32_t flags, BambooHandle * out);
typedef BambooStatus (*BambooDecodeStructureFn)(BambooBytes nbt, BambooHandle * out);
typedef BambooStatus (*BambooEncodeStructureFn)(BambooHandle structure, BambooTextBuffer * out);
typedef BambooStatus (*BambooStructureInfoFn)(BambooHandle structure, BambooStructureInfo * out, uint32_t size);
typedef BambooStatus (*BambooFreeStructureFn)(BambooHandle structure);
typedef BambooStatus (*BambooPlaceStructureFn)(BambooHandle structure, const BambooPlaceSpec * spec, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
typedef BambooStatus (*BambooSetBiomeFn)(BambooArea area, uint32_t biome, uint32_t * changed);
typedef BambooStatus (*BambooWhenLoadedFn)(BambooHandle dim, int32_t x, int32_t z, int32_t radius, uint32_t timeout, BambooHandle * ticket, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
typedef BambooStatus (*BambooAcquireChunkTicketAtFn)(BambooHandle dim, int32_t x, int32_t z, int32_t radius, uint8_t level, uint8_t persist, BambooHandle * out);
typedef BambooStatus (*BambooChunkTicketsFn)(BambooChunkTicket * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooWatchRegionFn)(BambooArea area, uint32_t flags, uint64_t user, BambooHandle * out);
typedef BambooStatus (*BambooUnwatchRegionFn)(BambooHandle region);
typedef BambooStatus (*BambooListenInFn)(uint16_t kind, uint8_t priority, uint8_t flags, BambooListenerFn call, uint64_t user);
typedef BambooStatus (*BambooWatchBlocksFn)(uint32_t causes);
typedef BambooStatus (*BambooCreateMapFn)(int32_t * id);
typedef BambooStatus (*BambooPaintMapFn)(int32_t id, uint8_t x, uint8_t y, uint8_t w, uint8_t h, BambooBytes colors);
typedef BambooStatus (*BambooSendMapFn)(BambooHandle player, int32_t id, uint8_t x, uint8_t y, uint8_t w, uint8_t h, BambooBytes colors);
typedef BambooStatus (*BambooIslandTimeLeftFn)(uint32_t * micros);
typedef BambooStatus (*BambooServerMetricsFn)(BambooServerMetrics * out, uint32_t size);
typedef BambooStatus (*BambooReadChunkFn)(BambooHandle dim, int32_t x, int32_t z, uint32_t flags, BambooChunkViewFn call, uint64_t user);
typedef BambooStatus (*BambooRegenerateChunkFn)(BambooHandle dim, int32_t x, int32_t z, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
#define BAMBOO_SENDER_PLAYER ((uint32_t)1)
#define BAMBOO_SENDER_CONSOLE ((uint32_t)2)
#define BAMBOO_SENDER_RCON ((uint32_t)3)
#define BAMBOO_SENDER_COMMAND_BLOCK ((uint32_t)4)
#define BAMBOO_SENDER_FUNCTION ((uint32_t)5)
#define BAMBOO_SENDER_ENTITY ((uint32_t)6)
typedef struct BambooSenderInfo {
    uint32_t kind;
    uint32_t reserved;
    BambooHandle player;
    BambooHandle entity;
    uint32_t level;
    uint32_t reserved2;
    BambooLocation location;
} BambooSenderInfo;
#define BAMBOO_PERMISSION_DEFAULT ((uint8_t)2)
typedef BambooStatus (*BambooReplyFn)(BambooStr text);
typedef BambooStatus (*BambooSenderInfoFn)(BambooSenderInfo * out, uint32_t size);
typedef BambooStatus (*BambooRunCommandFn)(BambooHandle as_player, uint8_t level, BambooStr line, uint64_t user, BambooTaskFn done);
typedef BambooStatus (*BambooPermissionNodeAtFn)(uint32_t index, BambooTextBuffer * name, uint8_t * level);
typedef BambooStatus (*BambooRefreshCommandsFn)(BambooHandle player);
typedef BambooStatus (*BambooOverrideCommandFn)(BambooStr root);
typedef struct BambooAccountRow {
    BambooUuid player;
    int64_t balance;
} BambooAccountRow;
typedef BambooStatus (*BambooServiceAnswerFn)(uint8_t * output, BambooStr text);
typedef BambooStatus (*BambooServiceCallFn)(BambooStr caller, BambooStr request, BambooServiceAnswerFn answer, uint8_t * output, uint64_t user);
typedef BambooStatus (*BambooShareCurrencyFn)(BambooStr name, BambooStr plugin);
typedef BambooStatus (*BambooCurrencyTopFn)(BambooStr name, uint32_t offset, BambooAccountRow * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooSyncCurrencyFn)(BambooStr name);
typedef BambooStatus (*BambooProvideCallFn)(BambooStr name, uint32_t version, BambooServiceCallFn call, uint64_t user);
typedef BambooStatus (*BambooCallServiceFn)(BambooStr name, uint32_t version, BambooStr request, BambooTextBuffer * reply);
#define BAMBOO_RETIRED_NOT_LOADED ((uint8_t)1)
#define BAMBOO_RETIRED_OFFLINE ((uint8_t)2)
#define BAMBOO_RETIRED_REFUSED ((uint8_t)3)
#define BAMBOO_RETIRED_REPLACED ((uint8_t)4)
#define BAMBOO_RETIRED_TIMEOUT ((uint8_t)5)
#define BAMBOO_RETIRED_GONE ((uint8_t)6)
#define BAMBOO_RETIRED_STOPPING ((uint8_t)7)
typedef BambooStatus (*BambooRemoteFn)(BambooHandle * out);
typedef BambooStatus (*BambooRemoteScheduleFn)(BambooHandle remote, BambooTaskPlan plan, BambooTask task);
typedef BambooStatus (*BambooRemoteLogFn)(BambooHandle remote, uint8_t level, BambooStr text);
typedef BambooStatus (*BambooRunTogetherFn)(const BambooUuid * players, uint32_t count, uint32_t delay, uint64_t user, BambooTaskFn call, BambooTaskFn retired);
typedef BambooStatus (*BambooRetireReasonFn)(uint8_t * out);
typedef BambooStatus (*BambooLastErrorFn)(BambooTextBuffer * out);
typedef BambooStatus (*BambooOnIslandsMergedFn)(uint64_t slot, BambooMergeFn call, uint64_t user);
typedef BambooStatus (*BambooWorldDirectoryFn)(BambooTextBuffer * out);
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
    BambooHealthFn health;
    BambooSetHealthFn set_health;
    BambooFoodFn food;
    BambooSetFoodFn set_food;
    BambooExperienceFn experience;
    BambooSetExperienceFn set_experience;
    BambooSetGameModeFn set_game_mode;
    BambooEffectFn effect;
    BambooAddEffectFn add_effect;
    BambooRemoveEffectFn remove_effect;
    BambooKickFn kick;
    BambooTitleFn title;
    BambooActionBarFn action_bar;
    BambooSoundFn sound;
    BambooParticlesFn particles;
    BambooRequestTeleportFn request_teleport;
    BambooRunOnEntityFn run_on_entity;
    BambooEntityByUuidFn entity_by_uuid;
    BambooEntityByIdFn entity_by_id;
    BambooEntitySubjectFn entity_subject;
    BambooEntityVelocityFn entity_velocity;
    BambooSetEntityVelocityFn set_entity_velocity;
    BambooSetEntityPositionFn set_entity_position;
    BambooSetEntityTypeFn set_entity_type;
    BambooEntityHealthFn entity_health;
    BambooSetEntityHealthFn set_entity_health;
    BambooEntityNameFn entity_name;
    BambooSetEntityNameFn set_entity_name;
    BambooEntityTagsFn entity_tags;
    BambooSetEntityTagFn set_entity_tag;
    BambooSpawnEntityFn spawn_entity;
    BambooRemoveEntityFn remove_entity;
    BambooRideEntityFn ride_entity;
    BambooIslandRandomFn island_random;
    BambooIslandValueFn island_value;
    BambooSetIslandValueFn set_island_value;
    BambooItemFromSlotFn item_from_slot;
    BambooItemToSlotFn item_to_slot;
    BambooItemNewFn item_new;
    BambooItemInfoFn item_info;
    BambooItemCountFn item_count;
    BambooItemEncodeFn item_encode;
    BambooItemDecodeFn item_decode;
    BambooItemComponentFn item_component;
    BambooSetItemComponentFn set_item_component;
    BambooPersistentGetFn persistent_get;
    BambooPersistentSetFn persistent_set;
    BambooPersistentRemoveFn persistent_remove;
    BambooPersistentHasFn persistent_has;
    BambooPersistentKeysFn persistent_keys;
    BambooReadBlockEntityFn read_block_entity;
    BambooWriteBlockEntityFn write_block_entity;
    BambooContainerSlotFn container_slot;
    BambooSetContainerSlotFn set_container_slot;
    BambooBiomeFn biome;
    BambooHeightmapFn heightmap;
    BambooRegisterCommandTreeFn command_tree;
    BambooRunExclusiveFn run_exclusive;
    BambooAcquireChunkTicketFn acquire_chunk_ticket;
    BambooReleaseChunkTicketFn release_chunk_ticket;
    BambooWorldStatsFn world_stats;
    BambooChatReplaceFn chat_replace;
    BambooChatDecorateFn chat_decorate;
    BambooScoreboardReadFn scoreboard_read;
    BambooScoreboardWriteFn scoreboard_write;
    BambooTabHeaderFooterFn tab_header_footer;
    BambooTabDisplayNameFn tab_display_name;
    BambooBossBarReadFn boss_bar_read;
    BambooBossBarWriteFn boss_bar_write;
    BambooChatDecorateInlineFn chat_decorate_inline;
    BambooPermissionNodeFn permission_node;
    BambooRegisterPermissionProviderFn permission_provider;
    BambooHasPermissionFn has_permission;
    BambooRegisterPermissionTreeFn permission_tree;
    BambooRunAsyncFn run_async;
    BambooRegisterChannelFn register_channel;
    BambooSendPayloadFn send_payload;
    BambooPlayerChannelFn player_channel;
    BambooEventBlocksFn event_blocks;
    BambooSetEventBlocksFn set_event_blocks;
    BambooEventAmountFn event_amount;
    BambooSetEventAmountFn set_event_amount;
    BambooEventItemsFn event_items;
    BambooSetEventItemsFn set_event_items;
    BambooContextKindFn context_kind;
    BambooOwnsChunkFn owns_chunk;
    BambooPlayersInFn players_in;
    BambooRegistryIdFn registry_id;
    BambooRegistryKeyFn registry_key;
    BambooInTagFn in_tag;
    BambooParseStateFn parse_state;
    BambooFormatStateFn format_state;
    BambooSnapshotBlocksFn snapshot_blocks;
    BambooItemMatchesFn item_matches;
    BambooCommitSlotsFn commit_slots;
    BambooScheduleFn schedule;
    BambooCancelTaskFn cancel_task;
    BambooShowDialogFn show_dialog;
    BambooEntityAiFn entity_ai;
    BambooSetEntityAiFn set_entity_ai;
    BambooOpenChestFn open_chest;
    BambooChestUserFn chest_user;
    BambooFinishChestFn finish_chest;
    BambooEntityTargetFn entity_target;
    BambooSetEntityTargetFn set_entity_target;
    BambooClearEntityTargetFn clear_entity_target;
    BambooEntitiesInFn entities_in;
    BambooRaycastEntityFn raycast_entity;
    BambooAttributeFn attribute;
    BambooSetAttributeBaseFn set_attribute_base;
    BambooResetAttributeBaseFn reset_attribute_base;
    BambooAttributeModifierFn attribute_modifier;
    BambooSetAttributeModifierFn set_attribute_modifier;
    BambooRemoveAttributeModifierFn remove_attribute_modifier;
    BambooClearAttributeModifiersFn clear_attribute_modifiers;
    BambooEquipmentDropChanceFn equipment_drop_chance;
    BambooSetEquipmentDropChanceFn set_equipment_drop_chance;
    BambooResetEquipmentDropChanceFn reset_equipment_drop_chance;
    BambooMobFlagsFn mob_flags;
    BambooSetMobFlagFn set_mob_flag;
    BambooAirSupplyFn air_supply;
    BambooSetAirSupplyFn set_air_supply;
    BambooFreezeTicksFn freeze_ticks;
    BambooSetFreezeTicksFn set_freeze_ticks;
    BambooFireTicksFn fire_ticks;
    BambooSetFireTicksFn set_fire_ticks;
    BambooDamageCooldownFn damage_cooldown;
    BambooSetDamageCooldownFn set_damage_cooldown;
    BambooAbsorptionFn absorption;
    BambooSetAbsorptionFn set_absorption;
    BambooFallDistanceFn fall_distance;
    BambooSetFallDistanceFn set_fall_distance;
    BambooIsGroundedFn is_grounded;
    BambooHurtTicksFn hurt_ticks;
    BambooLastDamageFn last_damage;
    BambooEyeLocationFn eye_location;
    BambooEntityBoundsFn entity_bounds;
    BambooPlayerExhaustionFn player_exhaustion;
    BambooSetPlayerExhaustionFn set_player_exhaustion;
    BambooEventDamageFn event_damage;
    BambooSetEventDamageFn set_event_damage;
    BambooDamageSourceFn damage_source;
    BambooCanNavigateToFn can_navigate_to;
    BambooNavigateToFn navigate_to;
    BambooNavigationFn navigation;
    BambooNavigationNodeFn navigation_node;
    BambooStopNavigationFn stop_navigation;
    BambooPauseNavigationFn pause_navigation;
    BambooResumeNavigationFn resume_navigation;
    BambooSetNavigationSpeedFn set_navigation_speed;
    BambooSetHomeFn set_home;
    BambooHomeFn home;
    BambooClearHomeFn clear_home;
    BambooReturnHomeFn return_home;
    BambooLookAtFn look_at;
    BambooMobJumpFn mob_jump;
    BambooAddGoalFn add_goal;
    BambooGoalFn goal;
    BambooSetGoalEnabledFn set_goal_enabled;
    BambooSetGoalPriorityFn set_goal_priority;
    BambooRemoveGoalFn remove_goal;
    BambooGoalCountFn goal_count;
    BambooClearGoalsFn clear_goals;
    BambooWorldClockFn world_clock;
    BambooSetWorldTimeFn set_world_time;
    BambooAddWorldTimeFn add_world_time;
    BambooSetClockRateFn set_clock_rate;
    BambooSetClockPausedFn set_clock_paused;
    BambooWorldWeatherFn world_weather;
    BambooSetWeatherFn set_weather;
    BambooWorldBorderFn world_border;
    BambooSetBorderCenterFn set_border_center;
    BambooSetBorderSizeFn set_border_size;
    BambooSetBorderDamageFn set_border_damage;
    BambooSetBorderWarningFn set_border_warning;
    BambooHideFromFn hide_from;
    BambooShowToFn show_to;
    BambooIsHiddenFromFn is_hidden_from;
    BambooIsHiddenByMeFn is_hidden_by_me;
    BambooHiddenCountFn hidden_count;
    BambooClearHiddenFn clear_hidden;
    BambooPluginCountFn plugin_count;
    BambooPluginIdFn plugin_id;
    BambooPluginEnabledFn plugin_enabled;
    BambooRegisterServiceFn register_service;
    BambooUnregisterServiceFn unregister_service;
    BambooServiceProviderFn service_provider;
    BambooServiceVersionFn service_version;
    BambooServiceRequestFn service_request;
    BambooServiceNextFn service_next;
    BambooServiceSenderFn service_sender;
    BambooServicePayloadFn service_payload;
    BambooServiceReplyFn service_reply;
    BambooServiceResponseFn service_response;
    BambooServiceCancelFn service_cancel;
    BambooServicePendingFn service_pending;
    BambooOpenCurrencyFn open_currency;
    BambooCurrencyProviderFn currency_provider;
    BambooCurrencyDecimalsFn currency_decimals;
    BambooAccountFn account;
    BambooBalanceFn balance;
    BambooCanAffordFn can_afford;
    BambooDepositFn deposit;
    BambooWithdrawFn withdraw;
    BambooTransferFn transfer;
    BambooTransactionIdFn transaction_id;
    BambooCurrencyAccountsFn currency_accounts;
    BambooCurrencySupplyFn currency_supply;
    BambooPlayerViewFn player_view;
    BambooPlayerTextFn player_text;
    BambooOnlinePlayersFn online_players;
    BambooFindPlayerFn find_player;
    BambooPlayerByUuidFn player_by_uuid;
    BambooKnownNameFn known_name;
    BambooSetHeldSlotFn set_held_slot;
    BambooSetFlightFn set_flight;
    BambooRespawnFn respawn;
    BambooEffectsFn effects;
    BambooCapturePlayerFn capture_player;
    BambooRestorePlayerFn restore_player;
    BambooPlayerSpawnFn player_spawn;
    BambooSetPlayerSpawnFn set_player_spawn;
    BambooSetHiddenFn set_hidden;
    BambooSetSeesHiddenFn set_sees_hidden;
    BambooSetNameTagFn set_name_tag;
    BambooSetTabOrderFn set_tab_order;
    BambooOpenPlayerFn open_player;
    BambooClosePlayerFn close_player;
    BambooTitleJsonFn title_json;
    BambooClearTitleFn clear_title;
    BambooActionBarJsonFn action_bar_json;
    BambooKickJsonFn kick_json;
    BambooSetSidebarFn set_sidebar;
    BambooShowExperienceFn show_experience;
    BambooShowBlocksFn show_blocks;
    BambooParticlesAtFn particles_at;
    BambooSoundAtFn sound_at;
    BambooSendResourcePackFn send_resource_pack;
    BambooRemoveResourcePackFn remove_resource_pack;
    BambooSpawnEntityDataFn spawn_entity_data;
    BambooEntityDataFn entity_data;
    BambooMergeEntityDataFn merge_entity_data;
    BambooSetEntityRotationFn set_entity_rotation;
    BambooDamageFn damage;
    BambooPushFn push;
    BambooRaycastBlockFn raycast_block;
    BambooIsFreeFn is_free;
    BambooTeleportFn teleport;
    BambooMountFn mount;
    BambooVehicleOfFn vehicle_of;
    BambooPassengersOfFn passengers_of;
    BambooLeashedByFn leashed_by;
    BambooGiveItemFn give_item;
    BambooTakeItemsFn take_items;
    BambooCountItemsFn count_items;
    BambooDropItemFn drop_item;
    BambooSetCooldownFn set_cooldown;
    BambooCooldownFn cooldown;
    BambooGiveExperienceFn give_experience;
    BambooDamageItemFn damage_item;
    BambooRollLootFn roll_loot;
    BambooEventWeaponFn event_weapon;
    BambooEventItemCopyFn event_item_copy;
    BambooSetEventItemCopiesFn set_event_item_copies;
    BambooEventGridFn event_grid;
    BambooSetEventResultFn set_event_result;
    BambooSetEventSignLinesFn set_event_sign_lines;
    BambooSetEventVectorFn set_event_vector;
    BambooSetDeathOutcomeFn set_death_outcome;
    BambooChatRecipientsFn chat_recipients;
    BambooChatContentFn chat_content;
    BambooSetEventTextFn set_event_text;
    BambooDenyLoginJsonFn deny_login_json;
    BambooOpenWindowFn open_window;
    BambooWindowItemFn window_item;
    BambooSetWindowSlotsFn set_window_slots;
    BambooWindowTextFn window_text;
    BambooCloseWindowFn close_window;
    BambooOpenMerchantFn open_merchant;
    BambooDimensionKeyFn dimension_key;
    BambooFindDimensionFn find_dimension;
    BambooDimensionsFn dimensions;
    BambooDimensionInfoFn dimension_info;
    BambooGameRuleFn game_rule;
    BambooSetGameRuleFn set_game_rule;
    BambooWorldSpawnFn world_spawn;
    BambooSetWorldSpawnFn set_world_spawn;
    BambooBlockInfoFn block_info;
    BambooTurnStateFn turn_state;
    BambooBlockEntitiesInFn block_entities_in;
    BambooFillBlocksFn fill_blocks;
    BambooWriteAreaFn write_area;
    BambooWriteBlocksFn write_blocks;
    BambooCaptureStructureFn capture_structure;
    BambooDecodeStructureFn decode_structure;
    BambooEncodeStructureFn encode_structure;
    BambooStructureInfoFn structure_info;
    BambooFreeStructureFn free_structure;
    BambooPlaceStructureFn place_structure;
    BambooSetBiomeFn set_biome;
    BambooWhenLoadedFn when_loaded;
    BambooAcquireChunkTicketAtFn acquire_chunk_ticket_at;
    BambooChunkTicketsFn chunk_tickets;
    BambooWatchRegionFn watch_region;
    BambooUnwatchRegionFn unwatch_region;
    BambooListenInFn listen_in;
    BambooWatchBlocksFn watch_blocks;
    BambooCreateMapFn create_map;
    BambooPaintMapFn paint_map;
    BambooSendMapFn send_map;
    BambooIslandTimeLeftFn island_time_left;
    BambooServerMetricsFn server_metrics;
    BambooReadChunkFn read_chunk;
    BambooRegenerateChunkFn regenerate_chunk;
    BambooReplyFn reply;
    BambooSenderInfoFn sender_info;
    BambooRunCommandFn run_command;
    BambooPermissionNodeAtFn permission_node_at;
    BambooRefreshCommandsFn refresh_commands;
    BambooOverrideCommandFn override_command;
    BambooShareCurrencyFn share_currency;
    BambooCurrencyTopFn currency_top;
    BambooSyncCurrencyFn sync_currency;
    BambooProvideCallFn provide_call;
    BambooCallServiceFn call_service;
    BambooRemoteFn remote;
    BambooRemoteScheduleFn remote_schedule;
    BambooRemoteLogFn remote_log;
    BambooRunTogetherFn run_together;
    BambooRetireReasonFn retire_reason;
    BambooLastErrorFn last_error;
    BambooOnIslandsMergedFn on_islands_merged;
    BambooWorldDirectoryFn world_directory;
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
#define BAMBOO_HELD_SLOT_CHANGE ((uint16_t)38)
typedef struct BambooHeldSlotChange {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t previous;
    uint8_t proposed;
} BambooHeldSlotChange;
#define BAMBOO_ITEM_CONSUME ((uint16_t)39)
typedef struct BambooItemConsume {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t hand;
    int32_t item;
    int32_t count;
} BambooItemConsume;
#define BAMBOO_INVENTORY_DRAG ((uint16_t)40)
typedef struct BambooInventoryDrag {
    BambooEventHeader header;
    BambooHandle player;
    int32_t container;
    int32_t mode;
    int32_t item;
    int32_t count;
    BambooBytes slots;
} BambooInventoryDrag;
#define BAMBOO_CRAFT_RESULT ((uint16_t)41)
typedef struct BambooCraftResult {
    BambooEventHeader header;
    BambooHandle player;
    int32_t container;
    int32_t menu_type;
    int32_t slot;
    int32_t item;
    int32_t count;
} BambooCraftResult;
#define BAMBOO_ENTITY_TAME ((uint16_t)42)
typedef struct BambooEntityTame {
    BambooEventHeader header;
    BambooHandle player;
    BambooEntitySubject subject;
    BambooUuid owner_uuid;
} BambooEntityTame;
#define BAMBOO_ENTITY_BREED ((uint16_t)43)
typedef struct BambooEntityBreed {
    BambooEventHeader header;
    BambooHandle player;
    BambooEntitySubject subject;
    BambooHandle parent;
    BambooHandle partner;
} BambooEntityBreed;
#define BAMBOO_PROJECTILE_HIT ((uint16_t)44)
typedef struct BambooProjectileHit {
    BambooEventHeader header;
    BambooHandle player;
    BambooEntitySubject subject;
    BambooHandle target;
    BambooBlockPos pos;
    int32_t face;
} BambooProjectileHit;
#define BAMBOO_TARGET_CHANGE ((uint16_t)45)
typedef struct BambooTargetChange {
    BambooEventHeader header;
    BambooHandle player;
    BambooEntitySubject subject;
    BambooHandle previous;
    BambooHandle proposed;
} BambooTargetChange;
#define BAMBOO_ENTITY_RIDE ((uint16_t)46)
typedef struct BambooEntityRide {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle rider;
    BambooHandle vehicle;
    uint8_t mounting;
    uint8_t can_cancel;
    uint8_t reason;
} BambooEntityRide;
#define BAMBOO_RIDE_VOLUNTARY ((uint8_t)0)
#define BAMBOO_RIDE_VEHICLE_REMOVED ((uint8_t)1)
#define BAMBOO_RIDE_PASSENGER_REMOVED ((uint8_t)2)
#define BAMBOO_RIDE_DIMENSION ((uint8_t)3)
#define BAMBOO_RIDE_OTHER ((uint8_t)4)
#define BAMBOO_CONSOLE_COMMAND ((uint16_t)47)
typedef struct BambooConsoleCommand {
    BambooEventHeader header;
    BambooStr text;
} BambooConsoleCommand;
typedef BambooStatus (*BambooNetworkReplyFn)(BambooStr value);
#define BAMBOO_PRE_LOGIN ((uint16_t)48)
typedef struct BambooPreLogin {
    BambooEventHeader header;
    BambooUuid uuid;
    BambooStr name;
    BambooStr address;
    BambooStr reason;
    BambooNetworkReplyFn reply;
} BambooPreLogin;
#define BAMBOO_SERVER_LIST_PING ((uint16_t)49)
typedef struct BambooServerListPing {
    BambooEventHeader header;
    BambooStr listing;
    BambooNetworkReplyFn reply;
} BambooServerListPing;
#define BAMBOO_PLUGIN_MESSAGE ((uint16_t)50)
typedef struct BambooPluginMessage {
    BambooEventHeader header;
    BambooHandle player;
    BambooStr channel;
    BambooBytes data;
} BambooPluginMessage;
#define BAMBOO_BLOCK_EXPLODE ((uint16_t)51)
typedef struct BambooBlockExplode {
    BambooEventHeader header;
    BambooLocation location;
    float power;
    int32_t source_type;
    BambooHandle source;
} BambooBlockExplode;
#define BAMBOO_PISTON_MOVE ((uint16_t)52)
typedef struct BambooPistonMove {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t direction;
    uint8_t extending;
    BambooBytes moved;
    BambooBytes destroyed;
} BambooPistonMove;
#define BAMBOO_FLUID_FLOW ((uint16_t)53)
typedef struct BambooFluidFlow {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos from;
    BambooBlockPos to;
    uint8_t direction;
    BambooHandle previous;
    BambooHandle proposed;
} BambooFluidFlow;
#define BAMBOO_BLOCK_BURN ((uint16_t)54)
typedef struct BambooBlockBurn {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos fire;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
} BambooBlockBurn;
#define BAMBOO_FIRE_SPREAD ((uint16_t)55)
typedef struct BambooFireSpread {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos fire;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
} BambooFireSpread;
#define BAMBOO_BLOCK_GROW ((uint16_t)56)
typedef struct BambooBlockGrow {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
} BambooBlockGrow;
#define BAMBOO_BLOCK_SPREAD ((uint16_t)57)
typedef struct BambooBlockSpread {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos source;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
} BambooBlockSpread;
#define BAMBOO_LEAVES_DECAY ((uint16_t)58)
typedef struct BambooLeavesDecay {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle state;
} BambooLeavesDecay;
#define BAMBOO_BLOCK_FORM ((uint16_t)59)
typedef struct BambooBlockForm {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
    BambooHandle entity;
} BambooBlockForm;
#define BAMBOO_BLOCK_FADE ((uint16_t)60)
typedef struct BambooBlockFade {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
} BambooBlockFade;
#define BAMBOO_ENTITY_CHANGE_BLOCK ((uint16_t)61)
typedef struct BambooEntityChangeBlock {
    BambooEventHeader header;
    BambooHandle entity;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
} BambooEntityChangeBlock;
#define BAMBOO_BLOCK_FERTILIZE ((uint16_t)62)
typedef struct BambooBlockFertilize {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
} BambooBlockFertilize;
#define BAMBOO_MOISTURE_CHANGE ((uint16_t)63)
typedef struct BambooMoistureChange {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
} BambooMoistureChange;
#define BAMBOO_SPONGE_ABSORB ((uint16_t)64)
typedef struct BambooSpongeAbsorb {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
} BambooSpongeAbsorb;
#define BAMBOO_CAULDRON_LEVEL_CHANGE ((uint16_t)65)
typedef struct BambooCauldronLevelChange {
    BambooEventHeader header;
    BambooHandle entity;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
    uint8_t reason;
} BambooCauldronLevelChange;
#define BAMBOO_CAULDRON_BUCKET_FILL ((uint8_t)0)
#define BAMBOO_CAULDRON_BUCKET_EMPTY ((uint8_t)1)
#define BAMBOO_CAULDRON_BOTTLE_FILL ((uint8_t)2)
#define BAMBOO_CAULDRON_BOTTLE_EMPTY ((uint8_t)3)
#define BAMBOO_CAULDRON_BANNER_WASH ((uint8_t)4)
#define BAMBOO_CAULDRON_ARMOR_WASH ((uint8_t)5)
#define BAMBOO_CAULDRON_SHULKER_WASH ((uint8_t)6)
#define BAMBOO_CAULDRON_EXTINGUISH ((uint8_t)7)
#define BAMBOO_CAULDRON_NATURAL_FILL ((uint8_t)8)
#define BAMBOO_BLOCK_TELEPORT ((uint16_t)66)
typedef struct BambooBlockTeleport {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos from;
    BambooBlockPos to;
    BambooHandle state;
} BambooBlockTeleport;
#define BAMBOO_BLOCK_IGNITE ((uint16_t)67)
typedef struct BambooBlockIgnite {
    BambooEventHeader header;
    BambooHandle entity;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
    uint8_t cause;
} BambooBlockIgnite;
#define BAMBOO_IGNITE_LIGHTNING ((uint8_t)0)
#define BAMBOO_IGNITE_EXPLOSION ((uint8_t)1)
#define BAMBOO_IGNITE_FIREBALL ((uint8_t)2)
#define BAMBOO_IGNITE_ENDER_CRYSTAL ((uint8_t)3)
#define BAMBOO_IGNITE_FLINT_AND_STEEL ((uint8_t)4)
#define BAMBOO_IGNITE_FIRE_CHARGE ((uint8_t)5)
#define BAMBOO_IGNITE_DISPENSER ((uint8_t)6)
#define BAMBOO_IGNITE_ARROW ((uint8_t)7)
#define BAMBOO_TNT_PRIME ((uint16_t)68)
typedef struct BambooTntPrime {
    BambooEventHeader header;
    BambooHandle entity;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t cause;
} BambooTntPrime;
#define BAMBOO_PRIME_FIRE ((uint8_t)0)
#define BAMBOO_PRIME_REDSTONE ((uint8_t)1)
#define BAMBOO_PRIME_PLAYER ((uint8_t)2)
#define BAMBOO_PRIME_EXPLOSION ((uint8_t)3)
#define BAMBOO_PRIME_PROJECTILE ((uint8_t)4)
#define BAMBOO_PRIME_DISPENSER ((uint8_t)5)
#define BAMBOO_STRUCTURE_GROW ((uint16_t)69)
typedef struct BambooStructureGrow {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    uint8_t bonemeal;
} BambooStructureGrow;
#define BAMBOO_FLUID_LEVEL_CHANGE ((uint16_t)70)
typedef struct BambooFluidLevelChange {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle proposed;
} BambooFluidLevelChange;
#define BAMBOO_BLOCK_DISPENSE ((uint16_t)71)
typedef struct BambooBlockDispense {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t item;
    int32_t count;
    uint8_t slot;
    uint8_t direction;
    uint8_t dropper;
} BambooBlockDispense;
#define BAMBOO_FURNACE_BURN ((uint16_t)72)
typedef struct BambooFurnaceBurn {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t fuel;
    int32_t burn_time;
    uint8_t station;
} BambooFurnaceBurn;
#define BAMBOO_BLOCK_COOK ((uint16_t)73)
typedef struct BambooBlockCook {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t source;
    int32_t result;
    int32_t count;
    uint8_t station;
    uint8_t slot;
} BambooBlockCook;
#define BAMBOO_COOK_FURNACE ((uint8_t)0)
#define BAMBOO_COOK_BLAST_FURNACE ((uint8_t)1)
#define BAMBOO_COOK_SMOKER ((uint8_t)2)
#define BAMBOO_COOK_CAMPFIRE ((uint8_t)3)
#define BAMBOO_BREW ((uint16_t)74)
typedef struct BambooBrew {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t ingredient;
    int32_t fuel;
} BambooBrew;
#define BAMBOO_INVENTORY_MOVE_ITEM ((uint16_t)75)
typedef struct BambooInventoryMoveItem {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos from;
    BambooBlockPos to;
    BambooHandle from_entity;
    BambooHandle to_entity;
    int32_t item;
    int32_t count;
    uint8_t source_initiated;
} BambooInventoryMoveItem;
#define BAMBOO_NOTE_PLAY ((uint16_t)76)
typedef struct BambooNotePlay {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t instrument;
    uint8_t note;
} BambooNotePlay;
#define BAMBOO_BELL_RING ((uint16_t)77)
typedef struct BambooBellRing {
    BambooEventHeader header;
    BambooHandle entity;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t direction;
} BambooBellRing;
#define BAMBOO_BLOCK_RECEIVE_GAME_EVENT ((uint16_t)78)
typedef struct BambooBlockReceiveGameEvent {
    BambooEventHeader header;
    BambooHandle entity;
    BambooHandle dimension;
    BambooBlockPos pos;
    double x;
    double y;
    double z;
    uint8_t game_event;
} BambooBlockReceiveGameEvent;
#define BAMBOO_BLOCK_EXP ((uint16_t)79)
typedef struct BambooBlockExp {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle state;
    int32_t experience;
} BambooBlockExp;
#define BAMBOO_PORTAL_CREATE ((uint16_t)80)
typedef struct BambooPortalCreate {
    BambooEventHeader header;
    BambooHandle entity;
    BambooHandle dimension;
    BambooBlockPos min;
    BambooBlockPos max;
    uint8_t reason;
} BambooPortalCreate;
#define BAMBOO_PORTAL_FIRE ((uint8_t)0)
#define BAMBOO_PORTAL_NETHER_PAIR ((uint8_t)1)
#define BAMBOO_PORTAL_END_PLATFORM ((uint8_t)2)
#define BAMBOO_BLOCK_DROP_ITEM ((uint16_t)81)
typedef struct BambooBlockDropItem {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle entity;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle state;
    uint8_t cause;
} BambooBlockDropItem;
#define BAMBOO_DROP_PLAYER ((uint8_t)0)
#define BAMBOO_DROP_EXPLOSION ((uint8_t)1)
#define BAMBOO_DROP_ENTITY ((uint8_t)2)
#define BAMBOO_DROP_BLOCK ((uint8_t)3)
#define BAMBOO_COOK_START ((uint16_t)82)
typedef struct BambooCookStart {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t station;
    int32_t item;
    int32_t total;
} BambooCookStart;
#define BAMBOO_COOK_BREWING_STAND ((uint8_t)4)
#define BAMBOO_FURNACE_EXTRACT ((uint16_t)83)
typedef struct BambooFurnaceExtract {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t station;
    int32_t experience;
} BambooFurnaceExtract;
#define BAMBOO_BREWING_FUEL ((uint16_t)84)
typedef struct BambooBrewingFuel {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t fuel;
    int32_t uses;
} BambooBrewingFuel;
#define BAMBOO_INVENTORY_PICKUP_ITEM ((uint16_t)85)
typedef struct BambooInventoryPickupItem {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle cart;
    BambooHandle item_entity;
    int32_t item;
    int32_t count;
} BambooInventoryPickupItem;
#define BAMBOO_BLOCK_DISPENSE_ARMOR ((uint16_t)86)
typedef struct BambooBlockDispenseArmor {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle entity;
    int32_t item;
    uint8_t slot;
} BambooBlockDispenseArmor;
#define BAMBOO_BLOCK_SHEAR_ENTITY ((uint16_t)87)
typedef struct BambooBlockShearEntity {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle entity;
    int32_t tool;
} BambooBlockShearEntity;
#define BAMBOO_CRAFTER_CRAFT ((uint16_t)88)
typedef struct BambooCrafterCraft {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t item;
    int32_t count;
} BambooCrafterCraft;
#define BAMBOO_COMPOST_ITEM ((uint16_t)89)
typedef struct BambooCompostItem {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t item;
    int32_t layers;
} BambooCompostItem;
#define BAMBOO_SPAWNER_SPAWN ((uint16_t)90)
typedef struct BambooSpawnerSpawn {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle entity;
    int32_t entity_type;
    BambooLocation location;
    uint8_t trial;
} BambooSpawnerSpawn;
#define BAMBOO_BEACON_EFFECT ((uint16_t)91)
typedef struct BambooBeaconEffect {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t effect;
    int32_t amplifier;
    int32_t duration;
    uint8_t primary;
} BambooBeaconEffect;
#define BAMBOO_BLOCK_DISPENSE_LOOT ((uint16_t)92)
typedef struct BambooBlockDispenseLoot {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t trial;
} BambooBlockDispenseLoot;
#define BAMBOO_VAULT_CHANGE_STATE ((uint16_t)93)
typedef struct BambooVaultChangeState {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t from;
    uint8_t to;
} BambooVaultChangeState;
#define BAMBOO_VAULT_INACTIVE ((uint8_t)0)
#define BAMBOO_VAULT_ACTIVE ((uint8_t)1)
#define BAMBOO_VAULT_UNLOCKING ((uint8_t)2)
#define BAMBOO_VAULT_EJECTING ((uint8_t)3)
#define BAMBOO_ENTITY_RECEIVE_GAME_EVENT ((uint16_t)94)
typedef struct BambooEntityReceiveGameEvent {
    BambooEventHeader header;
    BambooHandle entity;
    BambooHandle dimension;
    BambooHandle source_entity;
    uint8_t event;
    BambooLocation location;
} BambooEntityReceiveGameEvent;
#define BAMBOO_BLOCK_DAMAGE ((uint16_t)95)
typedef struct BambooBlockDamage {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle state;
    uint8_t face;
    int32_t item;
    uint8_t insta_break;
} BambooBlockDamage;
#define BAMBOO_BLOCK_DAMAGE_ABORT ((uint16_t)96)
typedef struct BambooBlockDamageAbort {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle state;
    int32_t item;
} BambooBlockDamageAbort;
#define BAMBOO_BLOCK_CAN_BUILD ((uint16_t)97)
typedef struct BambooBlockCanBuild {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle state;
    uint8_t buildable;
} BambooBlockCanBuild;
#define BAMBOO_PLAYER_HARVEST_BLOCK ((uint16_t)98)
typedef struct BambooPlayerHarvestBlock {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle state;
    uint8_t hand;
} BambooPlayerHarvestBlock;
#define BAMBOO_PLAYER_SHEAR_ENTITY ((uint16_t)99)
typedef struct BambooPlayerShearEntity {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle entity;
    BambooHandle dimension;
    int32_t tool;
    uint8_t hand;
} BambooPlayerShearEntity;
#define BAMBOO_PLAYER_FISH ((uint16_t)100)
typedef struct BambooPlayerFish {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle hook;
    BambooHandle caught;
    BambooHandle dimension;
    uint8_t state;
    uint8_t hand;
} BambooPlayerFish;
#define BAMBOO_FISH_CAST ((uint8_t)0)
#define BAMBOO_FISH_CAUGHT_FISH ((uint8_t)1)
#define BAMBOO_FISH_CAUGHT_ENTITY ((uint8_t)2)
#define BAMBOO_FISH_IN_GROUND ((uint8_t)3)
#define BAMBOO_FISH_REEL_IN ((uint8_t)4)
#define BAMBOO_FISH_BITE ((uint8_t)5)
#define BAMBOO_FISH_FAILED_ATTEMPT ((uint8_t)6)
#define BAMBOO_FISH_LURED ((uint8_t)7)
#define BAMBOO_PLAYER_BED_ENTER ((uint16_t)101)
typedef struct BambooPlayerBedEnter {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t result;
} BambooPlayerBedEnter;
#define BAMBOO_BED_OK ((uint8_t)0)
#define BAMBOO_BED_NOT_POSSIBLE_NOW ((uint8_t)1)
#define BAMBOO_BED_NOT_SAFE ((uint8_t)2)
#define BAMBOO_BED_TOO_FAR_AWAY ((uint8_t)3)
#define BAMBOO_BED_OBSTRUCTED ((uint8_t)4)
#define BAMBOO_BED_OTHER_PROBLEM ((uint8_t)5)
#define BAMBOO_PLAYER_BED_LEAVE ((uint16_t)102)
typedef struct BambooPlayerBedLeave {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t forced;
} BambooPlayerBedLeave;
#define BAMBOO_EXPLOSION_PRIME ((uint16_t)103)
typedef struct BambooExplosionPrime {
    BambooEventHeader header;
    BambooHandle source;
    int32_t source_type;
    BambooLocation location;
    float power;
    uint8_t fire;
} BambooExplosionPrime;
#define BAMBOO_ENTITY_PORTAL ((uint16_t)104)
typedef struct BambooEntityPortal {
    BambooEventHeader header;
    BambooHandle entity;
    int32_t entity_type;
    BambooLocation location;
    BambooHandle to;
    uint8_t portal;
} BambooEntityPortal;
#define BAMBOO_PORTAL_NETHER ((uint8_t)0)
#define BAMBOO_PORTAL_END ((uint8_t)1)
#define BAMBOO_PORTAL_END_GATEWAY ((uint8_t)2)
#define BAMBOO_PLAYER_TOGGLE ((uint16_t)105)
typedef struct BambooPlayerToggle {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t toggle;
    uint8_t state;
} BambooPlayerToggle;
#define BAMBOO_TOGGLE_SNEAK ((uint8_t)0)
#define BAMBOO_TOGGLE_SPRINT ((uint8_t)1)
#define BAMBOO_TOGGLE_FLIGHT ((uint8_t)2)
#define BAMBOO_PLAYER_SWAP_HANDS ((uint16_t)106)
typedef struct BambooPlayerSwapHands {
    BambooEventHeader header;
    BambooHandle player;
    int32_t main_hand;
    int32_t main_count;
    int32_t off_hand;
    int32_t off_count;
} BambooPlayerSwapHands;
#define BAMBOO_PLAYER_ITEM_DAMAGE ((uint16_t)107)
typedef struct BambooPlayerItemDamage {
    BambooEventHeader header;
    BambooHandle player;
    int32_t item;
    uint8_t hand;
    int32_t original;
} BambooPlayerItemDamage;
#define BAMBOO_PLAYER_ITEM_BREAK ((uint16_t)108)
typedef struct BambooPlayerItemBreak {
    BambooEventHeader header;
    BambooHandle player;
    int32_t item;
    uint8_t hand;
} BambooPlayerItemBreak;
#define BAMBOO_WEAR_MAIN_HAND ((uint8_t)0)
#define BAMBOO_WEAR_OFF_HAND ((uint8_t)1)
#define BAMBOO_WEAR_FEET ((uint8_t)2)
#define BAMBOO_WEAR_LEGS ((uint8_t)3)
#define BAMBOO_WEAR_CHEST ((uint8_t)4)
#define BAMBOO_WEAR_HEAD ((uint8_t)5)
#define BAMBOO_ENTITY_PICKUP_ITEM ((uint16_t)109)
typedef struct BambooEntityPickupItem {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle item;
    int32_t item_id;
    int32_t count;
} BambooEntityPickupItem;
#define BAMBOO_ENTITY_TELEPORT ((uint16_t)110)
typedef struct BambooEntityTeleport {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooLocation to;
} BambooEntityTeleport;
#define BAMBOO_ENTITY_COMBUST ((uint16_t)111)
typedef struct BambooEntityCombust {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle combuster;
    int32_t ticks;
    uint8_t cause;
} BambooEntityCombust;
#define BAMBOO_COMBUST_SUN ((uint8_t)0)
#define BAMBOO_COMBUST_FIRE ((uint8_t)1)
#define BAMBOO_COMBUST_LAVA ((uint8_t)2)
#define BAMBOO_COMBUST_ARROW ((uint8_t)3)
#define BAMBOO_COMBUST_ENCHANTMENT ((uint8_t)4)
#define BAMBOO_COMBUST_FIREBALL ((uint8_t)5)
#define BAMBOO_COMBUST_ZOMBIE ((uint8_t)6)
#define BAMBOO_COMBUST_LIGHTNING ((uint8_t)7)
#define BAMBOO_COMBUST_PROJECTILE ((uint8_t)8)
#define BAMBOO_COMBUST_WITHER_SKELETON ((uint8_t)9)
#define BAMBOO_COMBUST_DRAGON ((uint8_t)10)
#define BAMBOO_ITEM_DESPAWN ((uint16_t)112)
typedef struct BambooItemDespawn {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t item_id;
    int32_t count;
} BambooItemDespawn;
#define BAMBOO_ITEM_MERGE ((uint16_t)113)
typedef struct BambooItemMerge {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle target;
    int32_t item_id;
    int32_t count;
    int32_t target_count;
} BambooItemMerge;
#define BAMBOO_ENTITY_RESURRECT ((uint16_t)114)
typedef struct BambooEntityResurrect {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle player;
    int32_t item_id;
    uint8_t hand;
} BambooEntityResurrect;
#define BAMBOO_RESURRECT_NO_HAND ((uint8_t)255)
#define BAMBOO_PLAYER_ITEM_MEND ((uint16_t)115)
typedef struct BambooPlayerItemMend {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle orb;
    int32_t item;
    int32_t experience;
    int32_t original;
    uint8_t slot;
} BambooPlayerItemMend;
#define BAMBOO_INVENTORY_CREATIVE ((uint16_t)116)
typedef struct BambooInventoryCreative {
    BambooEventHeader header;
    BambooHandle player;
    int32_t slot;
    int32_t item;
    int32_t count;
} BambooInventoryCreative;
#define BAMBOO_PLAYER_ANIMATION ((uint16_t)117)
typedef struct BambooPlayerAnimation {
    BambooEventHeader header;
    BambooHandle player;
    int32_t item;
    uint8_t hand;
} BambooPlayerAnimation;
#define BAMBOO_ENCHANT_ITEM ((uint16_t)118)
typedef struct BambooEnchantItem {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t item;
    int32_t button;
    int32_t required_level;
    int32_t enchantments;
} BambooEnchantItem;
#define BAMBOO_TRADE_SELECT ((uint16_t)119)
typedef struct BambooTradeSelect {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle merchant;
    int32_t index;
    int32_t item;
    int32_t count;
} BambooTradeSelect;
#define BAMBOO_PLAYER_TRADE ((uint16_t)120)
typedef struct BambooPlayerTrade {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle merchant;
    int32_t index;
    int32_t item;
    int32_t count;
    int32_t cost_a;
    int32_t count_a;
    int32_t cost_b;
    int32_t count_b;
    int32_t uses;
    uint64_t user;
} BambooPlayerTrade;
#define BAMBOO_STONECUTTER_SELECT ((uint16_t)121)
typedef struct BambooStonecutterSelect {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t index;
    int32_t item;
    BambooStr recipe;
} BambooStonecutterSelect;
#define BAMBOO_LOOM_SELECT ((uint16_t)122)
typedef struct BambooLoomSelect {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t index;
    int32_t pattern;
    int32_t banner;
    int32_t dye;
} BambooLoomSelect;
#define BAMBOO_PREPARE_RESULT ((uint16_t)123)
typedef struct BambooPrepareResult {
    BambooEventHeader header;
    BambooHandle player;
    int32_t container;
    int32_t menu_type;
    int32_t slot;
    int32_t item;
    int32_t count;
    int32_t cost;
    int32_t addition;
    int32_t map_id;
    BambooStr recipe;
} BambooPrepareResult;
#define BAMBOO_RECIPE_DISCOVER ((uint16_t)124)
typedef struct BambooRecipeDiscover {
    BambooEventHeader header;
    BambooHandle player;
    BambooStr recipe;
} BambooRecipeDiscover;
#define BAMBOO_RECIPE_BOOK_CLICK ((uint16_t)125)
typedef struct BambooRecipeBookClick {
    BambooEventHeader header;
    BambooHandle player;
    int32_t container;
    int32_t display;
    BambooStr recipe;
    uint8_t use_max_items;
} BambooRecipeBookClick;
#define BAMBOO_PREPARE_ENCHANT ((uint16_t)126)
typedef struct BambooPrepareEnchant {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t item;
    int32_t cost_0;
    int32_t cost_1;
    int32_t cost_2;
    int32_t clue_0;
    int32_t clue_1;
    int32_t clue_2;
    int32_t level_0;
    int32_t level_1;
    int32_t level_2;
} BambooPrepareEnchant;
#define BAMBOO_LECTERN_TAKE ((uint16_t)127)
typedef struct BambooLecternTake {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    int32_t item;
    int32_t page;
} BambooLecternTake;
#define BAMBOO_BOOK_EDIT ((uint16_t)128)
typedef struct BambooBookEdit {
    BambooEventHeader header;
    BambooHandle player;
    int32_t slot;
    uint8_t signing;
    BambooStr title;
    const BambooStr * pages;
    size_t count;
} BambooBookEdit;
#define BAMBOO_PLAYER_MOVE ((uint16_t)129)
typedef struct BambooPlayerMove {
    BambooEventHeader header;
    BambooHandle player;
    BambooLocation from;
    BambooLocation to;
    float from_yaw;
    float from_pitch;
    float yaw;
    float pitch;
    uint8_t on_ground;
} BambooPlayerMove;
#define BAMBOO_INVENTORY_SEARCH ((uint16_t)130)
typedef struct BambooInventorySearch {
    BambooEventHeader header;
    BambooHandle dimension;
    BambooBlockPos origin;
    BambooBlockPos target;
    BambooHandle cart;
    BambooHandle container;
    uint8_t found;
    uint8_t pull;
    uint8_t dropper;
} BambooInventorySearch;
#define BAMBOO_CLIENT_OPTIONS ((uint16_t)131)
typedef struct BambooClientOptions {
    BambooEventHeader header;
    BambooHandle player;
    BambooStr language;
    int32_t view_distance;
    uint8_t chat_visibility;
    uint8_t chat_colors;
    uint8_t model_customisation;
    uint8_t main_hand;
    uint8_t text_filtering;
    uint8_t allows_listing;
    uint8_t particle_status;
} BambooClientOptions;
#define BAMBOO_LOCALE_CHANGE ((uint16_t)132)
typedef struct BambooLocaleChange {
    BambooEventHeader header;
    BambooHandle player;
    BambooStr previous;
    BambooStr language;
} BambooLocaleChange;
#define BAMBOO_RESOURCE_PACK_STATUS ((uint16_t)133)
typedef struct BambooResourcePackStatus {
    BambooEventHeader header;
    BambooHandle player;
    BambooUuid pack;
    uint8_t action;
} BambooResourcePackStatus;
#define BAMBOO_PLAYER_INPUT ((uint16_t)134)
typedef struct BambooPlayerInput {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t previous;
    uint8_t flags;
} BambooPlayerInput;
#define BAMBOO_PLAYER_JUMP ((uint16_t)135)
typedef struct BambooPlayerJump {
    BambooEventHeader header;
    BambooHandle player;
    BambooLocation from;
    BambooLocation to;
} BambooPlayerJump;
#define BAMBOO_PLAYER_KICK ((uint16_t)136)
typedef struct BambooPlayerKick {
    BambooEventHeader header;
    BambooHandle player;
    BambooBytes reason;
} BambooPlayerKick;
#define BAMBOO_ADVANCEMENT_CRITERION ((uint16_t)137)
typedef struct BambooAdvancementCriterion {
    BambooEventHeader header;
    BambooHandle player;
    BambooStr advancement;
    BambooStr criterion;
} BambooAdvancementCriterion;
#define BAMBOO_ADVANCEMENT_DONE ((uint16_t)138)
typedef struct BambooAdvancementDone {
    BambooEventHeader header;
    BambooHandle player;
    BambooStr advancement;
} BambooAdvancementDone;
#define BAMBOO_PLAYER_OPEN_SIGN ((uint16_t)139)
typedef struct BambooPlayerOpenSign {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint8_t side;
} BambooPlayerOpenSign;
#define BAMBOO_PLAYER_ITEM_COOLDOWN ((uint16_t)140)
typedef struct BambooPlayerItemCooldown {
    BambooEventHeader header;
    BambooHandle player;
    int32_t item;
    int32_t ticks;
    BambooStr group;
} BambooPlayerItemCooldown;
#define BAMBOO_PLAYER_LEASH_ENTITY ((uint16_t)141)
typedef struct BambooPlayerLeashEntity {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle entity;
    BambooHandle holder;
    BambooHandle dimension;
} BambooPlayerLeashEntity;
#define BAMBOO_PLAYER_UNLEASH_ENTITY ((uint16_t)142)
typedef struct BambooPlayerUnleashEntity {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle entity;
    BambooHandle holder;
    BambooHandle dimension;
} BambooPlayerUnleashEntity;
#define BAMBOO_ENTITY_UNLEASH ((uint16_t)143)
typedef struct BambooEntityUnleash {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle holder;
    uint8_t reason;
} BambooEntityUnleash;
#define BAMBOO_UNLEASH_DISTANCE ((uint8_t)0)
#define BAMBOO_UNLEASH_INVALID ((uint8_t)1)
#define BAMBOO_UNLEASH_TIMEOUT ((uint8_t)2)
#define BAMBOO_ENTITY_POTION_EFFECT ((uint16_t)144)
typedef struct BambooEntityPotionEffect {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooMobEffect previous;
    BambooMobEffect proposed;
    uint8_t action;
} BambooEntityPotionEffect;
#define BAMBOO_POTION_ADD ((uint8_t)0)
#define BAMBOO_POTION_UPDATE ((uint8_t)1)
#define BAMBOO_POTION_REMOVE ((uint8_t)2)
#define BAMBOO_POTION_CLEAR ((uint8_t)3)
#define BAMBOO_POTION_EXPIRE ((uint8_t)4)
#define BAMBOO_POTION_RESTORE ((uint8_t)5)
#define BAMBOO_ENTITY_KNOCKBACK ((uint16_t)145)
typedef struct BambooEntityKnockback {
    BambooEventHeader header;
    BambooEntitySubject subject;
    double strength;
    double x;
    double y;
    double z;
} BambooEntityKnockback;
#define BAMBOO_ENTITY_DROP_ITEM ((uint16_t)146)
typedef struct BambooEntityDropItem {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t item_id;
    int32_t count;
} BambooEntityDropItem;
#define BAMBOO_ENTITY_TOGGLE_GLIDE ((uint16_t)147)
typedef struct BambooEntityToggleGlide {
    BambooEventHeader header;
    BambooEntitySubject subject;
    uint8_t enabled;
} BambooEntityToggleGlide;
#define BAMBOO_ENTITY_TOGGLE_SWIM ((uint16_t)148)
typedef struct BambooEntityToggleSwim {
    BambooEventHeader header;
    BambooEntitySubject subject;
    uint8_t enabled;
} BambooEntityToggleSwim;
#define BAMBOO_ENTITY_INTERACT ((uint16_t)149)
typedef struct BambooEntityInteract {
    BambooEventHeader header;
    BambooHandle entity;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle state;
} BambooEntityInteract;
#define BAMBOO_PLAYER_ITEM_FRAME_CHANGE ((uint16_t)150)
typedef struct BambooPlayerItemFrameChange {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle frame;
    int32_t item_id;
    uint8_t action;
} BambooPlayerItemFrameChange;
#define BAMBOO_FRAME_INSERT ((uint8_t)0)
#define BAMBOO_FRAME_ROTATE ((uint8_t)1)
#define BAMBOO_FRAME_REMOVE ((uint8_t)2)
#define BAMBOO_PLAYER_NAME_ENTITY ((uint16_t)151)
typedef struct BambooPlayerNameEntity {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle entity;
    BambooStr name;
} BambooPlayerNameEntity;
#define BAMBOO_PLAYER_RIPTIDE ((uint16_t)152)
typedef struct BambooPlayerRiptide {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t hand;
    float strength;
} BambooPlayerRiptide;
#define BAMBOO_PLAYER_ELYTRA_BOOST ((uint16_t)153)
typedef struct BambooPlayerElytraBoost {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t hand;
    int32_t count;
} BambooPlayerElytraBoost;
#define BAMBOO_PLAYER_ARMOR_CHANGE ((uint16_t)154)
typedef struct BambooPlayerArmorChange {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t slot;
    int32_t previous;
    int32_t current;
} BambooPlayerArmorChange;
#define BAMBOO_PLAYER_SET_SPAWN ((uint16_t)155)
typedef struct BambooPlayerSetSpawn {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    float yaw;
    float pitch;
    uint8_t cause;
    uint8_t forced;
} BambooPlayerSetSpawn;
#define BAMBOO_SET_SPAWN_BED ((uint8_t)0)
#define BAMBOO_SET_SPAWN_ANCHOR ((uint8_t)1)
#define BAMBOO_SET_SPAWN_COMMAND ((uint8_t)2)
#define BAMBOO_PLAYER_STOP_USING_ITEM ((uint16_t)156)
typedef struct BambooPlayerStopUsingItem {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t hand;
    int32_t item_id;
    int32_t ticks;
} BambooPlayerStopUsingItem;
#define BAMBOO_POTION_SPLASH ((uint16_t)157)
typedef struct BambooPotionSplash {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle owner;
    int32_t potion;
} BambooPotionSplash;
#define BAMBOO_LINGERING_POTION_SPLASH ((uint16_t)158)
typedef struct BambooLingeringPotionSplash {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle owner;
    int32_t potion;
} BambooLingeringPotionSplash;
#define BAMBOO_AREA_EFFECT_CLOUD_APPLY ((uint16_t)159)
typedef struct BambooAreaEffectCloudApply {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle target;
    float radius;
} BambooAreaEffectCloudApply;
#define BAMBOO_EXP_BOTTLE ((uint16_t)160)
typedef struct BambooExpBottle {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t experience;
} BambooExpBottle;
#define BAMBOO_FIREWORK_EXPLODE ((uint16_t)161)
typedef struct BambooFireworkExplode {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle owner;
} BambooFireworkExplode;
#define BAMBOO_ENTITY_PLACE ((uint16_t)162)
typedef struct BambooEntityPlace {
    BambooEventHeader header;
    BambooHandle player;
    BambooLocation location;
    int32_t entity_type;
} BambooEntityPlace;
#define BAMBOO_SHEEP_DYE_WOOL ((uint16_t)163)
typedef struct BambooSheepDyeWool {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle player;
    int32_t previous;
    int32_t proposed;
} BambooSheepDyeWool;
#define BAMBOO_SHEEP_REGROW_WOOL ((uint16_t)164)
typedef struct BambooSheepRegrowWool {
    BambooEventHeader header;
    BambooEntitySubject subject;
} BambooSheepRegrowWool;
#define BAMBOO_SLIME_SPLIT ((uint16_t)165)
typedef struct BambooSlimeSplit {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t size;
    int32_t count;
} BambooSlimeSplit;
#define BAMBOO_CREEPER_POWER ((uint16_t)166)
typedef struct BambooCreeperPower {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle bolt;
} BambooCreeperPower;
#define BAMBOO_PIG_ZAP ((uint16_t)167)
typedef struct BambooPigZap {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle bolt;
} BambooPigZap;
#define BAMBOO_STRIDER_TEMPERATURE_CHANGE ((uint16_t)168)
typedef struct BambooStriderTemperatureChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    uint8_t cold;
} BambooStriderTemperatureChange;
#define BAMBOO_BAT_TOGGLE_SLEEP ((uint16_t)169)
typedef struct BambooBatToggleSleep {
    BambooEventHeader header;
    BambooEntitySubject subject;
    uint8_t resting;
} BambooBatToggleSleep;
#define BAMBOO_PIGLIN_BARTER ((uint16_t)170)
typedef struct BambooPiglinBarter {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t stacks;
} BambooPiglinBarter;
#define BAMBOO_VILLAGER_CAREER_CHANGE ((uint16_t)171)
typedef struct BambooVillagerCareerChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t previous;
    int32_t proposed;
} BambooVillagerCareerChange;
#define BAMBOO_VILLAGER_ACQUIRE_TRADE ((uint16_t)172)
typedef struct BambooVillagerAcquireTrade {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t cost;
    int32_t result;
    int32_t count;
    int32_t uses;
    int32_t max_uses;
} BambooVillagerAcquireTrade;
#define BAMBOO_VILLAGER_REPLENISH_TRADE ((uint16_t)173)
typedef struct BambooVillagerReplenishTrade {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t cost;
    int32_t result;
    int32_t count;
    int32_t uses;
    int32_t max_uses;
} BambooVillagerReplenishTrade;
#define BAMBOO_HORSE_JUMP ((uint16_t)174)
typedef struct BambooHorseJump {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle rider;
    int32_t scale;
} BambooHorseJump;
#define BAMBOO_ENTITY_ENTER_LOVE_MODE ((uint16_t)175)
typedef struct BambooEntityEnterLoveMode {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle player;
    int32_t ticks;
} BambooEntityEnterLoveMode;
#define BAMBOO_ENTITY_SPELL_CAST ((uint16_t)176)
typedef struct BambooEntitySpellCast {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t spell;
} BambooEntitySpellCast;
#define BAMBOO_PLAYER_CHANGED_MAIN_HAND ((uint16_t)177)
typedef struct BambooPlayerChangedMainHand {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t previous;
    uint8_t current;
} BambooPlayerChangedMainHand;
#define BAMBOO_PLAYER_READY_ARROW ((uint16_t)178)
typedef struct BambooPlayerReadyArrow {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t hand;
    int32_t weapon;
    int32_t ammo;
    int32_t count;
} BambooPlayerReadyArrow;
#define BAMBOO_PLAYER_VELOCITY ((uint16_t)179)
typedef struct BambooPlayerVelocity {
    BambooEventHeader header;
    BambooHandle player;
    double x;
    double y;
    double z;
} BambooPlayerVelocity;
#define BAMBOO_PLAYER_FLOWER_POT_MANIPULATE ((uint16_t)180)
typedef struct BambooPlayerFlowerPotManipulate {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle dimension;
    BambooBlockPos pos;
    BambooHandle previous;
    BambooHandle current;
    uint8_t planting;
} BambooPlayerFlowerPotManipulate;
#define BAMBOO_PLAYER_HEALTH_CHANGE ((uint16_t)181)
typedef struct BambooPlayerHealthChange {
    BambooEventHeader header;
    BambooHandle player;
    float previous;
    float current;
} BambooPlayerHealthChange;
#define BAMBOO_PLAYER_ABSORPTION_CHANGE ((uint16_t)182)
typedef struct BambooPlayerAbsorptionChange {
    BambooEventHeader header;
    BambooHandle player;
    float previous;
    float current;
} BambooPlayerAbsorptionChange;
#define BAMBOO_PLAYER_AIR_CHANGE ((uint16_t)183)
typedef struct BambooPlayerAirChange {
    BambooEventHeader header;
    BambooHandle player;
    int32_t previous;
    int32_t current;
} BambooPlayerAirChange;
#define BAMBOO_PLAYER_FREEZE_CHANGE ((uint16_t)184)
typedef struct BambooPlayerFreezeChange {
    BambooEventHeader header;
    BambooHandle player;
    int32_t previous;
    int32_t current;
} BambooPlayerFreezeChange;
#define BAMBOO_PLAYER_BURNING_CHANGE ((uint16_t)185)
typedef struct BambooPlayerBurningChange {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t previous;
    uint8_t current;
} BambooPlayerBurningChange;
#define BAMBOO_PLAYER_LEVEL_CHANGE ((uint16_t)186)
typedef struct BambooPlayerLevelChange {
    BambooEventHeader header;
    BambooHandle player;
    int32_t previous;
    int32_t current;
} BambooPlayerLevelChange;
#define BAMBOO_PLAYER_SATURATION_CHANGE ((uint16_t)187)
typedef struct BambooPlayerSaturationChange {
    BambooEventHeader header;
    BambooHandle player;
    float previous;
    float current;
} BambooPlayerSaturationChange;
#define BAMBOO_PLAYER_EXHAUSTION_CHANGE ((uint16_t)188)
typedef struct BambooPlayerExhaustionChange {
    BambooEventHeader header;
    BambooHandle player;
    float previous;
    float current;
} BambooPlayerExhaustionChange;
#define BAMBOO_PLAYER_GROUND_CHANGE ((uint16_t)189)
typedef struct BambooPlayerGroundChange {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t previous;
    uint8_t current;
} BambooPlayerGroundChange;
#define BAMBOO_PLAYER_HAND_CHANGE ((uint16_t)190)
typedef struct BambooPlayerHandChange {
    BambooEventHeader header;
    BambooHandle player;
    int32_t slot;
    BambooItem previous;
    BambooItem current;
} BambooPlayerHandChange;
#define BAMBOO_PLAYER_ATTRIBUTE_CHANGE ((uint16_t)191)
typedef struct BambooPlayerAttributeChange {
    BambooEventHeader header;
    BambooHandle player;
    int32_t attribute;
    double old_base;
    double base;
    double previous;
    double current;
} BambooPlayerAttributeChange;
#define BAMBOO_ENTITY_HEALTH_CHANGE ((uint16_t)192)
typedef struct BambooEntityHealthChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    float previous;
    float current;
} BambooEntityHealthChange;
#define BAMBOO_ENTITY_AIR_CHANGE ((uint16_t)193)
typedef struct BambooEntityAirChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t previous;
    int32_t current;
} BambooEntityAirChange;
#define BAMBOO_ENTITY_FREEZE_CHANGE ((uint16_t)194)
typedef struct BambooEntityFreezeChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t previous;
    int32_t current;
} BambooEntityFreezeChange;
#define BAMBOO_ENTITY_BURNING_CHANGE ((uint16_t)195)
typedef struct BambooEntityBurningChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    uint8_t previous;
    uint8_t current;
} BambooEntityBurningChange;
#define BAMBOO_ENTITY_GROUND_CHANGE ((uint16_t)196)
typedef struct BambooEntityGroundChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    uint8_t previous;
    uint8_t current;
} BambooEntityGroundChange;
#define BAMBOO_ENTITY_AGGRESSION_CHANGE ((uint16_t)197)
typedef struct BambooEntityAggressionChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    uint8_t previous;
    uint8_t current;
} BambooEntityAggressionChange;
#define BAMBOO_ENTITY_BABY_CHANGE ((uint16_t)198)
typedef struct BambooEntityBabyChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    uint8_t previous;
    uint8_t current;
} BambooEntityBabyChange;
#define BAMBOO_ENTITY_WATER_CHANGE ((uint16_t)199)
typedef struct BambooEntityWaterChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    uint8_t previous;
    uint8_t current;
} BambooEntityWaterChange;
#define BAMBOO_ENTITY_ARROW_COUNT_CHANGE ((uint16_t)200)
typedef struct BambooEntityArrowCountChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t previous;
    int32_t current;
} BambooEntityArrowCountChange;
#define BAMBOO_ENTITY_STINGER_COUNT_CHANGE ((uint16_t)201)
typedef struct BambooEntityStingerCountChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t previous;
    int32_t current;
} BambooEntityStingerCountChange;
#define BAMBOO_ENTITY_FLAGS_CHANGE ((uint16_t)202)
typedef struct BambooEntityFlagsChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    uint32_t previous;
    uint32_t current;
} BambooEntityFlagsChange;
#define BAMBOO_ENTITY_EQUIPMENT_CHANGE ((uint16_t)203)
typedef struct BambooEntityEquipmentChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t slot;
    BambooItem previous;
    BambooItem current;
} BambooEntityEquipmentChange;
#define BAMBOO_ENTITY_ATTRIBUTE_CHANGE ((uint16_t)204)
typedef struct BambooEntityAttributeChange {
    BambooEventHeader header;
    BambooEntitySubject subject;
    int32_t attribute;
    double old_base;
    double base;
    double previous;
    double current;
} BambooEntityAttributeChange;
#define BAMBOO_TELEPORT_BY_OTHER ((uint32_t)0)
#define BAMBOO_TELEPORT_BY_PLUGIN ((uint32_t)1)
#define BAMBOO_TELEPORT_BY_COMMAND ((uint32_t)2)
#define BAMBOO_TELEPORT_BY_ENDER_PEARL ((uint32_t)3)
#define BAMBOO_TELEPORT_BY_CHORUS_FRUIT ((uint32_t)4)
#define BAMBOO_TELEPORT_BY_PORTAL ((uint32_t)5)
#define BAMBOO_TELEPORT_BY_SPECTATOR ((uint32_t)6)
#define BAMBOO_TELEPORT_BY_RESPAWN_POINT ((uint32_t)7)
#define BAMBOO_ENTITY_DROPS ((uint16_t)205)
typedef struct BambooEntityDrops {
    BambooEventHeader header;
    BambooEntitySubject subject;
    BambooHandle attacker;
    BambooUuid attacker_uuid;
} BambooEntityDrops;
#define BAMBOO_ENTITY_DAMAGED ((uint16_t)206)
typedef struct BambooEntityDamaged {
    BambooEventHeader header;
    BambooDataTarget target;
    BambooHandle attacker;
    BambooUuid attacker_uuid;
    int32_t damage_type;
    float dealt;
    float absorbed;
    uint32_t killed;
} BambooEntityDamaged;
#define BAMBOO_ENTITY_LOADED ((uint16_t)207)
typedef struct BambooEntityLoaded {
    BambooEventHeader header;
    BambooEntitySubject subject;
} BambooEntityLoaded;
#define BAMBOO_CUSTOM_CLICK ((uint16_t)208)
typedef struct BambooCustomClick {
    BambooEventHeader header;
    BambooHandle player;
    BambooStr id;
    BambooBytes payload;
} BambooCustomClick;
#define BAMBOO_CLICK_WINDOW ((uint32_t)0)
#define BAMBOO_CLICK_INVENTORY ((uint32_t)1)
#define BAMBOO_CLICK_OUTSIDE ((uint32_t)2)
#define BAMBOO_WINDOW_CLICK ((uint16_t)209)
typedef struct BambooWindowClick {
    BambooEventHeader header;
    BambooHandle player;
    int32_t window;
    int32_t slot;
    int32_t input;
    int32_t button;
    uint32_t region;
    uint32_t reserved;
    uint64_t user;
} BambooWindowClick;
#define BAMBOO_CLOSED_BY_PLAYER ((uint32_t)1)
#define BAMBOO_CLOSED_BY_PLUGIN ((uint32_t)2)
#define BAMBOO_CLOSED_REPLACED ((uint32_t)3)
#define BAMBOO_CLOSED_GONE ((uint32_t)4)
#define BAMBOO_CLOSED_OTHER ((uint32_t)0)
#define BAMBOO_WINDOW_CLOSE ((uint16_t)210)
typedef struct BambooWindowClose {
    BambooEventHeader header;
    BambooHandle player;
    int32_t window;
    uint32_t reserved;
    uint64_t user;
    uint32_t reason;
    uint32_t reserved2;
} BambooWindowClose;
#define BAMBOO_PLAYER_DYING ((uint16_t)211)
typedef struct BambooPlayerDying {
    BambooEventHeader header;
    BambooHandle player;
    int32_t damage_type;
    uint32_t reserved;
    BambooHandle attacker;
    BambooUuid attacker_uuid;
    BambooHandle direct;
    uint32_t attacker_is_player;
    uint32_t reserved2;
} BambooPlayerDying;
#define BAMBOO_ANNOUNCE_JOIN ((uint32_t)1)
#define BAMBOO_ANNOUNCE_QUIT ((uint32_t)2)
#define BAMBOO_ANNOUNCE_DEATH ((uint32_t)3)
#define BAMBOO_ANNOUNCE_ADVANCEMENT ((uint32_t)4)
#define BAMBOO_ANNOUNCEMENT ((uint16_t)212)
typedef struct BambooAnnouncement {
    BambooEventHeader header;
    BambooHandle player;
    BambooUuid uuid;
    uint32_t kind;
    uint32_t reserved;
    BambooHandle killer;
    BambooStr text;
} BambooAnnouncement;
#define BAMBOO_VERDICT_ALLOWED ((uint32_t)0)
#define BAMBOO_VERDICT_BANNED ((uint32_t)1)
#define BAMBOO_VERDICT_WHITELIST ((uint32_t)2)
#define BAMBOO_VERDICT_IP_BANNED ((uint32_t)3)
#define BAMBOO_VERDICT_FULL ((uint32_t)4)
#define BAMBOO_LOGIN_VERDICT ((uint16_t)213)
typedef struct BambooLoginVerdict {
    BambooEventHeader header;
    BambooUuid uuid;
    BambooStr name;
    BambooStr address;
    uint32_t verdict;
    uint32_t reserved;
    BambooStr reason;
    BambooNetworkReplyFn reply;
} BambooLoginVerdict;
#define BAMBOO_CONTAINER_CHANGE ((uint16_t)214)
typedef struct BambooContainerChange {
    BambooEventHeader header;
    BambooHandle player;
    int32_t container;
    uint32_t reserved;
    BambooHandle dimension;
    BambooBlockPos pos;
    uint32_t reserved2;
    BambooHandle entity;
    int32_t slot;
    BambooItem before;
    BambooItem after;
    uint32_t reserved3;
} BambooContainerChange;
#define BAMBOO_CAUSE_PLAYER ((uint8_t)1)
#define BAMBOO_CAUSE_DROP ((uint8_t)2)
#define BAMBOO_CAUSE_FLUID ((uint8_t)3)
#define BAMBOO_CAUSE_FIRE ((uint8_t)4)
#define BAMBOO_CAUSE_EXPLOSION ((uint8_t)5)
#define BAMBOO_CAUSE_MOB ((uint8_t)6)
#define BAMBOO_CAUSE_PISTON ((uint8_t)7)
#define BAMBOO_CAUSE_GROWTH ((uint8_t)8)
#define BAMBOO_CAUSE_REDSTONE ((uint8_t)9)
#define BAMBOO_CAUSE_PLUGIN ((uint8_t)10)
#define BAMBOO_CAUSE_COMMAND ((uint8_t)11)
typedef struct BambooBlockChange {
    BambooBlockPos pos;
    uint8_t cause;
    uint8_t reserved;
    uint16_t reserved2;
    BambooHandle before;
    BambooHandle after;
    BambooHandle actor;
    BambooUuid actor_uuid;
    int32_t actor_type;
    uint32_t reserved3;
} BambooBlockChange;
#define BAMBOO_BLOCK_CHANGES ((uint16_t)215)
typedef struct BambooBlockChanges {
    BambooEventHeader header;
    BambooHandle dimension;
    const BambooBlockChange * changes;
    uint32_t count;
    uint32_t reserved;
} BambooBlockChanges;
#define BAMBOO_CROSS_WALK ((uint32_t)1)
#define BAMBOO_CROSS_RIDE ((uint32_t)2)
#define BAMBOO_CROSS_TELEPORT ((uint32_t)3)
#define BAMBOO_CROSS_RESPAWN ((uint32_t)4)
#define BAMBOO_CROSS_DIMENSION ((uint32_t)5)
#define BAMBOO_CROSS_JOIN ((uint32_t)6)
#define BAMBOO_CROSS_QUIT ((uint32_t)7)
#define BAMBOO_CROSS_REGION ((uint32_t)8)
#define BAMBOO_REGION_CROSS ((uint16_t)216)
typedef struct BambooRegionCross {
    BambooEventHeader header;
    BambooHandle player;
    BambooHandle region;
    uint64_t user;
    uint32_t entered;
    uint32_t cause;
    uint32_t can_cancel;
    uint32_t reserved;
    BambooLocation from;
    BambooLocation to;
} BambooRegionCross;
typedef const BambooPluginDescriptor * (*BambooEntryFn)(void);

const BambooPluginDescriptor *bamboo_plugin_v1(void);

#ifdef __cplusplus
}
#endif
#endif
