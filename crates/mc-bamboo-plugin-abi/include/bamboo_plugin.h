#ifndef BAMBOO_PLUGIN_H
#define BAMBOO_PLUGIN_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ABI major version. */
#define BAMBOO_ABI_MAJOR ((uint16_t)1)
/* Minimum host minor version. */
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
/* Object or registry handle for this run. */
typedef uint64_t BambooHandle;
/* Borrowed UTF-8 string. */
typedef struct BambooStr {
    /* First byte. */
    const uint8_t * ptr;
    /* Length in bytes. */
    size_t len;
} BambooStr;
/* Borrowed bytes. */
typedef struct BambooBytes {
    /* First byte. */
    const uint8_t * ptr;
    /* Length in bytes. */
    size_t len;
} BambooBytes;
/* Common event prefix. */
typedef struct BambooEventHeader {
    /* Size of the complete event. */
    uint32_t size;
    /* Event kind. */
    uint16_t kind;
    /* Mutable event flags. */
    uint16_t flags;
} BambooEventHeader;
/* Event kind. */
#define BAMBOO_PLAYER_JOIN ((uint16_t)0)
/* Event kind. */
#define BAMBOO_PLAYER_QUIT ((uint16_t)1)
/* Event kind. */
#define BAMBOO_PLAYER_CHAT ((uint16_t)2)
/* Event kind. */
#define BAMBOO_PLAYER_COMMAND ((uint16_t)3)
/* Event kind. */
#define BAMBOO_BLOCK_BREAK ((uint16_t)4)
/* Event kind. */
#define BAMBOO_BLOCK_PLACE ((uint16_t)5)
/* Event flag. */
#define BAMBOO_CANCELLED ((uint16_t)1)
/* Listener flag. */
#define BAMBOO_IGNORE_CANCELLED ((uint8_t)1)
/* Listener priority. */
#define BAMBOO_LOWEST ((uint8_t)0)
/* Listener priority. */
#define BAMBOO_LOW ((uint8_t)1)
/* Listener priority. */
#define BAMBOO_NORMAL ((uint8_t)2)
/* Listener priority. */
#define BAMBOO_HIGH ((uint8_t)3)
/* Listener priority. */
#define BAMBOO_HIGHEST ((uint8_t)4)
/* Listener priority. */
#define BAMBOO_MONITOR ((uint8_t)5)
/* Log level. */
#define BAMBOO_LOG_ERROR ((uint8_t)0)
/* Log level. */
#define BAMBOO_LOG_WARN ((uint8_t)1)
/* Log level. */
#define BAMBOO_LOG_INFO ((uint8_t)2)
/* Log level. */
#define BAMBOO_LOG_DEBUG ((uint8_t)3)
/* Log level. */
#define BAMBOO_LOG_TRACE ((uint8_t)4)
/* Block coordinates. */
typedef struct BambooBlockPos {
    /* X. */
    int32_t x;
    /* Y. */
    int32_t y;
    /* Z. */
    int32_t z;
} BambooBlockPos;
/* Player joined. */
typedef struct BambooPlayerJoin {
    /* Event prefix. */
    BambooEventHeader header;
    /* Acting player. */
    BambooHandle player;
} BambooPlayerJoin;
/* Player leaving. */
typedef struct BambooPlayerQuit {
    /* Event prefix. */
    BambooEventHeader header;
    /* Acting player. */
    BambooHandle player;
} BambooPlayerQuit;
/* Player chat. */
typedef struct BambooPlayerChat {
    /* Event prefix. */
    BambooEventHeader header;
    /* Acting player. */
    BambooHandle player;
    /* Read-only message body. */
    BambooStr text;
} BambooPlayerChat;
/* Player command before parsing. */
typedef struct BambooPlayerCommand {
    /* Event prefix. */
    BambooEventHeader header;
    /* Acting player. */
    BambooHandle player;
    /* Command without the leading slash. */
    BambooStr text;
} BambooPlayerCommand;
/* Block about to break. */
typedef struct BambooBlockBreak {
    /* Event prefix. */
    BambooEventHeader header;
    /* Acting player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Position being changed. */
    BambooBlockPos pos;
    /* Previous block state. */
    BambooHandle previous;
} BambooBlockBreak;
/* Block about to be placed. */
typedef struct BambooBlockPlace {
    /* Event prefix. */
    BambooEventHeader header;
    /* Acting player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Position being changed. */
    BambooBlockPos pos;
    /* Previous block state. */
    BambooHandle previous;
    /* Proposed block state. */
    BambooHandle placed;
} BambooBlockPlace;
/* Location. */
typedef struct BambooLocation {
    /* Dimension. */
    BambooHandle dimension;
    /* X. */
    double x;
    /* Y. */
    double y;
    /* Z. */
    double z;
} BambooLocation;
/* Player UUID as two big-endian words. */
typedef struct BambooUuid {
    /* High word. */
    uint64_t high;
    /* Low word. */
    uint64_t low;
} BambooUuid;
/* Owner or dimension with block or chunk coordinates. */
typedef struct BambooDataTarget {
    /* Object or dimension handle. */
    BambooHandle owner;
    /* Chunk or block position. */
    BambooBlockPos pos;
    /* Target kind. */
    uint8_t kind;
} BambooDataTarget;
/* BucketFill. */
#define BAMBOO_BUCKET_FILL ((uint16_t)6)
/* Bucket Fill. */
typedef struct BambooBucketFill {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Pos. */
    BambooBlockPos pos;
    /* Previous. */
    BambooHandle previous;
    /* Proposed. */
    BambooHandle proposed;
    /* Item. */
    int32_t item;
    /* Hand. */
    uint8_t hand;
} BambooBucketFill;
/* BucketEmpty. */
#define BAMBOO_BUCKET_EMPTY ((uint16_t)7)
/* Bucket Empty. */
typedef struct BambooBucketEmpty {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Pos. */
    BambooBlockPos pos;
    /* Previous. */
    BambooHandle previous;
    /* Proposed. */
    BambooHandle proposed;
    /* Item. */
    int32_t item;
    /* Hand. */
    uint8_t hand;
} BambooBucketEmpty;
/* UseBlock. */
#define BAMBOO_USE_BLOCK ((uint16_t)8)
/* Use Block. */
typedef struct BambooUseBlock {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Pos. */
    BambooBlockPos pos;
    /* Face. */
    uint8_t face;
    /* Hand. */
    uint8_t hand;
    /* Item. */
    int32_t item;
} BambooUseBlock;
/* UseAir. */
#define BAMBOO_USE_AIR ((uint16_t)9)
/* Use Air. */
typedef struct BambooUseAir {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Pos. */
    BambooBlockPos pos;
    /* Hand. */
    uint8_t hand;
    /* Item. */
    int32_t item;
} BambooUseAir;
/* UseEntity. */
#define BAMBOO_USE_ENTITY ((uint16_t)10)
/* Use Entity. */
typedef struct BambooUseEntity {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Pos. */
    BambooBlockPos pos;
    /* Entity. */
    int32_t entity;
    /* Hand. */
    uint8_t hand;
    /* Item. */
    int32_t item;
    /* Whether a player or an entity was clicked. */
    BambooDataTarget target;
} BambooUseEntity;
/* SignEdit. */
#define BAMBOO_SIGN_EDIT ((uint16_t)11)
/* Sign Edit. */
typedef struct BambooSignEdit {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Pos. */
    BambooBlockPos pos;
    /* Back is zero and front is one. */
    uint8_t side;
    /* First. */
    BambooStr first;
    /* Second. */
    BambooStr second;
    /* Third. */
    BambooStr third;
    /* Fourth. */
    BambooStr fourth;
} BambooSignEdit;
/* MoveBlock. */
#define BAMBOO_MOVE_BLOCK ((uint16_t)12)
/* Move Block. */
typedef struct BambooMoveBlock {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* From. */
    BambooLocation from;
    /* To. */
    BambooLocation to;
} BambooMoveBlock;
/* MoveChunk. */
#define BAMBOO_MOVE_CHUNK ((uint16_t)13)
/* Move Chunk. */
typedef struct BambooMoveChunk {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* From. */
    BambooLocation from;
    /* To. */
    BambooLocation to;
} BambooMoveChunk;
/* PlayerTeleport. */
#define BAMBOO_PLAYER_TELEPORT ((uint16_t)14)
/* Player Teleport. */
typedef struct BambooPlayerTeleport {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* From. */
    BambooLocation from;
    /* To. */
    BambooLocation to;
    /* TELEPORT_BY_* / TELEPORT_BY_*. */
    uint32_t cause;
    /* Reserved, zero. */
    uint32_t reserved;
} BambooPlayerTeleport;
/* ChangeDimension. */
#define BAMBOO_CHANGE_DIMENSION ((uint16_t)15)
/* Change Dimension. */
typedef struct BambooChangeDimension {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* From. */
    BambooLocation from;
    /* To. */
    BambooLocation to;
} BambooChangeDimension;
/* PlayerRespawn. */
#define BAMBOO_PLAYER_RESPAWN ((uint16_t)16)
/* Player Respawn. */
typedef struct BambooPlayerRespawn {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Location. */
    BambooLocation location;
} BambooPlayerRespawn;
/* ChangeGameMode. */
#define BAMBOO_CHANGE_GAME_MODE ((uint16_t)17)
/* Change Game Mode. */
typedef struct BambooChangeGameMode {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous. */
    uint8_t previous;
    /* Proposed. */
    uint8_t proposed;
} BambooChangeGameMode;
/* PlayerDeath. */
#define BAMBOO_PLAYER_DEATH ((uint16_t)18)
/* Player Death. */
typedef struct BambooPlayerDeath {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Damage type. */
    int32_t damage_type;
    /* Causing entity or zero. */
    BambooHandle attacker;
    /* Causing UUID or zero. */
    BambooUuid attacker_uuid;
} BambooPlayerDeath;
/* PlayerHurt. */
#define BAMBOO_PLAYER_HURT ((uint16_t)19)
/* Player Hurt. */
typedef struct BambooPlayerHurt {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Damage type. */
    int32_t damage_type;
    /* Amount. */
    float amount;
} BambooPlayerHurt;
/* FoodChange. */
#define BAMBOO_FOOD_CHANGE ((uint16_t)20)
/* Food Change. */
typedef struct BambooFoodChange {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous. */
    int32_t previous;
    /* Proposed. */
    int32_t proposed;
    /* Previous saturation. */
    float previous_saturation;
    /* Proposed saturation. */
    float saturation;
} BambooFoodChange;
/* ExperienceChange. */
#define BAMBOO_EXPERIENCE_CHANGE ((uint16_t)21)
/* Experience Change. */
typedef struct BambooExperienceChange {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Old level. */
    int32_t old_level;
    /* Old progress. */
    float old_progress;
    /* Level. */
    int32_t level;
    /* Progress. */
    float progress;
    /* Previous total. */
    int32_t old_total;
    /* Proposed total. */
    int32_t total;
} BambooExperienceChange;
/* InventoryClick. */
#define BAMBOO_INVENTORY_CLICK ((uint16_t)22)
/* Inventory Click. */
typedef struct BambooInventoryClick {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Container. */
    int32_t container;
    /* Slot. */
    int32_t slot;
    /* Button. */
    int32_t button;
    /* Input. */
    int32_t input;
} BambooInventoryClick;
/* ContainerOpen. */
#define BAMBOO_CONTAINER_OPEN ((uint16_t)23)
/* Container Open. */
typedef struct BambooContainerOpen {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Menu type. */
    int32_t menu_type;
    /* Dimension. */
    BambooHandle dimension;
    /* Position of a block container. */
    BambooBlockPos pos;
    /* Container. */
    int32_t container;
    /* Entity container or zero. */
    BambooHandle entity;
} BambooContainerOpen;
/* ContainerClose. */
#define BAMBOO_CONTAINER_CLOSE ((uint16_t)24)
/* Container Close. */
typedef struct BambooContainerClose {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Container. */
    int32_t container;
    /* Dimension. */
    BambooHandle dimension;
    /* Position of a block container. */
    BambooBlockPos pos;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Entity container or zero. */
    BambooHandle entity;
} BambooContainerClose;
/* ItemDrop. */
#define BAMBOO_ITEM_DROP ((uint16_t)25)
/* Item Drop. */
typedef struct BambooItemDrop {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Item. */
    int32_t item;
    /* Count. */
    int32_t count;
} BambooItemDrop;
/* ItemPickup. */
#define BAMBOO_ITEM_PICKUP ((uint16_t)26)
/* Item Pickup. */
typedef struct BambooItemPickup {
    /* Header. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Entity. */
    int32_t entity;
    /* Item. */
    int32_t item;
    /* Count. */
    int32_t count;
} BambooItemPickup;
/* Listener with an opaque plugin cookie. */
typedef BambooStatus (*BambooListenerFn)(BambooEventHeader * event, uint64_t user);
/* Log under the active plugin's target. */
typedef BambooStatus (*BambooLogFn)(uint8_t level, BambooStr text);
/* Register during on_load only. */
typedef BambooStatus (*BambooListenFn)(uint16_t kind, uint8_t priority, uint8_t flags, BambooListenerFn call, uint64_t user);
/* Subject at the event boundary. */
typedef struct BambooEntitySubject {
    /* Runtime handle. */
    BambooHandle entity;
    /* Persistent identity. */
    BambooUuid uuid;
    /* Entity type. */
    int32_t entity_type;
    /* Location. */
    BambooLocation location;
} BambooEntitySubject;
/* EntitySpawn. */
#define BAMBOO_ENTITY_SPAWN ((uint16_t)27)
/* EntitySpawn. */
typedef struct BambooEntitySpawn {
    /* Header. */
    BambooEventHeader header;
    /* Associated player, zero if absent. */
    BambooHandle player;
    /* Subject. */
    BambooEntitySubject subject;
    /* Reason. */
    uint8_t reason;
} BambooEntitySpawn;
/* EntityRemove. */
#define BAMBOO_ENTITY_REMOVE ((uint16_t)28)
/* EntityRemove. */
typedef struct BambooEntityRemove {
    /* Header. */
    BambooEventHeader header;
    /* Associated player, zero if absent. */
    BambooHandle player;
    /* Subject. */
    BambooEntitySubject subject;
    /* Reason. */
    uint8_t reason;
} BambooEntityRemove;
/* EntityHurt. */
#define BAMBOO_ENTITY_HURT ((uint16_t)29)
/* EntityHurt. */
typedef struct BambooEntityHurt {
    /* Header. */
    BambooEventHeader header;
    /* Associated player, zero if absent. */
    BambooHandle player;
    /* Subject. */
    BambooEntitySubject subject;
    /* Damage type. */
    int32_t damage_type;
    /* Damage before mitigation. */
    float amount;
    /* Causing entity handle. */
    BambooHandle attacker;
    /* Causing UUID, zero when unknown. */
    BambooUuid attacker_uuid;
} BambooEntityHurt;
/* EntityDeath. */
#define BAMBOO_ENTITY_DEATH ((uint16_t)30)
/* EntityDeath. */
typedef struct BambooEntityDeath {
    /* Header. */
    BambooEventHeader header;
    /* Associated player, zero if absent. */
    BambooHandle player;
    /* Subject. */
    BambooEntitySubject subject;
    /* Damage type. */
    int32_t damage_type;
    /* Causing entity handle. */
    BambooHandle attacker;
    /* Causing UUID, zero when unknown. */
    BambooUuid attacker_uuid;
} BambooEntityDeath;
/* PlayerAttackEntity. */
#define BAMBOO_PLAYER_ATTACK_ENTITY ((uint16_t)31)
/* PlayerAttackEntity. */
typedef struct BambooPlayerAttackEntity {
    /* Header. */
    BambooEventHeader header;
    /* Associated player, zero if absent. */
    BambooHandle player;
    /* Subject. */
    BambooEntitySubject subject;
} BambooPlayerAttackEntity;
/* spawn reason. */
#define BAMBOO_SPAWN_OTHER ((uint8_t)0)
/* spawn reason. */
#define BAMBOO_SPAWN_NATURAL ((uint8_t)1)
/* spawn reason. */
#define BAMBOO_SPAWN_SPAWNER ((uint8_t)2)
/* spawn reason. */
#define BAMBOO_SPAWN_BREEDING ((uint8_t)3)
/* spawn reason. */
#define BAMBOO_SPAWN_SPAWN_EGG ((uint8_t)4)
/* spawn reason. */
#define BAMBOO_SPAWN_CONVERSION ((uint8_t)5)
/* spawn reason. */
#define BAMBOO_SPAWN_SUMMON ((uint8_t)6)
/* spawn reason. */
#define BAMBOO_SPAWN_COMMAND ((uint8_t)7)
/* spawn reason. */
#define BAMBOO_SPAWN_DROP ((uint8_t)8)
/* spawn reason. */
#define BAMBOO_SPAWN_PROJECTILE ((uint8_t)9)
/* remove reason. */
#define BAMBOO_REMOVE_OTHER ((uint8_t)0)
/* remove reason. */
#define BAMBOO_REMOVE_DEATH ((uint8_t)1)
/* remove reason. */
#define BAMBOO_REMOVE_DESPAWN ((uint8_t)2)
/* remove reason. */
#define BAMBOO_REMOVE_BUCKET ((uint8_t)3)
/* remove reason. */
#define BAMBOO_REMOVE_MERGE ((uint8_t)4)
/* remove reason. */
#define BAMBOO_REMOVE_CONVERSION ((uint8_t)5)
/* remove reason. */
#define BAMBOO_REMOVE_COMMAND ((uint8_t)6)
/* Player state during this call. */
typedef struct BambooPlayerInfo {
    /* Player UUID. */
    BambooUuid uuid;
    /* Dimension. */
    BambooHandle dimension;
    /* X. */
    double x;
    /* Y. */
    double y;
    /* Z. */
    double z;
    /* Game mode. */
    uint8_t game_mode;
} BambooPlayerInfo;
/* Caller-owned byte buffer; len receives the required byte count. */
typedef struct BambooTextBuffer {
    /* Writable output. */
    uint8_t * ptr;
    /* Capacity. */
    size_t capacity;
    /* Required length. */
    size_t len;
} BambooTextBuffer;
/* Execute a command. */
typedef BambooStatus (*BambooCommandFn)(BambooHandle sender, BambooStr arguments, uint64_t user);
/* Run or retire a task. */
typedef BambooStatus (*BambooTaskFn)(BambooHandle player, uint64_t user);
/* Task callbacks and opaque plugin cookie. */
typedef struct BambooTask {
    /* Run. */
    BambooTaskFn call;
    /* Target retired. */
    BambooTaskFn retired;
    /* Cookie. */
    uint64_t user;
} BambooTask;
/* Register a literal command root. */
typedef BambooStatus (*BambooRegisterCommandFn)(BambooStr name, uint8_t level, BambooCommandFn call, uint64_t user);
/* Read player state. */
typedef BambooStatus (*BambooPlayerInfoFn)(BambooHandle player, BambooPlayerInfo * out);
/* Read player name. */
typedef BambooStatus (*BambooPlayerNameFn)(BambooHandle player, BambooTextBuffer * out);
/* System message; zero broadcasts. */
typedef BambooStatus (*BambooMessageFn)(BambooHandle player, BambooStr text, uint8_t json);
/* Read block state. */
typedef BambooStatus (*BambooBlockReadFn)(BambooHandle dim, BambooBlockPos pos, BambooHandle * out);
/* Set block state. */
typedef BambooStatus (*BambooBlockWriteFn)(BambooHandle dim, BambooBlockPos pos, BambooHandle state);
/* Resolve default block state. */
typedef BambooStatus (*BambooBlockFindFn)(BambooStr name, BambooHandle * out);
/* Look up block name. */
typedef BambooStatus (*BambooBlockNameFn)(BambooHandle state, BambooTextBuffer * out);
/* Read global game tick. */
typedef BambooStatus (*BambooTickFn)(int64_t * out);
/* Schedule on the master. */
typedef BambooStatus (*BambooRunGlobalFn)(uint32_t delay, BambooTask task);
/* Schedule at a chunk. */
typedef BambooStatus (*BambooRunAtFn)(BambooHandle dim, int32_t chunk_x, int32_t chunk_z, uint32_t delay, BambooTask task);
/* Schedule on a player. */
typedef BambooStatus (*BambooRunOnPlayerFn)(BambooUuid uuid, uint32_t delay, BambooTask task);
/* Food and saturation. */
typedef struct BambooFood {
    /* Food level. */
    int32_t level;
    /* Saturation. */
    float saturation;
} BambooFood;
/* Player experience. */
typedef struct BambooExperience {
    /* Level. */
    int32_t level;
    /* Total points. */
    int32_t total;
    /* Fraction of level. */
    float progress;
} BambooExperience;
/* Active status effect. */
typedef struct BambooMobEffect {
    /* Effect registry ID. */
    int32_t id;
    /* Ticks, or -1 for infinite. */
    int32_t duration;
    /* Zero-based amplifier. */
    uint8_t amplifier;
    /* Ambient flag. */
    uint8_t ambient;
    /* Show particles. */
    uint8_t particles;
    /* Show icon. */
    uint8_t icon;
} BambooMobEffect;
/* Item stack summary. */
typedef struct BambooItem {
    /* Registry ID. */
    int32_t id;
    /* Stack count. */
    int32_t count;
} BambooItem;
/* health points. */
typedef BambooStatus (*BambooHealthFn)(BambooHandle player, float * out);
/* Set health points. */
typedef BambooStatus (*BambooSetHealthFn)(BambooHandle player, float value);
/* Food and saturation. */
typedef BambooStatus (*BambooFoodFn)(BambooHandle player, BambooFood * out);
/* Set food and saturation. */
typedef BambooStatus (*BambooSetFoodFn)(BambooHandle player, BambooFood value);
/* Level, total experience and progress. */
typedef BambooStatus (*BambooExperienceFn)(BambooHandle player, BambooExperience * out);
/* Set experience. */
typedef BambooStatus (*BambooSetExperienceFn)(BambooHandle player, BambooExperience value);
/* Set game mode. */
typedef BambooStatus (*BambooSetGameModeFn)(BambooHandle player, uint8_t mode);
/* Read an active effect. */
typedef BambooStatus (*BambooEffectFn)(BambooHandle player, int32_t effect, BambooMobEffect * out);
/* Apply a status effect. */
typedef BambooStatus (*BambooAddEffectFn)(BambooHandle player, BambooMobEffect value);
/* Remove a status effect. */
typedef BambooStatus (*BambooRemoveEffectFn)(BambooHandle player, int32_t effect);
/* Disconnect a player. */
typedef BambooStatus (*BambooKickFn)(BambooHandle player, BambooStr reason);
/* Send title and subtitle. */
typedef BambooStatus (*BambooTitleFn)(BambooHandle player, BambooStr title, BambooStr subtitle);
/* Show action bar text. */
typedef BambooStatus (*BambooActionBarFn)(BambooHandle player, BambooStr message);
/* Play a sound at the player. */
typedef BambooStatus (*BambooSoundFn)(BambooHandle player, int32_t sound, float volume, float pitch);
/* Show particles at the player. */
typedef BambooStatus (*BambooParticlesFn)(BambooHandle player, BambooStr options, int32_t count);
/* Read a player inventory slot. */
typedef BambooStatus (*BambooInventorySlotFn)(BambooHandle player, int32_t slot, BambooItem * out);
/* Set a player inventory slot. */
typedef BambooStatus (*BambooSetInventorySlotFn)(BambooHandle player, int32_t slot, BambooItem value);
/* Request a teleport with arrival and retirement callbacks. */
typedef BambooStatus (*BambooRequestTeleportFn)(BambooHandle player, BambooLocation location, float yaw, float pitch, BambooTask task);
/* Motion per tick. */
typedef struct BambooVelocity {
    /* X. */
    double x;
    /* Y. */
    double y;
    /* Z. */
    double z;
} BambooVelocity;
/* Follow an entity across islands and dimensions. */
typedef BambooStatus (*BambooRunOnEntityFn)(BambooUuid uuid, uint32_t delay, BambooTask task);
/* Look up a local entity by UUID. */
typedef BambooStatus (*BambooEntityByUuidFn)(BambooUuid uuid, BambooHandle * out);
/* Look up a local entity by runtime ID. */
typedef BambooStatus (*BambooEntityByIdFn)(int32_t id, BambooHandle * out);
/* Read entity identity, type and position. */
typedef BambooStatus (*BambooEntitySubjectFn)(BambooHandle entity, BambooEntitySubject * out);
/* Read entity velocity. */
typedef BambooStatus (*BambooEntityVelocityFn)(BambooHandle entity, BambooVelocity * out);
/* Set entity velocity. */
typedef BambooStatus (*BambooSetEntityVelocityFn)(BambooHandle entity, BambooVelocity value);
/* Move an entity within its island. */
typedef BambooStatus (*BambooSetEntityPositionFn)(BambooHandle entity, BambooLocation location);
/* Convert the type of a local entity. */
typedef BambooStatus (*BambooSetEntityTypeFn)(BambooHandle entity, int32_t kind);
/* Read a living entity's health. */
typedef BambooStatus (*BambooEntityHealthFn)(BambooHandle entity, float * out);
/* Set a living entity's health. */
typedef BambooStatus (*BambooSetEntityHealthFn)(BambooHandle entity, float value);
/* Read the custom name as a JSON text component. */
typedef BambooStatus (*BambooEntityNameFn)(BambooHandle entity, BambooTextBuffer * out);
/* Set a JSON text component or clear it with an empty string. */
typedef BambooStatus (*BambooSetEntityNameFn)(BambooHandle entity, BambooStr value);
/* Read the tags as a JSON array of strings. */
typedef BambooStatus (*BambooEntityTagsFn)(BambooHandle entity, BambooTextBuffer * out);
/* Add or remove a tag. */
typedef BambooStatus (*BambooSetEntityTagFn)(BambooHandle entity, BambooStr name, uint8_t present);
/* Spawn an entity on this island. */
typedef BambooStatus (*BambooSpawnEntityFn)(int32_t kind, BambooLocation location, BambooHandle * out);
/* Permanently remove a local entity. */
typedef BambooStatus (*BambooRemoveEntityFn)(BambooHandle entity);
/* Mount a vehicle or dismount with a zero vehicle. */
typedef BambooStatus (*BambooRideEntityFn)(BambooHandle entity, BambooHandle vehicle);
/* Draw from this plugin's island random stream. */
typedef BambooStatus (*BambooIslandRandomFn)(uint64_t * out);
/* Read a slot from this plugin's island storage. */
typedef BambooStatus (*BambooIslandValueFn)(uint64_t slot, BambooTextBuffer * out);
/* Write a slot in this plugin's island storage. */
typedef BambooStatus (*BambooSetIslandValueFn)(uint64_t slot, BambooStr value);
/* Persistent target kind. */
#define BAMBOO_DATA_PLAYER ((uint8_t)1)
/* Persistent target kind. */
#define BAMBOO_DATA_ENTITY ((uint8_t)2)
/* Persistent target kind. */
#define BAMBOO_DATA_CHUNK ((uint8_t)3)
/* Persistent target kind. */
#define BAMBOO_DATA_BLOCK_ENTITY ((uint8_t)4)
/* Persistent target kind. */
#define BAMBOO_DATA_ITEM ((uint8_t)5)
/* Copy an inventory, container or mob equipment slot. */
typedef BambooStatus (*BambooItemFromSlotFn)(BambooDataTarget target, int32_t slot, BambooHandle * out);
/* Overwrite an inventory, container or mob equipment slot. */
typedef BambooStatus (*BambooItemToSlotFn)(BambooDataTarget target, int32_t slot, BambooHandle item);
/* Create a stack. */
typedef BambooStatus (*BambooItemNewFn)(BambooItem value, BambooHandle * out);
/* Read stack kind and count. */
typedef BambooStatus (*BambooItemInfoFn)(BambooHandle item, BambooItem * out);
/* Set stack count. */
typedef BambooStatus (*BambooItemCountFn)(BambooHandle item, int32_t count);
/* Encode archive NBT. */
typedef BambooStatus (*BambooItemEncodeFn)(BambooHandle item, BambooTextBuffer * out);
/* Decode archive NBT. */
typedef BambooStatus (*BambooItemDecodeFn)(BambooBytes bytes, BambooHandle * out);
/* Read a component, using JSON for name and lore. */
typedef BambooStatus (*BambooItemComponentFn)(BambooHandle item, BambooStr name, BambooTextBuffer * out);
/* Set a component or remove it with an empty span. */
typedef BambooStatus (*BambooSetItemComponentFn)(BambooHandle item, BambooStr name, BambooBytes bytes);
/* Read a typed persistent value. */
typedef BambooStatus (*BambooPersistentGetFn)(BambooDataTarget target, BambooStr key, uint8_t kind, BambooTextBuffer * out);
/* Write a typed persistent value. */
typedef BambooStatus (*BambooPersistentSetFn)(BambooDataTarget target, BambooStr key, uint8_t kind, BambooBytes bytes);
/* Remove a plugin key. */
typedef BambooStatus (*BambooPersistentRemoveFn)(BambooDataTarget target, BambooStr key);
/* Test a plugin key. */
typedef BambooStatus (*BambooPersistentHasFn)(BambooDataTarget target, BambooStr key, uint8_t * out);
/* List plugin keys as a JSON array. */
typedef BambooStatus (*BambooPersistentKeysFn)(BambooDataTarget target, BambooTextBuffer * out);
/* ChunkDelivered / ChunkDelivered. */
#define BAMBOO_CHUNK_DELIVERED ((uint16_t)32)
/* ChunkDelivered / ChunkDelivered. */
typedef struct BambooChunkDelivered {
    /* Event header. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Island that took the column. */
    uint32_t island;
    /* Chunk X. */
    int32_t x;
    /* Chunk Z. */
    int32_t z;
    /* Delivery generation. */
    uint64_t generation;
} BambooChunkDelivered;
/* ChunkReclaimed / ChunkReclaimed. */
#define BAMBOO_CHUNK_RECLAIMED ((uint16_t)33)
/* ChunkReclaimed / ChunkReclaimed. */
typedef struct BambooChunkReclaimed {
    /* Event header. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Island that returned the column. */
    uint32_t island;
    /* Chunk X. */
    int32_t x;
    /* Chunk Z. */
    int32_t z;
    /* Reclaim generation. */
    uint64_t generation;
} BambooChunkReclaimed;
/* WeatherChange / WeatherChange. */
#define BAMBOO_WEATHER_CHANGE ((uint16_t)34)
/* WeatherChange / WeatherChange. */
typedef struct BambooWeatherChange {
    /* Event header. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Previous weather. */
    uint8_t previous;
    /* Current weather. */
    uint8_t weather;
} BambooWeatherChange;
/* TimeJump / TimeJump. */
#define BAMBOO_TIME_JUMP ((uint16_t)35)
/* TimeJump / TimeJump. */
typedef struct BambooTimeJump {
    /* Event header. */
    BambooEventHeader header;
    /* Clock dimension. */
    BambooHandle dimension;
    /* Previous total clock ticks. */
    int64_t previous;
    /* New total clock ticks. */
    int64_t time;
} BambooTimeJump;
/* WorldSave / WorldSave. */
#define BAMBOO_WORLD_SAVE ((uint16_t)36)
/* WorldSave / WorldSave. */
typedef struct BambooWorldSave {
    /* Event header. */
    BambooEventHeader header;
    /* Game tick. */
    int64_t game_tick;
    /* SAVE_* reason. */
    uint8_t reason;
    /* Explicit flush flag. */
    uint8_t flush;
} BambooWorldSave;
/* DatapackReload / DatapackReload. */
#define BAMBOO_DATAPACK_RELOAD ((uint16_t)37)
/* DatapackReload / DatapackReload. */
typedef struct BambooDatapackReload {
    /* Event header. */
    BambooEventHeader header;
    /* Previous pack generation. */
    uint64_t previous;
    /* Current pack generation. */
    uint64_t generation;
} BambooDatapackReload;
/* WEATHER_CLEAR / WEATHER_CLEAR. */
#define BAMBOO_WEATHER_CLEAR ((uint8_t)0)
/* WEATHER_RAIN / WEATHER_RAIN. */
#define BAMBOO_WEATHER_RAIN ((uint8_t)1)
/* WEATHER_THUNDER / WEATHER_THUNDER. */
#define BAMBOO_WEATHER_THUNDER ((uint8_t)2)
/* SAVE_AUTO / SAVE_AUTO. */
#define BAMBOO_SAVE_AUTO ((uint8_t)0)
/* SAVE_COMMAND / SAVE_COMMAND. */
#define BAMBOO_SAVE_COMMAND ((uint8_t)1)
/* SAVE_SHUTDOWN / SAVE_SHUTDOWN. */
#define BAMBOO_SAVE_SHUTDOWN ((uint8_t)2)
/* Caller-owned binary output buffer. */
typedef struct BambooByteBuffer {
    /* Writable output. */
    uint8_t * ptr;
    /* Capacity. */
    size_t capacity;
    /* Required byte count. */
    size_t len;
} BambooByteBuffer;
/* Non-air blocks. */
#define BAMBOO_HEIGHT_WORLD_SURFACE ((uint8_t)0)
/* Motion-blocking blocks. */
#define BAMBOO_HEIGHT_OCEAN_FLOOR ((uint8_t)1)
/* Motion-blocking blocks and fluids. */
#define BAMBOO_HEIGHT_MOTION_BLOCKING ((uint8_t)2)
/* Motion-blocking blocks except leaves, and fluids. */
#define BAMBOO_HEIGHT_MOTION_BLOCKING_NO_LEAVES ((uint8_t)3)
/* Read an unnamed NBT compound, including its type byte. */
typedef BambooStatus (*BambooReadBlockEntityFn)(BambooHandle dim, BambooBlockPos pos, BambooByteBuffer * out);
/* Write an unnamed NBT compound. */
typedef BambooStatus (*BambooWriteBlockEntityFn)(BambooHandle dim, BambooBlockPos pos, BambooBytes value);
/* Read one slot of a block container. */
typedef BambooStatus (*BambooContainerSlotFn)(BambooHandle dim, BambooBlockPos pos, int32_t slot, BambooItem * out);
/* Write one slot of a block container. */
typedef BambooStatus (*BambooSetContainerSlotFn)(BambooHandle dim, BambooBlockPos pos, int32_t slot, BambooItem value);
/* Read the biome registry ID. */
typedef BambooStatus (*BambooBiomeFn)(BambooHandle dim, BambooBlockPos pos, uint32_t * out);
/* Read the first free Y of a heightmap. */
typedef BambooStatus (*BambooHeightmapFn)(BambooHandle dim, int32_t x, int32_t z, uint8_t kind, int32_t * out);
/* Command Sender. */
#define BAMBOO_COMMAND_SENDER ((uint8_t)0)
/* Command World. */
#define BAMBOO_COMMAND_WORLD ((uint8_t)1)
/* Arg Literal. */
#define BAMBOO_ARG_LITERAL ((uint8_t)0)
/* Arg Bool. */
#define BAMBOO_ARG_BOOL ((uint8_t)1)
/* Arg Integer. */
#define BAMBOO_ARG_INTEGER ((uint8_t)2)
/* Arg Long. */
#define BAMBOO_ARG_LONG ((uint8_t)3)
/* Arg Float. */
#define BAMBOO_ARG_FLOAT ((uint8_t)4)
/* Arg Double. */
#define BAMBOO_ARG_DOUBLE ((uint8_t)5)
/* Arg Word. */
#define BAMBOO_ARG_WORD ((uint8_t)6)
/* Arg Quoted. */
#define BAMBOO_ARG_QUOTED ((uint8_t)7)
/* Arg Greedy. */
#define BAMBOO_ARG_GREEDY ((uint8_t)8)
/* Arg Block Pos. */
#define BAMBOO_ARG_BLOCK_POS ((uint8_t)9)
/* Arg Entity. */
#define BAMBOO_ARG_ENTITY ((uint8_t)10)
/* Arg Player. */
#define BAMBOO_ARG_PLAYER ((uint8_t)11)
/* Arg Vec3. */
#define BAMBOO_ARG_VEC3 ((uint8_t)12)
/* Arg Identifier. */
#define BAMBOO_ARG_IDENTIFIER ((uint8_t)13)
/* Select Single. */
#define BAMBOO_SELECT_SINGLE ((uint8_t)1)
/* Target Player. */
#define BAMBOO_TARGET_PLAYER ((uint8_t)1)
/* Root has no parent. */
#define BAMBOO_COMMAND_ROOT ((uint32_t)4294967295)
/* Resolved selector target. */
typedef struct BambooCommandTarget {
    /* Runtime handle. */
    BambooHandle handle;
    /* Dimension. */
    BambooHandle dimension;
    /* TARGET_PLAYER identifies a player. */
    uint8_t flags;
} BambooCommandTarget;
/* Parsed argument with kind selecting the readable fields. */
typedef struct BambooCommandArgument {
    /* Parameter name. */
    BambooStr name;
    /* ARG_* kind. */
    uint8_t kind;
    /* Boolean and integer value. */
    int64_t integer;
    /* Floating-point value. */
    double number;
    /* String value. */
    BambooStr text;
    /* Resolved coordinates. */
    BambooLocation location;
    /* Resolved selector array. */
    const BambooCommandTarget * targets;
    /* Target count. */
    size_t target_count;
} BambooCommandArgument;
/* Call-scoped argument view. */
typedef struct BambooCommandArguments {
    /* Argument array. */
    const BambooCommandArgument * ptr;
    /* Argument count. */
    size_t len;
} BambooCommandArguments;
/* Execute a parsed command. */
typedef BambooStatus (*BambooParsedCommandFn)(BambooHandle sender, BambooCommandArguments arguments, uint64_t user);
/* Snapshot of one suggestion request. */
typedef struct BambooSuggestionRequest {
    /* Player name. */
    BambooStr player;
    /* Player UUID. */
    BambooUuid uuid;
    /* Player permission level. */
    uint8_t level;
    /* Full input. */
    BambooStr input;
    /* Cursor in UTF-16 code units. */
    uint32_t cursor;
    /* Text to replace. */
    BambooStr remaining;
    /* Arguments parsed so far. */
    BambooCommandArguments arguments;
} BambooSuggestionRequest;
/* Append one value during the callback. */
typedef BambooStatus (*BambooSuggestionAddFn)(uint8_t * output, BambooStr text);
/* Compute suggestions from a snapshot. */
typedef BambooStatus (*BambooSuggestionFn)(const BambooSuggestionRequest * request, BambooSuggestionAddFn add, uint8_t * output, uint64_t user);
/* Parents precede children and the root is a literal. */
typedef struct BambooCommandTreeNode {
    /* Parent index or COMMAND_ROOT. */
    uint32_t parent;
    /* Literal or argument name. */
    BambooStr name;
    /* ARG_* kind. */
    uint8_t kind;
    /* Minimum permission. */
    uint8_t level;
    /* SELECT_SINGLE for entity selectors. */
    uint8_t flags;
    /* Lower bound, encoded as bits for floats. */
    int64_t min;
    /* Upper bound, encoded as bits for floats. */
    int64_t max;
    /* Entry for an executable node. */
    BambooParsedCommandFn execute;
    /* Custom suggestion entry for an argument. */
    BambooSuggestionFn suggest;
    /* Execution cookie. */
    uint64_t user;
    /* Suggestion cookie. */
    uint64_t suggest_user;
} BambooCommandTreeNode;
/* Register one command tree. */
typedef BambooStatus (*BambooRegisterCommandTreeFn)(uint8_t scope, const BambooCommandTreeNode * nodes, size_t count);
/* Schedule an exclusive task. */
typedef BambooStatus (*BambooRunExclusiveFn)(uint32_t delay, BambooTask task);
/* Counts available in exclusive world access. */
typedef struct BambooWorldStats {
    /* Online players. */
    uint64_t players;
    /* Non-player entities. */
    uint64_t entities;
    /* Delivered chunks. */
    uint64_t chunks;
} BambooWorldStats;
/* Acquire a plugin-owned load ticket. */
typedef BambooStatus (*BambooAcquireChunkTicketFn)(BambooHandle dim, int32_t chunk_x, int32_t chunk_z, BambooHandle * out);
/* Release one of this plugin's tickets. */
typedef BambooStatus (*BambooReleaseChunkTicketFn)(BambooHandle ticket);
/* Count the exclusively borrowed world. */
typedef BambooStatus (*BambooWorldStatsFn)(BambooWorldStats * out);
/* Cancel chat and resend it as a system message. */
typedef BambooStatus (*BambooChatReplaceFn)(BambooStr content, uint8_t json);
/* Decorate the body with a synced chat type and display components. */
typedef BambooStatus (*BambooChatDecorateFn)(BambooStr chat_type, BambooStr sender_json, BambooStr target_json);
/* Objective. */
#define BAMBOO_SCORE_READ_OBJECTIVE ((uint8_t)0)
/* Score. */
#define BAMBOO_SCORE_READ_SCORE ((uint8_t)1)
/* Display slot. */
#define BAMBOO_SCORE_READ_DISPLAY ((uint8_t)2)
/* Team. */
#define BAMBOO_SCORE_READ_TEAM ((uint8_t)3)
/* Team membership. */
#define BAMBOO_SCORE_READ_MEMBERSHIP ((uint8_t)4)
/* Add an objective. */
#define BAMBOO_SCORE_OBJECTIVE_ADD ((uint8_t)0)
/* Remove an objective. */
#define BAMBOO_SCORE_OBJECTIVE_REMOVE ((uint8_t)1)
/* Set an objective title. */
#define BAMBOO_SCORE_OBJECTIVE_TITLE ((uint8_t)2)
/* Set a score. */
#define BAMBOO_SCORE_SET ((uint8_t)3)
/* Reset a score. */
#define BAMBOO_SCORE_RESET ((uint8_t)4)
/* Set a display slot. */
#define BAMBOO_SCORE_DISPLAY ((uint8_t)5)
/* Add a team. */
#define BAMBOO_TEAM_ADD ((uint8_t)6)
/* Remove a team. */
#define BAMBOO_TEAM_REMOVE ((uint8_t)7)
/* Join a team. */
#define BAMBOO_TEAM_JOIN ((uint8_t)8)
/* Leave a team. */
#define BAMBOO_TEAM_LEAVE ((uint8_t)9)
/* Set a team title. */
#define BAMBOO_TEAM_TITLE ((uint8_t)10)
/* Set a team prefix. */
#define BAMBOO_TEAM_PREFIX ((uint8_t)11)
/* Set a team suffix. */
#define BAMBOO_TEAM_SUFFIX ((uint8_t)12)
/* Set a team color. */
#define BAMBOO_TEAM_COLOR ((uint8_t)13)
/* Set friendly fire. */
#define BAMBOO_TEAM_FRIENDLY_FIRE ((uint8_t)14)
/* Set name tag visibility. */
#define BAMBOO_TEAM_VISIBILITY ((uint8_t)15)
/* Read scoreboard snapshot data as JSON. */
typedef BambooStatus (*BambooScoreboardReadFn)(uint8_t query, BambooStr id, BambooStr argument, uint8_t slot, BambooTextBuffer * out);
/* Queue a scoreboard write. */
typedef BambooStatus (*BambooScoreboardWriteFn)(uint8_t operation, BambooStr id, BambooStr argument, int32_t number, BambooStr component);
/* Set one player's tab header and footer. */
typedef BambooStatus (*BambooTabHeaderFooterFn)(BambooHandle player, BambooStr header, BambooStr footer);
/* Set or clear a player's tab display name. */
typedef BambooStatus (*BambooTabDisplayNameFn)(BambooHandle player, BambooStr name);
/* Create. */
#define BAMBOO_BOSS_CREATE ((uint8_t)0)
/* Remove. */
#define BAMBOO_BOSS_REMOVE ((uint8_t)1)
/* Title. */
#define BAMBOO_BOSS_TITLE ((uint8_t)2)
/* Progress. */
#define BAMBOO_BOSS_PROGRESS ((uint8_t)3)
/* Color. */
#define BAMBOO_BOSS_COLOR ((uint8_t)4)
/* Overlay. */
#define BAMBOO_BOSS_STYLE ((uint8_t)5)
/* Add a viewer. */
#define BAMBOO_BOSS_ADD_VIEWER ((uint8_t)6)
/* Remove a viewer. */
#define BAMBOO_BOSS_REMOVE_VIEWER ((uint8_t)7)
/* Read an owned boss bar snapshot. */
typedef BambooStatus (*BambooBossBarReadFn)(BambooStr id, BambooTextBuffer * out);
/* Queue a change to an owned boss bar. */
typedef BambooStatus (*BambooBossBarWriteFn)(uint8_t operation, BambooStr id, uint32_t value, BambooHandle player, BambooStr title);
/* Decorate this chat using an inline type definition. */
typedef BambooStatus (*BambooChatDecorateInlineFn)(BambooStr definition, BambooStr sender, BambooStr target);
/* Online player in a permission check. */
typedef struct BambooPermissionSubject {
    /* Player handle. */
    BambooHandle player;
    /* Player UUID. */
    BambooUuid uuid;
    /* Player name. */
    BambooStr name;
    /* OP permission level. */
    uint8_t level;
    /* Player's dimension, since 1.4. */
    BambooHandle dimension;
} BambooPermissionSubject;
/* Check a node and return 0, 1 or, since 1.4, PERMISSION_DEFAULT. */
typedef BambooStatus (*BambooPermissionProviderFn)(const BambooPermissionSubject * subject, BambooStr node, uint64_t user, uint8_t * out);
/* Register a node's default minimum level. */
typedef BambooStatus (*BambooPermissionNodeFn)(BambooStr node, uint8_t level);
/* Register the sole provider. */
typedef BambooStatus (*BambooRegisterPermissionProviderFn)(BambooPermissionProviderFn provider, uint64_t user);
/* Query an online player's permission. */
typedef BambooStatus (*BambooHasPermissionFn)(BambooHandle player, BambooStr node, uint8_t * out);
/* Register a command tree with named or OP permissions. */
typedef BambooStatus (*BambooRegisterPermissionTreeFn)(uint8_t scope, const BambooCommandTreeNode * nodes, const BambooStr * names, size_t count);
/* Register a messaging channel. */
typedef BambooStatus (*BambooRegisterChannelFn)(BambooStr channel);
/* Send a channel payload. */
typedef BambooStatus (*BambooSendPayloadFn)(BambooHandle player, BambooStr channel, BambooBytes data);
/* Query peer registration. */
typedef BambooStatus (*BambooPlayerChannelFn)(BambooHandle player, BambooStr channel, uint8_t * out);
/* Schedule background work. */
typedef BambooStatus (*BambooRunAsyncFn)(BambooTask task);
typedef BambooStatus (*BambooEventBlocksFn)(BambooBlockPos * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooSetEventBlocksFn)(const BambooBlockPos * blocks, uint32_t count);
typedef BambooStatus (*BambooEventAmountFn)(int32_t * out);
typedef BambooStatus (*BambooSetEventAmountFn)(int32_t value);
typedef BambooStatus (*BambooEventItemsFn)(BambooItem * out, uint32_t capacity, uint32_t * count);
typedef BambooStatus (*BambooSetEventItemsFn)(const BambooItem * items, uint32_t count);
/* REGISTRY ITEM. */
#define BAMBOO_REGISTRY_ITEM ((uint8_t)1)
/* REGISTRY BLOCK. */
#define BAMBOO_REGISTRY_BLOCK ((uint8_t)2)
/* REGISTRY ENTITY_TYPE. */
#define BAMBOO_REGISTRY_ENTITY_TYPE ((uint8_t)3)
/* REGISTRY EFFECT. */
#define BAMBOO_REGISTRY_EFFECT ((uint8_t)4)
/* REGISTRY SOUND. */
#define BAMBOO_REGISTRY_SOUND ((uint8_t)5)
/* REGISTRY BIOME. */
#define BAMBOO_REGISTRY_BIOME ((uint8_t)6)
/* CONTEXT GLOBAL. */
#define BAMBOO_CONTEXT_GLOBAL ((uint8_t)1)
/* CONTEXT ISLAND. */
#define BAMBOO_CONTEXT_ISLAND ((uint8_t)2)
/* CONTEXT WORLD. */
#define BAMBOO_CONTEXT_WORLD ((uint8_t)3)
/* CONTEXT SUBJECT. */
#define BAMBOO_CONTEXT_SUBJECT ((uint8_t)4)
/* CONTEXT ENTITY. */
#define BAMBOO_CONTEXT_ENTITY ((uint8_t)5)
/* CONTEXT BLOCKS. */
#define BAMBOO_CONTEXT_BLOCKS ((uint8_t)6)
/* CONTEXT PLACING. */
#define BAMBOO_CONTEXT_PLACING ((uint8_t)7)
/* Integer box, inclusive min and exclusive max. */
typedef struct BambooArea {
    BambooHandle dimension;
    BambooBlockPos min;
    BambooBlockPos max;
} BambooArea;
/* Stack copy handles, zero denotes empty. */
typedef struct BambooSlotEdit {
    BambooHandle expected;
    BambooHandle replacement;
    int32_t slot;
} BambooSlotEdit;
/* Current callback borrow kind. */
typedef BambooStatus (*BambooContextKindFn)(uint8_t * out);
/* Loaded and owned by this callback. */
typedef BambooStatus (*BambooOwnsChunkFn)(BambooHandle dimension, int32_t x, int32_t z, uint8_t * out);
/* Owned players inside the box in ID order. */
typedef BambooStatus (*BambooPlayersInFn)(BambooArea area, BambooHandle * out, uint32_t capacity, uint32_t * count);
/* Resolve a namespaced registry key. */
typedef BambooStatus (*BambooRegistryIdFn)(uint8_t kind, BambooStr key, int32_t * out);
/* Get the namespaced registry key. */
typedef BambooStatus (*BambooRegistryKeyFn)(uint8_t kind, int32_t id, BambooTextBuffer * out);
/* Test membership in the active world tag. */
typedef BambooStatus (*BambooInTagFn)(uint8_t kind, int32_t id, BambooStr tag, uint8_t * out);
/* Parse a block state with optional properties. */
typedef BambooStatus (*BambooParseStateFn)(BambooStr input, BambooHandle * out);
/* Canonical full block state. */
typedef BambooStatus (*BambooFormatStateFn)(BambooHandle state, BambooTextBuffer * out);
/* Read y,z,x order with UINT64_MAX for missing cells. */
typedef BambooStatus (*BambooSnapshotBlocksFn)(BambooArea area, BambooHandle * out, uint32_t capacity, uint32_t * count);
/* Compare callback-owned stacks. */
typedef BambooStatus (*BambooItemMatchesFn)(BambooHandle a, BambooHandle b, uint8_t ignore_count, uint8_t * out);
/* Atomic batch, -1 on success or the conflicting slot. */
typedef BambooStatus (*BambooCommitSlotsFn)(BambooDataTarget target, const BambooSlotEdit * edits, uint32_t count, int32_t * conflict);
/* Global. */
#define BAMBOO_TASK_GLOBAL ((uint8_t)1)
/* Chunk. */
#define BAMBOO_TASK_CHUNK ((uint8_t)2)
/* Player UUID. */
#define BAMBOO_TASK_PLAYER ((uint8_t)3)
/* Entity UUID. */
#define BAMBOO_TASK_ENTITY ((uint8_t)4)
/* Minimum delay one tick, zero period means once. */
typedef struct BambooTaskPlan {
    BambooHandle dimension;
    BambooUuid uuid;
    int32_t chunk_x;
    int32_t chunk_z;
    uint32_t delay;
    uint32_t period;
    uint8_t kind;
} BambooTaskPlan;
/* Return a plugin-owned task ID. */
typedef BambooStatus (*BambooScheduleFn)(BambooTaskPlan plan, BambooTask task, BambooHandle * out);
/* Stop future calls without interrupting a running callback. */
typedef BambooStatus (*BambooCancelTaskFn)(BambooHandle id, uint8_t * cancelled);
/* Show an inline dialog to one owned player. */
typedef BambooStatus (*BambooShowDialogFn)(BambooHandle player, BambooStr json);
/* Whether vanilla AI is enabled. */
typedef BambooStatus (*BambooEntityAiFn)(BambooHandle entity, uint8_t * enabled);
/* Toggle vanilla AI on one mob. */
typedef BambooStatus (*BambooSetEntityAiFn)(BambooHandle entity, uint8_t enabled);
/* Open a read-only chest with zero for empty slots. */
typedef BambooStatus (*BambooOpenChestFn)(BambooHandle player, BambooStr title, const BambooHandle * slots, uint32_t count, uint64_t user, int32_t * out);
/* Look up the caller's chest token. */
typedef BambooStatus (*BambooChestUserFn)(BambooHandle player, int32_t container, uint64_t * out);
/* Complete a chest click; an empty command just closes. */
typedef BambooStatus (*BambooFinishChestFn)(BambooHandle player, int32_t container, BambooStr command);
/* No live target. */
#define BAMBOO_ATTACK_TARGET_NONE ((uint8_t)0)
/* Player target. */
#define BAMBOO_ATTACK_TARGET_PLAYER ((uint8_t)1)
/* Non-player mob target. */
#define BAMBOO_ATTACK_TARGET_MOB ((uint8_t)2)
/* Snapshot of a live attack target. */
typedef struct BambooAttackTarget {
    /* Runtime handle or zero for no target. */
    BambooHandle entity;
    /* Persistent identity of the target. */
    BambooUuid uuid;
    /* One of ATTACK_TARGET_NONE, ATTACK_TARGET_PLAYER, ATTACK_TARGET_MOB. */
    uint8_t kind;
} BambooAttackTarget;
/* Read a regular zombie's current target. */
typedef BambooStatus (*BambooEntityTargetFn)(BambooHandle entity, BambooAttackTarget * out);
/* Request a cancellable target change by UUID. */
typedef BambooStatus (*BambooSetEntityTargetFn)(BambooHandle entity, BambooUuid target);
/* Request a cancellable clear. */
typedef BambooStatus (*BambooClearEntityTargetFn)(BambooHandle entity);
/* Match all non-player entity types. */
#define BAMBOO_ENTITY_TYPE_ANY ((int32_t)-1)
/* Copy non-player subjects in handle order. Use ENTITY_TYPE_ANY or an entity registry ID. */
typedef BambooStatus (*BambooEntitiesInFn)(BambooArea area, int32_t entity_type, BambooEntitySubject * out, uint32_t capacity, uint32_t * count);
/* First unobstructed entity intersection on a segment. */
typedef struct BambooEntityHit {
    /* Zero subject handle on a miss. */
    BambooEntitySubject subject;
    /* Intersection point in world coordinates. */
    BambooLocation point;
    /* Distance from the origin in blocks. */
    double distance;
} BambooEntityHit;
/* Trace at most 64 blocks, excluding one handle or zero for none. */
typedef BambooStatus (*BambooRaycastEntityFn)(BambooLocation from, BambooLocation to, BambooHandle exclude, BambooEntityHit * out);
/* Attributes. */
#define BAMBOO_REGISTRY_ATTRIBUTE ((uint8_t)7)
/* Damage types. */
#define BAMBOO_REGISTRY_DAMAGE_TYPE ((uint8_t)8)
/* Flat addition. */
#define BAMBOO_MODIFIER_ADD ((uint8_t)0)
/* Add a fraction of the base. */
#define BAMBOO_MODIFIER_MULTIPLY_BASE ((uint8_t)1)
/* Multiply the total by one plus the amount. */
#define BAMBOO_MODIFIER_MULTIPLY_TOTAL ((uint8_t)2)
/* Mob flag persistent. */
#define BAMBOO_MOB_PERSISTENT ((uint32_t)1)
/* Mob flag can_pick_up_loot. */
#define BAMBOO_MOB_CAN_PICK_UP_LOOT ((uint32_t)2)
/* Mob flag silent. */
#define BAMBOO_MOB_SILENT ((uint32_t)4)
/* Mob flag no_gravity. */
#define BAMBOO_MOB_NO_GRAVITY ((uint32_t)8)
/* Mob flag invulnerable. */
#define BAMBOO_MOB_INVULNERABLE ((uint32_t)16)
/* Mob flag glowing. */
#define BAMBOO_MOB_GLOWING ((uint32_t)32)
/* Equipment slot main_hand. */
#define BAMBOO_EQUIP_MAIN_HAND ((int32_t)98)
/* Equipment slot off_hand. */
#define BAMBOO_EQUIP_OFF_HAND ((int32_t)99)
/* Equipment slot feet. */
#define BAMBOO_EQUIP_FEET ((int32_t)100)
/* Equipment slot legs. */
#define BAMBOO_EQUIP_LEGS ((int32_t)101)
/* Equipment slot chest. */
#define BAMBOO_EQUIP_CHEST ((int32_t)102)
/* Equipment slot head. */
#define BAMBOO_EQUIP_HEAD ((int32_t)103)
/* Equipment slot body. */
#define BAMBOO_EQUIP_BODY ((int32_t)105)
/* Equipment slot saddle. */
#define BAMBOO_EQUIP_SADDLE ((int32_t)106)
/* Living attribute snapshot. */
typedef struct BambooAttributeInfo {
    /* Base. */
    double base;
    /* Effective value. */
    double value;
    /* Default base. */
    double default_base;
    /* Minimum. */
    double min;
    /* Maximum. */
    double max;
    /* Modifier count. */
    uint32_t modifiers;
} BambooAttributeInfo;
/* Attribute modifier. */
typedef struct BambooAttributeModifier {
    /* Amount or factor. */
    double amount;
    /* Operation. */
    uint8_t operation;
} BambooAttributeModifier;
/* Current bounding box in world coordinates. */
typedef struct BambooEntityBounds {
    /* min x / min x. */
    double min_x;
    /* min y / min y. */
    double min_y;
    /* min z / min z. */
    double min_z;
    /* max x / max x. */
    double max_x;
    /* max y / max y. */
    double max_y;
    /* max z / max z. */
    double max_z;
} BambooEntityBounds;
/* Damage source for the active hurt callback. */
typedef struct BambooDamageInfo {
    /* Damage type ID. */
    int32_t damage_type;
    /* Causing entity or zero. */
    BambooHandle attacker;
    /* Direct entity or zero. */
    BambooHandle direct;
    /* Causing UUID or zero. */
    BambooUuid attacker_uuid;
    /* Original amount. */
    float original;
    /* Caused by a player. */
    uint8_t attacker_is_player;
    /* Editable damage path. */
    uint8_t editable;
} BambooDamageInfo;
/* Read base, effective value, default, bounds and modifier count. */
typedef BambooStatus (*BambooAttributeFn)(BambooDataTarget target, int32_t attribute, BambooAttributeInfo * out);
/* Set the persistent base value. */
typedef BambooStatus (*BambooSetAttributeBaseFn)(BambooDataTarget target, int32_t attribute, double base);
/* Restore the default base without removing modifiers. */
typedef BambooStatus (*BambooResetAttributeBaseFn)(BambooDataTarget target, int32_t attribute);
/* Read a temporary modifier owned by this plugin. */
typedef BambooStatus (*BambooAttributeModifierFn)(BambooDataTarget target, int32_t attribute, BambooStr key, BambooAttributeModifier * out);
/* Upsert an owned transient modifier. */
typedef BambooStatus (*BambooSetAttributeModifierFn)(BambooDataTarget target, int32_t attribute, BambooStr key, BambooAttributeModifier modifier);
/* Remove one owned transient modifier. */
typedef BambooStatus (*BambooRemoveAttributeModifierFn)(BambooDataTarget target, int32_t attribute, BambooStr key);
/* Clear owned modifiers on one attribute and return the count. */
typedef BambooStatus (*BambooClearAttributeModifiersFn)(BambooDataTarget target, int32_t attribute, uint32_t * out);
/* Read a mob equipment drop chance. */
typedef BambooStatus (*BambooEquipmentDropChanceFn)(BambooHandle entity, int32_t slot, float * out);
/* Set a mob equipment drop chance. */
typedef BambooStatus (*BambooSetEquipmentDropChanceFn)(BambooHandle entity, int32_t slot, float chance);
/* Reset the slot to the vanilla default. */
typedef BambooStatus (*BambooResetEquipmentDropChanceFn)(BambooHandle entity, int32_t slot);
/* Read the mob behavior bit mask. */
typedef BambooStatus (*BambooMobFlagsFn)(BambooHandle entity, uint32_t * out);
/* Set one mob behavior flag. */
typedef BambooStatus (*BambooSetMobFlagFn)(BambooHandle entity, uint32_t flag, uint8_t enabled);
/* Read air supply. */
typedef BambooStatus (*BambooAirSupplyFn)(BambooDataTarget target, int32_t * out);
/* Set air supply. */
typedef BambooStatus (*BambooSetAirSupplyFn)(BambooDataTarget target, int32_t value);
/* Read frozen ticks. */
typedef BambooStatus (*BambooFreezeTicksFn)(BambooDataTarget target, int32_t * out);
/* Set frozen ticks. */
typedef BambooStatus (*BambooSetFreezeTicksFn)(BambooDataTarget target, int32_t value);
/* Read fire ticks. */
typedef BambooStatus (*BambooFireTicksFn)(BambooDataTarget target, int32_t * out);
/* Set fire ticks. */
typedef BambooStatus (*BambooSetFireTicksFn)(BambooDataTarget target, int32_t value);
/* Read damage cooldown. */
typedef BambooStatus (*BambooDamageCooldownFn)(BambooDataTarget target, int32_t * out);
/* Set damage cooldown. */
typedef BambooStatus (*BambooSetDamageCooldownFn)(BambooDataTarget target, int32_t value);
/* Read absorption. */
typedef BambooStatus (*BambooAbsorptionFn)(BambooDataTarget target, float * out);
/* Set absorption. */
typedef BambooStatus (*BambooSetAbsorptionFn)(BambooDataTarget target, float value);
/* Read fall distance. */
typedef BambooStatus (*BambooFallDistanceFn)(BambooDataTarget target, double * out);
/* Set fall distance. */
typedef BambooStatus (*BambooSetFallDistanceFn)(BambooDataTarget target, double value);
/* Check whether the target is grounded. */
typedef BambooStatus (*BambooIsGroundedFn)(BambooDataTarget target, uint8_t * out);
/* Read remaining hurt animation ticks. */
typedef BambooStatus (*BambooHurtTicksFn)(BambooDataTarget target, int32_t * out);
/* Read the last damage used by the cooldown check. */
typedef BambooStatus (*BambooLastDamageFn)(BambooDataTarget target, float * out);
/* Read eye coordinates. */
typedef BambooStatus (*BambooEyeLocationFn)(BambooDataTarget target, BambooLocation * out);
/* Read world-space bounds. */
typedef BambooStatus (*BambooEntityBoundsFn)(BambooDataTarget target, BambooEntityBounds * out);
/* Read player food exhaustion. */
typedef BambooStatus (*BambooPlayerExhaustionFn)(BambooHandle player, float * out);
/* Set player food exhaustion. */
typedef BambooStatus (*BambooSetPlayerExhaustionFn)(BambooHandle player, float value);
/* Read current damage before mitigation. */
typedef BambooStatus (*BambooEventDamageFn)(float * out);
/* Stage damage before mitigation. */
typedef BambooStatus (*BambooSetEventDamageFn)(float value);
/* Read the current damage source. */
typedef BambooStatus (*BambooDamageSourceFn)(BambooDamageInfo * out);
/* Navigation state idle. */
#define BAMBOO_NAV_IDLE ((uint8_t)0)
/* Navigation state moving. */
#define BAMBOO_NAV_MOVING ((uint8_t)1)
/* Navigation state arrived. */
#define BAMBOO_NAV_ARRIVED ((uint8_t)2)
/* Navigation state stuck. */
#define BAMBOO_NAV_STUCK ((uint8_t)3)
/* Navigation state stopped. */
#define BAMBOO_NAV_STOPPED ((uint8_t)4)
/* Navigation state timeout. */
#define BAMBOO_NAV_TIMEOUT ((uint8_t)5)
/* Navigation state paused. */
#define BAMBOO_NAV_PAUSED ((uint8_t)6)
/* Plugin navigation status. */
typedef struct BambooNavigationInfo {
    /* Target. */
    BambooLocation target;
    /* Speed. */
    double speed;
    /* Nodes. */
    uint32_t nodes;
    /* Next. */
    uint32_t next;
    /* Remaining. */
    uint32_t remaining;
    /* Reach. */
    int32_t reach;
    /* State. */
    uint8_t state;
} BambooNavigationInfo;
/* Custom goal. */
typedef struct BambooGoalInfo {
    /* User. */
    uint64_t user;
    /* Interval. */
    uint32_t interval;
    /* Priority. */
    uint8_t priority;
    /* Enabled. */
    uint8_t enabled;
    /* Running. */
    uint8_t running;
} BambooGoalInfo;
/* Dimension clock. */
typedef struct BambooClockInfo {
    /* Ticks. */
    int64_t ticks;
    /* Fraction. */
    float fraction;
    /* Rate. */
    float rate;
    /* Paused. */
    uint8_t paused;
} BambooClockInfo;
/* Weather snapshot. */
typedef struct BambooWeatherInfo {
    /* Rain time. */
    int32_t rain_time;
    /* Thunder time. */
    int32_t thunder_time;
    /* Clear time. */
    int32_t clear_time;
    /* Rain level. */
    float rain_level;
    /* Thunder level. */
    float thunder_level;
    /* Kind. */
    uint8_t kind;
} BambooWeatherInfo;
/* World border. */
typedef struct BambooBorderInfo {
    /* X. */
    double x;
    /* Z. */
    double z;
    /* Size. */
    double size;
    /* Target. */
    double target;
    /* Remaining. */
    int64_t remaining;
    /* Damage. */
    double damage;
    /* Buffer. */
    double buffer;
    /* Warning blocks. */
    int32_t warning_blocks;
    /* Warning seconds. */
    int32_t warning_seconds;
} BambooBorderInfo;
/* Balance and last change sequence. */
typedef struct BambooAccountInfo {
    /* Balance. */
    int64_t balance;
    /* Revision. */
    uint64_t revision;
} BambooAccountInfo;
/* Can navigate to. */
typedef BambooStatus (*BambooCanNavigateToFn)(BambooHandle entity, BambooLocation point, int32_t reach, uint8_t * out);
/* Navigate to. */
typedef BambooStatus (*BambooNavigateToFn)(BambooHandle entity, BambooLocation point, double speed, int32_t reach, uint32_t timeout, uint32_t * out);
/* Navigation. */
typedef BambooStatus (*BambooNavigationFn)(BambooHandle entity, BambooNavigationInfo * out);
/* Navigation node. */
typedef BambooStatus (*BambooNavigationNodeFn)(BambooHandle entity, uint32_t index, BambooBlockPos * out);
/* Stop navigation. */
typedef BambooStatus (*BambooStopNavigationFn)(BambooHandle entity);
/* Pause navigation. */
typedef BambooStatus (*BambooPauseNavigationFn)(BambooHandle entity);
/* Resume navigation. */
typedef BambooStatus (*BambooResumeNavigationFn)(BambooHandle entity);
/* Set navigation speed. */
typedef BambooStatus (*BambooSetNavigationSpeedFn)(BambooHandle entity, double speed);
/* Set home. */
typedef BambooStatus (*BambooSetHomeFn)(BambooHandle entity, BambooLocation point);
/* Home. */
typedef BambooStatus (*BambooHomeFn)(BambooHandle entity, BambooLocation * out);
/* Clear home. */
typedef BambooStatus (*BambooClearHomeFn)(BambooHandle entity);
/* Return home. */
typedef BambooStatus (*BambooReturnHomeFn)(BambooHandle entity, double speed, int32_t reach, uint32_t timeout, uint32_t * out);
/* Look at. */
typedef BambooStatus (*BambooLookAtFn)(BambooHandle entity, BambooLocation point);
/* Mob jump. */
typedef BambooStatus (*BambooMobJumpFn)(BambooHandle entity);
/* Add goal. */
typedef BambooStatus (*BambooAddGoalFn)(BambooHandle entity, uint8_t priority, uint32_t interval, BambooTask task);
/* Goal. */
typedef BambooStatus (*BambooGoalFn)(BambooHandle entity, uint64_t user, BambooGoalInfo * out);
/* Set goal enabled. */
typedef BambooStatus (*BambooSetGoalEnabledFn)(BambooHandle entity, uint64_t user, uint8_t enabled);
/* Set goal priority. */
typedef BambooStatus (*BambooSetGoalPriorityFn)(BambooHandle entity, uint64_t user, uint8_t priority);
/* Remove goal. */
typedef BambooStatus (*BambooRemoveGoalFn)(BambooHandle entity, uint64_t user);
/* Goal count. */
typedef BambooStatus (*BambooGoalCountFn)(BambooHandle entity, uint32_t * out);
/* Clear goals. */
typedef BambooStatus (*BambooClearGoalsFn)(BambooHandle entity, uint32_t * out);
/* World clock. */
typedef BambooStatus (*BambooWorldClockFn)(BambooHandle dim, BambooClockInfo * out);
/* Set world time. */
typedef BambooStatus (*BambooSetWorldTimeFn)(BambooHandle dim, int64_t ticks);
/* Add world time. */
typedef BambooStatus (*BambooAddWorldTimeFn)(BambooHandle dim, int64_t ticks);
/* Set clock rate. */
typedef BambooStatus (*BambooSetClockRateFn)(BambooHandle dim, float rate);
/* Set clock paused. */
typedef BambooStatus (*BambooSetClockPausedFn)(BambooHandle dim, uint8_t paused);
/* World weather. */
typedef BambooStatus (*BambooWorldWeatherFn)(BambooHandle dim, BambooWeatherInfo * out);
/* Set weather. */
typedef BambooStatus (*BambooSetWeatherFn)(BambooHandle dim, uint8_t kind, int32_t duration);
/* World border. */
typedef BambooStatus (*BambooWorldBorderFn)(BambooHandle dim, BambooBorderInfo * out);
/* Set border center. */
typedef BambooStatus (*BambooSetBorderCenterFn)(BambooHandle dim, double x, double z);
/* Set border size. */
typedef BambooStatus (*BambooSetBorderSizeFn)(BambooHandle dim, double size, int32_t ticks);
/* Set border damage. */
typedef BambooStatus (*BambooSetBorderDamageFn)(BambooHandle dim, double damage, double buffer);
/* Set border warning. */
typedef BambooStatus (*BambooSetBorderWarningFn)(BambooHandle dim, int32_t blocks, int32_t seconds);
/* Hide from. */
typedef BambooStatus (*BambooHideFromFn)(BambooHandle viewer, BambooDataTarget target);
/* Show to. */
typedef BambooStatus (*BambooShowToFn)(BambooHandle viewer, BambooDataTarget target);
/* Is hidden from. */
typedef BambooStatus (*BambooIsHiddenFromFn)(BambooHandle viewer, BambooDataTarget target, uint8_t * out);
/* Is hidden by me. */
typedef BambooStatus (*BambooIsHiddenByMeFn)(BambooHandle viewer, BambooDataTarget target, uint8_t * out);
/* Hidden count. */
typedef BambooStatus (*BambooHiddenCountFn)(BambooHandle viewer, uint32_t * out);
/* Clear hidden. */
typedef BambooStatus (*BambooClearHiddenFn)(BambooHandle viewer, uint32_t * out);
/* Plugin count. */
typedef BambooStatus (*BambooPluginCountFn)(uint32_t * out);
/* Plugin id. */
typedef BambooStatus (*BambooPluginIdFn)(uint32_t index, BambooTextBuffer * out);
/* Plugin enabled. */
typedef BambooStatus (*BambooPluginEnabledFn)(BambooStr plugin, uint8_t * out);
/* Register service. */
typedef BambooStatus (*BambooRegisterServiceFn)(BambooStr name, uint32_t version);
/* Unregister service. */
typedef BambooStatus (*BambooUnregisterServiceFn)(BambooStr name);
/* Service provider. */
typedef BambooStatus (*BambooServiceProviderFn)(BambooStr name, BambooTextBuffer * out);
/* Service version. */
typedef BambooStatus (*BambooServiceVersionFn)(BambooStr name, uint32_t * out);
/* Service request. */
typedef BambooStatus (*BambooServiceRequestFn)(BambooStr name, uint32_t version, BambooStr data, uint32_t ttl, uint64_t * out);
/* Service next. */
typedef BambooStatus (*BambooServiceNextFn)(BambooStr name, uint64_t * out);
/* Service sender. */
typedef BambooStatus (*BambooServiceSenderFn)(uint64_t request, BambooTextBuffer * out);
/* Service payload. */
typedef BambooStatus (*BambooServicePayloadFn)(uint64_t request, BambooTextBuffer * out);
/* Service reply. */
typedef BambooStatus (*BambooServiceReplyFn)(uint64_t request, BambooStr data);
/* Service response. */
typedef BambooStatus (*BambooServiceResponseFn)(uint64_t request, BambooTextBuffer * out);
/* Service cancel. */
typedef BambooStatus (*BambooServiceCancelFn)(uint64_t request);
/* Service pending. */
typedef BambooStatus (*BambooServicePendingFn)(BambooStr name, uint32_t * out);
/* Open currency. */
typedef BambooStatus (*BambooOpenCurrencyFn)(BambooStr name, uint8_t decimals);
/* Currency provider. */
typedef BambooStatus (*BambooCurrencyProviderFn)(BambooStr name, BambooTextBuffer * out);
/* Currency decimals. */
typedef BambooStatus (*BambooCurrencyDecimalsFn)(BambooStr name, uint8_t * out);
/* Account. */
typedef BambooStatus (*BambooAccountFn)(BambooStr name, BambooUuid player, BambooAccountInfo * out);
/* Balance. */
typedef BambooStatus (*BambooBalanceFn)(BambooStr name, BambooUuid player, int64_t * out);
/* Can afford. */
typedef BambooStatus (*BambooCanAffordFn)(BambooStr name, BambooUuid player, int64_t amount, uint8_t * out);
/* Deposit. */
typedef BambooStatus (*BambooDepositFn)(BambooStr name, BambooUuid player, int64_t amount, uint64_t reference, uint64_t * out);
/* Withdraw. */
typedef BambooStatus (*BambooWithdrawFn)(BambooStr name, BambooUuid player, int64_t amount, uint64_t reference, uint64_t * out);
/* Transfer. */
typedef BambooStatus (*BambooTransferFn)(BambooStr name, BambooUuid from, BambooUuid to, int64_t amount, uint64_t reference, uint64_t * out);
/* Transaction id. */
typedef BambooStatus (*BambooTransactionIdFn)(BambooStr name, uint64_t reference, uint64_t * out);
/* Currency accounts. */
typedef BambooStatus (*BambooCurrencyAccountsFn)(BambooStr name, uint32_t * out);
/* Currency supply. */
typedef BambooStatus (*BambooCurrencySupplyFn)(BambooStr name, int64_t * out);
/* Leave this cell alone or restore the real one; the same value marks missing cells in
 * `snapshot_blocks`. Zero is air. */
#define BAMBOO_BLOCK_UNCHANGED ((uint64_t)18446744073709551615ULL)
/* Sneaking. */
#define BAMBOO_VIEW_SNEAKING ((uint32_t)1)
/* Sprinting. */
#define BAMBOO_VIEW_SPRINTING ((uint32_t)2)
/* Gliding. */
#define BAMBOO_VIEW_GLIDING ((uint32_t)4)
/* Flying. */
#define BAMBOO_VIEW_FLYING ((uint32_t)8)
/* Swimming. */
#define BAMBOO_VIEW_SWIMMING ((uint32_t)16)
/* On the ground. */
#define BAMBOO_VIEW_ON_GROUND ((uint32_t)32)
/* Using an item. */
#define BAMBOO_VIEW_USING_ITEM ((uint32_t)64)
/* Sleeping. */
#define BAMBOO_VIEW_SLEEPING ((uint32_t)128)
/* What a player is doing right now. */
typedef struct BambooPlayerView {
    /* Yaw. */
    float yaw;
    /* Pitch. */
    float pitch;
    /* Selected hotbar slot, 0-8. */
    int32_t selected_slot;
    /* VIEW_* bits. */
    uint32_t flags;
    /* Motion per tick. */
    BambooVelocity velocity;
    /* Round trip in milliseconds. */
    int32_t latency_ms;
    /* Eye height above the feet. */
    float eye_height;
} BambooPlayerView;
/* Client language such as zh_cn. */
#define BAMBOO_PLAYER_TEXT_LANGUAGE ((uint8_t)1)
/* Network address. */
#define BAMBOO_PLAYER_TEXT_ADDRESS ((uint8_t)2)
/* Host name the client connected to. */
#define BAMBOO_PLAYER_TEXT_HOST ((uint8_t)3)
/* Client brand. */
#define BAMBOO_PLAYER_TEXT_BRAND ((uint8_t)4)
/* One player in the roster. */
typedef struct BambooPlayerRef {
    /* Persistent identity. */
    BambooUuid uuid;
    /* Online handle or zero when offline. */
    BambooHandle player;
    /* HIDE_* bits; whether to show them is up to you. */
    uint32_t hidden;
    /* Reserved, zero. */
    uint32_t reserved;
} BambooPlayerRef;
/* A spawn point. */
typedef struct BambooSpawnPoint {
    /* Where. */
    BambooLocation at;
    /* Yaw. */
    float yaw;
    /* Pitch. */
    float pitch;
} BambooSpawnPoint;
/* The body with its sounds, particles and block animations. */
#define BAMBOO_HIDE_BODY ((uint32_t)1)
/* Tab list, selectors, suggestions, /list and the server list. */
#define BAMBOO_HIDE_LISTED ((uint32_t)2)
/* Targeting, collision, pressure plates, pickups, placement and the sleep count. */
#define BAMBOO_HIDE_PHYSICAL ((uint32_t)4)
/* Join, quit, death and advancement messages. */
#define BAMBOO_HIDE_ANNOUNCED ((uint32_t)8)
/* Inventory. */
#define BAMBOO_PART_INVENTORY ((uint32_t)1)
/* Ender chest. */
#define BAMBOO_PART_ENDER_CHEST ((uint32_t)2)
/* Experience. */
#define BAMBOO_PART_EXPERIENCE ((uint32_t)4)
/* Health and food. */
#define BAMBOO_PART_HEALTH ((uint32_t)8)
/* Status effects. */
#define BAMBOO_PART_EFFECTS ((uint32_t)16)
/* Game mode. */
#define BAMBOO_PART_GAME_MODE ((uint32_t)32)
/* Attributes. */
#define BAMBOO_PART_ATTRIBUTES ((uint32_t)64)
/* Position and rotation. */
#define BAMBOO_PART_LOCATION ((uint32_t)128)
/* Everything. */
#define BAMBOO_PART_ALL ((uint32_t)255)
/* An offline player's save; owner is the handle from open_player. */
#define BAMBOO_DATA_PLAYER_FILE ((uint8_t)6)
/* A player or entity known by UUID only: owner is the high word, pos.x and pos.y the halves of
 * the low word. */
#define BAMBOO_DATA_UUID ((uint8_t)7)
/* Set the team collision rule. */
#define BAMBOO_TEAM_COLLISION ((uint8_t)16)
/* Set whether invisible teammates are visible. */
#define BAMBOO_TEAM_SEE_INVISIBLE ((uint8_t)17)
/* Always. */
#define BAMBOO_NAME_TAG_ALWAYS ((uint8_t)0)
/* Never. */
#define BAMBOO_NAME_TAG_NEVER ((uint8_t)1)
/* Name tags hide from other teams; collision pushes other teams only. */
#define BAMBOO_NAME_TAG_OTHER_TEAMS ((uint8_t)2)
/* Name tags hide from the own team; collision pushes the own team only. */
#define BAMBOO_NAME_TAG_OWN_TEAM ((uint8_t)3)
/* Leave this rule alone. */
#define BAMBOO_NAME_TAG_KEEP ((uint8_t)255)
/* One plugin's layer on a player's name tag. */
typedef struct BambooNameTag {
    /* Structure size. */
    uint32_t size;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Prefix component or empty for none. */
    BambooStr prefix;
    /* Suffix component or empty for none. */
    BambooStr suffix;
    /* Color 0-15, or -1 to leave it alone. */
    int32_t color;
    /* NAME_TAG_* / NAME_TAG_*. */
    uint8_t visibility;
    /* NAME_TAG_* / NAME_TAG_*. */
    uint8_t collision;
    /* 0, 1 or NAME_TAG_KEEP. */
    uint8_t see_invisible;
    /* Reserved, zero. */
    uint8_t reserved2;
} BambooNameTag;
/* Read rotation, posture, motion and latency. */
typedef BambooStatus (*BambooPlayerViewFn)(BambooHandle player, BambooPlayerView * out, uint32_t size);
/* Read the language, address, host or brand on any thread. */
typedef BambooStatus (*BambooPlayerTextFn)(BambooHandle player, uint8_t what, BambooTextBuffer * out);
/* List online players on any thread. */
typedef BambooStatus (*BambooOnlinePlayersFn)(BambooPlayerRef * out, uint32_t capacity, uint32_t * count);
/* Find a player by name, online first, then known ones, on any thread. */
typedef BambooStatus (*BambooFindPlayerFn)(BambooStr name, BambooPlayerRef * out);
/* Find a player by UUID on any thread. */
typedef BambooStatus (*BambooPlayerByUuidFn)(BambooUuid uuid, BambooPlayerRef * out);
/* Read the last known name on any thread. */
typedef BambooStatus (*BambooKnownNameFn)(BambooUuid uuid, BambooTextBuffer * out);
/* Change the selected hotbar slot. */
typedef BambooStatus (*BambooSetHeldSlotFn)(BambooHandle player, int32_t slot);
/* Grant or revoke flight; a NaN speed leaves it unchanged. */
typedef BambooStatus (*BambooSetFlightFn)(BambooHandle player, uint8_t allowed, uint8_t flying, float speed);
/* Respawn a dead player; null at uses the vanilla rules. */
typedef BambooStatus (*BambooRespawnFn)(BambooHandle player, const BambooLocation * at);
/* List every active effect. */
typedef BambooStatus (*BambooEffectsFn)(BambooDataTarget target, BambooMobEffect * out, uint32_t capacity, uint32_t * count);
/* Save parts of a player as versioned NBT, or REFUSED when restore_player could not read it
 * back. */
typedef BambooStatus (*BambooCapturePlayerFn)(BambooHandle player, uint32_t parts, BambooTextBuffer * data);
/* Write saved parts back to a player. */
typedef BambooStatus (*BambooRestorePlayerFn)(BambooHandle player, BambooBytes data, uint32_t parts, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
/* Read the bed or anchor spawn. */
typedef BambooStatus (*BambooPlayerSpawnFn)(BambooHandle player, BambooSpawnPoint * out);
/* Set or clear the personal spawn. */
typedef BambooStatus (*BambooSetPlayerSpawnFn)(BambooHandle player, const BambooSpawnPoint * at, uint8_t forced);
/* Hide a player by HIDE_* bits, zero to show. */
typedef BambooStatus (*BambooSetHiddenFn)(BambooHandle player, uint32_t what);
/* Set whether a player sees hidden ones. */
typedef BambooStatus (*BambooSetSeesHiddenFn)(BambooHandle viewer, uint8_t sees);
/* Set your name tag layer, null to remove it. */
typedef BambooStatus (*BambooSetNameTagFn)(BambooHandle player, const BambooNameTag * tag);
/* Set the order in the tab list, higher first, zero by default. */
typedef BambooStatus (*BambooSetTabOrderFn)(BambooHandle player, int32_t order);
/* Open an offline player's save. */
typedef BambooStatus (*BambooOpenPlayerFn)(BambooUuid uuid, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
/* Close an offline save, optionally writing it. */
typedef BambooStatus (*BambooClosePlayerFn)(BambooHandle data, uint8_t save);
/* Show regardless of distance and particle settings. */
#define BAMBOO_PARTICLE_FORCE ((uint32_t)1)
/* Master. */
#define BAMBOO_SOURCE_MASTER ((uint8_t)0)
/* Music. */
#define BAMBOO_SOURCE_MUSIC ((uint8_t)1)
/* Records. */
#define BAMBOO_SOURCE_RECORDS ((uint8_t)2)
/* Weather. */
#define BAMBOO_SOURCE_WEATHER ((uint8_t)3)
/* Blocks. */
#define BAMBOO_SOURCE_BLOCKS ((uint8_t)4)
/* Hostile creatures. */
#define BAMBOO_SOURCE_HOSTILE ((uint8_t)5)
/* Friendly creatures. */
#define BAMBOO_SOURCE_NEUTRAL ((uint8_t)6)
/* Players. */
#define BAMBOO_SOURCE_PLAYERS ((uint8_t)7)
/* Ambient. */
#define BAMBOO_SOURCE_AMBIENT ((uint8_t)8)
/* Voice. */
#define BAMBOO_SOURCE_VOICE ((uint8_t)9)
/* Interface. */
#define BAMBOO_SOURCE_UI ((uint8_t)10)
/* One particle burst. */
typedef struct BambooParticlePoint {
    /* X / X. */
    double x;
    /* Y / Y. */
    double y;
    /* Z / Z. */
    double z;
    /* X spread. */
    float dx;
    /* Y spread. */
    float dy;
    /* Z spread. */
    float dz;
    /* Speed. */
    float speed;
    /* Count. */
    int32_t count;
    /* Reserved, zero. */
    int32_t reserved;
} BambooParticlePoint;
/* One cell and the state to write. */
typedef struct BambooBlockWrite {
    /* Position. */
    BambooBlockPos pos;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Block state or BLOCK_UNCHANGED. */
    BambooHandle state;
} BambooBlockWrite;
/* Send a title, subtitle and times, -1 to keep a time. */
typedef BambooStatus (*BambooTitleJsonFn)(BambooHandle player, BambooStr title, BambooStr subtitle, int32_t fade_in, int32_t stay, int32_t fade_out);
/* Clear the title and optionally its times. */
typedef BambooStatus (*BambooClearTitleFn)(BambooHandle player, uint8_t reset);
/* Send an action bar component. */
typedef BambooStatus (*BambooActionBarJsonFn)(BambooHandle player, BambooStr text);
/* Disconnect with a component reason. */
typedef BambooStatus (*BambooKickJsonFn)(BambooHandle player, BambooStr reason);
/* Set one player's sidebar, empty title to remove it. */
typedef BambooStatus (*BambooSetSidebarFn)(BambooHandle player, BambooStr title, const BambooStr * lines, uint32_t count);
/* Change only the displayed experience, -1 to restore. */
typedef BambooStatus (*BambooShowExperienceFn)(BambooHandle player, int32_t level, float progress);
/* Show blocks only one player sees. */
typedef BambooStatus (*BambooShowBlocksFn)(BambooHandle player, BambooHandle dim, const BambooBlockWrite * cells, uint32_t count);
/* Show particles at a set of points. */
typedef BambooStatus (*BambooParticlesAtFn)(BambooHandle dim, BambooStr options, const BambooParticlePoint * points, uint32_t count, const BambooHandle * viewers, uint32_t viewer_count, uint32_t flags);
/* Play a sound at a location. */
typedef BambooStatus (*BambooSoundAtFn)(BambooLocation at, BambooStr sound, uint8_t source, float volume, float pitch, const BambooHandle * viewers, uint32_t viewer_count);
/* Push a resource pack. */
typedef BambooStatus (*BambooSendResourcePackFn)(BambooHandle player, BambooUuid id, BambooStr url, BambooStr sha1, uint8_t required, BambooStr prompt);
/* Remove a pack, a zero UUID removes all. */
typedef BambooStatus (*BambooRemoveResourcePackFn)(BambooHandle player, BambooUuid id);
/* Knock back away from xyz. */
#define BAMBOO_DAMAGE_FROM ((uint32_t)1)
/* No knockback. */
#define BAMBOO_DAMAGE_NO_KNOCKBACK ((uint32_t)2)
/* Ignore the damage cooldown. */
#define BAMBOO_DAMAGE_IGNORE_COOLDOWN ((uint32_t)4)
/* Where damage comes from. */
typedef struct BambooDamageSpec {
    /* Structure size. */
    uint32_t size;
    /* Damage type ID. */
    int32_t damage_type;
    /* Causing entity or zero. */
    BambooHandle attacker;
    /* Direct entity or zero. */
    BambooHandle direct;
    /* Source X. */
    double x;
    /* Source Y. */
    double y;
    /* Source Z. */
    double z;
    /* DAMAGE_* bits. */
    uint32_t flags;
    /* Reserved, zero. */
    uint32_t reserved;
} BambooDamageSpec;
/* Use collision shapes. */
#define BAMBOO_RAY_COLLIDER ((uint32_t)0)
/* Use outline shapes. */
#define BAMBOO_RAY_OUTLINE ((uint32_t)1)
/* Stop at fluids too. */
#define BAMBOO_RAY_FLUIDS ((uint32_t)2)
/* A block hit by a ray. */
typedef struct BambooBlockHit {
    /* Block. */
    BambooBlockPos pos;
    /* Face, or -1 on a miss. */
    int32_t face;
    /* Hit X. */
    double x;
    /* Hit Y. */
    double y;
    /* Hit Z. */
    double z;
    /* Block state. */
    BambooHandle state;
    /* Distance from the origin. */
    double distance;
} BambooBlockHit;
/* Bring the whole vehicle tree. */
#define BAMBOO_TELEPORT_VEHICLE ((uint32_t)1)
/* Bring leashed mobs within 10 blocks. */
#define BAMBOO_TELEPORT_LEASHED ((uint32_t)2)
/* Find a standable spot near the target. */
#define BAMBOO_TELEPORT_SAFE ((uint32_t)4)
/* Spawn an entity from NBT, passengers included. */
typedef BambooStatus (*BambooSpawnEntityDataFn)(int32_t kind, BambooLocation at, float yaw, float pitch, BambooBytes nbt, BambooHandle * out);
/* Read an entity's full NBT. */
typedef BambooStatus (*BambooEntityDataFn)(BambooHandle entity, BambooTextBuffer * out);
/* Merge entity NBT except UUID, position and passengers. */
typedef BambooStatus (*BambooMergeEntityDataFn)(BambooHandle entity, BambooBytes nbt);
/* Set rotation, NaN keeps a value. */
typedef BambooStatus (*BambooSetEntityRotationFn)(BambooHandle entity, float yaw, float pitch, float head_yaw);
/* Deal damage the way /damage does. */
typedef BambooStatus (*BambooDamageFn)(BambooDataTarget target, float amount, const BambooDamageSpec * spec, float * dealt);
/* Add to the current motion. */
typedef BambooStatus (*BambooPushFn)(BambooDataTarget target, BambooVelocity by);
/* Find the first block on a segment. */
typedef BambooStatus (*BambooRaycastBlockFn)(BambooLocation from, BambooLocation to, uint32_t flags, BambooBlockHit * out);
/* Whether this body fits at a location. */
typedef BambooStatus (*BambooIsFreeFn)(BambooDataTarget body, BambooLocation at, uint8_t * out);
/* Teleport a player or entity across islands and dimensions. */
typedef BambooStatus (*BambooTeleportFn)(BambooDataTarget who, BambooLocation to, float yaw, float pitch, uint32_t flags, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
/* Mount a vehicle, zero to dismount. */
typedef BambooStatus (*BambooMountFn)(BambooDataTarget rider, BambooHandle vehicle);
/* What it is riding. */
typedef BambooStatus (*BambooVehicleOfFn)(BambooDataTarget rider, BambooHandle * out);
/* List passengers. */
typedef BambooStatus (*BambooPassengersOfFn)(BambooHandle vehicle, BambooDataTarget * out, uint32_t capacity, uint32_t * count);
/* List leashed mobs. */
typedef BambooStatus (*BambooLeashedByFn)(BambooDataTarget holder, BambooHandle * out, uint32_t capacity, uint32_t * count);
/* Place everything or nothing. */
#define BAMBOO_GIVE_ALL_OR_NOTHING ((uint8_t)1)
/* Drop what does not fit. */
#define BAMBOO_GIVE_DROP_REST ((uint8_t)2)
/* Take nothing unless there is enough. */
#define BAMBOO_TAKE_ALL_OR_NOTHING ((uint8_t)1)
/* Put items into a player or container. */
typedef BambooStatus (*BambooGiveItemFn)(BambooDataTarget target, BambooHandle item, int32_t count, uint8_t flags, int32_t * left);
/* Take items matching a sample. */
typedef BambooStatus (*BambooTakeItemsFn)(BambooDataTarget target, BambooHandle sample, int32_t count, uint8_t flags, int32_t * taken);
/* Count matching items and free room. */
typedef BambooStatus (*BambooCountItemsFn)(BambooDataTarget target, BambooHandle sample, int32_t * count, int32_t * room);
/* Drop an item, optionally for one owner. */
typedef BambooStatus (*BambooDropItemFn)(BambooLocation at, BambooHandle item, const BambooVelocity * velocity, const BambooUuid * owner, BambooHandle * out);
/* Set a cooldown, zero clears it. */
typedef BambooStatus (*BambooSetCooldownFn)(BambooHandle player, BambooStr group, int32_t ticks);
/* Read the remaining cooldown. */
typedef BambooStatus (*BambooCooldownFn)(BambooHandle player, BambooStr group, int32_t * left);
/* Give experience points by the vanilla rules. */
typedef BambooStatus (*BambooGiveExperienceFn)(BambooHandle player, int32_t points);
/* Wear the item in a slot. */
typedef BambooStatus (*BambooDamageItemFn)(BambooHandle player, int32_t slot, int32_t amount);
/* Roll a loot table. */
typedef BambooStatus (*BambooRollLootFn)(BambooStr table, BambooLocation at, BambooHandle killer, BambooHandle tool, uint64_t seed, BambooHandle * items, uint32_t capacity, uint32_t * count);
/* Keep items. */
#define BAMBOO_DEATH_KEEP_ITEMS ((uint32_t)1)
/* Keep experience. */
#define BAMBOO_DEATH_KEEP_EXPERIENCE ((uint32_t)2)
/* Items vanish. */
#define BAMBOO_DEATH_VANISH_ITEMS ((uint32_t)4)
/* Respawn immediately. */
#define BAMBOO_DEATH_RESPAWN_NOW ((uint32_t)8)
/* Copy the weapon of this attack. */
typedef BambooStatus (*BambooEventWeaponFn)(BambooHandle * item);
/* Copy one item of the event with its components. */
typedef BambooStatus (*BambooEventItemCopyFn)(uint32_t index, BambooHandle * item);
/* Replace the event's items, at most 64. */
typedef BambooStatus (*BambooSetEventItemCopiesFn)(const BambooHandle * items, uint32_t count);
/* Copy one ingredient cell. */
typedef BambooStatus (*BambooEventGridFn)(uint32_t index, BambooHandle * item);
/* Replace the result, zero clears it. */
typedef BambooStatus (*BambooSetEventResultFn)(BambooHandle item);
/* Replace the four sign lines. */
typedef BambooStatus (*BambooSetEventSignLinesFn)(const BambooStr * lines, uint32_t count);
/* Replace knockback or velocity, within 10 per axis. */
typedef BambooStatus (*BambooSetEventVectorFn)(double x, double y, double z);
/* Choose what happens after death. */
typedef BambooStatus (*BambooSetDeathOutcomeFn)(uint32_t flags);
/* Send this chat to these players only. */
typedef BambooStatus (*BambooChatRecipientsFn)(const BambooHandle * players, uint32_t count);
/* Replace the displayed body and keep the signature. */
typedef BambooStatus (*BambooChatContentFn)(BambooStr json);
/* Replace the announcement text. */
typedef BambooStatus (*BambooSetEventTextFn)(BambooStr json);
/* Set the login refusal as a component. */
typedef BambooStatus (*BambooDenyLoginJsonFn)(BambooStr json);
/* Read only. */
#define BAMBOO_SLOT_LOCKED ((uint8_t)0)
/* May be taken. */
#define BAMBOO_SLOT_TAKE ((uint8_t)1)
/* May be filled. */
#define BAMBOO_SLOT_PLACE ((uint8_t)2)
/* May be taken and filled. */
#define BAMBOO_SLOT_FREE ((uint8_t)3)
/* One window slot. */
typedef struct BambooWindowSlot {
    /* Stack copy or zero. */
    BambooHandle item;
    /* SLOT_* / SLOT_*. */
    uint8_t rule;
    /* Reserved, zero. */
    uint8_t reserved;
    /* Reserved, zero. */
    uint16_t reserved2;
    /* Reserved, zero. */
    uint32_t reserved3;
} BambooWindowSlot;
/* A change to one window slot. */
typedef struct BambooWindowEdit {
    /* Slot. */
    int32_t slot;
    /* SLOT_* / SLOT_*. */
    uint8_t rule;
    /* Reserved, zero. */
    uint8_t reserved;
    /* Reserved, zero. */
    uint16_t reserved2;
    /* Stack copy or zero. */
    BambooHandle item;
} BambooWindowEdit;
/* Chest with 9-54 slots. */
#define BAMBOO_WINDOW_CHEST ((uint8_t)0)
/* Hopper with 5 slots. */
#define BAMBOO_WINDOW_HOPPER ((uint8_t)1)
/* Dispenser with 9 slots. */
#define BAMBOO_WINDOW_DISPENSER ((uint8_t)2)
/* Anvil with 3 slots and a text field. */
#define BAMBOO_WINDOW_ANVIL ((uint8_t)3)
/* Lock the player's own inventory. */
#define BAMBOO_WINDOW_LOCK_INVENTORY ((uint8_t)1)
/* Report clicks in the own inventory. */
#define BAMBOO_WINDOW_REPORT_INVENTORY ((uint8_t)2)
/* Reading a slot before the close records nothing, so a crash still returns it. */
#define BAMBOO_WINDOW_SETTLE_ON_CLOSE ((uint8_t)4)
/* A window to open. */
typedef struct BambooWindowSpec {
    /* Structure size. */
    uint32_t size;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Title component. */
    BambooStr title;
    /* WINDOW_* kind. */
    uint8_t kind;
    /* Sum of WINDOW_LOCK_INVENTORY, WINDOW_REPORT_INVENTORY and WINDOW_SETTLE_ON_CLOSE. */
    uint8_t flags;
    /* Reserved, zero. */
    uint16_t reserved2;
    /* Slot count. */
    uint32_t count;
    /* Slots. */
    const BambooWindowSlot * slots;
    /* Plugin cookie. */
    uint64_t user;
} BambooWindowSpec;
/* One merchant offer. */
typedef struct BambooOffer {
    /* First payment. */
    BambooHandle first;
    /* Second payment or zero. */
    BambooHandle second;
    /* Item sold. */
    BambooHandle result;
    /* Trades before it locks. */
    int32_t max_uses;
    /* Experience per trade. */
    int32_t experience;
} BambooOffer;
/* Open a custom window. */
typedef BambooStatus (*BambooOpenWindowFn)(BambooHandle player, const BambooWindowSpec * spec, int32_t * window);
/* Copy one window slot. */
typedef BambooStatus (*BambooWindowItemFn)(BambooHandle player, int32_t window, int32_t slot, BambooHandle * item);
/* Change window slots. */
typedef BambooStatus (*BambooSetWindowSlotsFn)(BambooHandle player, int32_t window, const BambooWindowEdit * edits, uint32_t count);
/* Read the text typed in an anvil window. */
typedef BambooStatus (*BambooWindowTextFn)(BambooHandle player, int32_t window, BambooTextBuffer * out);
/* Close a window, zero closes any. */
typedef BambooStatus (*BambooCloseWindowFn)(BambooHandle player, int32_t window);
/* Open a merchant window. */
typedef BambooStatus (*BambooOpenMerchantFn)(BambooHandle player, BambooStr title, const BambooOffer * offers, uint32_t count, uint64_t user, int32_t * window);
/* Write, light, send and save only. */
#define BAMBOO_EDIT_QUIET ((uint32_t)0)
/* Notify neighbors. */
#define BAMBOO_EDIT_NEIGHBORS ((uint32_t)1)
/* Update own and neighbor shapes. */
#define BAMBOO_EDIT_SHAPES ((uint32_t)2)
/* Run placement and removal callbacks. */
#define BAMBOO_EDIT_CALLBACKS ((uint32_t)4)
/* Same as write_block. */
#define BAMBOO_EDIT_ALL ((uint32_t)7)
/* Fixed facts about a dimension. */
typedef struct BambooDimensionInfo {
    /* Lowest Y. */
    int32_t min_y;
    /* Height. */
    int32_t height;
    /* Sea level. */
    int32_t sea_level;
    /* Has a ceiling. */
    uint8_t has_ceiling;
    /* Has skylight. */
    uint8_t has_skylight;
    /* Reserved, zero. */
    uint16_t reserved;
    /* Coordinate scale. */
    double coordinate_scale;
    /* Difficulty 0-3. */
    int32_t difficulty;
    /* Reserved, zero. */
    uint32_t reserved2;
    /* World seed. */
    int64_t seed;
} BambooDimensionInfo;
/* Air. */
#define BAMBOO_BLOCK_IS_AIR ((uint32_t)1)
/* Solid. */
#define BAMBOO_BLOCK_IS_SOLID ((uint32_t)2)
/* Full collision cube. */
#define BAMBOO_BLOCK_IS_FULL ((uint32_t)4)
/* Replaceable. */
#define BAMBOO_BLOCK_IS_REPLACEABLE ((uint32_t)8)
/* Fluid. */
#define BAMBOO_BLOCK_IS_FLUID ((uint32_t)16)
/* Waterlogged. */
#define BAMBOO_BLOCK_IS_WATERLOGGED ((uint32_t)32)
/* Has a block entity. */
#define BAMBOO_BLOCK_HAS_ENTITY ((uint32_t)64)
/* Needs support. */
#define BAMBOO_BLOCK_NEEDS_SUPPORT ((uint32_t)128)
/* Falls. */
#define BAMBOO_BLOCK_FALLS ((uint32_t)256)
/* Hurts entities. */
#define BAMBOO_BLOCK_HURTS ((uint32_t)512)
/* Fixed facts about a block state. */
typedef struct BambooBlockInfo {
    /* BLOCK_* bits. */
    uint32_t flags;
    /* Block registry ID. */
    int32_t block;
    /* First state of this block. */
    BambooHandle first_state;
    /* Number of states. */
    uint32_t state_count;
    /* Map color ID. */
    int32_t map_color;
    /* Light emission. */
    int32_t light;
    /* Hardness, -1 is unbreakable. */
    float hardness;
    /* Blast resistance. */
    float blast_resistance;
    /* Reserved, zero. */
    uint32_t reserved;
} BambooBlockInfo;
/* Summary of a structure template. */
typedef struct BambooStructureInfo {
    /* Dimensions. */
    BambooBlockPos extent;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Cells. */
    uint64_t blocks;
    /* Block entities. */
    uint32_t block_entities;
    /* Entities. */
    uint32_t entities;
    /* Data version. */
    int32_t data_version;
    /* Reserved, zero. */
    uint32_t reserved2;
} BambooStructureInfo;
/* Include entities. */
#define BAMBOO_CAPTURE_ENTITIES ((uint32_t)1)
/* Remove existing entities there first, except players. */
#define BAMBOO_PLACE_CLEAR_ENTITIES ((uint32_t)1)
/* Place the template's entities. */
#define BAMBOO_PLACE_ENTITIES ((uint32_t)2)
/* Skip the template's air. */
#define BAMBOO_PLACE_SKIP_AIR ((uint32_t)4)
/* Finish now; the whole area must be on this island. */
#define BAMBOO_PLACE_NOW ((uint32_t)8)
/* Write only inside the clip box. */
#define BAMBOO_PLACE_CLIP ((uint32_t)16)
/* How to place a structure. */
typedef struct BambooPlaceSpec {
    /* Structure size. */
    uint32_t size;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Dimension. */
    BambooHandle dimension;
    /* Where the template's lowest corner goes. */
    BambooBlockPos at;
    /* Clockwise quarter turns, 0-3. */
    uint8_t rotation;
    /* 0 none, 1 left-right, 2 front-back. */
    uint8_t mirror;
    /* Reserved, zero. */
    uint16_t reserved2;
    /* EDIT_* bits. */
    uint32_t edit;
    /* PLACE_* bits. */
    uint32_t flags;
    /* Inclusive world corner. */
    BambooBlockPos clip_min;
    /* Exclusive world corner. */
    BambooBlockPos clip_max;
} BambooPlaceSpec;
/* One of your chunk tickets. */
typedef struct BambooChunkTicket {
    /* Ticket handle. */
    BambooHandle ticket;
    /* Dimension. */
    BambooHandle dimension;
    /* Chunk X. */
    int32_t x;
    /* Chunk Z. */
    int32_t z;
    /* Radius in chunks. */
    int32_t radius;
    /* TICKET_* / TICKET_*. */
    uint8_t level;
    /* Saved with the world. */
    uint8_t persist;
    /* Reserved, zero. */
    uint16_t reserved;
} BambooChunkTicket;
/* Load only. */
#define BAMBOO_TICKET_LOAD ((uint8_t)0)
/* Tick blocks. */
#define BAMBOO_TICKET_BLOCKS ((uint8_t)1)
/* Tick entities too. */
#define BAMBOO_TICKET_ENTITIES ((uint8_t)2)
/* Report players crossing. */
#define BAMBOO_WATCH_CROSSING ((uint32_t)1)
/* Ask before crossing and allow a veto. */
#define BAMBOO_WATCH_ASK ((uint32_t)2)
/* Only bounds listen_in. */
#define BAMBOO_WATCH_LISTEN_ONLY ((uint32_t)4)
/* Published server health. */
typedef struct BambooServerMetrics {
    /* Actual TPS. */
    double tps;
    /* Mean milliseconds per tick. */
    double mean_mspt;
    /* Peak milliseconds per tick. */
    double peak_mspt;
    /* Target TPS. */
    double target_tps;
    /* Online players. */
    uint32_t players;
    /* Player limit. */
    uint32_t max_players;
    /* Islands. */
    uint32_t islands;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Ticks since start. */
    int64_t uptime_ticks;
    /* 1 when not updated for a while. */
    uint32_t stale;
    /* Reserved, zero. */
    uint32_t reserved2;
} BambooServerMetrics;
/* One 16-cube of blocks. Values fill each word from the low bit without straddling, in y, z, x
 * order. */
typedef struct BambooSectionView {
    /* Palette. */
    const BambooHandle * palette;
    /* Palette length. */
    uint32_t palette_count;
    /* Bits per cell, zero when the whole section is entry 0. */
    uint32_t bits;
    /* Packed data. */
    const uint64_t * data;
    /* Number of 64-bit words. */
    uint32_t data_count;
    /* Reserved, zero. */
    uint32_t reserved;
} BambooSectionView;
/* One block entity. */
typedef struct BambooBlockEntityView {
    /* World position. */
    BambooBlockPos pos;
    /* Block entity type ID. */
    int32_t kind;
    /* Unnamed NBT compound. */
    BambooBytes nbt;
} BambooBlockEntityView;
/* A read-only chunk copy valid for one callback. */
typedef struct BambooChunkView {
    /* Structure size. */
    uint32_t size;
    /* Chunk X. */
    int32_t x;
    /* Chunk Z. */
    int32_t z;
    /* Lowest section Y. */
    int32_t min_section;
    /* Sections from the bottom. */
    const BambooSectionView * sections;
    /* Number of sections. */
    uint32_t section_count;
    /* Number of block entities. */
    uint32_t block_entity_count;
    /* Four heightmaps in HEIGHT_* order, 256 z, x entries each. */
    const int32_t * heightmaps;
    /* Block entities. */
    const BambooBlockEntityView * block_entities;
    /* Number of entities. */
    uint32_t entity_count;
    /* Reserved, zero. */
    uint32_t reserved;
} BambooChunkView;
/* Receive a chunk copy on a background thread; null view when there is none. */
typedef BambooStatus (*BambooChunkViewFn)(const BambooChunkView * view, uint64_t user);
/* Combine one slot's two values when islands merge. */
typedef BambooStatus (*BambooMergeFn)(uint64_t slot, BambooStr kept, BambooStr dropped, BambooTextBuffer * out, uint64_t user);
/* Read unloaded chunks from disk without loading them. */
#define BAMBOO_READ_FROM_DISK ((uint32_t)1)
/* Generate chunks missing from disk. */
#define BAMBOO_READ_GENERATE ((uint32_t)2)
/* Read a dimension key on any thread. */
typedef BambooStatus (*BambooDimensionKeyFn)(BambooHandle dim, BambooTextBuffer * out);
/* Find a dimension by key on any thread. */
typedef BambooStatus (*BambooFindDimensionFn)(BambooStr key, BambooHandle * out);
/* List dimensions on any thread. */
typedef BambooStatus (*BambooDimensionsFn)(BambooHandle * out, uint32_t capacity, uint32_t * count);
/* Read dimension facts on any thread. */
typedef BambooStatus (*BambooDimensionInfoFn)(BambooHandle dim, BambooDimensionInfo * out, uint32_t size);
/* Read a game rule. */
typedef BambooStatus (*BambooGameRuleFn)(BambooHandle dim, BambooStr name, BambooTextBuffer * out);
/* Change a game rule. */
typedef BambooStatus (*BambooSetGameRuleFn)(BambooHandle dim, BambooStr name, BambooStr value);
/* Read the world spawn. */
typedef BambooStatus (*BambooWorldSpawnFn)(BambooSpawnPoint * out);
/* Set the world spawn. */
typedef BambooStatus (*BambooSetWorldSpawnFn)(BambooSpawnPoint at);
/* Read block state facts on any thread. */
typedef BambooStatus (*BambooBlockInfoFn)(BambooHandle state, BambooBlockInfo * out, uint32_t size);
/* Rotate or mirror a block state on any thread. */
typedef BambooStatus (*BambooTurnStateFn)(BambooHandle state, uint8_t rotation, uint8_t mirror, BambooHandle * out);
/* List block entities in a box. */
typedef BambooStatus (*BambooBlockEntitiesInFn)(BambooArea area, BambooBlockPos * out, uint32_t capacity, uint32_t * count);
/* Fill a box with one state. */
typedef BambooStatus (*BambooFillBlocksFn)(BambooArea area, BambooHandle state, const BambooHandle * only, uint32_t only_count, uint32_t edit, uint32_t * changed);
/* Write a box in snapshot order. */
typedef BambooStatus (*BambooWriteAreaFn)(BambooArea area, const BambooHandle * states, uint32_t count, uint32_t edit, uint32_t * changed);
/* Write scattered cells. */
typedef BambooStatus (*BambooWriteBlocksFn)(BambooHandle dim, const BambooBlockWrite * cells, uint32_t count, uint32_t edit, uint32_t * written);
/* Capture a box as a template. */
typedef BambooStatus (*BambooCaptureStructureFn)(BambooArea area, uint32_t flags, BambooHandle * out);
/* Decode a vanilla structure file on any thread. */
typedef BambooStatus (*BambooDecodeStructureFn)(BambooBytes nbt, BambooHandle * out);
/* Encode a vanilla structure file on any thread. */
typedef BambooStatus (*BambooEncodeStructureFn)(BambooHandle structure, BambooTextBuffer * out);
/* Read a template summary on any thread. */
typedef BambooStatus (*BambooStructureInfoFn)(BambooHandle structure, BambooStructureInfo * out, uint32_t size);
/* Free a template on any thread. */
typedef BambooStatus (*BambooFreeStructureFn)(BambooHandle structure);
/* Place a template, spread over ticks by default. */
typedef BambooStatus (*BambooPlaceStructureFn)(BambooHandle structure, const BambooPlaceSpec * spec, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
/* Set biomes on the 4-block grid. */
typedef BambooStatus (*BambooSetBiomeFn)(BambooArea area, uint32_t biome, uint32_t * changed);
/* Wait until chunks are loaded. */
typedef BambooStatus (*BambooWhenLoadedFn)(BambooHandle dim, int32_t x, int32_t z, int32_t radius, uint32_t timeout, BambooHandle * ticket, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
/* Acquire a ticket with a radius and level. */
typedef BambooStatus (*BambooAcquireChunkTicketAtFn)(BambooHandle dim, int32_t x, int32_t z, int32_t radius, uint8_t level, uint8_t persist, BambooHandle * out);
/* List your chunk tickets. */
typedef BambooStatus (*BambooChunkTicketsFn)(BambooChunkTicket * out, uint32_t capacity, uint32_t * count);
/* Watch a region. */
typedef BambooStatus (*BambooWatchRegionFn)(BambooArea area, uint32_t flags, uint64_t user, BambooHandle * out);
/* Stop watching a region. */
typedef BambooStatus (*BambooUnwatchRegionFn)(BambooHandle region);
/* Listen inside your regions only, during on_load. */
typedef BambooStatus (*BambooListenInFn)(uint16_t kind, uint8_t priority, uint8_t flags, BambooListenerFn call, uint64_t user);
/* Choose the causes of reported block changes, during on_load. */
typedef BambooStatus (*BambooWatchBlocksFn)(uint32_t causes);
/* Create a map. */
typedef BambooStatus (*BambooCreateMapFn)(int32_t * id);
/* Paint a map. */
typedef BambooStatus (*BambooPaintMapFn)(int32_t id, uint8_t x, uint8_t y, uint8_t w, uint8_t h, BambooBytes colors);
/* Send map pixels to one player. */
typedef BambooStatus (*BambooSendMapFn)(BambooHandle player, int32_t id, uint8_t x, uint8_t y, uint8_t w, uint8_t h, BambooBytes colors);
/* Microseconds left in this island's tick. */
typedef BambooStatus (*BambooIslandTimeLeftFn)(uint32_t * micros);
/* Read server health on any thread. */
typedef BambooStatus (*BambooServerMetricsFn)(BambooServerMetrics * out, uint32_t size);
/* Read a chunk in the background. */
typedef BambooStatus (*BambooReadChunkFn)(BambooHandle dim, int32_t x, int32_t z, uint32_t flags, BambooChunkViewFn call, uint64_t user);
/* Drop a chunk so it generates again. */
typedef BambooStatus (*BambooRegenerateChunkFn)(BambooHandle dim, int32_t x, int32_t z, uint64_t user, BambooTaskFn done, BambooTaskFn retired);
/* Player. */
#define BAMBOO_SENDER_PLAYER ((uint32_t)1)
/* Console. */
#define BAMBOO_SENDER_CONSOLE ((uint32_t)2)
/* RCON / RCON. */
#define BAMBOO_SENDER_RCON ((uint32_t)3)
/* Command block. */
#define BAMBOO_SENDER_COMMAND_BLOCK ((uint32_t)4)
/* Function. */
#define BAMBOO_SENDER_FUNCTION ((uint32_t)5)
/* Entity. */
#define BAMBOO_SENDER_ENTITY ((uint32_t)6)
/* Who runs the command. */
typedef struct BambooSenderInfo {
    /* SENDER_* / SENDER_*. */
    uint32_t kind;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Player or zero. */
    BambooHandle player;
    /* Entity or zero. */
    BambooHandle entity;
    /* Permission level. */
    uint32_t level;
    /* Reserved, zero. */
    uint32_t reserved2;
    /* Where it runs. */
    BambooLocation location;
} BambooSenderInfo;
/* The provider has no opinion; use the registered default level. */
#define BAMBOO_PERMISSION_DEFAULT ((uint8_t)2)
/* Answer whoever ran the command. */
typedef BambooStatus (*BambooReplyFn)(BambooStr text);
/* Read the command sender. */
typedef BambooStatus (*BambooSenderInfoFn)(BambooSenderInfo * out, uint32_t size);
/* Queue a command; done gets the result value as its first argument. */
typedef BambooStatus (*BambooRunCommandFn)(BambooHandle as_player, uint8_t level, BambooStr line, uint64_t user, BambooTaskFn done);
/* List permission nodes on any thread. */
typedef BambooStatus (*BambooPermissionNodeAtFn)(uint32_t index, BambooTextBuffer * name, uint8_t * level);
/* Resend the command tree, zero for everyone. */
typedef BambooStatus (*BambooRefreshCommandsFn)(BambooHandle player);
/* Take over a vanilla command name during on_load. */
typedef BambooStatus (*BambooOverrideCommandFn)(BambooStr root);
/* One account and its balance. */
typedef struct BambooAccountRow {
    /* Account owner. */
    BambooUuid player;
    /* Balance. */
    int64_t balance;
} BambooAccountRow;
/* Write the answer inside the callback. */
typedef BambooStatus (*BambooServiceAnswerFn)(uint8_t * output, BambooStr text);
/* Answer another plugin's synchronous call. */
typedef BambooStatus (*BambooServiceCallFn)(BambooStr caller, BambooStr request, BambooServiceAnswerFn answer, uint8_t * output, uint64_t user);
/* Let another plugin post entries, * for all. */
typedef BambooStatus (*BambooShareCurrencyFn)(BambooStr name, BambooStr plugin);
/* Rank accounts by balance, writing up to capacity rows with count set to the rows written. */
typedef BambooStatus (*BambooCurrencyTopFn)(BambooStr name, uint32_t offset, BambooAccountRow * out, uint32_t capacity, uint32_t * count);
/* Wait for the ledger to reach disk, in background tasks only. */
typedef BambooStatus (*BambooSyncCurrencyFn)(BambooStr name);
/* Offer a synchronous service. */
typedef BambooStatus (*BambooProvideCallFn)(BambooStr name, uint32_t version, BambooServiceCallFn call, uint64_t user);
/* Call another plugin synchronously. */
typedef BambooStatus (*BambooCallServiceFn)(BambooStr name, uint32_t version, BambooStr request, BambooTextBuffer * reply);
/* Not loaded. */
#define BAMBOO_RETIRED_NOT_LOADED ((uint8_t)1)
/* Offline. */
#define BAMBOO_RETIRED_OFFLINE ((uint8_t)2)
/* Refused. */
#define BAMBOO_RETIRED_REFUSED ((uint8_t)3)
/* Replaced by a later one. */
#define BAMBOO_RETIRED_REPLACED ((uint8_t)4)
/* Timed out. */
#define BAMBOO_RETIRED_TIMEOUT ((uint8_t)5)
/* Target gone. */
#define BAMBOO_RETIRED_GONE ((uint8_t)6)
/* Server stopping or plugin disabled. */
#define BAMBOO_RETIRED_STOPPING ((uint8_t)7)
/* Get a handle usable from other threads. */
typedef BambooStatus (*BambooRemoteFn)(BambooHandle * out);
/* Schedule a task from any thread. */
typedef BambooStatus (*BambooRemoteScheduleFn)(BambooHandle remote, BambooTaskPlan plan, BambooTask task);
/* Log from any thread. */
typedef BambooStatus (*BambooRemoteLogFn)(BambooHandle remote, uint8_t level, BambooStr text);
/* Borrow the islands of several players together. */
typedef BambooStatus (*BambooRunTogetherFn)(const BambooUuid * players, uint32_t count, uint32_t delay, uint64_t user, BambooTaskFn call, BambooTaskFn retired);
/* Why it did not happen, inside retired only. */
typedef BambooStatus (*BambooRetireReasonFn)(uint8_t * out);
/* Why the last call on this thread failed. */
typedef BambooStatus (*BambooLastErrorFn)(BambooTextBuffer * out);
/* How to combine a slot when islands merge, during on_load. */
typedef BambooStatus (*BambooOnIslandsMergedFn)(uint64_t slot, BambooMergeFn call, uint64_t user);
/* Your data directory inside the world, read-only during on_load. */
typedef BambooStatus (*BambooWorldDirectoryFn)(BambooTextBuffer * out);
/* Append-only host function table. */
typedef struct BambooHostTable {
    /* Structure size. */
    uint32_t size;
    /* ABI minor version. */
    uint16_t abi_minor;
    /* Logging. */
    BambooLogFn log;
    /* Listener registration. */
    BambooListenFn listen;
    /* Register a literal command root. */
    BambooRegisterCommandFn command;
    /* Read player state. */
    BambooPlayerInfoFn player_info;
    /* Read player name. */
    BambooPlayerNameFn player_name;
    /* System message; zero broadcasts. */
    BambooMessageFn message;
    /* Read block state. */
    BambooBlockReadFn read_block;
    /* Set block state. */
    BambooBlockWriteFn write_block;
    /* Resolve default block state. */
    BambooBlockFindFn find_block;
    /* Look up block name. */
    BambooBlockNameFn block_name;
    /* Read global game tick. */
    BambooTickFn game_tick;
    /* Schedule on the master. */
    BambooRunGlobalFn run_global;
    /* Schedule at a chunk. */
    BambooRunAtFn run_at;
    /* Schedule on a player. */
    BambooRunOnPlayerFn run_on_player;
    /* Read a player inventory slot. */
    BambooInventorySlotFn inventory_slot;
    /* Set a player inventory slot. */
    BambooSetInventorySlotFn set_inventory_slot;
    /* health points. */
    BambooHealthFn health;
    /* Set health points. */
    BambooSetHealthFn set_health;
    /* Food and saturation. */
    BambooFoodFn food;
    /* Set food and saturation. */
    BambooSetFoodFn set_food;
    /* Level, total experience and progress. */
    BambooExperienceFn experience;
    /* Set experience. */
    BambooSetExperienceFn set_experience;
    /* Set game mode. */
    BambooSetGameModeFn set_game_mode;
    /* Read an active effect. */
    BambooEffectFn effect;
    /* Apply a status effect. */
    BambooAddEffectFn add_effect;
    /* Remove a status effect. */
    BambooRemoveEffectFn remove_effect;
    /* Disconnect a player. */
    BambooKickFn kick;
    /* Send title and subtitle. */
    BambooTitleFn title;
    /* Show action bar text. */
    BambooActionBarFn action_bar;
    /* Play a sound at the player. */
    BambooSoundFn sound;
    /* Show particles at the player. */
    BambooParticlesFn particles;
    /* Request a teleport. */
    BambooRequestTeleportFn request_teleport;
    /* Follow an entity across islands and dimensions. */
    BambooRunOnEntityFn run_on_entity;
    /* Look up a local entity by UUID. */
    BambooEntityByUuidFn entity_by_uuid;
    /* Look up a local entity by runtime ID. */
    BambooEntityByIdFn entity_by_id;
    /* Read entity identity, type and position. */
    BambooEntitySubjectFn entity_subject;
    /* Read entity velocity. */
    BambooEntityVelocityFn entity_velocity;
    /* Set entity velocity. */
    BambooSetEntityVelocityFn set_entity_velocity;
    /* Move an entity within its island. */
    BambooSetEntityPositionFn set_entity_position;
    /* Convert the type of a local entity. */
    BambooSetEntityTypeFn set_entity_type;
    /* Read a living entity's health. */
    BambooEntityHealthFn entity_health;
    /* Set a living entity's health. */
    BambooSetEntityHealthFn set_entity_health;
    /* Read the custom name as a JSON text component. */
    BambooEntityNameFn entity_name;
    /* Set a JSON text component or clear it with an empty string. */
    BambooSetEntityNameFn set_entity_name;
    /* Read the tags as a JSON array of strings. */
    BambooEntityTagsFn entity_tags;
    /* Add or remove a tag. */
    BambooSetEntityTagFn set_entity_tag;
    /* Spawn an entity on this island. */
    BambooSpawnEntityFn spawn_entity;
    /* Permanently remove a local entity. */
    BambooRemoveEntityFn remove_entity;
    /* Mount a vehicle or dismount with a zero vehicle. */
    BambooRideEntityFn ride_entity;
    /* Draw from this plugin's island random stream. */
    BambooIslandRandomFn island_random;
    /* Read a slot from this plugin's island storage. */
    BambooIslandValueFn island_value;
    /* Write a slot in this plugin's island storage. */
    BambooSetIslandValueFn set_island_value;
    /* Copy the target slot. */
    BambooItemFromSlotFn item_from_slot;
    /* Overwrite the target slot. */
    BambooItemToSlotFn item_to_slot;
    /* Create a stack. */
    BambooItemNewFn item_new;
    /* Read stack kind and count. */
    BambooItemInfoFn item_info;
    /* Set stack count. */
    BambooItemCountFn item_count;
    /* Encode archive NBT. */
    BambooItemEncodeFn item_encode;
    /* Decode archive NBT. */
    BambooItemDecodeFn item_decode;
    /* Read a component, using JSON for name and lore. */
    BambooItemComponentFn item_component;
    /* Set a component or remove it with an empty span. */
    BambooSetItemComponentFn set_item_component;
    /* Read a typed persistent value. */
    BambooPersistentGetFn persistent_get;
    /* Write a typed persistent value. */
    BambooPersistentSetFn persistent_set;
    /* Remove a plugin key. */
    BambooPersistentRemoveFn persistent_remove;
    /* Test a plugin key. */
    BambooPersistentHasFn persistent_has;
    /* List plugin keys as a JSON array. */
    BambooPersistentKeysFn persistent_keys;
    /* Read block entity NBT. */
    BambooReadBlockEntityFn read_block_entity;
    /* Write block entity NBT. */
    BambooWriteBlockEntityFn write_block_entity;
    /* Read a container slot. */
    BambooContainerSlotFn container_slot;
    /* Write a container slot. */
    BambooSetContainerSlotFn set_container_slot;
    /* Query biome. */
    BambooBiomeFn biome;
    /* Query heightmap. */
    BambooHeightmapFn heightmap;
    /* Register a command tree. */
    BambooRegisterCommandTreeFn command_tree;
    /* Schedule an exclusive task. */
    BambooRunExclusiveFn run_exclusive;
    /* Acquire a chunk ticket. */
    BambooAcquireChunkTicketFn acquire_chunk_ticket;
    /* Release a chunk ticket. */
    BambooReleaseChunkTicketFn release_chunk_ticket;
    /* World counts. */
    BambooWorldStatsFn world_stats;
    /* Since 1.1. Replace chat with a system message. */
    BambooChatReplaceFn chat_replace;
    /* Since 1.1. Set chat decoration. */
    BambooChatDecorateFn chat_decorate;
    /* Since 1.1. Query scoreboard. */
    BambooScoreboardReadFn scoreboard_read;
    /* Since 1.1. Change scoreboard. */
    BambooScoreboardWriteFn scoreboard_write;
    /* Since 1.1. Set tab header and footer. */
    BambooTabHeaderFooterFn tab_header_footer;
    /* Since 1.1. Set tab display name. */
    BambooTabDisplayNameFn tab_display_name;
    /* Since 1.1. Read an owned boss bar. */
    BambooBossBarReadFn boss_bar_read;
    /* Since 1.1. Change an owned boss bar. */
    BambooBossBarWriteFn boss_bar_write;
    /* Since 1.1. Inline chat type. */
    BambooChatDecorateInlineFn chat_decorate_inline;
    /* Since 1.1. Register a permission node. */
    BambooPermissionNodeFn permission_node;
    /* Since 1.1. Register the permission provider. */
    BambooRegisterPermissionProviderFn permission_provider;
    /* Since 1.1. Check permission. */
    BambooHasPermissionFn has_permission;
    /* Since 1.1. Register a tree with permissions. */
    BambooRegisterPermissionTreeFn permission_tree;
    /* Since 1.1. Background execution. */
    BambooRunAsyncFn run_async;
    /* Since 1.1. Register a channel. */
    BambooRegisterChannelFn register_channel;
    /* Since 1.1. Send a payload. */
    BambooSendPayloadFn send_payload;
    /* Since 1.1. Query peer registration. */
    BambooPlayerChannelFn player_channel;
    /* Since 1.2. Read the current event's cell list. */
    BambooEventBlocksFn event_blocks;
    /* Since 1.2. Narrow the current event's cell list. */
    BambooSetEventBlocksFn set_event_blocks;
    /* Since 1.2. Read the current event's editable amount. */
    BambooEventAmountFn event_amount;
    /* Since 1.2. Replace the current event's editable amount. */
    BambooSetEventAmountFn set_event_amount;
    /* Since 1.2. Read the current event's item list. */
    BambooEventItemsFn event_items;
    /* Since 1.2. Replace the current event's item list. */
    BambooSetEventItemsFn set_event_items;
    /* Since 1.3. Current callback borrow kind. */
    BambooContextKindFn context_kind;
    /* Since 1.3. Loaded and owned by this callback. */
    BambooOwnsChunkFn owns_chunk;
    /* Since 1.3. Owned players inside the box in ID order. */
    BambooPlayersInFn players_in;
    /* Since 1.3. Resolve a namespaced registry key. */
    BambooRegistryIdFn registry_id;
    /* Since 1.3. Get the namespaced registry key. */
    BambooRegistryKeyFn registry_key;
    /* Since 1.3. Test membership in the active world tag. */
    BambooInTagFn in_tag;
    /* Since 1.3. Parse a block state with optional properties. */
    BambooParseStateFn parse_state;
    /* Since 1.3. Canonical full block state. */
    BambooFormatStateFn format_state;
    /* Since 1.3. Read y,z,x order with UINT64_MAX for missing cells. */
    BambooSnapshotBlocksFn snapshot_blocks;
    /* Since 1.3. Compare callback-owned stacks. */
    BambooItemMatchesFn item_matches;
    /* Since 1.3. Atomic batch, -1 on success or the conflicting slot. */
    BambooCommitSlotsFn commit_slots;
    /* Since 1.3. Cancellable one-shot or repeating task. */
    BambooScheduleFn schedule;
    /* Since 1.3. Cancel an owned task. */
    BambooCancelTaskFn cancel_task;
    /* Since 1.3. Show an inline dialog to one owned player. */
    BambooShowDialogFn show_dialog;
    /* Since 1.3. Whether vanilla AI is enabled. */
    BambooEntityAiFn entity_ai;
    /* Since 1.3. Toggle vanilla AI on one mob. */
    BambooSetEntityAiFn set_entity_ai;
    /* Since 1.3. Open a read-only chest. */
    BambooOpenChestFn open_chest;
    /* Since 1.3. Look up the caller's chest token. */
    BambooChestUserFn chest_user;
    /* Since 1.3. Complete a chest click. */
    BambooFinishChestFn finish_chest;
    /* Since 1.3. Read the current attack target. */
    BambooEntityTargetFn entity_target;
    /* Since 1.3. Request a new attack target. */
    BambooSetEntityTargetFn set_entity_target;
    /* Since 1.3. Request clearing the attack target. */
    BambooClearEntityTargetFn clear_entity_target;
    /* Since 1.3. Snapshot non-player entities inside an owned box. */
    BambooEntitiesInFn entities_in;
    /* Since 1.3. Trace the first unobstructed entity. */
    BambooRaycastEntityFn raycast_entity;
    /* Since 1.3. Read base, effective value, default, bounds and modifier count. */
    BambooAttributeFn attribute;
    /* Since 1.3. Set the persistent base value. */
    BambooSetAttributeBaseFn set_attribute_base;
    /* Since 1.3. Restore the default base without removing modifiers. */
    BambooResetAttributeBaseFn reset_attribute_base;
    /* Since 1.3. Read a temporary modifier owned by this plugin. */
    BambooAttributeModifierFn attribute_modifier;
    /* Since 1.3. Upsert an owned transient modifier. */
    BambooSetAttributeModifierFn set_attribute_modifier;
    /* Since 1.3. Remove one owned transient modifier. */
    BambooRemoveAttributeModifierFn remove_attribute_modifier;
    /* Since 1.3. Clear owned modifiers on one attribute and return the count. */
    BambooClearAttributeModifiersFn clear_attribute_modifiers;
    /* Since 1.3. Read a mob equipment drop chance. */
    BambooEquipmentDropChanceFn equipment_drop_chance;
    /* Since 1.3. Set a mob equipment drop chance. */
    BambooSetEquipmentDropChanceFn set_equipment_drop_chance;
    /* Since 1.3. Reset the slot to the vanilla default. */
    BambooResetEquipmentDropChanceFn reset_equipment_drop_chance;
    /* Since 1.3. Read the mob behavior bit mask. */
    BambooMobFlagsFn mob_flags;
    /* Since 1.3. Set one mob behavior flag. */
    BambooSetMobFlagFn set_mob_flag;
    /* Since 1.3. Read air supply. */
    BambooAirSupplyFn air_supply;
    /* Since 1.3. Set air supply. */
    BambooSetAirSupplyFn set_air_supply;
    /* Since 1.3. Read frozen ticks. */
    BambooFreezeTicksFn freeze_ticks;
    /* Since 1.3. Set frozen ticks. */
    BambooSetFreezeTicksFn set_freeze_ticks;
    /* Since 1.3. Read fire ticks. */
    BambooFireTicksFn fire_ticks;
    /* Since 1.3. Set fire ticks. */
    BambooSetFireTicksFn set_fire_ticks;
    /* Since 1.3. Read damage cooldown. */
    BambooDamageCooldownFn damage_cooldown;
    /* Since 1.3. Set damage cooldown. */
    BambooSetDamageCooldownFn set_damage_cooldown;
    /* Since 1.3. Read absorption. */
    BambooAbsorptionFn absorption;
    /* Since 1.3. Set absorption. */
    BambooSetAbsorptionFn set_absorption;
    /* Since 1.3. Read fall distance. */
    BambooFallDistanceFn fall_distance;
    /* Since 1.3. Set fall distance. */
    BambooSetFallDistanceFn set_fall_distance;
    /* Since 1.3. Check whether the target is grounded. */
    BambooIsGroundedFn is_grounded;
    /* Since 1.3. Read remaining hurt animation ticks. */
    BambooHurtTicksFn hurt_ticks;
    /* Since 1.3. Read the last damage used by the cooldown check. */
    BambooLastDamageFn last_damage;
    /* Since 1.3. Read eye coordinates. */
    BambooEyeLocationFn eye_location;
    /* Since 1.3. Read world-space bounds. */
    BambooEntityBoundsFn entity_bounds;
    /* Since 1.3. Read player food exhaustion. */
    BambooPlayerExhaustionFn player_exhaustion;
    /* Since 1.3. Set player food exhaustion. */
    BambooSetPlayerExhaustionFn set_player_exhaustion;
    /* Since 1.3. Read current damage before mitigation. */
    BambooEventDamageFn event_damage;
    /* Since 1.3. Stage damage before mitigation. */
    BambooSetEventDamageFn set_event_damage;
    /* Since 1.3. Read the current damage source. */
    BambooDamageSourceFn damage_source;
    /* Since 1.3. Can navigate to. */
    BambooCanNavigateToFn can_navigate_to;
    /* Since 1.3. Navigate to. */
    BambooNavigateToFn navigate_to;
    /* Since 1.3. Navigation. */
    BambooNavigationFn navigation;
    /* Since 1.3. Navigation node. */
    BambooNavigationNodeFn navigation_node;
    /* Since 1.3. Stop navigation. */
    BambooStopNavigationFn stop_navigation;
    /* Since 1.3. Pause navigation. */
    BambooPauseNavigationFn pause_navigation;
    /* Since 1.3. Resume navigation. */
    BambooResumeNavigationFn resume_navigation;
    /* Since 1.3. Set navigation speed. */
    BambooSetNavigationSpeedFn set_navigation_speed;
    /* Since 1.3. Set home. */
    BambooSetHomeFn set_home;
    /* Since 1.3. Home. */
    BambooHomeFn home;
    /* Since 1.3. Clear home. */
    BambooClearHomeFn clear_home;
    /* Since 1.3. Return home. */
    BambooReturnHomeFn return_home;
    /* Since 1.3. Look at. */
    BambooLookAtFn look_at;
    /* Since 1.3. Mob jump. */
    BambooMobJumpFn mob_jump;
    /* Since 1.3. Add goal. */
    BambooAddGoalFn add_goal;
    /* Since 1.3. Goal. */
    BambooGoalFn goal;
    /* Since 1.3. Set goal enabled. */
    BambooSetGoalEnabledFn set_goal_enabled;
    /* Since 1.3. Set goal priority. */
    BambooSetGoalPriorityFn set_goal_priority;
    /* Since 1.3. Remove goal. */
    BambooRemoveGoalFn remove_goal;
    /* Since 1.3. Goal count. */
    BambooGoalCountFn goal_count;
    /* Since 1.3. Clear goals. */
    BambooClearGoalsFn clear_goals;
    /* Since 1.3. World clock. */
    BambooWorldClockFn world_clock;
    /* Since 1.3. Set world time. */
    BambooSetWorldTimeFn set_world_time;
    /* Since 1.3. Add world time. */
    BambooAddWorldTimeFn add_world_time;
    /* Since 1.3. Set clock rate. */
    BambooSetClockRateFn set_clock_rate;
    /* Since 1.3. Set clock paused. */
    BambooSetClockPausedFn set_clock_paused;
    /* Since 1.3. World weather. */
    BambooWorldWeatherFn world_weather;
    /* Since 1.3. Set weather. */
    BambooSetWeatherFn set_weather;
    /* Since 1.3. World border. */
    BambooWorldBorderFn world_border;
    /* Since 1.3. Set border center. */
    BambooSetBorderCenterFn set_border_center;
    /* Since 1.3. Set border size. */
    BambooSetBorderSizeFn set_border_size;
    /* Since 1.3. Set border damage. */
    BambooSetBorderDamageFn set_border_damage;
    /* Since 1.3. Set border warning. */
    BambooSetBorderWarningFn set_border_warning;
    /* Since 1.3. Hide from. */
    BambooHideFromFn hide_from;
    /* Since 1.3. Show to. */
    BambooShowToFn show_to;
    /* Since 1.3. Is hidden from. */
    BambooIsHiddenFromFn is_hidden_from;
    /* Since 1.3. Is hidden by me. */
    BambooIsHiddenByMeFn is_hidden_by_me;
    /* Since 1.3. Hidden count. */
    BambooHiddenCountFn hidden_count;
    /* Since 1.3. Clear hidden. */
    BambooClearHiddenFn clear_hidden;
    /* Since 1.3. Plugin count. */
    BambooPluginCountFn plugin_count;
    /* Since 1.3. Plugin id. */
    BambooPluginIdFn plugin_id;
    /* Since 1.3. Plugin enabled. */
    BambooPluginEnabledFn plugin_enabled;
    /* Since 1.3. Register service. */
    BambooRegisterServiceFn register_service;
    /* Since 1.3. Unregister service. */
    BambooUnregisterServiceFn unregister_service;
    /* Since 1.3. Service provider. */
    BambooServiceProviderFn service_provider;
    /* Since 1.3. Service version. */
    BambooServiceVersionFn service_version;
    /* Since 1.3. Service request. */
    BambooServiceRequestFn service_request;
    /* Since 1.3. Service next. */
    BambooServiceNextFn service_next;
    /* Since 1.3. Service sender. */
    BambooServiceSenderFn service_sender;
    /* Since 1.3. Service payload. */
    BambooServicePayloadFn service_payload;
    /* Since 1.3. Service reply. */
    BambooServiceReplyFn service_reply;
    /* Since 1.3. Service response. */
    BambooServiceResponseFn service_response;
    /* Since 1.3. Service cancel. */
    BambooServiceCancelFn service_cancel;
    /* Since 1.3. Service pending. */
    BambooServicePendingFn service_pending;
    /* Since 1.3. Open currency. */
    BambooOpenCurrencyFn open_currency;
    /* Since 1.3. Currency provider. */
    BambooCurrencyProviderFn currency_provider;
    /* Since 1.3. Currency decimals. */
    BambooCurrencyDecimalsFn currency_decimals;
    /* Since 1.3. Account. */
    BambooAccountFn account;
    /* Since 1.3. Balance. */
    BambooBalanceFn balance;
    /* Since 1.3. Can afford. */
    BambooCanAffordFn can_afford;
    /* Since 1.3. Deposit. */
    BambooDepositFn deposit;
    /* Since 1.3. Withdraw. */
    BambooWithdrawFn withdraw;
    /* Since 1.3. Transfer. */
    BambooTransferFn transfer;
    /* Since 1.3. Transaction id. */
    BambooTransactionIdFn transaction_id;
    /* Since 1.3. Currency accounts. */
    BambooCurrencyAccountsFn currency_accounts;
    /* Since 1.3. Currency supply. */
    BambooCurrencySupplyFn currency_supply;
    /* Since 1.4. Read rotation, posture, motion and latency. */
    BambooPlayerViewFn player_view;
    /* Since 1.4. Read the language, address, host or brand on any thread. */
    BambooPlayerTextFn player_text;
    /* Since 1.4. List online players on any thread. */
    BambooOnlinePlayersFn online_players;
    /* Since 1.4. Find a player by name, online first, then known ones, on any thread. */
    BambooFindPlayerFn find_player;
    /* Since 1.4. Find a player by UUID on any thread. */
    BambooPlayerByUuidFn player_by_uuid;
    /* Since 1.4. Read the last known name on any thread. */
    BambooKnownNameFn known_name;
    /* Since 1.4. Change the selected hotbar slot. */
    BambooSetHeldSlotFn set_held_slot;
    /* Since 1.4. Grant or revoke flight; a NaN speed leaves it unchanged. */
    BambooSetFlightFn set_flight;
    /* Since 1.4. Respawn a dead player; null at uses the vanilla rules. */
    BambooRespawnFn respawn;
    /* Since 1.4. List every active effect. */
    BambooEffectsFn effects;
    /* Since 1.4. Save parts of a player as versioned NBT. */
    BambooCapturePlayerFn capture_player;
    /* Since 1.4. Write saved parts back to a player. */
    BambooRestorePlayerFn restore_player;
    /* Since 1.4. Read the bed or anchor spawn. */
    BambooPlayerSpawnFn player_spawn;
    /* Since 1.4. Set or clear the personal spawn. */
    BambooSetPlayerSpawnFn set_player_spawn;
    /* Since 1.4. Hide a player by HIDE_* bits, zero to show. */
    BambooSetHiddenFn set_hidden;
    /* Since 1.4. Set whether a player sees hidden ones. */
    BambooSetSeesHiddenFn set_sees_hidden;
    /* Since 1.4. Set your name tag layer, null to remove it. */
    BambooSetNameTagFn set_name_tag;
    /* Since 1.4. Set the order in the tab list. */
    BambooSetTabOrderFn set_tab_order;
    /* Since 1.4. Open an offline player's save. */
    BambooOpenPlayerFn open_player;
    /* Since 1.4. Close an offline save, optionally writing it. */
    BambooClosePlayerFn close_player;
    /* Since 1.4. Send a title, subtitle and times, -1 to keep a time. */
    BambooTitleJsonFn title_json;
    /* Since 1.4. Clear the title and optionally its times. */
    BambooClearTitleFn clear_title;
    /* Since 1.4. Send an action bar component. */
    BambooActionBarJsonFn action_bar_json;
    /* Since 1.4. Disconnect with a component reason. */
    BambooKickJsonFn kick_json;
    /* Since 1.4. Set one player's sidebar, empty title to remove it. */
    BambooSetSidebarFn set_sidebar;
    /* Since 1.4. Change only the displayed experience, -1 to restore. */
    BambooShowExperienceFn show_experience;
    /* Since 1.4. Show blocks only one player sees. */
    BambooShowBlocksFn show_blocks;
    /* Since 1.4. Show particles at a set of points. */
    BambooParticlesAtFn particles_at;
    /* Since 1.4. Play a sound at a location. */
    BambooSoundAtFn sound_at;
    /* Since 1.4. Push a resource pack. */
    BambooSendResourcePackFn send_resource_pack;
    /* Since 1.4. Remove a pack, a zero UUID removes all. */
    BambooRemoveResourcePackFn remove_resource_pack;
    /* Since 1.4. Spawn an entity from NBT, passengers included. */
    BambooSpawnEntityDataFn spawn_entity_data;
    /* Since 1.4. Read an entity's full NBT. */
    BambooEntityDataFn entity_data;
    /* Since 1.4. Merge entity NBT except UUID, position and passengers. */
    BambooMergeEntityDataFn merge_entity_data;
    /* Since 1.4. Set rotation, NaN keeps a value. */
    BambooSetEntityRotationFn set_entity_rotation;
    /* Since 1.4. Deal damage the way /damage does. */
    BambooDamageFn damage;
    /* Since 1.4. Add to the current motion. */
    BambooPushFn push;
    /* Since 1.4. Find the first block on a segment. */
    BambooRaycastBlockFn raycast_block;
    /* Since 1.4. Whether this body fits at a location. */
    BambooIsFreeFn is_free;
    /* Since 1.4. Teleport a player or entity across islands and dimensions. */
    BambooTeleportFn teleport;
    /* Since 1.4. Mount a vehicle, zero to dismount. */
    BambooMountFn mount;
    /* Since 1.4. What it is riding. */
    BambooVehicleOfFn vehicle_of;
    /* Since 1.4. List passengers. */
    BambooPassengersOfFn passengers_of;
    /* Since 1.4. List leashed mobs. */
    BambooLeashedByFn leashed_by;
    /* Since 1.4. Put items into a player or container. */
    BambooGiveItemFn give_item;
    /* Since 1.4. Take items matching a sample. */
    BambooTakeItemsFn take_items;
    /* Since 1.4. Count matching items and free room. */
    BambooCountItemsFn count_items;
    /* Since 1.4. Drop an item, optionally for one owner. */
    BambooDropItemFn drop_item;
    /* Since 1.4. Set a cooldown, zero clears it. */
    BambooSetCooldownFn set_cooldown;
    /* Since 1.4. Read the remaining cooldown. */
    BambooCooldownFn cooldown;
    /* Since 1.4. Give experience points by the vanilla rules. */
    BambooGiveExperienceFn give_experience;
    /* Since 1.4. Wear the item in a slot. */
    BambooDamageItemFn damage_item;
    /* Since 1.4. Roll a loot table. */
    BambooRollLootFn roll_loot;
    /* Since 1.4. Copy the weapon of this attack. */
    BambooEventWeaponFn event_weapon;
    /* Since 1.4. Copy one item of the event with its components. */
    BambooEventItemCopyFn event_item_copy;
    /* Since 1.4. Replace the event's items, at most 64. */
    BambooSetEventItemCopiesFn set_event_item_copies;
    /* Since 1.4. Copy one ingredient cell. */
    BambooEventGridFn event_grid;
    /* Since 1.4. Replace the result, zero clears it. */
    BambooSetEventResultFn set_event_result;
    /* Since 1.4. Replace the four sign lines. */
    BambooSetEventSignLinesFn set_event_sign_lines;
    /* Since 1.4. Replace knockback or velocity, within 10 per axis. */
    BambooSetEventVectorFn set_event_vector;
    /* Since 1.4. Choose what happens after death. */
    BambooSetDeathOutcomeFn set_death_outcome;
    /* Since 1.4. Send this chat to these players only. */
    BambooChatRecipientsFn chat_recipients;
    /* Since 1.4. Replace the displayed body and keep the signature. */
    BambooChatContentFn chat_content;
    /* Since 1.4. Replace the announcement text. */
    BambooSetEventTextFn set_event_text;
    /* Since 1.4. Set the login refusal as a component. */
    BambooDenyLoginJsonFn deny_login_json;
    /* Since 1.4. Open a custom window. */
    BambooOpenWindowFn open_window;
    /* Since 1.4. Copy one window slot. */
    BambooWindowItemFn window_item;
    /* Since 1.4. Change window slots. */
    BambooSetWindowSlotsFn set_window_slots;
    /* Since 1.4. Read the text typed in an anvil window. */
    BambooWindowTextFn window_text;
    /* Since 1.4. Close a window, zero closes any. */
    BambooCloseWindowFn close_window;
    /* Since 1.4. Open a merchant window. */
    BambooOpenMerchantFn open_merchant;
    /* Since 1.4. Read a dimension key on any thread. */
    BambooDimensionKeyFn dimension_key;
    /* Since 1.4. Find a dimension by key on any thread. */
    BambooFindDimensionFn find_dimension;
    /* Since 1.4. List dimensions on any thread. */
    BambooDimensionsFn dimensions;
    /* Since 1.4. Read dimension facts on any thread. */
    BambooDimensionInfoFn dimension_info;
    /* Since 1.4. Read a game rule. */
    BambooGameRuleFn game_rule;
    /* Since 1.4. Change a game rule. */
    BambooSetGameRuleFn set_game_rule;
    /* Since 1.4. Read the world spawn. */
    BambooWorldSpawnFn world_spawn;
    /* Since 1.4. Set the world spawn. */
    BambooSetWorldSpawnFn set_world_spawn;
    /* Since 1.4. Read block state facts on any thread. */
    BambooBlockInfoFn block_info;
    /* Since 1.4. Rotate or mirror a block state on any thread. */
    BambooTurnStateFn turn_state;
    /* Since 1.4. List block entities in a box. */
    BambooBlockEntitiesInFn block_entities_in;
    /* Since 1.4. Fill a box with one state. */
    BambooFillBlocksFn fill_blocks;
    /* Since 1.4. Write a box in snapshot order. */
    BambooWriteAreaFn write_area;
    /* Since 1.4. Write scattered cells. */
    BambooWriteBlocksFn write_blocks;
    /* Since 1.4. Capture a box as a template. */
    BambooCaptureStructureFn capture_structure;
    /* Since 1.4. Decode a vanilla structure file on any thread. */
    BambooDecodeStructureFn decode_structure;
    /* Since 1.4. Encode a vanilla structure file on any thread. */
    BambooEncodeStructureFn encode_structure;
    /* Since 1.4. Read a template summary on any thread. */
    BambooStructureInfoFn structure_info;
    /* Since 1.4. Free a template on any thread. */
    BambooFreeStructureFn free_structure;
    /* Since 1.4. Place a template, spread over ticks by default. */
    BambooPlaceStructureFn place_structure;
    /* Since 1.4. Set biomes on the 4-block grid. */
    BambooSetBiomeFn set_biome;
    /* Since 1.4. Wait until chunks are loaded. */
    BambooWhenLoadedFn when_loaded;
    /* Since 1.4. Acquire a ticket with a radius and level. */
    BambooAcquireChunkTicketAtFn acquire_chunk_ticket_at;
    /* Since 1.4. List your chunk tickets. */
    BambooChunkTicketsFn chunk_tickets;
    /* Since 1.4. Watch a region. */
    BambooWatchRegionFn watch_region;
    /* Since 1.4. Stop watching a region. */
    BambooUnwatchRegionFn unwatch_region;
    /* Since 1.4. Listen inside your regions only, during on_load. */
    BambooListenInFn listen_in;
    /* Since 1.4. Choose the causes of reported block changes, during on_load. */
    BambooWatchBlocksFn watch_blocks;
    /* Since 1.4. Create a map. */
    BambooCreateMapFn create_map;
    /* Since 1.4. Paint a map. */
    BambooPaintMapFn paint_map;
    /* Since 1.4. Send map pixels to one player. */
    BambooSendMapFn send_map;
    /* Since 1.4. Microseconds left in this island's tick. */
    BambooIslandTimeLeftFn island_time_left;
    /* Since 1.4. Read server health on any thread. */
    BambooServerMetricsFn server_metrics;
    /* Since 1.4. Read a chunk in the background. */
    BambooReadChunkFn read_chunk;
    /* Since 1.4. Drop a chunk so it generates again. */
    BambooRegenerateChunkFn regenerate_chunk;
    /* Since 1.4. Answer whoever ran the command. */
    BambooReplyFn reply;
    /* Since 1.4. Read the command sender. */
    BambooSenderInfoFn sender_info;
    /* Since 1.4. Queue a command; done gets the result value as its first argument. */
    BambooRunCommandFn run_command;
    /* Since 1.4. List permission nodes on any thread. */
    BambooPermissionNodeAtFn permission_node_at;
    /* Since 1.4. Resend the command tree, zero for everyone. */
    BambooRefreshCommandsFn refresh_commands;
    /* Since 1.4. Take over a vanilla command name during on_load. */
    BambooOverrideCommandFn override_command;
    /* Since 1.4. Let another plugin post entries, * for all. */
    BambooShareCurrencyFn share_currency;
    /* Since 1.4. Rank accounts by balance. */
    BambooCurrencyTopFn currency_top;
    /* Since 1.4. Wait for the ledger to reach disk, in background tasks only. */
    BambooSyncCurrencyFn sync_currency;
    /* Since 1.4. Offer a synchronous service. */
    BambooProvideCallFn provide_call;
    /* Since 1.4. Call another plugin synchronously. */
    BambooCallServiceFn call_service;
    /* Since 1.4. Get a handle usable from other threads. */
    BambooRemoteFn remote;
    /* Since 1.4. Schedule a task from any thread. */
    BambooRemoteScheduleFn remote_schedule;
    /* Since 1.4. Log from any thread. */
    BambooRemoteLogFn remote_log;
    /* Since 1.4. Borrow the islands of several players together. */
    BambooRunTogetherFn run_together;
    /* Since 1.4. Why it did not happen, inside retired only. */
    BambooRetireReasonFn retire_reason;
    /* Since 1.4. Why the last call on this thread failed. */
    BambooLastErrorFn last_error;
    /* Since 1.4. How to combine a slot when islands merge, during on_load. */
    BambooOnIslandsMergedFn on_islands_merged;
    /* Since 1.4. Your data directory inside the world, read-only during on_load. */
    BambooWorldDirectoryFn world_directory;
} BambooHostTable;
/* Metadata borrowed during on_load. */
typedef struct BambooLoadInfo {
    /* Structure size. */
    uint32_t size;
    /* Absolute UTF-8 plugin directory. */
    BambooStr plugin_dir;
} BambooLoadInfo;
/* Load and register. */
typedef BambooStatus (*BambooLoadFn)(const BambooHostTable * host, const BambooLoadInfo * info);
/* Enable or disable. */
typedef BambooStatus (*BambooLifecycleFn)(void);
/* Static descriptor returned by the entry point. */
typedef struct BambooPluginDescriptor {
    /* Structure size. */
    uint32_t size;
    /* ABI major version. */
    uint16_t abi_major;
    /* ABI minor version. */
    uint16_t abi_minor;
    /* Before the world opens. */
    BambooLoadFn on_load;
    /* Before the first tick. */
    BambooLifecycleFn on_enable;
    /* Before the final save, with no other callback running. */
    BambooLifecycleFn on_disable;
} BambooPluginDescriptor;
/* HeldSlotChange. */
#define BAMBOO_HELD_SLOT_CHANGE ((uint16_t)38)
/* HeldSlotChange. */
typedef struct BambooHeldSlotChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player or zero. */
    BambooHandle player;
    /* Previous hotbar slot. */
    uint8_t previous;
    /* Requested hotbar slot. */
    uint8_t proposed;
} BambooHeldSlotChange;
/* ItemConsume. */
#define BAMBOO_ITEM_CONSUME ((uint16_t)39)
/* ItemConsume. */
typedef struct BambooItemConsume {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player or zero. */
    BambooHandle player;
    /* Hand. */
    uint8_t hand;
    /* Item ID. */
    int32_t item;
    /* Stack count before use. */
    int32_t count;
} BambooItemConsume;
/* InventoryDrag. */
#define BAMBOO_INVENTORY_DRAG ((uint16_t)40)
/* InventoryDrag. */
typedef struct BambooInventoryDrag {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player or zero. */
    BambooHandle player;
    /* Container ID. */
    int32_t container;
    /* Distribution mode. */
    int32_t mode;
    /* Cursor item. */
    int32_t item;
    /* Cursor count. */
    int32_t count;
    /* Little-endian u16 slots in selection order. */
    BambooBytes slots;
} BambooInventoryDrag;
/* CraftResult. */
#define BAMBOO_CRAFT_RESULT ((uint16_t)41)
/* CraftResult. */
typedef struct BambooCraftResult {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player or zero. */
    BambooHandle player;
    /* Container ID. */
    int32_t container;
    /* Menu type. */
    int32_t menu_type;
    /* Result slot. */
    int32_t slot;
    /* Result item. */
    int32_t item;
    /* Result count. */
    int32_t count;
} BambooCraftResult;
/* EntityTame. */
#define BAMBOO_ENTITY_TAME ((uint16_t)42)
/* EntityTame. */
typedef struct BambooEntityTame {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player or zero. */
    BambooHandle player;
    /* Animal. */
    BambooEntitySubject subject;
    /* Proposed owner. */
    BambooUuid owner_uuid;
} BambooEntityTame;
/* EntityBreed. */
#define BAMBOO_ENTITY_BREED ((uint16_t)43)
/* EntityBreed. */
typedef struct BambooEntityBreed {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player or zero. */
    BambooHandle player;
    /* Offspring. */
    BambooEntitySubject subject;
    /* First parent or zero. */
    BambooHandle parent;
    /* Second parent or zero. */
    BambooHandle partner;
} BambooEntityBreed;
/* ProjectileHit. */
#define BAMBOO_PROJECTILE_HIT ((uint16_t)44)
/* ProjectileHit. */
typedef struct BambooProjectileHit {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player or zero. */
    BambooHandle player;
    /* Projectile. */
    BambooEntitySubject subject;
    /* Hit entity or zero for blocks. */
    BambooHandle target;
    /* Hit block or cell of entity contact. */
    BambooBlockPos pos;
    /* Face or minus one for entity hits. */
    int32_t face;
} BambooProjectileHit;
/* TargetChange. */
#define BAMBOO_TARGET_CHANGE ((uint16_t)45)
/* TargetChange. */
typedef struct BambooTargetChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player or zero. */
    BambooHandle player;
    /* Attacking mob. */
    BambooEntitySubject subject;
    /* Previous target or zero. */
    BambooHandle previous;
    /* Proposed target or zero. */
    BambooHandle proposed;
} BambooTargetChange;
/* EntityRide. */
#define BAMBOO_ENTITY_RIDE ((uint16_t)46)
/* EntityRide. */
typedef struct BambooEntityRide {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player or zero. */
    BambooHandle player;
    /* Passenger. */
    BambooHandle rider;
    /* Vehicle. */
    BambooHandle vehicle;
    /* One for mounting. */
    uint8_t mounting;
    /* One when cancellable. */
    uint8_t can_cancel;
    /* Cause. */
    uint8_t reason;
} BambooEntityRide;
/* Voluntary. */
#define BAMBOO_RIDE_VOLUNTARY ((uint8_t)0)
/* Vehicle removed. */
#define BAMBOO_RIDE_VEHICLE_REMOVED ((uint8_t)1)
/* Passenger removed. */
#define BAMBOO_RIDE_PASSENGER_REMOVED ((uint8_t)2)
/* Dimension change. */
#define BAMBOO_RIDE_DIMENSION ((uint8_t)3)
/* Other forced change. */
#define BAMBOO_RIDE_OTHER ((uint8_t)4)
/* Local console command. */
#define BAMBOO_CONSOLE_COMMAND ((uint16_t)47)
/* Local console input before parsing. */
typedef struct BambooConsoleCommand {
    /* Event prefix. */
    BambooEventHeader header;
    /* Input with one optional leading slash removed. */
    BambooStr text;
} BambooConsoleCommand;
/* Copy the current listener's response. */
typedef BambooStatus (*BambooNetworkReplyFn)(BambooStr value);
/* Authenticated pre-login. */
#define BAMBOO_PRE_LOGIN ((uint16_t)48)
/* Login admission snapshot. */
typedef struct BambooPreLogin {
    /* Event prefix. */
    BambooEventHeader header;
    /* Authenticated identity. */
    BambooUuid uuid;
    /* Authenticated name. */
    BambooStr name;
    /* Player address. */
    BambooStr address;
    /* Current refusal reason. */
    BambooStr reason;
    /* Set refusal reason. */
    BambooNetworkReplyFn reply;
} BambooPreLogin;
/* Server list request. */
#define BAMBOO_SERVER_LIST_PING ((uint16_t)49)
/* Editable server listing. */
typedef struct BambooServerListPing {
    /* Event prefix. */
    BambooEventHeader header;
    /* JSON of every listing field, see docs/plugin-api.md. */
    BambooStr listing;
    /* Replace listing fields. */
    BambooNetworkReplyFn reply;
} BambooServerListPing;
/* Player channel payload. */
#define BAMBOO_PLUGIN_MESSAGE ((uint16_t)50)
/* Payload received on the player's island. */
typedef struct BambooPluginMessage {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Channel. */
    BambooStr channel;
    /* Bytes. */
    BambooBytes data;
} BambooPluginMessage;
/* Explosion about to destroy blocks. */
#define BAMBOO_BLOCK_EXPLODE ((uint16_t)51)
/* Before an explosion destroys blocks; cells via the host table. */
typedef struct BambooBlockExplode {
    /* Event prefix. */
    BambooEventHeader header;
    /* Centre. */
    BambooLocation location;
    /* Power. */
    float power;
    /* Direct source entity type or minus one. */
    int32_t source_type;
    /* Direct source entity or zero. */
    BambooHandle source;
} BambooBlockExplode;
/* Piston about to move blocks. */
#define BAMBOO_PISTON_MOVE ((uint16_t)52)
/* Piston about to move blocks. */
typedef struct BambooPistonMove {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Piston base. */
    BambooBlockPos pos;
    /* Piston facing. */
    uint8_t direction;
    /* One when extending, zero for a sticky pull. */
    uint8_t extending;
    /* Moved cells as a BlockPos array. */
    BambooBytes moved;
    /* Destroyed cells as a BlockPos array. */
    BambooBytes destroyed;
} BambooPistonMove;
/* Fluid about to flow. */
#define BAMBOO_FLUID_FLOW ((uint16_t)53)
/* Fluid about to flow. */
typedef struct BambooFluidFlow {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Source cell. */
    BambooBlockPos from;
    /* Target cell. */
    BambooBlockPos to;
    /* Direction. */
    uint8_t direction;
    /* Previous target state. */
    BambooHandle previous;
    /* Proposed fluid block. */
    BambooHandle proposed;
} BambooFluidFlow;
/* Fire about to burn a block. */
#define BAMBOO_BLOCK_BURN ((uint16_t)54)
/* Fire about to burn a block. */
typedef struct BambooBlockBurn {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Fire cell. */
    BambooBlockPos fire;
    /* Burning cell. */
    BambooBlockPos pos;
    /* Previous state. */
    BambooHandle previous;
    /* Fire or air. */
    BambooHandle proposed;
} BambooBlockBurn;
/* Fire about to spread. */
#define BAMBOO_FIRE_SPREAD ((uint16_t)55)
/* Fire about to spread. */
typedef struct BambooFireSpread {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Fire cell. */
    BambooBlockPos fire;
    /* Target cell. */
    BambooBlockPos pos;
    /* Previous state. */
    BambooHandle previous;
    /* Fire state. */
    BambooHandle proposed;
} BambooFireSpread;
/* Random tick growth. */
#define BAMBOO_BLOCK_GROW ((uint16_t)56)
/* Random tick growth. */
typedef struct BambooBlockGrow {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Cell. */
    BambooBlockPos pos;
    /* Previous state. */
    BambooHandle previous;
    /* Proposed state. */
    BambooHandle proposed;
} BambooBlockGrow;
/* Spread to another cell. */
#define BAMBOO_BLOCK_SPREAD ((uint16_t)57)
/* Spread to another cell. */
typedef struct BambooBlockSpread {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Source cell. */
    BambooBlockPos source;
    /* Target cell. */
    BambooBlockPos pos;
    /* Previous state. */
    BambooHandle previous;
    /* Proposed state. */
    BambooHandle proposed;
} BambooBlockSpread;
/* Leaves about to decay. */
#define BAMBOO_LEAVES_DECAY ((uint16_t)58)
/* Leaves about to decay. */
typedef struct BambooLeavesDecay {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Leaves cell. */
    BambooBlockPos pos;
    /* Leaves state. */
    BambooHandle state;
} BambooLeavesDecay;
/* Block about to form. */
#define BAMBOO_BLOCK_FORM ((uint16_t)59)
/* Before weather, fluids, surroundings or an entity form a block. */
typedef struct BambooBlockForm {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Cell. */
    BambooBlockPos pos;
    /* Previous state. */
    BambooHandle previous;
    /* Proposed state. */
    BambooHandle proposed;
    /* Forming entity or player, zero for the world. */
    BambooHandle entity;
} BambooBlockForm;
/* Block about to fade. */
#define BAMBOO_BLOCK_FADE ((uint16_t)60)
/* Before a block melts, dries or fades. */
typedef struct BambooBlockFade {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Cell. */
    BambooBlockPos pos;
    /* Previous state. */
    BambooHandle previous;
    /* Proposed state. */
    BambooHandle proposed;
} BambooBlockFade;
/* Entity about to change a block. */
#define BAMBOO_ENTITY_CHANGE_BLOCK ((uint16_t)61)
/* Before a mob or player changes one block. */
typedef struct BambooEntityChangeBlock {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity or player. */
    BambooHandle entity;
    /* Dimension. */
    BambooHandle dimension;
    /* Cell. */
    BambooBlockPos pos;
    /* Previous state. */
    BambooHandle previous;
    /* Proposed state. */
    BambooHandle proposed;
} BambooEntityChangeBlock;
/* Bone meal growth. */
#define BAMBOO_BLOCK_FERTILIZE ((uint16_t)62)
/* Bone meal changed blocks; cells via the host table. */
typedef struct BambooBlockFertilize {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player, zero for a dispenser. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Fertilized cell. */
    BambooBlockPos pos;
} BambooBlockFertilize;
/* Farmland moisture change. */
#define BAMBOO_MOISTURE_CHANGE ((uint16_t)63)
/* Before farmland gets wetter or drier. */
typedef struct BambooMoistureChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Farmland cell. */
    BambooBlockPos pos;
    /* Previous state. */
    BambooHandle previous;
    /* Proposed state. */
    BambooHandle proposed;
} BambooMoistureChange;
/* Sponge about to absorb. */
#define BAMBOO_SPONGE_ABSORB ((uint16_t)64)
/* Before a sponge absorbs; cells via the host table. */
typedef struct BambooSpongeAbsorb {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Sponge cell. */
    BambooBlockPos pos;
} BambooSpongeAbsorb;
/* Cauldron level change. */
#define BAMBOO_CAULDRON_LEVEL_CHANGE ((uint16_t)65)
/* Before a cauldron's contents or level change. */
typedef struct BambooCauldronLevelChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity or player, zero if none. */
    BambooHandle entity;
    /* Dimension. */
    BambooHandle dimension;
    /* Cauldron cell. */
    BambooBlockPos pos;
    /* Previous state. */
    BambooHandle previous;
    /* Proposed state. */
    BambooHandle proposed;
    /* Reason. */
    uint8_t reason;
} BambooCauldronLevelChange;
/* Cauldron change: Scooped with a bucket. */
#define BAMBOO_CAULDRON_BUCKET_FILL ((uint8_t)0)
/* Cauldron change: Emptied a bucket into it. */
#define BAMBOO_CAULDRON_BUCKET_EMPTY ((uint8_t)1)
/* Cauldron change: Filled a bottle. */
#define BAMBOO_CAULDRON_BOTTLE_FILL ((uint8_t)2)
/* Cauldron change: Poured a water bottle. */
#define BAMBOO_CAULDRON_BOTTLE_EMPTY ((uint8_t)3)
/* Cauldron change: Washed a banner. */
#define BAMBOO_CAULDRON_BANNER_WASH ((uint8_t)4)
/* Cauldron change: Washed a dyed item. */
#define BAMBOO_CAULDRON_ARMOR_WASH ((uint8_t)5)
/* Cauldron change: Washed a shulker box. */
#define BAMBOO_CAULDRON_SHULKER_WASH ((uint8_t)6)
/* Cauldron change: A burning entity was extinguished. */
#define BAMBOO_CAULDRON_EXTINGUISH ((uint8_t)7)
/* Cauldron change: Rain, snow or dripstone. */
#define BAMBOO_CAULDRON_NATURAL_FILL ((uint8_t)8)
/* Block about to teleport. */
#define BAMBOO_BLOCK_TELEPORT ((uint16_t)66)
/* Before a dragon egg teleports. */
typedef struct BambooBlockTeleport {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Origin. */
    BambooBlockPos from;
    /* Destination. */
    BambooBlockPos to;
    /* Block state. */
    BambooHandle state;
} BambooBlockTeleport;
/* Block about to be ignited. */
#define BAMBOO_BLOCK_IGNITE ((uint16_t)67)
/* Before lightning, explosions, fireballs, crystals, flint and steel, fire charges, dispensers
 * or burning projectiles ignite a block. */
typedef struct BambooBlockIgnite {
    /* Event prefix. */
    BambooEventHeader header;
    /* Igniting entity, player or projectile owner; zero if none. */
    BambooHandle entity;
    /* Dimension. */
    BambooHandle dimension;
    /* Ignited cell. */
    BambooBlockPos pos;
    /* Previous state. */
    BambooHandle previous;
    /* Fire, or the lit campfire or candle. */
    BambooHandle proposed;
    /* Cause. */
    uint8_t cause;
} BambooBlockIgnite;
/* Ignite cause: Lightning. */
#define BAMBOO_IGNITE_LIGHTNING ((uint8_t)0)
/* Ignite cause: An explosion's fire. */
#define BAMBOO_IGNITE_EXPLOSION ((uint8_t)1)
/* Ignite cause: A small fireball. */
#define BAMBOO_IGNITE_FIREBALL ((uint8_t)2)
/* Ignite cause: An end crystal. */
#define BAMBOO_IGNITE_ENDER_CRYSTAL ((uint8_t)3)
/* Ignite cause: A player's flint and steel. */
#define BAMBOO_IGNITE_FLINT_AND_STEEL ((uint8_t)4)
/* Ignite cause: A player's fire charge. */
#define BAMBOO_IGNITE_FIRE_CHARGE ((uint8_t)5)
/* Ignite cause: Flint and steel in a dispenser. */
#define BAMBOO_IGNITE_DISPENSER ((uint8_t)6)
/* Ignite cause: A burning projectile. */
#define BAMBOO_IGNITE_ARROW ((uint8_t)7)
/* TNT about to be primed. */
#define BAMBOO_TNT_PRIME ((uint16_t)68)
/* Before a TNT block becomes primed TNT. */
typedef struct BambooTntPrime {
    /* Event prefix. */
    BambooEventHeader header;
    /* Priming entity, player or projectile owner; zero if none. */
    BambooHandle entity;
    /* Dimension. */
    BambooHandle dimension;
    /* TNT cell. */
    BambooBlockPos pos;
    /* Cause. */
    uint8_t cause;
} BambooTntPrime;
/* Prime cause: Fire. */
#define BAMBOO_PRIME_FIRE ((uint8_t)0)
/* Prime cause: Redstone. */
#define BAMBOO_PRIME_REDSTONE ((uint8_t)1)
/* Prime cause: A player's flint and steel or fire charge. */
#define BAMBOO_PRIME_PLAYER ((uint8_t)2)
/* Prime cause: An explosion. */
#define BAMBOO_PRIME_EXPLOSION ((uint8_t)3)
/* Prime cause: A burning projectile. */
#define BAMBOO_PRIME_PROJECTILE ((uint8_t)4)
/* Prime cause: Flint and steel in a dispenser. */
#define BAMBOO_PRIME_DISPENSER ((uint8_t)5)
/* Tree or huge mushroom grown. */
#define BAMBOO_STRUCTURE_GROW ((uint16_t)69)
/* After a sapling, mushroom or fungus grows into its structure; cells via event_blocks. */
typedef struct BambooStructureGrow {
    /* Event prefix. */
    BambooEventHeader header;
    /* Bone meal player; zero for random ticks, dispensers and villagers. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Sapling, mushroom or fungus cell. */
    BambooBlockPos pos;
    /* The sapling, mushroom or fungus before growing. */
    BambooHandle previous;
    /* One when grown by bone meal. */
    uint8_t bonemeal;
} BambooStructureGrow;
/* Flowing fluid about to change level or dry up. */
#define BAMBOO_FLUID_LEVEL_CHANGE ((uint16_t)70)
/* Before a non-source fluid rewrites its own cell with a recomputed level or air. */
typedef struct BambooFluidLevelChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Fluid cell. */
    BambooBlockPos pos;
    /* Previous state. */
    BambooHandle previous;
    /* New fluid block, or air when drying up. */
    BambooHandle proposed;
} BambooFluidLevelChange;
/* Dispenser or dropper about to dispense. */
#define BAMBOO_BLOCK_DISPENSE ((uint16_t)71)
/* Before a dispenser runs an item behaviour or a dropper throws an item. */
typedef struct BambooBlockDispense {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Dispenser or dropper cell. */
    BambooBlockPos pos;
    /* Item id in the chosen slot. */
    int32_t item;
    /* Count in the chosen slot. */
    int32_t count;
    /* Chosen slot. */
    uint8_t slot;
    /* Facing. */
    uint8_t direction;
    /* One for a dropper. */
    uint8_t dropper;
} BambooBlockDispense;
/* Furnace about to consume fuel. */
#define BAMBOO_FURNACE_BURN ((uint16_t)72)
/* Before a furnace lights up on a fuel item; burn ticks via event_amount. */
typedef struct BambooFurnaceBurn {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Furnace cell. */
    BambooBlockPos pos;
    /* Fuel item id. */
    int32_t fuel;
    /* Vanilla burn ticks. */
    int32_t burn_time;
    /* COOK_* station. */
    uint8_t station;
} BambooFurnaceBurn;
/* Furnace or campfire about to finish a cook. */
#define BAMBOO_BLOCK_COOK ((uint16_t)73)
/* Before a furnace or campfire turns an ingredient into its result. */
typedef struct BambooBlockCook {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Furnace or campfire cell. */
    BambooBlockPos pos;
    /* Ingredient item id. */
    int32_t source;
    /* Result item id. */
    int32_t result;
    /* Result count. */
    int32_t count;
    /* COOK_* station. */
    uint8_t station;
    /* Campfire slot, zero for furnaces. */
    uint8_t slot;
} BambooBlockCook;
/* Station: Furnace. */
#define BAMBOO_COOK_FURNACE ((uint8_t)0)
/* Station: Blast furnace. */
#define BAMBOO_COOK_BLAST_FURNACE ((uint8_t)1)
/* Station: Smoker. */
#define BAMBOO_COOK_SMOKER ((uint8_t)2)
/* Station: Campfire. */
#define BAMBOO_COOK_CAMPFIRE ((uint8_t)3)
/* Brewing stand about to finish. */
#define BAMBOO_BREW ((uint16_t)74)
/* Before a brewing stand turns its bottles into the results. */
typedef struct BambooBrew {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Brewing stand cell. */
    BambooBlockPos pos;
    /* Ingredient item id. */
    int32_t ingredient;
    /* Remaining fuel uses. */
    int32_t fuel;
} BambooBrew;
/* Hopper or dropper about to move an item. */
#define BAMBOO_INVENTORY_MOVE_ITEM ((uint16_t)75)
/* Before a hopper pushes or pulls, a hopper minecart pulls, or a dropper inserts an item between
 * containers. */
typedef struct BambooInventoryMoveItem {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Source container cell. */
    BambooBlockPos from;
    /* Destination container cell. */
    BambooBlockPos to;
    /* Source entity container, or zero. */
    BambooHandle from_entity;
    /* Destination entity container, or zero. */
    BambooHandle to_entity;
    /* Moved item id. */
    int32_t item;
    /* Moved count. */
    int32_t count;
    /* One when the source pushes, zero when the destination pulls. */
    uint8_t source_initiated;
} BambooInventoryMoveItem;
/* Note block about to play. */
#define BAMBOO_NOTE_PLAY ((uint16_t)76)
/* Before a note block queues its play event from a hit, a use or redstone. */
typedef struct BambooNotePlay {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player who hit or used it; zero for redstone. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Note block cell. */
    BambooBlockPos pos;
    /* Instrument, numbered in vanilla NoteBlockInstrument order. */
    uint8_t instrument;
    /* Note 0-24. */
    uint8_t note;
} BambooNotePlay;
/* Bell about to ring. */
#define BAMBOO_BELL_RING ((uint16_t)77)
/* Before a bell rings from a player, a projectile, a villager, redstone or an explosion. */
typedef struct BambooBellRing {
    /* Event prefix. */
    BambooEventHeader header;
    /* Ringing entity, player or projectile; zero for redstone and explosions. */
    BambooHandle entity;
    /* Dimension. */
    BambooHandle dimension;
    /* Bell cell. */
    BambooBlockPos pos;
    /* Hit direction id, the bell's facing when none is given. */
    uint8_t direction;
} BambooBellRing;
/* Block about to accept a game event. */
#define BAMBOO_BLOCK_RECEIVE_GAME_EVENT ((uint16_t)78)
/* Before a sculk sensor, calibrated sensor or shrieker accepts a vibration, or a catalyst
 * accepts a death. */
typedef struct BambooBlockReceiveGameEvent {
    /* Event prefix. */
    BambooEventHeader header;
    /* Source entity or player of the event; zero if none. */
    BambooHandle entity;
    /* Dimension. */
    BambooHandle dimension;
    /* Receiving block cell. */
    BambooBlockPos pos;
    /* Event source X. */
    double x;
    /* Event source Y. */
    double y;
    /* Event source Z. */
    double z;
    /* Game event registry id. */
    uint8_t game_event;
} BambooBlockReceiveGameEvent;
/* Block about to drop experience. */
#define BAMBOO_BLOCK_EXP ((uint16_t)79)
/* After a broken ore, sculk block or spawner computes its experience and before orbs spawn;
 * amount via event_amount, not cancellable. */
typedef struct BambooBlockExp {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Broken cell. */
    BambooBlockPos pos;
    /* Broken block state. */
    BambooHandle state;
    /* Vanilla experience. */
    int32_t experience;
} BambooBlockExp;
/* Portal or end platform about to be built. */
#define BAMBOO_PORTAL_CREATE ((uint16_t)80)
/* Before fire lights a nether portal, a paired portal is built for a traveller, or the end
 * platform is placed. */
typedef struct BambooPortalCreate {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity or player causing it; zero when unknown. */
    BambooHandle entity;
    /* Dimension. */
    BambooHandle dimension;
    /* Minimum corner of the cells to write. */
    BambooBlockPos min;
    /* Maximum corner, inclusive. */
    BambooBlockPos max;
    /* PORTAL_* reason. */
    uint8_t reason;
} BambooPortalCreate;
/* Portal reason: fire lit a frame. */
#define BAMBOO_PORTAL_FIRE ((uint8_t)0)
/* Portal reason: paired portal for a traveller. */
#define BAMBOO_PORTAL_NETHER_PAIR ((uint8_t)1)
/* Portal reason: end platform. */
#define BAMBOO_PORTAL_END_PLATFORM ((uint8_t)2)
/* Broken block about to drop items. */
#define BAMBOO_BLOCK_DROP_ITEM ((uint16_t)81)
/* After a broken block computes its drops and before the item entities spawn; the list via
 * event_items. */
typedef struct BambooBlockDropItem {
    /* Event prefix. */
    BambooEventHeader header;
    /* Mining player, or the player behind a blast; zero otherwise. */
    BambooHandle player;
    /* Breaking entity or blast source; zero if none. */
    BambooHandle entity;
    /* Dimension. */
    BambooHandle dimension;
    /* Broken cell. */
    BambooBlockPos pos;
    /* Broken block state. */
    BambooHandle state;
    /* Cause, one of DROP_*. */
    uint8_t cause;
} BambooBlockDropItem;
/* Mined by a player. */
#define BAMBOO_DROP_PLAYER ((uint8_t)0)
/* An explosion. */
#define BAMBOO_DROP_EXPLOSION ((uint8_t)1)
/* Destroyed by an entity. */
#define BAMBOO_DROP_ENTITY ((uint8_t)2)
/* Pistons, water, lost support, leaf decay and other block logic. */
#define BAMBOO_DROP_BLOCK ((uint8_t)3)
/* Furnace, campfire or brewing stand about to start an item. */
#define BAMBOO_COOK_START ((uint16_t)82)
/* Before a furnace starts its next input, a campfire takes food or a brewing stand starts a
 * brew; total ticks via event_amount, not cancellable. */
typedef struct BambooCookStart {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Block cell. */
    BambooBlockPos pos;
    /* COOK_* station; COOK_BREWING_STAND for brewing stands. */
    uint8_t station;
    /* Input or ingredient item id. */
    int32_t item;
    /* Vanilla total ticks. */
    int32_t total;
} BambooCookStart;
/* Brewing stand. */
#define BAMBOO_COOK_BREWING_STAND ((uint8_t)4)
/* Player taking furnace output and experience. */
#define BAMBOO_FURNACE_EXTRACT ((uint16_t)83)
/* Before orbs spawn for a player taking furnace output; experience via event_amount, not
 * cancellable. */
typedef struct BambooFurnaceExtract {
    /* Event prefix. */
    BambooEventHeader header;
    /* Taking player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Furnace cell. */
    BambooBlockPos pos;
    /* COOK_* station. */
    uint8_t station;
    /* Vanilla experience. */
    int32_t experience;
} BambooFurnaceExtract;
/* Brewing stand about to consume fuel. */
#define BAMBOO_BREWING_FUEL ((uint16_t)84)
/* Before a brewing stand eats a fuel item; the refilled uses via event_amount. */
typedef struct BambooBrewingFuel {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Brewing stand. */
    BambooBlockPos pos;
    /* Fuel item id. */
    int32_t fuel;
    /* Vanilla refilled uses. */
    int32_t uses;
} BambooBrewingFuel;
/* Hopper or hopper minecart about to pick up an item entity. */
#define BAMBOO_INVENTORY_PICKUP_ITEM ((uint16_t)85)
/* Before a hopper block or hopper minecart absorbs an item entity. */
typedef struct BambooInventoryPickupItem {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Hopper cell, or the cell a hopper minecart is in. */
    BambooBlockPos pos;
    /* Hopper minecart; zero for a hopper block. */
    BambooHandle cart;
    /* The item entity. */
    BambooHandle item_entity;
    /* Item id. */
    int32_t item;
    /* Stack count on the ground. */
    int32_t count;
} BambooInventoryPickupItem;
/* Dispenser about to equip an entity. */
#define BAMBOO_BLOCK_DISPENSE_ARMOR ((uint16_t)86)
/* Before a dispenser equips the entity in front with an equippable item. */
typedef struct BambooBlockDispenseArmor {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Dispenser. */
    BambooBlockPos pos;
    /* Entity to equip. */
    BambooHandle entity;
    /* Item id. */
    int32_t item;
    /* Equipment slot (the Equippable slot id). */
    uint8_t slot;
} BambooBlockDispenseArmor;
/* Dispenser about to shear an entity. */
#define BAMBOO_BLOCK_SHEAR_ENTITY ((uint16_t)87)
/* Before a dispenser's shears shear a sheep, mooshroom, bogged, snow golem or sulfur cube; leash
 * snipping is not included. */
typedef struct BambooBlockShearEntity {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Dispenser. */
    BambooBlockPos pos;
    /* Entity to shear. */
    BambooHandle entity;
    /* Shears item id. */
    int32_t tool;
} BambooBlockShearEntity;
/* Crafter about to craft. */
#define BAMBOO_CRAFTER_CRAFT ((uint16_t)88)
/* After a crafter assembles its result and before it ejects it and spends the grid; the result
 * via event_items. */
typedef struct BambooCrafterCraft {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Crafter. */
    BambooBlockPos pos;
    /* Vanilla result item id. */
    int32_t item;
    /* Vanilla result count. */
    int32_t count;
} BambooCrafterCraft;
/* Composter about to take an item. */
#define BAMBOO_COMPOST_ITEM ((uint16_t)89)
/* After a composter rolls the layers for an item from a player or a hopper and before it writes;
 * layers via event_amount. */
typedef struct BambooCompostItem {
    /* Event prefix. */
    BambooEventHeader header;
    /* Composting player; zero for a hopper. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Composter. */
    BambooBlockPos pos;
    /* Item id. */
    int32_t item;
    /* Vanilla rolled layers; zero adds none. */
    int32_t layers;
} BambooCompostItem;
/* Spawner or trial spawner about to spawn a mob. */
#define BAMBOO_SPAWNER_SPAWN ((uint16_t)90)
/* After a spawner or trial spawner builds a mob that passed every spawn check and before it
 * enters the world. */
typedef struct BambooSpawnerSpawn {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Spawner cell; a spawner minecart's own cell. */
    BambooBlockPos pos;
    /* The mob, built but not yet in the world. */
    BambooHandle entity;
    /* Entity type. */
    int32_t entity_type;
    /* Spawn location. */
    BambooLocation location;
    /* One for a trial spawner. */
    uint8_t trial;
} BambooSpawnerSpawn;
/* Beacon about to give a player an effect. */
#define BAMBOO_BEACON_EFFECT ((uint16_t)91)
/* Before a beacon's 80-tick pulse gives one player its primary or secondary effect; once per
 * player and effect. */
typedef struct BambooBeaconEffect {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Beacon. */
    BambooBlockPos pos;
    /* Effect registry id. */
    int32_t effect;
    /* Amplifier. */
    int32_t amplifier;
    /* Duration in ticks. */
    int32_t duration;
    /* One for the primary effect. */
    uint8_t primary;
} BambooBeaconEffect;
/* Vault or trial spawner about to dispense loot. */
#define BAMBOO_BLOCK_DISPENSE_LOOT ((uint16_t)92)
/* After a vault resolves its reward for a key and before it unlocks, or a trial spawner resolves
 * a reward and before ejecting; the loot via event_items. */
typedef struct BambooBlockDispenseLoot {
    /* Event prefix. */
    BambooEventHeader header;
    /* Key player; zero for a trial spawner. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Vault or trial spawner. */
    BambooBlockPos pos;
    /* One for a trial spawner. */
    uint8_t trial;
} BambooBlockDispenseLoot;
/* Vault about to change state. */
#define BAMBOO_VAULT_CHANGE_STATE ((uint16_t)93)
/* Before a vault switches between inactive, active, unlocking and ejecting and writes its block. */
typedef struct BambooVaultChangeState {
    /* Event prefix. */
    BambooEventHeader header;
    /* Key player for unlocking; zero otherwise. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Vault. */
    BambooBlockPos pos;
    /* Previous state. */
    uint8_t from;
    /* New state. */
    uint8_t to;
} BambooVaultChangeState;
/* Inactive. */
#define BAMBOO_VAULT_INACTIVE ((uint8_t)0)
/* Active. */
#define BAMBOO_VAULT_ACTIVE ((uint8_t)1)
/* Unlocking. */
#define BAMBOO_VAULT_UNLOCKING ((uint8_t)2)
/* Ejecting. */
#define BAMBOO_VAULT_EJECTING ((uint8_t)3)
/* Warden or allay about to accept a vibration. */
#define BAMBOO_ENTITY_RECEIVE_GAME_EVENT ((uint16_t)94)
/* Before an entity listener such as a warden or allay records a game event as a vibration
 * candidate; the entity side of BlockReceiveGameEvent, with no Paper counterpart. */
typedef struct BambooEntityReceiveGameEvent {
    /* Event prefix. */
    BambooEventHeader header;
    /* Listening entity. */
    BambooHandle entity;
    /* Dimension. */
    BambooHandle dimension;
    /* Source entity or player; zero if none. */
    BambooHandle source_entity;
    /* Game event registry id. */
    uint8_t event;
    /* Event source position. */
    BambooLocation location;
} BambooEntityReceiveGameEvent;
/* Player about to start digging a block. */
#define BAMBOO_BLOCK_DAMAGE ((uint16_t)95)
/* After a survival or adventure player starts digging and the first hit's progress is known,
 * before deciding whether the block breaks at once; instant break via event_amount, 0 or 1. */
typedef struct BambooBlockDamage {
    /* Event prefix. */
    BambooEventHeader header;
    /* Digging player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Dug cell. */
    BambooBlockPos pos;
    /* Block state. */
    BambooHandle state;
    /* Clicked face, a Direction id. */
    uint8_t face;
    /* Main-hand item id. */
    int32_t item;
    /* Whether vanilla breaks it at once. */
    uint8_t insta_break;
} BambooBlockDamage;
/* Player stopped digging a block midway. */
#define BAMBOO_BLOCK_DAMAGE_ABORT ((uint16_t)96)
/* After a player aborts digging and the cracks are cleared; not cancellable. */
typedef struct BambooBlockDamageAbort {
    /* Event prefix. */
    BambooEventHeader header;
    /* Digging player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Aborted cell. */
    BambooBlockPos pos;
    /* Block state. */
    BambooHandle state;
    /* Main-hand item id. */
    int32_t item;
} BambooBlockDamageAbort;
/* Whether a block may be placed. */
#define BAMBOO_BLOCK_CAN_BUILD ((uint16_t)97)
/* After a player or dispenser placing a block item computes the state and vanilla's placeability
 * (survival and no entity in the way); placeability via event_amount, 0 or 1, not cancellable. */
typedef struct BambooBlockCanBuild {
    /* Event prefix. */
    BambooEventHeader header;
    /* Placing player; zero for a dispenser. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Target cell. */
    BambooBlockPos pos;
    /* State to place. */
    BambooHandle state;
    /* Vanilla's placeability. */
    uint8_t buildable;
} BambooBlockCanBuild;
/* Player about to harvest a block. */
#define BAMBOO_PLAYER_HARVEST_BLOCK ((uint16_t)98)
/* After a player's harvest of sweet berries, glow berries or honeycomb computes the items and
 * before they drop; the items via event_items. */
typedef struct BambooPlayerHarvestBlock {
    /* Event prefix. */
    BambooEventHeader header;
    /* Harvesting player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Harvested cell. */
    BambooBlockPos pos;
    /* Block state before the harvest. */
    BambooHandle state;
    /* Hand, 0 main and 1 off. */
    uint8_t hand;
} BambooPlayerHarvestBlock;
/* Player about to shear an entity. */
#define BAMBOO_PLAYER_SHEAR_ENTITY ((uint16_t)99)
/* After a player's shears compute what a shearable sheep, mooshroom, bogged, snow golem or
 * sulfur cube drops and before the cut; the drops via event_items. */
typedef struct BambooPlayerShearEntity {
    /* Event prefix. */
    BambooEventHeader header;
    /* Shearing player. */
    BambooHandle player;
    /* Sheared entity. */
    BambooHandle entity;
    /* Dimension. */
    BambooHandle dimension;
    /* Shears item id. */
    int32_t tool;
    /* Hand, 0 main and 1 off. */
    uint8_t hand;
} BambooPlayerShearEntity;
/* Player fishing. */
#define BAMBOO_PLAYER_FISH ((uint16_t)100)
typedef struct BambooPlayerFish {
    /* Event prefix. */
    BambooEventHeader header;
    /* Fishing player. */
    BambooHandle player;
    /* Bobber; zero when casting. */
    BambooHandle hook;
    /* Hooked entity; zero if none. */
    BambooHandle caught;
    /* Dimension. */
    BambooHandle dimension;
    /* FISH_* state. */
    uint8_t state;
    /* Hand, 0 main and 1 off. */
    uint8_t hand;
} BambooPlayerFish;
/* Casting. */
#define BAMBOO_FISH_CAST ((uint8_t)0)
/* Caught items. */
#define BAMBOO_FISH_CAUGHT_FISH ((uint8_t)1)
/* Hooked an entity. */
#define BAMBOO_FISH_CAUGHT_ENTITY ((uint8_t)2)
/* Bobber on the ground. */
#define BAMBOO_FISH_IN_GROUND ((uint8_t)3)
/* Reeled in empty. */
#define BAMBOO_FISH_REEL_IN ((uint8_t)4)
/* About to bite. */
#define BAMBOO_FISH_BITE ((uint8_t)5)
/* Missed bite, notification only. */
#define BAMBOO_FISH_FAILED_ATTEMPT ((uint8_t)6)
/* A fish starts approaching the bobber. */
#define BAMBOO_FISH_LURED ((uint8_t)7)
/* Player about to get into bed. */
#define BAMBOO_PLAYER_BED_ENTER ((uint16_t)101)
/* After a player's bed click computes whether sleep is possible and before lying down or setting
 * spawn; the verdict via event_amount, 0 or 1. */
typedef struct BambooPlayerBedEnter {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Bed head. */
    BambooBlockPos pos;
    /* Vanilla result BED_*. */
    uint8_t result;
} BambooPlayerBedEnter;
/* Sleep possible. */
#define BAMBOO_BED_OK ((uint8_t)0)
/* Not night nor thunder. */
#define BAMBOO_BED_NOT_POSSIBLE_NOW ((uint8_t)1)
/* Monsters nearby. */
#define BAMBOO_BED_NOT_SAFE ((uint8_t)2)
/* Too far away. */
#define BAMBOO_BED_TOO_FAR_AWAY ((uint8_t)3)
/* Obstructed. */
#define BAMBOO_BED_OBSTRUCTED ((uint8_t)4)
/* Already asleep or dead. */
#define BAMBOO_BED_OTHER_PROBLEM ((uint8_t)5)
/* Player leaving bed. */
#define BAMBOO_PLAYER_BED_LEAVE ((uint16_t)102)
/* Before a sleeping player leaves the bed, woken or forced; notice only. */
typedef struct BambooPlayerBedLeave {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Bed head. */
    BambooBlockPos pos;
    /* Vanilla wakeImmediately: 1 when hurt, teleported, changing dimension or quitting, 0 on
     * getting up or morning. */
    uint8_t forced;
} BambooPlayerBedLeave;
/* Entity explosion about to start. */
#define BAMBOO_EXPLOSION_PRIME ((uint16_t)103)
/* Before an explosion of TNT, a TNT minecart, a creeper, a sulfur cube, a wither skull, a ghast
 * fireball or an end crystal starts, ahead of its game event, rays and damage. */
typedef struct BambooExplosionPrime {
    /* Event prefix. */
    BambooEventHeader header;
    /* Exploding entity. */
    BambooHandle source;
    /* Entity type id. */
    int32_t source_type;
    /* Explosion centre. */
    BambooLocation location;
    /* Explosion power. */
    float power;
    /* Whether it sets fire. */
    uint8_t fire;
} BambooExplosionPrime;
/* Non-player entity about to use a portal. */
#define BAMBOO_ENTITY_PORTAL ((uint16_t)104)
/* Before a non-player entity done waiting in a nether portal, end portal or end gateway leaves
 * for its destination; players use ChangeDimension and PlayerTeleport. */
typedef struct BambooEntityPortal {
    /* Event prefix. */
    BambooEventHeader header;
    /* Travelling entity. */
    BambooHandle entity;
    /* Entity type id. */
    int32_t entity_type;
    /* Current position. */
    BambooLocation location;
    /* Target dimension. */
    BambooHandle to;
    /* Portal kind PORTAL_*. */
    uint8_t portal;
} BambooEntityPortal;
/* Nether portal. */
#define BAMBOO_PORTAL_NETHER ((uint8_t)0)
/* End portal. */
#define BAMBOO_PORTAL_END ((uint8_t)1)
/* End gateway. */
#define BAMBOO_PORTAL_END_GATEWAY ((uint8_t)2)
/* Player about to toggle sneaking, sprinting or flight. */
#define BAMBOO_PLAYER_TOGGLE ((uint16_t)105)
/* Before a player's sneak key, sprint or flight state changes on the server; packets that change
 * nothing do not fire. */
typedef struct BambooPlayerToggle {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* What toggles, TOGGLE_*. */
    uint8_t toggle;
    /* New state, 1 on and 0 off. */
    uint8_t state;
} BambooPlayerToggle;
/* Sneak key. */
#define BAMBOO_TOGGLE_SNEAK ((uint8_t)0)
/* Sprinting. */
#define BAMBOO_TOGGLE_SPRINT ((uint8_t)1)
/* Flight. */
#define BAMBOO_TOGGLE_FLIGHT ((uint8_t)2)
/* Player about to swap hand items. */
#define BAMBOO_PLAYER_SWAP_HANDS ((uint16_t)106)
/* Before a player's swap-hands key exchanges two different hand items; cancel only. */
typedef struct BambooPlayerSwapHands {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Main hand item id. */
    int32_t main_hand;
    /* Main hand count. */
    int32_t main_count;
    /* Off hand item id. */
    int32_t off_hand;
    /* Off hand count. */
    int32_t off_count;
} BambooPlayerSwapHands;
/* Player's item about to lose durability. */
#define BAMBOO_PLAYER_ITEM_DAMAGE ((uint16_t)107)
/* After a player's item has its durability loss computed with enchantments and before it is
 * written; the loss via event_amount. */
typedef struct BambooPlayerItemDamage {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Item id. */
    int32_t item;
    /* Equipment slot, see WEAR_*. */
    uint8_t hand;
    /* Loss before enchantments. */
    int32_t original;
} BambooPlayerItemDamage;
/* Player's item broke. */
#define BAMBOO_PLAYER_ITEM_BREAK ((uint16_t)108)
/* After a player's item runs out of durability and shrinks; notice only. */
typedef struct BambooPlayerItemBreak {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Item id. */
    int32_t item;
    /* Equipment slot, see WEAR_*. */
    uint8_t hand;
} BambooPlayerItemBreak;
/* Main hand. */
#define BAMBOO_WEAR_MAIN_HAND ((uint8_t)0)
/* Off hand. */
#define BAMBOO_WEAR_OFF_HAND ((uint8_t)1)
/* Feet. */
#define BAMBOO_WEAR_FEET ((uint8_t)2)
/* Legs. */
#define BAMBOO_WEAR_LEGS ((uint8_t)3)
/* Chest. */
#define BAMBOO_WEAR_CHEST ((uint8_t)4)
/* Head. */
#define BAMBOO_WEAR_HEAD ((uint8_t)5)
/* Mob about to pick up an item. */
#define BAMBOO_ENTITY_PICKUP_ITEM ((uint16_t)109)
/* Before a mob picks up an item it wants in its own tick (the mob half of Paper's
 * EntityPickupItemEvent; players use 26 ItemPickup). The parallel driver asks with the stack at
 * tick start and settles against what is left on the ground. */
typedef struct BambooEntityPickupItem {
    /* Event prefix. */
    BambooEventHeader header;
    /* Picking mob. */
    BambooEntitySubject subject;
    /* Item entity on the ground. */
    BambooHandle item;
    /* Item id. */
    int32_t item_id;
    /* Count on the ground. */
    int32_t count;
} BambooEntityPickupItem;
/* Non-player entity about to teleport itself. */
#define BAMBOO_ENTITY_TELEPORT ((uint16_t)110)
/* Before a non-player entity moves to the landing it found in its own tick: endermen, shulkers,
 * mobs eating chorus fruit, pets catching up with their owner, cats. The parallel driver asks
 * the island thread at the original check. */
typedef struct BambooEntityTeleport {
    /* Event prefix. */
    BambooEventHeader header;
    /* Teleporting entity at its start. */
    BambooEntitySubject subject;
    /* Landing. */
    BambooLocation to;
} BambooEntityTeleport;
/* Player or entity about to catch fire. */
#define BAMBOO_ENTITY_COMBUST ((uint16_t)111)
/* Before ignition. The parallel driver asks the island thread at the original check. */
typedef struct BambooEntityCombust {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity catching fire. */
    BambooEntitySubject subject;
    /* Source entity, zero without an external entity. */
    BambooHandle combuster;
    /* Fire ticks to set. */
    int32_t ticks;
    /* Cause, COMBUST_*. */
    uint8_t cause;
} BambooEntityCombust;
/* Sunlight. */
#define BAMBOO_COMBUST_SUN ((uint8_t)0)
/* Fire or soul fire. */
#define BAMBOO_COMBUST_FIRE ((uint8_t)1)
/* Lava. */
#define BAMBOO_COMBUST_LAVA ((uint8_t)2)
/* Burning arrow. */
#define BAMBOO_COMBUST_ARROW ((uint8_t)3)
/* Fire Aspect or Flame. */
#define BAMBOO_COMBUST_ENCHANTMENT ((uint8_t)4)
/* Small fireball. */
#define BAMBOO_COMBUST_FIREBALL ((uint8_t)5)
/* An unarmed burning zombie. */
#define BAMBOO_COMBUST_ZOMBIE ((uint8_t)6)
/* Lightning strike. */
#define BAMBOO_COMBUST_LIGHTNING ((uint8_t)7)
/* A fireball sustaining its own flames. */
#define BAMBOO_COMBUST_PROJECTILE ((uint8_t)8)
/* A wither skeleton igniting an arrow. */
#define BAMBOO_COMBUST_WITHER_SKELETON ((uint8_t)9)
/* A sitting dragon igniting a projectile. */
#define BAMBOO_COMBUST_DRAGON ((uint8_t)10)
/* Item expiry. */
#define BAMBOO_ITEM_DESPAWN ((uint16_t)112)
/* Refusing age-based removal resets the age to zero. */
typedef struct BambooItemDespawn {
    /* Event prefix. */
    BambooEventHeader header;
    /* Expiring item. */
    BambooEntitySubject subject;
    /* Item id. */
    int32_t item_id;
    /* Count. */
    int32_t count;
} BambooItemDespawn;
/* Ground item merge. */
#define BAMBOO_ITEM_MERGE ((uint16_t)113)
/* Before combining compatible ground items. Refusal leaves both intact. */
typedef struct BambooItemMerge {
    /* Event prefix. */
    BambooEventHeader header;
    /* Source item. */
    BambooEntitySubject subject;
    /* Destination item. */
    BambooHandle target;
    /* Item id. */
    int32_t item_id;
    /* Source count. */
    int32_t count;
    /* Destination count. */
    int32_t target_count;
} BambooItemMerge;
/* Entity resurrection. */
#define BAMBOO_ENTITY_RESURRECT ((uint16_t)114)
/* After lethal damage and before consuming protection. Initially cancelled without protection. */
typedef struct BambooEntityResurrect {
    /* Event prefix. */
    BambooEventHeader header;
    /* Victim. */
    BambooEntitySubject subject;
    /* Victim player, zero for a mob. */
    BambooHandle player;
    /* Item id, zero if absent. */
    int32_t item_id;
    /* Main 0, off 1 or RESURRECT_NO_HAND. */
    uint8_t hand;
} BambooEntityResurrect;
/* No death protection item. */
#define BAMBOO_RESURRECT_NO_HAND ((uint8_t)255)
/* Player mending. */
#define BAMBOO_PLAYER_ITEM_MEND ((uint16_t)115)
/* Before repairing the selected equipment. Repair can be reduced to any amount down to zero. */
typedef struct BambooPlayerItemMend {
    /* Event prefix. */
    BambooEventHeader header;
    /* Recipient. */
    BambooHandle player;
    /* Experience orb. */
    BambooHandle orb;
    /* Item id. */
    int32_t item;
    /* Remaining experience. */
    int32_t experience;
    /* Original repair amount. */
    int32_t original;
    /* Equipment slot as in PlayerItemDamage.hand. */
    uint8_t slot;
} BambooPlayerItemMend;
/* Creative inventory action. */
#define BAMBOO_INVENTORY_CREATIVE ((uint16_t)116)
/* Before a creative slot write or drop outside the inventory. */
typedef struct BambooInventoryCreative {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Inventory slot 1 through 45, negative for a drop. */
    int32_t slot;
    /* New item id, zero when clearing. */
    int32_t item;
    /* New count. */
    int32_t count;
} BambooInventoryCreative;
/* Player arm swing. */
#define BAMBOO_PLAYER_ANIMATION ((uint16_t)117)
/* An inbound punch before broadcasting the swing and resetting the attack timer. */
typedef struct BambooPlayerAnimation {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Held item id. */
    int32_t item;
    /* Punch uses main hand 0. */
    uint8_t hand;
} BambooPlayerAnimation;
/* Enchanting table selection. */
#define BAMBOO_ENCHANT_ITEM ((uint16_t)118)
/* After a nonempty roll and before spending levels or lapis. */
typedef struct BambooEnchantItem {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Enchanting table. */
    BambooBlockPos pos;
    /* Item id before enchanting. */
    int32_t item;
    /* Selected option 0, 1 or 2. */
    int32_t button;
    /* Level requirement shown for the offer. */
    int32_t required_level;
    /* Number of rolled enchantments. */
    int32_t enchantments;
} BambooEnchantItem;
/* Merchant offer selection. */
#define BAMBOO_TRADE_SELECT ((uint16_t)119)
/* Before filling payments for a valid offer. */
typedef struct BambooTradeSelect {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Merchant. */
    BambooHandle merchant;
    /* Zero-based offer index. */
    int32_t index;
    /* Result item id. */
    int32_t item;
    /* Items sold per trade. */
    int32_t count;
} BambooTradeSelect;
/* Player trade. */
#define BAMBOO_PLAYER_TRADE ((uint16_t)120)
/* A refusal cancels the entire click before any trade is applied. */
typedef struct BambooPlayerTrade {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Merchant. */
    BambooHandle merchant;
    /* Zero-based offer index. */
    int32_t index;
    /* Result item id. */
    int32_t item;
    /* Items sold per trade. */
    int32_t count;
    /* First payment item. */
    int32_t cost_a;
    /* Adjusted first cost. */
    int32_t count_a;
    /* Second payment item or zero. */
    int32_t cost_b;
    /* Second cost. */
    int32_t count_b;
    /* Uses before this trade. */
    int32_t uses;
    /* The value you gave open_merchant, zero for a window another plugin opened, since 1.4. */
    uint64_t user;
} BambooPlayerTrade;
/* Select a stonecutting recipe. */
#define BAMBOO_STONECUTTER_SELECT ((uint16_t)121)
/* Cancellable with a callback-scoped recipe key. */
typedef struct BambooStonecutterSelect {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Position. */
    BambooBlockPos pos;
    /* Zero-based option. */
    int32_t index;
    /* Input item. */
    int32_t item;
    /* Recipe key. */
    BambooStr recipe;
} BambooStonecutterSelect;
/* Select a loom pattern. */
#define BAMBOO_LOOM_SELECT ((uint16_t)122)
/* Cancellable before updating the preview. */
typedef struct BambooLoomSelect {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Position. */
    BambooBlockPos pos;
    /* Zero-based option. */
    int32_t index;
    /* Pattern registry id. */
    int32_t pattern;
    /* Banner. */
    int32_t banner;
    /* Dye. */
    int32_t dye;
} BambooLoomSelect;
/* Workstation result preview. */
#define BAMBOO_PREPARE_RESULT ((uint16_t)123)
/* Cancelling clears the final preview and preserves inputs. */
typedef struct BambooPrepareResult {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Container id. */
    int32_t container;
    /* Menu type. */
    int32_t menu_type;
    /* Result slot. */
    int32_t slot;
    /* Result item. */
    int32_t item;
    /* Result count. */
    int32_t count;
    /* Anvil level cost or zero. */
    int32_t cost;
    /* Cartography ingredient or zero. */
    int32_t addition;
    /* Input map id or minus one. */
    int32_t map_id;
    /* Crafting or smithing recipe key, otherwise empty. */
    BambooStr recipe;
} BambooPrepareResult;
/* Learn a recipe. */
#define BAMBOO_RECIPE_DISCOVER ((uint16_t)124)
/* Cancellable before learning and highlighting. */
typedef struct BambooRecipeDiscover {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Callback-scoped recipe key. */
    BambooStr recipe;
} BambooRecipeDiscover;
/* Recipe book placement. */
#define BAMBOO_RECIPE_BOOK_CLICK ((uint16_t)125)
/* Cancellable before moving items. */
typedef struct BambooRecipeBookClick {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Container id. */
    int32_t container;
    /* Display id. */
    int32_t display;
    /* Callback-scoped recipe key. */
    BambooStr recipe;
    /* Place as many as possible. */
    uint8_t use_max_items;
} BambooRecipeBookClick;
/* Enchantment offers. */
#define BAMBOO_PREPARE_ENCHANT ((uint16_t)126)
/* Cancellable as a group before publishing the three offers. */
typedef struct BambooPrepareEnchant {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Position. */
    BambooBlockPos pos;
    /* Input item. */
    int32_t item;
    /* Offer 0 cost. */
    int32_t cost_0;
    /* Offer 1 cost. */
    int32_t cost_1;
    /* Offer 2 cost. */
    int32_t cost_2;
    /* Offer 0 enchantment hint. */
    int32_t clue_0;
    /* Offer 1 enchantment hint. */
    int32_t clue_1;
    /* Offer 2 enchantment hint. */
    int32_t clue_2;
    /* Offer 0 level hint. */
    int32_t level_0;
    /* Offer 1 level hint. */
    int32_t level_1;
    /* Offer 2 level hint. */
    int32_t level_2;
} BambooPrepareEnchant;
/* Take a lectern book. */
#define BAMBOO_LECTERN_TAKE ((uint16_t)127)
/* Cancellable before removing the book. */
typedef struct BambooLecternTake {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Position. */
    BambooBlockPos pos;
    /* Book item id. */
    int32_t item;
    /* Zero-based page, possibly minus one for an empty book. */
    int32_t page;
} BambooLecternTake;
/* Edit or sign a book. */
#define BAMBOO_BOOK_EDIT ((uint16_t)128)
/* Cancellable before writing with callback-scoped title and pages. */
typedef struct BambooBookEdit {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Hotbar 0-8 or offhand 40. */
    int32_t slot;
    /* Signing flag. */
    uint8_t signing;
    /* Title, empty when unsigned. */
    BambooStr title;
    /* Array of page views. */
    const BambooStr * pages;
    /* Page count, at most 100. */
    size_t count;
} BambooBookEdit;
/* Cancellable validated movement or rotation. */
#define BAMBOO_PLAYER_MOVE ((uint16_t)129)
/* Cancellable validated movement or rotation. */
typedef struct BambooPlayerMove {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous position. */
    BambooLocation from;
    /* Target position. */
    BambooLocation to;
    /* Previous yaw. */
    float from_yaw;
    /* Previous pitch. */
    float from_pitch;
    /* Target yaw. */
    float yaw;
    /* Target pitch. */
    float pitch;
    /* Reported ground flag. */
    uint8_t on_ground;
} BambooPlayerMove;
/* Cancellable after a container lookup before transfer. */
#define BAMBOO_INVENTORY_SEARCH ((uint16_t)130)
/* Cancellable after a container lookup before transfer. */
typedef struct BambooInventorySearch {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Initiator cell. */
    BambooBlockPos origin;
    /* Searched cell. */
    BambooBlockPos target;
    /* Hopper minecart or zero. */
    BambooHandle cart;
    /* Selected entity container or zero. */
    BambooHandle container;
    /* A block or entity container was found. */
    uint8_t found;
    /* One for pull, zero for push. */
    uint8_t pull;
    /* One for a dropper. */
    uint8_t dropper;
} BambooInventorySearch;
/* Changed client settings in play, read only. */
#define BAMBOO_CLIENT_OPTIONS ((uint16_t)131)
/* Changed client settings in play, read only. */
typedef struct BambooClientOptions {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Language. */
    BambooStr language;
    /* Requested view distance. */
    int32_t view_distance;
    /* Chat visibility. */
    uint8_t chat_visibility;
    /* Chat colors. */
    uint8_t chat_colors;
    /* Skin part mask. */
    uint8_t model_customisation;
    /* Main hand, one for right. */
    uint8_t main_hand;
    /* Filter text. */
    uint8_t text_filtering;
    /* Allow listing. */
    uint8_t allows_listing;
    /* Particle status. */
    uint8_t particle_status;
} BambooClientOptions;
/* Language changed in play, read only. */
#define BAMBOO_LOCALE_CHANGE ((uint16_t)132)
/* Language changed in play, read only. */
typedef struct BambooLocaleChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous language. */
    BambooStr previous;
    /* New language. */
    BambooStr language;
} BambooLocaleChange;
/* Resource pack reply in play, read only. */
#define BAMBOO_RESOURCE_PACK_STATUS ((uint16_t)133)
/* Resource pack reply in play, read only. */
typedef struct BambooResourcePackStatus {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Pack identifier. */
    BambooUuid pack;
    /* Protocol response ordinal 0-7. */
    uint8_t action;
} BambooResourcePackStatus;
/* Changed client input, read only. */
#define BAMBOO_PLAYER_INPUT ((uint16_t)134)
/* Changed client input, read only. */
typedef struct BambooPlayerInput {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous input bits. */
    uint8_t previous;
    /* New input bits. */
    uint8_t flags;
} BambooPlayerInput;
/* Cancellable before a ground jump. */
#define BAMBOO_PLAYER_JUMP ((uint16_t)135)
/* Cancellable before a ground jump. */
typedef struct BambooPlayerJump {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Position before the jump. */
    BambooLocation from;
    /* Requested position. */
    BambooLocation to;
} BambooPlayerJump;
/* Committed kick before quit, read only. */
#define BAMBOO_PLAYER_KICK ((uint16_t)136)
/* Committed kick before quit, read only. */
typedef struct BambooPlayerKick {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Network text component from the disconnect packet. */
    BambooBytes reason;
} BambooPlayerKick;
/* Cancellable before granting a new criterion. */
#define BAMBOO_ADVANCEMENT_CRITERION ((uint16_t)137)
/* Cancellable before granting a new criterion. */
typedef struct BambooAdvancementCriterion {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Advancement key. */
    BambooStr advancement;
    /* Criterion name. */
    BambooStr criterion;
} BambooAdvancementCriterion;
/* Read only after completion before rewards. */
#define BAMBOO_ADVANCEMENT_DONE ((uint16_t)138)
/* Read only after completion before rewards. */
typedef struct BambooAdvancementDone {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Advancement key. */
    BambooStr advancement;
} BambooAdvancementDone;
/* Before authorizing a sign editor. */
#define BAMBOO_PLAYER_OPEN_SIGN ((uint16_t)139)
/* Before authorizing a sign editor. */
typedef struct BambooPlayerOpenSign {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Sign position. */
    BambooBlockPos pos;
    /* Back is zero and front is one. */
    uint8_t side;
} BambooPlayerOpenSign;
/* Cancellable before setting a cooldown. */
#define BAMBOO_PLAYER_ITEM_COOLDOWN ((uint16_t)140)
/* Cancellable before setting a cooldown. */
typedef struct BambooPlayerItemCooldown {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Item id. */
    int32_t item;
    /* Proposed ticks. */
    int32_t ticks;
    /* Effective cooldown group key. */
    BambooStr group;
} BambooPlayerItemCooldown;
/* Before attaching or transferring a lead. */
#define BAMBOO_PLAYER_LEASH_ENTITY ((uint16_t)141)
/* Before attaching or transferring a lead. */
typedef struct BambooPlayerLeashEntity {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Leashed entity. */
    BambooHandle entity;
    /* New holder. */
    BambooHandle holder;
    /* Dimension. */
    BambooHandle dimension;
} BambooPlayerLeashEntity;
/* Before a player unties or cuts a lead. */
#define BAMBOO_PLAYER_UNLEASH_ENTITY ((uint16_t)142)
/* Before a player unties or cuts a lead. */
typedef struct BambooPlayerUnleashEntity {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Leashed entity. */
    BambooHandle entity;
    /* Previous holder. */
    BambooHandle holder;
    /* Dimension. */
    BambooHandle dimension;
} BambooPlayerUnleashEntity;
/* Read only before a leash breaks during a tick. */
#define BAMBOO_ENTITY_UNLEASH ((uint16_t)143)
/* Read only before a leash breaks during a tick. */
typedef struct BambooEntityUnleash {
    /* Event prefix. */
    BambooEventHeader header;
    /* Leashed entity. */
    BambooEntitySubject subject;
    /* Former holder or zero if unresolved. */
    BambooHandle holder;
    /* Break reason. */
    uint8_t reason;
} BambooEntityUnleash;
/* Beyond snap distance. */
#define BAMBOO_UNLEASH_DISTANCE ((uint8_t)0)
/* Either end is unavailable. */
#define BAMBOO_UNLEASH_INVALID ((uint8_t)1)
/* Holder restoration timed out. */
#define BAMBOO_UNLEASH_TIMEOUT ((uint8_t)2)
/* Before a player or mob effect changes. */
#define BAMBOO_ENTITY_POTION_EFFECT ((uint16_t)144)
/* Before a player or mob effect changes. */
typedef struct BambooEntityPotionEffect {
    /* Event prefix. */
    BambooEventHeader header;
    /* Affected entity. */
    BambooEntitySubject subject;
    /* Old effect or id -1. */
    BambooMobEffect previous;
    /* Incoming effect or id -1 on removal. */
    BambooMobEffect proposed;
    /* Transition kind. */
    uint8_t action;
} BambooEntityPotionEffect;
/* First application. */
#define BAMBOO_POTION_ADD ((uint8_t)0)
/* Attempted merge. */
#define BAMBOO_POTION_UPDATE ((uint8_t)1)
/* Explicit removal. */
#define BAMBOO_POTION_REMOVE ((uint8_t)2)
/* Bulk removal. */
#define BAMBOO_POTION_CLEAR ((uint8_t)3)
/* Expiration. */
#define BAMBOO_POTION_EXPIRE ((uint8_t)4)
/* Restore a hidden effect. */
#define BAMBOO_POTION_RESTORE ((uint8_t)5)
/* Before knockback, cancellable. */
#define BAMBOO_ENTITY_KNOCKBACK ((uint16_t)145)
/* Before knockback, cancellable. */
typedef struct BambooEntityKnockback {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Strength after resistance. */
    double strength;
    /* Proposed velocity on x. */
    double x;
    /* Proposed velocity on y. */
    double y;
    /* Proposed velocity on z. */
    double z;
} BambooEntityKnockback;
/* Before an entity drops a stack, cancellable. */
#define BAMBOO_ENTITY_DROP_ITEM ((uint16_t)146)
/* Before an entity drops a stack, cancellable. */
typedef struct BambooEntityDropItem {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Item id. */
    int32_t item_id;
    /* Count. */
    int32_t count;
} BambooEntityDropItem;
/* Before gliding changes, cancellable. */
#define BAMBOO_ENTITY_TOGGLE_GLIDE ((uint16_t)147)
/* Before gliding changes, cancellable. */
typedef struct BambooEntityToggleGlide {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Proposed state, 1 on or 0 off. */
    uint8_t enabled;
} BambooEntityToggleGlide;
/* Before swimming changes, cancellable. */
#define BAMBOO_ENTITY_TOGGLE_SWIM ((uint16_t)148)
/* Before swimming changes, cancellable. */
typedef struct BambooEntityToggleSwim {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Proposed state, 1 on or 0 off. */
    uint8_t enabled;
} BambooEntityToggleSwim;
/* Before triggering a plate or wire, cancellable. */
#define BAMBOO_ENTITY_INTERACT ((uint16_t)149)
/* Before triggering a plate or wire, cancellable. */
typedef struct BambooEntityInteract {
    /* Event prefix. */
    BambooEventHeader header;
    /* Triggering entity or player. */
    BambooHandle entity;
    /* Dimension. */
    BambooHandle dimension;
    /* Position. */
    BambooBlockPos pos;
    /* Block state. */
    BambooHandle state;
} BambooEntityInteract;
/* Before editing a frame, cancellable. */
#define BAMBOO_PLAYER_ITEM_FRAME_CHANGE ((uint16_t)150)
/* Before editing a frame, cancellable. */
typedef struct BambooPlayerItemFrameChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Frame. */
    BambooHandle frame;
    /* Inserted or displayed item. */
    int32_t item_id;
    /* Frame action. */
    uint8_t action;
} BambooPlayerItemFrameChange;
/* Insert. */
#define BAMBOO_FRAME_INSERT ((uint8_t)0)
/* Rotate. */
#define BAMBOO_FRAME_ROTATE ((uint8_t)1)
/* Pop. */
#define BAMBOO_FRAME_REMOVE ((uint8_t)2)
/* Before applying a name tag, cancellable. */
#define BAMBOO_PLAYER_NAME_ENTITY ((uint16_t)151)
/* Before applying a name tag, cancellable. */
typedef struct BambooPlayerNameEntity {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Target. */
    BambooHandle entity;
    /* Proposed text component as SNBT. */
    BambooStr name;
} BambooPlayerNameEntity;
/* Before riptide, cancellable. */
#define BAMBOO_PLAYER_RIPTIDE ((uint16_t)152)
/* Before riptide, cancellable. */
typedef struct BambooPlayerRiptide {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Main hand 0, off hand 1. */
    uint8_t hand;
    /* Spin strength. */
    float strength;
} BambooPlayerRiptide;
/* Before boosting, cancellable. */
#define BAMBOO_PLAYER_ELYTRA_BOOST ((uint16_t)153)
/* Before boosting, cancellable. */
typedef struct BambooPlayerElytraBoost {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Main hand 0, off hand 1. */
    uint8_t hand;
    /* Held rocket count. */
    int32_t count;
} BambooPlayerElytraBoost;
/* Armor change at sync, read only. */
#define BAMBOO_PLAYER_ARMOR_CHANGE ((uint16_t)154)
/* Armor change at sync, read only. */
typedef struct BambooPlayerArmorChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Equipment slot 2-5. */
    uint8_t slot;
    /* Old item or -1. */
    int32_t previous;
    /* New item or -1. */
    int32_t current;
} BambooPlayerArmorChange;
/* Before setting a personal spawn, cancellable. */
#define BAMBOO_PLAYER_SET_SPAWN ((uint16_t)155)
/* Before setting a personal spawn, cancellable. */
typedef struct BambooPlayerSetSpawn {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Target dimension. */
    BambooHandle dimension;
    /* Destination. */
    BambooBlockPos pos;
    /* Yaw. */
    float yaw;
    /* Pitch. */
    float pitch;
    /* Reason. */
    uint8_t cause;
    /* Forced spawn flag. */
    uint8_t forced;
} BambooPlayerSetSpawn;
/* Bed. */
#define BAMBOO_SET_SPAWN_BED ((uint8_t)0)
/* Respawn anchor. */
#define BAMBOO_SET_SPAWN_ANCHOR ((uint8_t)1)
/* Command. */
#define BAMBOO_SET_SPAWN_COMMAND ((uint8_t)2)
/* Stopped using an item, read only. */
#define BAMBOO_PLAYER_STOP_USING_ITEM ((uint16_t)156)
/* Stopped using an item, read only. */
typedef struct BambooPlayerStopUsingItem {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Main hand 0, off hand 1. */
    uint8_t hand;
    /* Original item. */
    int32_t item_id;
    /* Elapsed ticks. */
    int32_t ticks;
} BambooPlayerStopUsingItem;
/* Before splashing, cancellable. */
#define BAMBOO_POTION_SPLASH ((uint16_t)157)
/* Before splashing, cancellable. */
typedef struct BambooPotionSplash {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Thrower or zero. */
    BambooHandle owner;
    /* Base potion or -1. */
    int32_t potion;
} BambooPotionSplash;
/* Before a lingering splash, cancellable. */
#define BAMBOO_LINGERING_POTION_SPLASH ((uint16_t)158)
/* Before a lingering splash, cancellable. */
typedef struct BambooLingeringPotionSplash {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Thrower or zero. */
    BambooHandle owner;
    /* Base potion or -1. */
    int32_t potion;
} BambooLingeringPotionSplash;
/* Before cloud application per target, cancellable. */
#define BAMBOO_AREA_EFFECT_CLOUD_APPLY ((uint16_t)159)
/* Before cloud application per target, cancellable. */
typedef struct BambooAreaEffectCloudApply {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Target. */
    BambooHandle target;
    /* Current radius. */
    float radius;
} BambooAreaEffectCloudApply;
/* Before experience is awarded, cancellable. */
#define BAMBOO_EXP_BOTTLE ((uint16_t)160)
/* Before experience is awarded, cancellable. */
typedef struct BambooExpBottle {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Rolled experience. */
    int32_t experience;
} BambooExpBottle;
/* Before firework explosion, cancellable. */
#define BAMBOO_FIREWORK_EXPLODE ((uint16_t)161)
/* Before firework explosion, cancellable. */
typedef struct BambooFireworkExplode {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Owner or zero. */
    BambooHandle owner;
} BambooFireworkExplode;
/* Before entity placement, cancellable. */
#define BAMBOO_ENTITY_PLACE ((uint16_t)162)
/* Before entity placement, cancellable. */
typedef struct BambooEntityPlace {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Spawn location. */
    BambooLocation location;
    /* Entity type. */
    int32_t entity_type;
} BambooEntityPlace;
/* Before dyeing wool, cancellable. */
#define BAMBOO_SHEEP_DYE_WOOL ((uint16_t)163)
/* Before dyeing wool, cancellable. */
typedef struct BambooSheepDyeWool {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Player or zero for a spell. */
    BambooHandle player;
    /* Old dye. */
    int32_t previous;
    /* Proposed dye. */
    int32_t proposed;
} BambooSheepDyeWool;
/* Before wool regrowth, cancellable. */
#define BAMBOO_SHEEP_REGROW_WOOL ((uint16_t)164)
/* Before wool regrowth, cancellable. */
typedef struct BambooSheepRegrowWool {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
} BambooSheepRegrowWool;
/* Before splitting, cancellable. */
#define BAMBOO_SLIME_SPLIT ((uint16_t)165)
/* Before splitting, cancellable. */
typedef struct BambooSlimeSplit {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Parent size. */
    int32_t size;
    /* Child count. */
    int32_t count;
} BambooSlimeSplit;
/* Before lightning charges a creeper, cancellable. */
#define BAMBOO_CREEPER_POWER ((uint16_t)166)
/* Before lightning charges a creeper, cancellable. */
typedef struct BambooCreeperPower {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Lightning bolt. */
    BambooHandle bolt;
} BambooCreeperPower;
/* Before lightning converts a pig, cancellable. */
#define BAMBOO_PIG_ZAP ((uint16_t)167)
/* Before lightning converts a pig, cancellable. */
typedef struct BambooPigZap {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Lightning bolt. */
    BambooHandle bolt;
} BambooPigZap;
/* Before strider temperature changes, cancellable. */
#define BAMBOO_STRIDER_TEMPERATURE_CHANGE ((uint16_t)168)
/* Before strider temperature changes, cancellable. */
typedef struct BambooStriderTemperatureChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* One when turning cold. */
    uint8_t cold;
} BambooStriderTemperatureChange;
/* Before a bat toggles rest, cancellable. */
#define BAMBOO_BAT_TOGGLE_SLEEP ((uint16_t)169)
/* Before a bat toggles rest, cancellable. */
typedef struct BambooBatToggleSleep {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* One when starting rest. */
    uint8_t resting;
} BambooBatToggleSleep;
/* Before barter rewards, cancellable. */
#define BAMBOO_PIGLIN_BARTER ((uint16_t)170)
/* Before barter rewards, cancellable. */
typedef struct BambooPiglinBarter {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Reward stack count. */
    int32_t stacks;
} BambooPiglinBarter;
/* Before changing profession, cancellable. */
#define BAMBOO_VILLAGER_CAREER_CHANGE ((uint16_t)171)
/* Before changing profession, cancellable. */
typedef struct BambooVillagerCareerChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Old profession. */
    int32_t previous;
    /* Proposed profession. */
    int32_t proposed;
} BambooVillagerCareerChange;
/* Before acquiring an offer, cancellable. */
#define BAMBOO_VILLAGER_ACQUIRE_TRADE ((uint16_t)172)
/* Before acquiring an offer, cancellable. */
typedef struct BambooVillagerAcquireTrade {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* First payment item. */
    int32_t cost;
    /* Result item. */
    int32_t result;
    /* Result count. */
    int32_t count;
    /* Current uses. */
    int32_t uses;
    /* Maximum uses. */
    int32_t max_uses;
} BambooVillagerAcquireTrade;
/* Before replenishing an offer, cancellable. */
#define BAMBOO_VILLAGER_REPLENISH_TRADE ((uint16_t)173)
/* Before replenishing an offer, cancellable. */
typedef struct BambooVillagerReplenishTrade {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* First payment item. */
    int32_t cost;
    /* Result item. */
    int32_t result;
    /* Result count. */
    int32_t count;
    /* Current uses. */
    int32_t uses;
    /* Maximum uses. */
    int32_t max_uses;
} BambooVillagerReplenishTrade;
/* Before a mounted jump, cancellable. */
#define BAMBOO_HORSE_JUMP ((uint16_t)174)
/* Before a mounted jump, cancellable. */
typedef struct BambooHorseJump {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Rider. */
    BambooHandle rider;
    /* Jump charge. */
    int32_t scale;
} BambooHorseJump;
/* Before entering love mode, cancellable. */
#define BAMBOO_ENTITY_ENTER_LOVE_MODE ((uint16_t)175)
/* Before entering love mode, cancellable. */
typedef struct BambooEntityEnterLoveMode {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Feeder. */
    BambooHandle player;
    /* Duration. */
    int32_t ticks;
} BambooEntityEnterLoveMode;
/* Before casting, cancellable. */
#define BAMBOO_ENTITY_SPELL_CAST ((uint16_t)176)
/* Before casting, cancellable. */
typedef struct BambooEntitySpellCast {
    /* Event prefix. */
    BambooEventHeader header;
    /* Entity. */
    BambooEntitySubject subject;
    /* Spell id. */
    int32_t spell;
} BambooEntitySpellCast;
/* Preferred hand changed, read only. */
#define BAMBOO_PLAYER_CHANGED_MAIN_HAND ((uint16_t)177)
/* Preferred hand changed, read only. */
typedef struct BambooPlayerChangedMainHand {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous arm, left 0 or right 1. */
    uint8_t previous;
    /* New arm. */
    uint8_t current;
} BambooPlayerChangedMainHand;
/* Before drawing ammunition, cancellable. */
#define BAMBOO_PLAYER_READY_ARROW ((uint16_t)178)
/* Before drawing ammunition, cancellable. */
typedef struct BambooPlayerReadyArrow {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Main hand 0, off hand 1. */
    uint8_t hand;
    /* Weapon item ID. */
    int32_t weapon;
    /* Ammunition item ID. */
    int32_t ammo;
    /* Stack size before drawing. */
    int32_t count;
} BambooPlayerReadyArrow;
/* Before applying velocity, cancellable. */
#define BAMBOO_PLAYER_VELOCITY ((uint16_t)179)
/* Before applying velocity, cancellable. */
typedef struct BambooPlayerVelocity {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Proposed velocity x. */
    double x;
    /* Proposed velocity y. */
    double y;
    /* Proposed velocity z. */
    double z;
} BambooPlayerVelocity;
/* Before planting or emptying a flower pot, cancellable. */
#define BAMBOO_PLAYER_FLOWER_POT_MANIPULATE ((uint16_t)180)
/* Before planting or emptying a flower pot, cancellable. */
typedef struct BambooPlayerFlowerPotManipulate {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Dimension. */
    BambooHandle dimension;
    /* Pot position. */
    BambooBlockPos pos;
    /* Previous block state. */
    BambooHandle previous;
    /* Proposed block state. */
    BambooHandle current;
    /* Plant 1, take 0. */
    uint8_t planting;
} BambooPlayerFlowerPotManipulate;
/* Health changed on a player. */
#define BAMBOO_PLAYER_HEALTH_CHANGE ((uint16_t)181)
/* Health changed on a player, read only. */
typedef struct BambooPlayerHealthChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous value. */
    float previous;
    /* Current value. */
    float current;
} BambooPlayerHealthChange;
/* Absorption changed on a player. */
#define BAMBOO_PLAYER_ABSORPTION_CHANGE ((uint16_t)182)
/* Absorption changed on a player, read only. */
typedef struct BambooPlayerAbsorptionChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous value. */
    float previous;
    /* Current value. */
    float current;
} BambooPlayerAbsorptionChange;
/* Air supply changed on a player. */
#define BAMBOO_PLAYER_AIR_CHANGE ((uint16_t)183)
/* Air supply changed on a player, read only. */
typedef struct BambooPlayerAirChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous value. */
    int32_t previous;
    /* Current value. */
    int32_t current;
} BambooPlayerAirChange;
/* Frozen ticks changed on a player. */
#define BAMBOO_PLAYER_FREEZE_CHANGE ((uint16_t)184)
/* Frozen ticks changed on a player, read only. */
typedef struct BambooPlayerFreezeChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous value. */
    int32_t previous;
    /* Current value. */
    int32_t current;
} BambooPlayerFreezeChange;
/* Burning state changed on a player. */
#define BAMBOO_PLAYER_BURNING_CHANGE ((uint16_t)185)
/* Burning state changed on a player, read only. */
typedef struct BambooPlayerBurningChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous value. */
    uint8_t previous;
    /* Current value. */
    uint8_t current;
} BambooPlayerBurningChange;
/* Experience level changed on a player. */
#define BAMBOO_PLAYER_LEVEL_CHANGE ((uint16_t)186)
/* Experience level changed on a player, read only. */
typedef struct BambooPlayerLevelChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous value. */
    int32_t previous;
    /* Current value. */
    int32_t current;
} BambooPlayerLevelChange;
/* Saturation changed on a player. */
#define BAMBOO_PLAYER_SATURATION_CHANGE ((uint16_t)187)
/* Saturation changed on a player, read only. */
typedef struct BambooPlayerSaturationChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous value. */
    float previous;
    /* Current value. */
    float current;
} BambooPlayerSaturationChange;
/* Exhaustion changed on a player. */
#define BAMBOO_PLAYER_EXHAUSTION_CHANGE ((uint16_t)188)
/* Exhaustion changed on a player, read only. */
typedef struct BambooPlayerExhaustionChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous value. */
    float previous;
    /* Current value. */
    float current;
} BambooPlayerExhaustionChange;
/* Grounded state changed on a player. */
#define BAMBOO_PLAYER_GROUND_CHANGE ((uint16_t)189)
/* Grounded state changed on a player, read only. */
typedef struct BambooPlayerGroundChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Previous value. */
    uint8_t previous;
    /* Current value. */
    uint8_t current;
} BambooPlayerGroundChange;
/* Held stack changed. */
#define BAMBOO_PLAYER_HAND_CHANGE ((uint16_t)190)
/* Held stack changed, read only. */
typedef struct BambooPlayerHandChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Equipment slot ID. */
    int32_t slot;
    /* Previous item. */
    BambooItem previous;
    /* Current item. */
    BambooItem current;
} BambooPlayerHandChange;
/* Player attribute changed. */
#define BAMBOO_PLAYER_ATTRIBUTE_CHANGE ((uint16_t)191)
/* Player attribute changed, read only. */
typedef struct BambooPlayerAttributeChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Attribute registry ID. */
    int32_t attribute;
    /* Previous base. */
    double old_base;
    /* Current base. */
    double base;
    /* Previous effective value. */
    double previous;
    /* Current effective value. */
    double current;
} BambooPlayerAttributeChange;
/* Health changed on a mob. */
#define BAMBOO_ENTITY_HEALTH_CHANGE ((uint16_t)192)
/* Health changed on a mob, read only. */
typedef struct BambooEntityHealthChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Previous value. */
    float previous;
    /* Current value. */
    float current;
} BambooEntityHealthChange;
/* Air supply changed on a mob. */
#define BAMBOO_ENTITY_AIR_CHANGE ((uint16_t)193)
/* Air supply changed on a mob, read only. */
typedef struct BambooEntityAirChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Previous value. */
    int32_t previous;
    /* Current value. */
    int32_t current;
} BambooEntityAirChange;
/* Frozen ticks changed on a mob. */
#define BAMBOO_ENTITY_FREEZE_CHANGE ((uint16_t)194)
/* Frozen ticks changed on a mob, read only. */
typedef struct BambooEntityFreezeChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Previous value. */
    int32_t previous;
    /* Current value. */
    int32_t current;
} BambooEntityFreezeChange;
/* Burning state changed on a mob. */
#define BAMBOO_ENTITY_BURNING_CHANGE ((uint16_t)195)
/* Burning state changed on a mob, read only. */
typedef struct BambooEntityBurningChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Previous value. */
    uint8_t previous;
    /* Current value. */
    uint8_t current;
} BambooEntityBurningChange;
/* Grounded state changed on a mob. */
#define BAMBOO_ENTITY_GROUND_CHANGE ((uint16_t)196)
/* Grounded state changed on a mob, read only. */
typedef struct BambooEntityGroundChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Previous value. */
    uint8_t previous;
    /* Current value. */
    uint8_t current;
} BambooEntityGroundChange;
/* Aggressive stance changed on a mob. */
#define BAMBOO_ENTITY_AGGRESSION_CHANGE ((uint16_t)197)
/* Aggressive stance changed on a mob, read only. */
typedef struct BambooEntityAggressionChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Previous value. */
    uint8_t previous;
    /* Current value. */
    uint8_t current;
} BambooEntityAggressionChange;
/* Baby state changed on a mob. */
#define BAMBOO_ENTITY_BABY_CHANGE ((uint16_t)198)
/* Baby state changed on a mob, read only. */
typedef struct BambooEntityBabyChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Previous value. */
    uint8_t previous;
    /* Current value. */
    uint8_t current;
} BambooEntityBabyChange;
/* Water contact changed on a mob. */
#define BAMBOO_ENTITY_WATER_CHANGE ((uint16_t)199)
/* Water contact changed on a mob, read only. */
typedef struct BambooEntityWaterChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Previous value. */
    uint8_t previous;
    /* Current value. */
    uint8_t current;
} BambooEntityWaterChange;
/* Embedded arrows changed on a mob. */
#define BAMBOO_ENTITY_ARROW_COUNT_CHANGE ((uint16_t)200)
/* Embedded arrows changed on a mob, read only. */
typedef struct BambooEntityArrowCountChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Previous value. */
    int32_t previous;
    /* Current value. */
    int32_t current;
} BambooEntityArrowCountChange;
/* Embedded stingers changed on a mob. */
#define BAMBOO_ENTITY_STINGER_COUNT_CHANGE ((uint16_t)201)
/* Embedded stingers changed on a mob, read only. */
typedef struct BambooEntityStingerCountChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Previous value. */
    int32_t previous;
    /* Current value. */
    int32_t current;
} BambooEntityStingerCountChange;
/* Mob flags changed on a mob. */
#define BAMBOO_ENTITY_FLAGS_CHANGE ((uint16_t)202)
/* Mob flags changed on a mob, read only. */
typedef struct BambooEntityFlagsChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Previous value. */
    uint32_t previous;
    /* Current value. */
    uint32_t current;
} BambooEntityFlagsChange;
/* Mob equipment changed. */
#define BAMBOO_ENTITY_EQUIPMENT_CHANGE ((uint16_t)203)
/* Mob equipment changed, read only. */
typedef struct BambooEntityEquipmentChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Equipment slot ID. */
    int32_t slot;
    /* Previous item. */
    BambooItem previous;
    /* Current item. */
    BambooItem current;
} BambooEntityEquipmentChange;
/* Mob attribute changed. */
#define BAMBOO_ENTITY_ATTRIBUTE_CHANGE ((uint16_t)204)
/* Mob attribute changed, read only. */
typedef struct BambooEntityAttributeChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Changed mob. */
    BambooEntitySubject subject;
    /* Attribute registry ID. */
    int32_t attribute;
    /* Previous base. */
    double old_base;
    /* Current base. */
    double base;
    /* Previous effective value. */
    double previous;
    /* Current effective value. */
    double current;
} BambooEntityAttributeChange;
/* Other. */
#define BAMBOO_TELEPORT_BY_OTHER ((uint32_t)0)
/* Plugin. */
#define BAMBOO_TELEPORT_BY_PLUGIN ((uint32_t)1)
/* Command. */
#define BAMBOO_TELEPORT_BY_COMMAND ((uint32_t)2)
/* Ender pearl. */
#define BAMBOO_TELEPORT_BY_ENDER_PEARL ((uint32_t)3)
/* Chorus fruit. */
#define BAMBOO_TELEPORT_BY_CHORUS_FRUIT ((uint32_t)4)
/* Portal. */
#define BAMBOO_TELEPORT_BY_PORTAL ((uint32_t)5)
/* Spectator menu. */
#define BAMBOO_TELEPORT_BY_SPECTATOR ((uint32_t)6)
/* Bed or respawn anchor. */
#define BAMBOO_TELEPORT_BY_RESPAWN_POINT ((uint32_t)7)
/* Drops before they spawn. */
#define BAMBOO_ENTITY_DROPS ((uint16_t)205)
/* Drops of a player or mob, computed but not spawned. Items and experience are editable; no
 * veto. */
typedef struct BambooEntityDrops {
    /* Event prefix. */
    BambooEventHeader header;
    /* Subject. */
    BambooEntitySubject subject;
    /* Causing entity or zero. */
    BambooHandle attacker;
    /* Causing UUID or zero. */
    BambooUuid attacker_uuid;
} BambooEntityDrops;
/* After damage was applied. */
#define BAMBOO_ENTITY_DAMAGED ((uint16_t)206)
/* After a player or mob lost health, read only. */
typedef struct BambooEntityDamaged {
    /* Event prefix. */
    BambooEventHeader header;
    /* Who was hurt. */
    BambooDataTarget target;
    /* Causing entity or zero. */
    BambooHandle attacker;
    /* Causing UUID or zero. */
    BambooUuid attacker_uuid;
    /* Damage type. */
    int32_t damage_type;
    /* Health lost. */
    float dealt;
    /* Damage absorbed. */
    float absorbed;
    /* 1 when this hit killed. */
    uint32_t killed;
} BambooEntityDamaged;
/* An entity with your data loaded. */
#define BAMBOO_ENTITY_LOADED ((uint16_t)207)
/* An entity carrying your persistent keys arrived with its chunk, read only. */
typedef struct BambooEntityLoaded {
    /* Event prefix. */
    BambooEventHeader header;
    /* Subject. */
    BambooEntitySubject subject;
} BambooEntityLoaded;
/* A custom click from a dialog or chat. */
#define BAMBOO_CUSTOM_CLICK ((uint16_t)208)
/* Sent only to the plugin whose ID is the namespace, read only. */
typedef struct BambooCustomClick {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Click ID. */
    BambooStr id;
    /* Attached NBT, may be empty. */
    BambooBytes payload;
} BambooCustomClick;
/* In the window. */
#define BAMBOO_CLICK_WINDOW ((uint32_t)0)
/* In the own inventory. */
#define BAMBOO_CLICK_INVENTORY ((uint32_t)1)
/* Outside. */
#define BAMBOO_CLICK_OUTSIDE ((uint32_t)2)
/* A click in your window. */
#define BAMBOO_WINDOW_CLICK ((uint16_t)209)
/* Before it applies, cancellable. */
typedef struct BambooWindowClick {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Window. */
    int32_t window;
    /* Slot, or -1 outside. */
    int32_t slot;
    /* Click type. */
    int32_t input;
    /* Button. */
    int32_t button;
    /* CLICK_* / CLICK_*. */
    uint32_t region;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Cookie from opening. */
    uint64_t user;
} BambooWindowClick;
/* Closed by the player. */
#define BAMBOO_CLOSED_BY_PLAYER ((uint32_t)1)
/* Closed by a plugin. */
#define BAMBOO_CLOSED_BY_PLUGIN ((uint32_t)2)
/* Replaced by another window. */
#define BAMBOO_CLOSED_REPLACED ((uint32_t)3)
/* Player left, died or changed dimension. */
#define BAMBOO_CLOSED_GONE ((uint32_t)4)
/* Other. */
#define BAMBOO_CLOSED_OTHER ((uint32_t)0)
/* Your window closed. */
#define BAMBOO_WINDOW_CLOSE ((uint16_t)210)
/* Read only; window_item still works inside. */
typedef struct BambooWindowClose {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Window. */
    int32_t window;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Cookie from opening. */
    uint64_t user;
    /* CLOSED_* / CLOSED_*. */
    uint32_t reason;
    /* Reserved, zero. */
    uint32_t reserved2;
} BambooWindowClose;
/* A player is about to die. */
#define BAMBOO_PLAYER_DYING ((uint16_t)211)
/* Before the death sequence; cancelling leaves one health point. */
typedef struct BambooPlayerDying {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Damage type. */
    int32_t damage_type;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Causing entity or zero. */
    BambooHandle attacker;
    /* Causing UUID or zero. */
    BambooUuid attacker_uuid;
    /* Direct entity or zero. */
    BambooHandle direct;
    /* 1 when a player caused it. */
    uint32_t attacker_is_player;
    /* Reserved, zero. */
    uint32_t reserved2;
} BambooPlayerDying;
/* Join. */
#define BAMBOO_ANNOUNCE_JOIN ((uint32_t)1)
/* Quit. */
#define BAMBOO_ANNOUNCE_QUIT ((uint32_t)2)
/* Death. */
#define BAMBOO_ANNOUNCE_DEATH ((uint32_t)3)
/* Advancement. */
#define BAMBOO_ANNOUNCE_ADVANCEMENT ((uint32_t)4)
/* A join, quit, death or advancement message. */
#define BAMBOO_ANNOUNCEMENT ((uint16_t)212)
/* Before it is broadcast; cancellable and the text is editable. */
typedef struct BambooAnnouncement {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Player UUID. */
    BambooUuid uuid;
    /* ANNOUNCE_* / ANNOUNCE_*. */
    uint32_t kind;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Killer or zero. */
    BambooHandle killer;
    /* JSON component. */
    BambooStr text;
} BambooAnnouncement;
/* Allowed. */
#define BAMBOO_VERDICT_ALLOWED ((uint32_t)0)
/* Banned. */
#define BAMBOO_VERDICT_BANNED ((uint32_t)1)
/* Not whitelisted. */
#define BAMBOO_VERDICT_WHITELIST ((uint32_t)2)
/* Address banned. */
#define BAMBOO_VERDICT_IP_BANNED ((uint32_t)3)
/* Server full. */
#define BAMBOO_VERDICT_FULL ((uint32_t)4)
/* The vanilla login verdict. */
#define BAMBOO_LOGIN_VERDICT ((uint16_t)213)
/* The veto starts as the vanilla verdict; clear it to let the player in. */
typedef struct BambooLoginVerdict {
    /* Event prefix. */
    BambooEventHeader header;
    /* Authenticated identity. */
    BambooUuid uuid;
    /* Name. */
    BambooStr name;
    /* Address. */
    BambooStr address;
    /* VERDICT_* / VERDICT_*. */
    uint32_t verdict;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Refusal component. */
    BambooStr reason;
    /* Replace the reason, as JSON. */
    BambooNetworkReplyFn reply;
} BambooLoginVerdict;
/* A container slot changed. */
#define BAMBOO_CONTAINER_CHANGE ((uint16_t)214)
/* Reported per slot that really changed after a click, read only. */
typedef struct BambooContainerChange {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Window. */
    int32_t container;
    /* Reserved, zero. */
    uint32_t reserved;
    /* Dimension. */
    BambooHandle dimension;
    /* Block position. */
    BambooBlockPos pos;
    /* Reserved, zero. */
    uint32_t reserved2;
    /* Entity container or zero. */
    BambooHandle entity;
    /* Container slot. */
    int32_t slot;
    /* Previous item. */
    BambooItem before;
    /* Current item. */
    BambooItem after;
    /* Reserved, zero. */
    uint32_t reserved3;
} BambooContainerChange;
/* Player. */
#define BAMBOO_CAUSE_PLAYER ((uint8_t)1)
/* Lost its support. */
#define BAMBOO_CAUSE_DROP ((uint8_t)2)
/* Fluid. */
#define BAMBOO_CAUSE_FLUID ((uint8_t)3)
/* Fire. */
#define BAMBOO_CAUSE_FIRE ((uint8_t)4)
/* Explosion. */
#define BAMBOO_CAUSE_EXPLOSION ((uint8_t)5)
/* Mob. */
#define BAMBOO_CAUSE_MOB ((uint8_t)6)
/* Piston. */
#define BAMBOO_CAUSE_PISTON ((uint8_t)7)
/* Growth. */
#define BAMBOO_CAUSE_GROWTH ((uint8_t)8)
/* Redstone. */
#define BAMBOO_CAUSE_REDSTONE ((uint8_t)9)
/* Plugin. */
#define BAMBOO_CAUSE_PLUGIN ((uint8_t)10)
/* Command. */
#define BAMBOO_CAUSE_COMMAND ((uint8_t)11)
/* One changed cell. */
typedef struct BambooBlockChange {
    /* Position. */
    BambooBlockPos pos;
    /* CAUSE_* / CAUSE_*. */
    uint8_t cause;
    /* Reserved, zero. */
    uint8_t reserved;
    /* Reserved, zero. */
    uint16_t reserved2;
    /* Previous state. */
    BambooHandle before;
    /* Current state. */
    BambooHandle after;
    /* Who did it or zero. */
    BambooHandle actor;
    /* UUID or zero. */
    BambooUuid actor_uuid;
    /* Entity type or -1. */
    int32_t actor_type;
    /* Reserved, zero. */
    uint32_t reserved3;
} BambooBlockChange;
/* A batch of block changes. */
#define BAMBOO_BLOCK_CHANGES ((uint16_t)215)
/* Handed over after the block phase, at most 4096 per batch, read only. */
typedef struct BambooBlockChanges {
    /* Event prefix. */
    BambooEventHeader header;
    /* Dimension. */
    BambooHandle dimension;
    /* Changes. */
    const BambooBlockChange * changes;
    /* Number of changes. */
    uint32_t count;
    /* Reserved, zero. */
    uint32_t reserved;
} BambooBlockChanges;
/* Walking. */
#define BAMBOO_CROSS_WALK ((uint32_t)1)
/* Riding. */
#define BAMBOO_CROSS_RIDE ((uint32_t)2)
/* Teleport. */
#define BAMBOO_CROSS_TELEPORT ((uint32_t)3)
/* Respawn. */
#define BAMBOO_CROSS_RESPAWN ((uint32_t)4)
/* Dimension change. */
#define BAMBOO_CROSS_DIMENSION ((uint32_t)5)
/* Join. */
#define BAMBOO_CROSS_JOIN ((uint32_t)6)
/* Quit. */
#define BAMBOO_CROSS_QUIT ((uint32_t)7)
/* The region was added or removed. */
#define BAMBOO_CROSS_REGION ((uint32_t)8)
/* A player crosses a region. */
#define BAMBOO_REGION_CROSS ((uint16_t)216)
/* Cancellable when the region asks first and the player walks, rides or teleports. */
typedef struct BambooRegionCross {
    /* Event prefix. */
    BambooEventHeader header;
    /* Player. */
    BambooHandle player;
    /* Region. */
    BambooHandle region;
    /* Cookie from watching. */
    uint64_t user;
    /* 1 entering, 0 leaving. */
    uint32_t entered;
    /* CROSS_* / CROSS_*. */
    uint32_t cause;
    /* 1 when this crossing accepts a veto. */
    uint32_t can_cancel;
    /* Reserved, zero. */
    uint32_t reserved;
    /* From. */
    BambooLocation from;
    /* To. */
    BambooLocation to;
} BambooRegionCross;
/* Exported library entry point. */
typedef const BambooPluginDescriptor * (*BambooEntryFn)(void);

/* Marks what the server looks up. On Windows a DLL exports nothing without it. */
#ifndef BAMBOO_EXPORT
#if defined(_WIN32)
#define BAMBOO_EXPORT __declspec(dllexport)
#else
#define BAMBOO_EXPORT __attribute__((visibility("default")))
#endif
#endif

/* Define this one function; it is all the server looks for. The descriptor must stay valid, so make
 * it static. Set its abi_minor to the lowest version that has every function you call. */
BAMBOO_EXPORT const BambooPluginDescriptor *bamboo_plugin_v1(void);

/* A null-terminated UTF-8 string as the host takes it. It borrows the text. */
static inline BambooStr bamboo_str(const char *text) {
    BambooStr str;
    str.ptr = (const uint8_t *)text;
    str.len = 0;
    while (text[str.len] != 0) str.len++;
    return str;
}

#ifdef __cplusplus
}
#endif
#endif
