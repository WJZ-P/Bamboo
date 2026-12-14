// 整条 `/execute` 命令的官方对拍。
// 在 JVM 内搭一个最小的 `ServerLevel`，用官方 `Commands.performPrefixedCommand`
// 跑固定脚本。每条命令都从干净场景开始；输出方块表、计分板、是否跑到 `run`
// 和反馈文本的哈希，Rust 侧在同样的场景里重放比较。
//
// Oracle for whole `/execute` commands. A minimal in-JVM `ServerLevel` and
// official `Commands.performPrefixedCommand`; each case starts from a clean
// scene. Emits blocks, score, whether `run` happened, and a feedback hash.

import it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap;
import java.io.BufferedWriter;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.SharedConstants;
import net.minecraft.commands.CommandSource;
import net.minecraft.commands.CommandSourceStack;
import net.minecraft.commands.Commands;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.registries.Registries;
import net.minecraft.network.chat.Component;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ReloadableServerRegistries;
import net.minecraft.util.AbortableIterationConsumer;
import net.minecraft.util.RandomSource;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.ServerScoreboard;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.Difficulty;
import net.minecraft.world.DifficultyInstance;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.animal.cow.Cow;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.effect.MobEffectInstance;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.network.protocol.Packet;
import net.minecraft.server.network.ServerCommonPacketListenerImpl;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.StructureManager;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.entity.LevelEntityGetter;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.storage.LevelData;
import net.minecraft.world.phys.Vec2;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.scores.Objective;
import net.minecraft.world.scores.ScoreHolder;
import net.minecraft.world.scores.criteria.ObjectiveCriteria;
import sun.misc.Unsafe;

public final class ExecuteOracle {
    private static final Unsafe UNSAFE = loadUnsafe();
    private static final BlockPos TEST_POS = new BlockPos(4, -60, 6);
    /** 设了 `EXECUTE_ORACLE_TRACE` 时把每条命令的反馈原文和异常栈打到 stderr。 */
    private static final boolean DEBUG = System.getenv("EXECUTE_ORACLE_TRACE") != null;
    /** `Bootstrap.bootStrap` 会把 System.err 接到日志上，这里先留一份原始的。 */
    private static final PrintStream RAW_ERR = System.err;
    /** 32 条整命令场景；`store bossbar`、`in`、`if score` 和 NBT 目标需要更完整的
     *  WorldData / 谓词管理器 / NBT 数据源，见 README 的已知差异。 */
    private static final String[] SCENARIOS = {
        "compute default integer minecraft:brewing/uses_default",
        "compute default float minecraft:cooking/fast_speed_multiplier",
        "compute default float {type:\"constant\",value:-1.25f}",
        "execute store result score #total result run compute block 4 -60 6 float {type:\"constant\",value:1.5f} 4",
        "compute entity @e[type=cow,limit=1] integer {type:\"constant\",value:7}",
        "compute default integer {type:\"div\",left:5,right:0}",
        "compute default integer minecraft:missing",
        // 基础 run / 条件反馈
        "execute positioned 4 -60 6 run setblock 4 -60 6 stone",
        "execute if block 4 -60 6 stone run setblock 4 -60 6 stone",
        "execute unless block 4 -60 6 stone run setblock 4 -60 6 stone",
        "execute if block 2 -60 2 stone run setblock 4 -60 6 stone",
        "execute unless block 2 -60 2 stone run setblock 4 -60 6 stone",
        "execute if entity @e[type=cow] run setblock 4 -60 6 stone",
        "execute unless entity @e[type=cow] run setblock 4 -60 6 stone",
        "execute unless entity @e[type=slime] run setblock 4 -60 6 stone",
        // as / at 分叉与顺序
        "execute as @e[type=cow] at @s run setblock ~ ~ ~ stone",
        "execute at @e[type=cow] run setblock ~ ~ ~ stone",
        "execute as @e[type=cow,sort=nearest,limit=2] at @s run setblock ~ ~ ~ stone",
        "execute as @e[type=cow,sort=nearest,limit=1] at @s run setblock 4 -60 6 stone",
        "execute as @e[type=cow,sort=furthest,limit=1] at @s run setblock 4 -60 6 stone",
        "execute as @s at @s run setblock 4 -60 6 stone",
        // positioned / rotated / facing / align / anchored / in
        "execute positioned 2 -60 2 run setblock ~ ~ ~ stone",
        "execute positioned as @e[type=cow,limit=1,sort=nearest] run setblock 4 -60 6 stone",
        "execute rotated 90 0 run setblock 4 -60 6 stone",
        "execute rotated as @s run setblock 4 -60 6 stone",
        "execute facing 4 -60 6 run setblock 4 -60 6 stone",
        "execute facing entity @e[type=cow,limit=1,sort=nearest] eyes run setblock 4 -60 6 stone",
        "execute facing entity @e[type=cow,limit=1,sort=nearest] feet run setblock 4 -60 6 stone",
        "execute align xyz run setblock 4 -60 6 stone",
        "execute anchored eyes run setblock 4 -60 6 stone",
        "execute anchored feet run setblock 4 -60 6 stone",
        // blocks all / masked
        "execute if blocks 2 -60 2 2 -60 2 6 -60 6 all run setblock 4 -60 6 stone",
        "execute unless blocks 2 -60 2 2 -60 2 6 -60 6 masked run setblock 4 -60 6 stone",
        // score 条件
        // store 写回次数与值
        "execute store result score #total result run setblock 4 -60 6 stone",
        "execute store success score #total result run setblock 4 -60 6 stone",
        // `/trigger` 的真实返回值给 `execute store result`（不是隐含的 1）
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; execute store result score #total result run trigger t add 5",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; execute store result score #total result run trigger t set -7",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; execute store result score #total result run trigger t",
        // `store` 在分叉前后的回调次数、失败分支写 0、数据类型和倍数、`/data get` 的返回值
        // `store` callbacks before and after a fork, 0 from failing branches, data type and scale, `/data get` results
        "execute store success score #total result as @e[type=cow] run setblock 4 -60 6 stone",
        "execute store result score #total result as @e[type=cow] run setblock 4 -60 6 stone",
        "execute as @e[type=cow] store success score @s result run setblock 4 -60 6 stone ;; execute as @e[type=cow,scores={result=0}] run scoreboard players add #total result 1",
        "execute as @e[type=cow] at @s store result score @s result run setblock ~ ~ ~ stone ;; execute as @e[type=cow,scores={result=1}] run scoreboard players add #total result 1",
        "execute store success score #total result store result score @s result as @e[type=cow] run setblock 4 -60 6 stone",
        // `run execute` 接着同一条链：内层每个分支回调外层 `store`，零个分支不回调
        // `run execute` continues the chain: each inner branch calls the outer `store`, none means no call
        "execute store success score #total result run execute as @e[type=cow] run setblock 4 -60 6 stone",
        "execute store result score #total result run execute as @e[type=zombie] run setblock 4 -60 6 stone",
        "execute store result score #total result run execute if entity @e[type=cow]",
        "execute as @e[type=cow] store success score @s result run execute at @s run setblock ~ ~ ~ stone ;; execute as @e[type=cow,scores={result=1}] run scoreboard players add #total result 1",
        "execute store success score #total result unless entity @e[type=cow] run setblock 4 -60 6 stone",
        "execute store result storage minecraft:t v double 0.5 run setblock 4 -60 6 stone ;; execute store result score #total result run data get storage minecraft:t v 10",
        "execute store result storage minecraft:t v byte 300 run setblock 4 -60 6 stone ;; execute store result score #total result run data get storage minecraft:t v",
        "data merge storage minecraft:t {s:\"ab\",l:[1,2,3]} ;; execute store result score #total result run data get storage minecraft:t l",
        "data merge storage minecraft:t {s:\"ab\",l:[1,2,3]} ;; execute store result score #total result run data get storage minecraft:t s",
        "execute store result score #total nope run setblock 4 -60 6 stone",
        "execute store result score #total result if entity @e[type=cow]",
        "execute store success score #total result unless entity @e[type=cow]",
        "execute store result score #total result if blocks 2 -60 2 3 -60 3 8 -60 8 all",
        // 乘客谓词：假世界里没有乘客，两边都判假、都不放下石头
        "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{passenger:{entity_type:\"minecraft:pig\"}}} run setblock ~ ~ ~ stone",
        "execute as @e[type=cow] at @s store success score #total result run setblock ~ ~ ~ stone",
        "execute as @e[type=cow] at @s store result score #total result run setblock ~ ~ ~ stone",
        // 条件失败时的返回值
        "execute if score #total result matches 0 run setblock 4 -60 6 stone",
        "execute unless score #total result matches 0 run setblock 4 -60 6 stone",
        "execute if score #total result = #total result run setblock 4 -60 6 stone",
        "execute if block 4 -60 6 stone store success score #total result run setblock 4 -60 6 stone",
        "execute unless block 4 -60 6 stone store result score #total result run setblock 4 -60 6 stone",
        // /data 整条命令与 /execute 的 NBT 数据源
        "data merge storage minecraft:test {Value:7}",
        "data get storage minecraft:test Value",
        "data remove storage minecraft:test Value",
        "data modify storage minecraft:test Other set value 3",
        "execute if data storage minecraft:test Value run setblock 4 -60 6 stone",
        "execute unless data storage minecraft:test Missing run setblock 4 -60 6 stone",
        "execute store result storage minecraft:test Value int 1 run setblock 4 -60 6 stone",
        // /effect give|clear 的副作用与反馈（单/多目标、非生物目标、infinite、
        // hideParticles、强度上限、时长上限、清除指定效果、无可清效果）
        "effect give @s minecraft:speed 30 1",
        "effect give @s minecraft:speed infinite 2",
        "effect give @s minecraft:speed 1000000 255",
        "effect give @s minecraft:speed 3 0 true",
        "effect give @e[type=cow] minecraft:regeneration 12 1",
        "effect give @s minecraft:instant_health 5 2",
        "effect clear @s",
        "effect clear @s minecraft:speed",
        "effect clear @e[type=cow]",
        "effect give @s minecraft:speed 30 1 ;; effect clear @s minecraft:haste",
        "effect give @s minecraft:speed 30 1 ;; effect clear @s",
        "effect give @s minecraft:speed 30 1 ;; effect clear @s minecraft:speed",
        "effect give @e[type=item] minecraft:speed 10",
        // 条件写在链尾：官方走条件节点自己的 executes
        "execute if block 4 -60 6 air",
        "execute unless block 4 -60 6 air",
        "execute if entity @e[type=cow]",
        "execute unless entity @e[type=cow]",
        "execute unless entity @e[type=slime]",
        "execute if blocks 2 -60 2 2 -60 2 6 -60 6 all",
        "execute unless blocks 2 -60 2 2 -60 2 6 -60 6 masked",
        "execute if score #total result matches 0",
        "execute unless score #total result matches 0",
        "execute as @e[type=cow] if entity @s",
        // biome / dimension / loaded / stopwatch
        "execute if biome 4 -60 6 minecraft:plains run setblock 4 -60 6 stone",
        "execute unless biome 4 -60 6 minecraft:plains run setblock 4 -60 6 stone",
        "execute if biome 4 -60 6 minecraft:desert run setblock 4 -60 6 stone",
        "execute if biome 4 -60 6 #minecraft:is_overworld run setblock 4 -60 6 stone",
        "execute if biome 4 -60 6 #minecraft:is_nether run setblock 4 -60 6 stone",
        "execute unless biome 4 -60 6 #minecraft:is_nether run setblock 4 -60 6 stone",
        "execute if biome 4 -60 6 minecraft:plains",
        "execute if biome 4 -60 6 minecraft:desert",
        "execute if dimension minecraft:overworld run setblock 4 -60 6 stone",
        "execute unless dimension minecraft:overworld run setblock 4 -60 6 stone",
        "execute if dimension minecraft:nope run setblock 4 -60 6 stone",
        "execute if dimension minecraft:overworld",
        "execute if loaded 4 -60 6 run setblock 4 -60 6 stone",
        "execute unless loaded 4 -60 6 run setblock 4 -60 6 stone",
        "execute if loaded 4 -60 6",
        "execute if stopwatch minecraft:nope 0.. run setblock 4 -60 6 stone",
        "execute if dimension minecraft:nope",
        "execute if stopwatch minecraft:nope 0..",
        // `/stopwatch` 和真实秒表上的 `if stopwatch`（不比读数，只比范围两端）
        // `/stopwatch` and `if stopwatch` on a real stopwatch (ranges only, no readings)
        "stopwatch create minecraft:w ;; execute if stopwatch minecraft:w 0.. run setblock 4 -60 6 stone",
        "stopwatch create w ;; execute if stopwatch w ..-1 run setblock 4 -60 6 stone",
        "stopwatch create w ;; execute unless stopwatch w ..-0.5 run setblock 4 -60 6 stone",
        "stopwatch create w ;; execute if stopwatch w 0..1000",
        "stopwatch create w ;; execute if stopwatch w 5..1",
        "stopwatch create w ;; stopwatch create minecraft:w",
        "stopwatch create w ;; stopwatch remove w ;; execute if stopwatch w 0..",
        "stopwatch create w ;; execute store result score #total result run stopwatch restart w",
        "stopwatch restart nope",
        "stopwatch remove nope",
        "stopwatch query nope 2",
        "execute as @e[type=cow] run setblock 4 -60 6 stone",
        "execute as @e[type=cow] if dimension minecraft:nope run setblock 4 -60 6 stone",
        "execute as @e[type=cow] unless entity @s",
        // if predicate：引用、实体类型、效果、NBT、队伍、闪电、玩家
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{}} run setblock 4 -60 6 stone",
        "execute unless predicate {type:\"entity_properties\",entity:\"this\",predicate:{}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{}}",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/lightning\":{}}}",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{team:\"red\"}}",
        "execute unless predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{}}}}",
        "execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:{min:-9}}}",
        "execute if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"#minecraft:water\"}}}",
        "execute if predicate {type:\"location_check\",predicate:{biomes:\"#minecraft:is_nether\"}}",
        "execute unless predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{gamemode:[\"survival\"]}}}",
        "execute if predicate {type:entity_properties,entity:this,predicate:{'type_specific/player':{level:{min:0b,max:1b}},flags:{is_sneaking:0b}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:int_value_check,value:1b,test:{min:1b}} run setblock 4 -60 6 stone",
        "execute unless predicate {type:float_value_check,value:0b,test:1b} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"minecraft:entity_type\":\"minecraft:player\"}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{entity_type:\"cow\"}} run setblock 4 -60 6 stone",
        "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{entity_type:\"cow\"}} run setblock ~ ~ ~ stone",
        "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{entity_type:\"#minecraft:undead\"}} run setblock ~ ~ ~ stone",
        "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{}}}} run setblock ~ ~ ~ stone",
        "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{amplifier:1}}}} run setblock ~ ~ ~ stone",
        "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{amplifier:{min:2}}}}} run setblock ~ ~ ~ stone",
        "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{duration:{min:100},ambient:false,visible:true}}}} run setblock ~ ~ ~ stone",
        "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{duration:{max:100}}}}} run setblock ~ ~ ~ stone",
        "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{},\"minecraft:haste\":{}}}} run setblock ~ ~ ~ stone",
        "effect give @e[type=cow,sort=nearest,limit=1] minecraft:speed 30 1 ;; execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{}}} run setblock ~ ~ ~ stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{\"minecraft:speed\":{}}}} run setblock 4 -60 6 stone",
        "effect give @s minecraft:speed 30 0 true ;; execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{effects:{speed:{visible:false}}}} run setblock 4 -60 6 stone",
        "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{nbt:\"{Health:10.0f}\"}} run setblock ~ ~ ~ stone",
        "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{nbt:{Health:10.0f}}} run setblock ~ ~ ~ stone",
        "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{nbt:\"{Health:10}\"}} run setblock ~ ~ ~ stone",
        "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{nbt:\"{Health:11.0f}\"}} run setblock ~ ~ ~ stone",
        "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{nbt:\"{}\"}} run setblock ~ ~ ~ stone",
        "team add red ;; team join red @s ;; execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{team:\"red\"}} run setblock 4 -60 6 stone",
        "team add red ;; team join red @s ;; execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{team:\"blue\"}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{team:\"red\"}} run setblock 4 -60 6 stone",
        "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/lightning\":{}}} run setblock ~ ~ ~ stone",
        "execute as @e[type=cow] at @s if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"minecraft:type_specific/player\":{}}} run setblock ~ ~ ~ stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{gamemode:[\"creative\"],level:0,food:{level:{min:20},saturation:{max:5.0}}}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{gamemode:[\"survival\",\"adventure\"]}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{level:{min:1}}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{food:{level:{max:19}}}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/lightning\":{}}} run setblock 4 -60 6 stone",
        // entity_scores
        "scoreboard players set @s result 5 ;; execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:{min:1,max:9}}} run setblock 4 -60 6 stone",
        "scoreboard players set @s result 5 ;; execute if predicate {type:\"minecraft:entity_scores\",entity:\"this\",scores:{result:5}} run setblock 4 -60 6 stone",
        "scoreboard players set @s result 5 ;; execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:7}} run setblock 4 -60 6 stone",
        "scoreboard players set @s result 5 ;; execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:{min:6}}} run setblock 4 -60 6 stone",
        "scoreboard players set @s result 5 ;; execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{missing:5}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:{min:-9}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_scores\",entity:\"this\",scores:{}} run setblock 4 -60 6 stone",
        "execute as @e[type=cow] at @s if predicate {type:\"entity_scores\",entity:\"this\",scores:{result:{min:-9}}} run setblock ~ ~ ~ stone",
        // location_check：流体和群系
        "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"#minecraft:water\"}}} run setblock 4 -60 6 stone",
        "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"minecraft:water\"}}} run setblock 4 -60 6 stone",
        "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"minecraft:flowing_water\"}}} run setblock 4 -60 6 stone",
        "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{fluids:[\"minecraft:lava\",\"minecraft:flowing_lava\"]}}} run setblock 4 -60 6 stone",
        "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{state:{falling:\"false\"}}}} run setblock 4 -60 6 stone",
        "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{state:{falling:\"true\"}}}} run setblock 4 -60 6 stone",
        "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{state:{level:\"8\"}}}} run setblock 4 -60 6 stone",
        "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"minecraft:water\",state:{falling:{min:\"false\",max:\"true\"}}}}} run setblock 4 -60 6 stone",
        "setblock 2 -60 2 water strict ;; execute positioned 2 -60 2 if predicate {type:\"location_check\",predicate:{fluid:{}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"minecraft:empty\"}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"location_check\",predicate:{fluid:{fluids:\"#minecraft:water\"}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"location_check\",predicate:{fluid:{state:{falling:\"false\"}}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"location_check\",predicate:{biomes:\"minecraft:plains\"}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"location_check\",predicate:{biomes:\"#minecraft:is_nether\"}} run setblock 4 -60 6 stone",
        "setblock 2 -60 2 stone ;; execute positioned 2 -59 2 if predicate {type:\"location_check\",offsetY:-1,predicate:{block:{blocks:\"minecraft:stone\"}}} run setblock 4 -60 6 stone",
        // if|unless items|slots（字面量槽位范围、实体访问器、链尾数值条件）
        "item replace entity @e[type=cow] weapon.mainhand with stone[custom_data={a:1b,b:2}] 4 ;; execute if items entity @e[type=cow] weapon.* *[custom_data~{a:1b},count={min:3}]",
        "item replace entity @e[type=cow] weapon.mainhand with stone[custom_data={a:1b}] ;; execute if items entity @e[type=cow] weapon.* *[custom_data={a:1}|damage]",
        "setblock 2 -60 2 chest{LootTable:'minecraft:chests/simple_dungeon'} strict ;; execute if block 2 -60 2 chest{LootTable:'minecraft:chests/simple_dungeon'}",
        "setblock 2 -60 2 chest{Items:[]} strict ;; execute if block 2 -60 2 chest{Items:[{id:'minecraft:stone'}]}",
        "execute if entity @e[type=cow,nbt={OnGround:0b},predicate=!tool/can_shear]",
        "execute if entity @s[advancements={story/root={crafting_table=false}}]",
        "execute if entity @s[predicate=!test:missing]",
        "execute if items entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand minecraft:stone run setblock 4 -60 6 stone",
        "execute unless items entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand minecraft:stone run setblock 4 -60 6 stone",
        "execute if slots entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand run setblock 4 -60 6 stone",
        "execute unless slots entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand run setblock 4 -60 6 stone",
        "execute if slots entity @e[type=cow,limit=1,sort=nearest] armor.head run setblock 4 -60 6 stone",
        "execute if items entity @e[type=cow,limit=1,sort=nearest] container.0 minecraft:stone run setblock 4 -60 6 stone",
        "execute if slots entity @e[type=cow] weapon.mainhand run setblock 4 -60 6 stone",
        "execute if items entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand minecraft:stone",
        "execute unless items entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand minecraft:stone",
        "execute if slots entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand",
        "execute unless slots entity @e[type=cow,limit=1,sort=nearest] weapon.mainhand",
        "execute if slots entity @e[type=cow,limit=1,sort=nearest] weapon.* run setblock 4 -60 6 stone",
        "execute if items entity @e[type=cow,limit=1,sort=nearest] weapon.* minecraft:stone",
        // execute on（来源实体没有这些关系，全部空分支）
        "execute as @e[type=cow,limit=1,sort=nearest] on vehicle run setblock 4 -60 6 stone",
        "execute as @e[type=cow,limit=1,sort=nearest] on passengers run setblock 4 -60 6 stone",
        "execute as @e[type=cow,limit=1,sort=nearest] on owner run setblock 4 -60 6 stone",
        "execute as @e[type=cow,limit=1,sort=nearest] on attacker run setblock 4 -60 6 stone",
        "execute as @e[type=cow,limit=1,sort=nearest] on target run setblock 4 -60 6 stone",
        "execute as @e[type=cow,limit=1,sort=nearest] on leasher run setblock 4 -60 6 stone",
        "execute as @e[type=cow,limit=1,sort=nearest] on controller run setblock 4 -60 6 stone",
        "execute as @e[type=cow,limit=1,sort=nearest] on origin run setblock 4 -60 6 stone",
        // positioned over / summon
        "execute positioned over world_surface run setblock 4 -60 6 stone",
        "execute positioned over motion_blocking run setblock 4 -60 6 stone",
        "summon falling_block 4 -60 6 {Passengers:[{id:\"minecraft:tnt\",Passengers:[{id:\"minecraft:item\",Item:{id:\"minecraft:stone\",count:1},Passengers:[{id:\"minecraft:cow\"}]}]}]} ;; execute as @e[type=cow] on vehicle on vehicle on vehicle if entity @s[type=falling_block] run setblock 4 -60 6 stone",
        "summon minecart 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; execute as 13579bdf-0000-0000-0000-000000000001 if entity @s[type=minecart] run setblock 4 -60 6 stone",
        "execute summon minecraft:oak_boat if entity @s[type=oak_boat] run setblock 4 -60 6 stone",
        "execute summon minecraft:chest_minecart at @s run setblock 4 -60 6 stone",
        "execute summon minecraft:wither_skull if entity @s[type=wither_skull] run setblock 4 -60 6 stone",
        "summon oak_boat 4 -60 6 {Passengers:[{id:'minecraft:cow',Passengers:[{id:'minecraft:sheep'}]}]} ;; execute as @e[type=sheep] on vehicle on vehicle if entity @s[type=oak_boat] run setblock 4 -60 6 stone",
        "execute summon minecraft:cow run setblock 4 -60 6 stone",
        "execute summon minecraft:pig at @s run setblock 4 -60 6 stone",
        "setblock 2 -58 2 stone strict ;; setblock 2 -57 2 water strict ;; execute positioned 2 500 2 positioned over ocean_floor if block ~ ~-1 ~ stone run setblock 4 -60 6 stone",
        "setblock 2 -58 2 stone strict ;; setblock 2 -57 2 water strict ;; execute positioned 2 500 2 positioned over motion_blocking if block ~ ~-1 ~ water run setblock 4 -60 6 stone",
        "setblock 2 -58 2 stone strict ;; setblock 2 -56 2 oak_leaves strict ;; execute positioned 2 500 2 positioned over motion_blocking_no_leaves if block ~ ~-1 ~ stone run setblock 4 -60 6 stone",
        "setblock 2 -60 2 chest strict ;; execute if slots block 2 -60 2 container.26 run setblock 4 -60 6 stone",
        "execute summon minecraft:pig if entity @s[type=pig] run setblock 4 -60 6 stone",
        "execute as @e[type=cow,limit=1,sort=nearest] positioned 4 -61 6 anchored eyes run setblock ^ ^ ^ stone",
        "execute if slots entity @e[type=cow,limit=1,sort=nearest] [{type:\"slot_range\",slots:\"weapon.mainhand\"}, {type:\"slot_range\",slots:\"weapon.mainhand\"}]",
        "execute unless slots entity @e[type=cow,limit=1,sort=nearest] {type:\"empty\"} run setblock 4 -60 6 stone",
        // location_check 的 structures：超平坦世界没有结构，两边都判 false
        "execute if predicate {type:\"location_check\",predicate:{structures:\"minecraft:stronghold\"}} run setblock 4 -60 6 stone",
        "execute unless predicate {type:\"location_check\",predicate:{structures:\"#minecraft:eye_of_ender_located\"}} run setblock 4 -60 6 stone",
        "execute unless predicate {type:\"location_check\",predicate:{structures:\"#dolphin_located\"}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"location_check\",predicate:{structures:\"#minecraft:village\"}}",
        "execute if predicate {type:\"location_check\",predicate:{structures:\"#minecraft:unknown\"}}",
        "execute unless predicate {type:\"location_check\",predicate:{structures:\"minecraft:stronghold\"}} run setblock 4 -60 6 stone",
        // 实体子谓词 minecraft:slots（牛的空主手）
        "execute as @e[type=cow,limit=1,sort=nearest] if predicate {type:\"entity_properties\",entity:\"this\",predicate:{slots:{\"weapon.mainhand\":{}}}} run setblock 4 -60 6 stone",
        "execute as @e[type=cow,limit=1,sort=nearest] if predicate {type:\"entity_properties\",entity:\"this\",predicate:{slots:{\"weapon.mainhand\":{items:\"minecraft:stone\"}}}} run setblock 4 -60 6 stone",
        // /tag：加删、重复、选择器 tag=、返回值、列表（排序）、非生物实体
        "tag @s add vip",
        "tag @s add vip ;; tag @s add vip",
        "tag @s remove vip",
        "tag @s add vip ;; tag @s remove vip",
        "tag @e[type=cow] add herd",
        "tag @e[type=cow] add herd ;; execute as @e[type=cow,tag=herd] at @s run setblock ~ ~ ~ stone",
        "tag @e[type=cow,limit=1,sort=nearest] add herd ;; execute as @e[type=cow,tag=!herd] at @s run setblock ~ ~ ~ stone",
        "tag @e[type=cow] add herd ;; execute store result score #total result run tag @e[type=cow] remove herd",
        "tag @e[type=cow,limit=1,sort=furthest] add herd ;; execute store result score #total result run tag @e[type=cow] add herd",
        "execute if entity @s[tag=] run setblock 4 -60 6 stone",
        "tag @s add vip ;; execute if entity @s[tag=] run setblock 4 -60 6 stone",
        "execute if entity @s[tag=!] run setblock 4 -60 6 stone",
        "tag @s add vip ;; execute if entity @s[tag=!] run setblock 4 -60 6 stone",
        "tag @s add b ;; tag @s add a ;; tag @s add c ;; tag @s list",
        "tag @s add b ;; tag @s add a ;; execute store result score #total result run tag @s list",
        "tag @e[type=cow] list",
        "tag @e[type=cow] add herd ;; tag @e[type=cow,limit=1,sort=nearest] add calf ;; execute store result score #total result run tag @e[type=cow] list",
        "summon minecraft:command_block_minecart 4 -60 6 ;; tag @e[type=command_block_minecart] add m ;; execute if entity @e[type=command_block_minecart,tag=m] run setblock 4 -60 6 stone",
        "summon minecraft:pig 4 -60 6 {Tags:[\"b\",\"a\",\"b\"]} ;; tag @e[type=pig] list",
        // /attribute：取值、倍数、基础值、修饰符、各种失败
        "execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health get",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:movement_speed get 1000",
        "execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:movement_speed base get 1000",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health base set 30 ;; execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health base get",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health base set 30",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health base set 30 ;; attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health base reset",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier add bamboo:plate 4 add_value",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier add bamboo:plate 4 add_value ;; execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor get",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier add bamboo:plate 4 add_value ;; attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier add bamboo:plate 1 add_value",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier add bamboo:m 0.5 add_multiplied_base ;; execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health get 10",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier add bamboo:m 1 add_multiplied_total ;; execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health get",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier add bamboo:m 2 add_value ;; execute store result score #total result run attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier value get bamboo:m 3",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier add bamboo:m 2 add_value ;; attribute @e[type=cow,limit=1,sort=nearest] minecraft:max_health modifier remove bamboo:m",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier remove bamboo:none",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:armor modifier value get bamboo:none",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:block_interaction_range get",
        "attribute @e[type=cow,limit=1,sort=nearest] minecraft:block_interaction_range base reset",
        "execute store result score #total result run attribute @s minecraft:max_health get",
        "summon minecraft:command_block_minecart 4 -60 6 ;; attribute @e[type=command_block_minecart,limit=1] minecraft:max_health get",
        // /rotate：绝对、相对、看向坐标、看向实体、多目标报错
        "rotate @s 90 45",
        "rotate @s 90 45 ;; execute if entity @s[y_rotation=89..91,x_rotation=44..46] run setblock 4 -60 6 stone",
        "rotate @s ~10 ~-5 ;; execute if entity @s[y_rotation=9..11,x_rotation=-6..-4] run setblock 4 -60 6 stone",
        "rotate @s 0 120 ;; execute if entity @s[x_rotation=89..91] run setblock 4 -60 6 stone",
        "rotate @s facing 8.5 -60 20 ;; execute if entity @s[y_rotation=-1..1,x_rotation=-1..1] run setblock 4 -60 6 stone",
        "rotate @e[type=cow,limit=1,sort=nearest] facing 4.5 -60 6.5 ;; execute as @e[type=cow,limit=1,sort=nearest] at @s rotated as @s run setblock ^ ^ ^2 stone",
        "rotate @e[type=cow,limit=1,sort=nearest] facing entity @e[type=cow,limit=1,sort=furthest] ;; execute as @e[type=cow,limit=1,sort=nearest] if entity @s[y_rotation=134..136] run setblock 4 -60 6 stone",
        "execute store result score #total result run rotate @e[type=cow,limit=1,sort=nearest] 10 10",
        "rotate @e[type=cow] 10 10",
        // /swing：多目标、指定手和动作、来源实体、非生物
        "swing @e[type=cow]",
        "execute store result score #total result run swing @e[type=cow] offhand stab 3",
        "execute as @e[type=cow,limit=1,sort=nearest] run swing",
        "swing @e[type=cow,limit=1,sort=nearest] mainhand none",
        "summon minecraft:command_block_minecart 4 -60 6 ;; swing @e[type=command_block_minecart]",
        // /spectate：玩家不在旁观模式、附身自己
        "spectate @e[type=cow,limit=1,sort=nearest]",
        "spectate @s",
        "spectate",
        // /teammsg /tm：没有队伍、有队伍时的收件人数
        "teammsg hello",
        "team add red ;; team join red @s ;; execute store result score #total result run teammsg hello",
        "team add red ;; team join red @s ;; execute store result score #total result run tm hello",
        // /recipe：给、收回、全部、特殊配方、实体谓词 recipes
        "recipe give @s minecraft:oak_planks",
        "recipe give @s minecraft:oak_planks ;; recipe give @s minecraft:oak_planks",
        "recipe take @s minecraft:oak_planks",
        "recipe give @s minecraft:oak_planks ;; execute store result score #total result run recipe take @s *",
        "execute store result score #total result run recipe give @s *",
        "execute store result score #total result run recipe give @s minecraft:map_cloning",
        "recipe give @s minecraft:repair_item",
        "recipe give @s minecraft:no_such_recipe",
        "recipe give @s minecraft:oak_planks ;; execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{recipes:{\"minecraft:oak_planks\":true}}}} run setblock 4 -60 6 stone",
        "execute if predicate {type:\"entity_properties\",entity:\"this\",predicate:{\"type_specific/player\":{recipes:{\"minecraft:oak_planks\":true}}}} run setblock 4 -60 6 stone",
        // /spreadplayers：固定线程随机种子；超平坦地面、高台、水面、队伍、失败
        "spreadplayers 0 0 1 10 false @e[type=cow]",
        "spreadplayers 0 0 2 30 false @e[type=cow]",
        "spreadplayers 0 0 1 10 true @e[type=cow]",
        "spreadplayers 100 -40 3 8 under 100 false @e[type=cow]",
        "spreadplayers 0 0 50 1 false @e[type=cow]",
        "spreadplayers 0 0 1 10 under -100 false @e[type=cow]",
        "fill -12 -61 -12 12 -61 12 water strict ;; spreadplayers 0 0 1 10 false @e[type=cow]",
        "fill -12 -61 -12 12 -61 12 water strict ;; fill 3 -61 3 3 -61 3 stone strict ;; spreadplayers 0 0 1 10 false @e[type=cow]",
        "spreadplayers 0 0 1 10 under -62 false @e[type=cow]",
        "spreadplayers 0 0 1 10 false @e[type=cow] ;; execute as @e[type=cow] store result score @s result run data get entity @s Pos[0] 10 ;; execute as @e[type=cow] run scoreboard players operation #total result += @s result",
        "spreadplayers 100 -40 3 8 under 100 false @e[type=cow] ;; execute as @e[type=cow] store result score @s result run data get entity @s Pos[2] 10 ;; execute as @e[type=cow] run scoreboard players operation #total result += @s result",
        "fill -2 -55 -2 2 -55 2 stone strict ;; spreadplayers 0 0 1 4 false @e[type=cow]",
        "fill -2 -55 -2 2 -55 2 stone strict ;; spreadplayers 0 0 1 4 false @e[type=cow] ;; execute as @e[type=cow] at @s if block ~ ~-1 ~ stone run scoreboard players add #total result 1",
        // 各命令的真实返回值交给 `execute store result|success`（官方 `Command.run` 的 int；
        // 抛错的分支 success 写 0）。The real `Command.run` result of each command flows
        // into `execute store result|success`; a branch that throws stores 0 for success.
        // scoreboard
        "execute store result score #total result run scoreboard players set #a result 7",
        "execute store result score #total result run scoreboard players add @e[type=cow] result 3",
        "scoreboard players set #a result 5 ;; execute store result score #total result run scoreboard players remove #a result 2",
        "scoreboard players set #a result 5 ;; execute store result score #total result run scoreboard players get #a result",
        "execute store success score #total result run scoreboard players get #missing result",
        "scoreboard players set #a result 6 ;; scoreboard players set #b result 4 ;; execute store result score #total result run scoreboard players operation #a result *= #b result",
        "scoreboard players set #a result 6 ;; execute store result score #total result run scoreboard players reset #a",
        "execute store result score #total result run scoreboard objectives add extra dummy",
        "execute store result score #total result run scoreboard objectives list",
        "execute store success score #total result run scoreboard objectives modify result displayname \"R\"",
        "execute store result score #total result run scoreboard objectives modify result displayname \"R\"",
        "execute store success score #total result run scoreboard objectives add result dummy",
        "execute store success score #total result run scoreboard objectives setdisplay sidebar result",
        "execute store result score #total result run scoreboard objectives setdisplay sidebar result",
        "execute store result score #total result run scoreboard players list",
        "scoreboard objectives add t trigger ;; execute store result score #total result run scoreboard players enable @s t",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; execute store success score #total result run scoreboard players enable @s t",
        "execute store result score #total result run scoreboard players display name #total result \"X\"",
        // team
        "execute store result score #total result run team add red",
        "team add red ;; execute store result score #total result run team list",
        "team add red ;; execute store result score #total result run team join red @e[type=cow]",
        "team add red ;; execute store result score #total result run team modify red prefix \"p\"",
        "team add red ;; execute store result score #total result run team modify red color blue",
        "team add red ;; execute store success score #total result run team modify red color blue",
        "team add red ;; execute store success score #total result run team empty red",
        "team add red ;; team join red @e[type=cow] ;; execute store result score #total result run team empty red",
        // effect
        "execute store result score #total result run effect give @e[type=cow] minecraft:speed 10",
        "execute store success score #total result run effect clear @s",
        "effect give @s minecraft:speed 30 ;; execute store result score #total result run effect clear @s minecraft:speed",
        // blocks
        "setblock 4 -60 6 stone ;; execute store success score #total result run setblock 4 -60 6 stone",
        "execute store result score #total result run fill 0 -60 0 1 -60 1 stone",
        "fill 0 -60 0 1 -60 1 stone ;; execute store success score #total result run fill 0 -60 0 1 -60 1 stone",
        "fill 0 -60 0 1 -60 1 stone ;; execute store result score #total result run clone 0 -60 0 1 -60 1 4 -60 4",
        // gamerule
        "execute store result score #total result run gamerule max_entity_cramming",
        "execute store result score #total result run gamerule keep_inventory",
        "execute store result score #total result run gamerule max_entity_cramming 30",
        "execute store success score #total result run gamerule max_entity_cramming 24",
        // experience
        "execute store result score #total result run experience add @s 5 levels",
        "experience add @s 3 levels ;; execute store result score #total result run experience query @s levels",
        "execute store success score #total result run experience set @s 100 points",
        "execute store result score #total result run experience set @s 3 points",
        // players
        "execute store result score #total result run gamemode creative @s",
        "execute store success score #total result run gamemode creative @s",
        "execute store success score #total result run enchant @s minecraft:sharpness",
        "execute store result score #total result run title @s actionbar \"hi\"",
        "execute store result score #total result run title @s clear",
        "execute store result score #total result run playsound minecraft:block.stone.break master @s",
        "execute store result score #total result run stopsound @s",
        "execute store result score #total result run particle minecraft:flame 8.5 -60 8.5 0 0 0 0 1 force @s",
        "execute store result score #total result run spawnpoint @s 1 -60 1",
        // entities
        "execute store result score #total result run tp @e[type=cow] @s",
        "execute store result score #total result run summon minecraft:pig 1 -60 1",
        "execute store result score #total result run damage @e[type=cow,limit=1,sort=nearest] 1",
        "execute store success score #total result run ride @s dismount",
        "execute store success score #total result run random value 5..5",
        // bossbar
        "execute store result score #total result run bossbar add minecraft:b \"B\"",
        "bossbar add b \"B\" ;; execute store result score #total result run bossbar get b max",
        "bossbar add b \"B\" ;; execute store result score #total result run bossbar set b value 40",
        "bossbar add b \"B\" ;; execute store result score #total result run bossbar set b color red",
        "bossbar add b \"B\" ;; execute store result score #total result run bossbar get b visible",
        "bossbar add b \"B\" ;; execute store result score #total result run bossbar set b players @s",
        "bossbar add b \"B\" ;; execute store result score #total result run bossbar list",
        "bossbar add b \"B\" ;; execute store result score #total result run bossbar remove b",
        "execute store success score #total result run bossbar get nope value",
        // time
        "execute store result score #total result run time query gametime",
        // other root commands
        "execute store result score #total result run setworldspawn 1 -60 1 90",
        "execute store result score #total result run kill @e[type=cow]",
        "execute store success score #total result run kill @e[type=minecraft:pig]",
        "execute store result score #total result run teleport @e[type=cow] 2 -60 2",
        "execute store result score #total result run xp query @s points",
        "execute store result score #total result run xp add @s 2 levels",
        "execute store result score #total result run msg @s hi",
        "execute store result score #total result run tell @s hi",
        "execute store result score #total result run w @s hi",
        "execute store result score #total result run help tp",
        "execute store success score #total result run help nope",
        "execute store result score #total result run weather rain 100",
        "execute store result score #total result run weather clear 30s",
        "execute store result score #total result run weather thunder 2d",
        "execute store result score #total result run worldborder get",
        "execute store result score #total result run worldborder set 100",
        "worldborder set 100 ;; execute store success score #total result run worldborder set 100",
        "execute store result score #total result run worldborder center 3 4",
        "execute store result score #total result run worldborder damage amount 0.5",
        "execute store result score #total result run worldborder damage buffer 2",
        "execute store result score #total result run worldborder warning distance 7",
        "execute store result score #total result run worldborder warning time 9",
        "worldborder set 100 ;; execute store result score #total result run worldborder add -10",
        "execute store success score #total result run worldborder set 0",
        "execute store result score #total result run difficulty",
        "execute store result score #total result run difficulty hard",
        "execute store result score #total result run difficulty easy",
        "difficulty hard ;; execute store result score #total result run difficulty",
        "difficulty peaceful ;; execute store success score #total result run difficulty peaceful",
        "execute store result score #total result run defaultgamemode adventure",
        "execute store result score #total result run defaultgamemode creative",
        "execute store result score #total result run seed",
        "execute store result score #total result run setworldspawn 1 -60 1",
        "execute store result score #total result run setworldspawn 1 -60 1 90 10",
        "execute store result score #total result run setworldspawn",
        "execute store result score #total result run tp @s 3 -60 3",
        "execute store result score #total result run tp 3 -60 3",
        "execute store result score #total result run teleport @s ~1 ~ ~",
        "execute store result score #total result run say hi",
        "execute store result score #total result run me waves",
        "execute store result score #total result run list",
        "execute store result score #total result run list uuids",
        "execute store result score #total result run tellraw @s \"x\"",
        "execute store result score #total result run tellraw @a {\"text\":\"y\",\"color\":\"red\"}",
        "execute store result score #total result run tellraw @a[gamemode=survival] \"z\"",
        "execute store result score #total result run fillbiome 0 -60 0 3 -57 3 minecraft:desert",
        "execute store result score #total result run fillbiome 0 -60 0 3 -57 3 minecraft:plains",
        "execute store result score #total result run fillbiome 0 -60 0 3 -57 3 minecraft:desert replace minecraft:plains",
        "execute store result score #total result run fillbiome 0 -60 0 3 -57 3 minecraft:desert replace #minecraft:is_ocean",
        "execute store result score #total result run setworldspawn 0 400 0",
        "execute store result score #total result run setworldspawn 30000000 -60 0",
        "execute store result score #total result run setworldspawn ~ ~ ~ ~ ~",
        "execute store result score #total result run tp @s 0 400 0",
        "execute store result score #total result run tp @s 30000001 -60 0",
        "execute store result score #total result run tp @s 3 -60 3 90 45",
        "execute store result score #total result run tp @s 3 -60 3 facing 0 -60 0",
        "execute store result score #total result run tp @s @e[type=cow,limit=1,sort=nearest]",
        "execute store result score #total result run fillbiome 0 -60 0 300 -57 300 minecraft:desert",
        "execute store result score #total result run fillbiome 0 -64 0 15 319 15 minecraft:desert",
        "execute store result score #total result run fillbiome 0 -60 0 3 -57 3 minecraft:nope",
        "fillbiome 0 -60 0 3 -57 3 minecraft:desert ;; execute store result score #total result run fillbiome 0 -60 0 7 -57 7 minecraft:desert",
        "fillbiome 0 -60 0 3 -57 3 minecraft:desert ;; execute store result score #total result run fillbiome 0 -60 0 7 -57 7 minecraft:badlands replace minecraft:desert",
        "difficulty normal ;; execute store result score #total result run difficulty",
        "execute store success score #total result run difficulty normal",
        "defaultgamemode survival ;; execute store result score #total result run defaultgamemode survival",
        "execute store result score #total result run tellraw @a[gamemode=creative] \"c\"",
        "execute store result score #total result run tellraw @a[name=Observer] {\"translate\":\"chat.type.text\",\"with\":[\"a\",\"b\"]}",
        "execute store result score #total result run tellraw @p \"p\"",
        "#owner execute store result score #total result run ban Steve",
        "#owner execute store result score #total result run ban Steve griefing the base",
        "#owner ban Steve ;; execute store result score #total result run ban Steve",
        "#owner ban Steve ;; execute store result score #total result run pardon Steve",
        "#owner execute store result score #total result run pardon Steve",
        "#owner ban Steve spam ;; ban Alex ;; ban-ip 10.0.0.1 why ;; execute store result score #total result run banlist",
        "#owner ban Steve spam ;; ban Alex ;; execute store result score #total result run banlist players",
        "#owner ban-ip 10.0.0.1 why ;; ban-ip 192.168.1.20 ;; execute store result score #total result run banlist ips",
        "#owner execute store result score #total result run banlist",
        "#owner execute store result score #total result run ban-ip 10.0.0.1",
        "#owner execute store result score #total result run ban-ip 10.0.0.1 no reason given",
        "#owner ban-ip 10.0.0.1 ;; execute store result score #total result run ban-ip 10.0.0.1",
        "#owner ban-ip 10.0.0.1 ;; execute store result score #total result run pardon-ip 10.0.0.1",
        "#owner execute store result score #total result run pardon-ip 10.0.0.1",
        "#owner execute store result score #total result run pardon-ip notanip",
        "#owner execute store result score #total result run ban-ip Nobody",
        "#owner execute store result score #total result run op Steve",
        "#owner op Steve ;; execute store result score #total result run op Steve",
        "#owner op Steve ;; execute store result score #total result run deop Steve",
        "#owner execute store result score #total result run deop Steve",
        "#owner execute store result score #total result run whitelist add Steve",
        "#owner whitelist add Steve ;; execute store result score #total result run whitelist add Steve",
        "#owner whitelist add Steve ;; whitelist add Alex ;; execute store result score #total result run whitelist list",
        "#owner execute store result score #total result run whitelist list",
        "#owner whitelist add Steve ;; execute store result score #total result run whitelist remove Steve",
        "#owner execute store result score #total result run whitelist remove Steve",
        "#owner execute store result score #total result run whitelist on",
        "#owner whitelist on ;; execute store result score #total result run whitelist on",
        "#owner execute store result score #total result run whitelist off",
        "execute store result score #total result run ban Steve",
        "#owner execute store result score #total result run op @a",
        "#owner execute store result score #total result run whitelist add @a",
        "#owner whitelist add @a ;; execute store result score #total result run whitelist list",
        "#owner execute store result score #total result run ban Observer",
        "#owner execute store result score #total result run deop Observer",
        "#owner op Steve ;; op Alex ;; op Kitten ;; execute store result score #total result run deop @a",
        "#owner ban Steve ;; ban Alex ;; ban Bob ;; ban Carol ;; pardon Alex ;; execute store result score #total result run banlist players",
        "#owner execute store result score #total result run whitelist add NoSuchPlayerName_",
        "#owner execute store result score #total result run ban @e[type=cow]",
        "#owner execute store result score #total result run op @s",
        "#owner execute store result score #total result run whitelist add @p",
        "damage @s 1",
        "damage @e[type=cow,limit=1,sort=nearest] 2 minecraft:magic at 4 -60 6 ;; data get entity @e[type=cow,limit=1,sort=nearest] Health",
        "damage @e[type=cow,limit=1,sort=nearest] 2 minecraft:mob_attack by @e[type=cow,limit=1,sort=furthest] from @s",
        "damage @e[type=cow,limit=1,sort=nearest] 4 ;; damage @e[type=cow,limit=1,sort=nearest] 2",
        "ride @s mount @e[type=cow,limit=1,sort=nearest]",
        "ride @e[type=cow,limit=1,sort=nearest] mount @s",
        "summon pig 4 -60 6 {Passengers:[{id:'minecraft:sheep'}]} ;; ride @e[type=sheep,limit=1] mount @s",
        "summon pig 4 -60 6 {Passengers:[{id:'minecraft:sheep'}]} ;; ride @e[type=pig,limit=1] mount @e[type=sheep,limit=1]",
        "summon pig 4 -60 6 {Passengers:[{id:'minecraft:sheep'}]} ;; ride @e[type=sheep,limit=1] dismount ;; execute as @e[type=pig] on passengers run scoreboard players add #total result 1",
        "rotate @s -540 91 ;; execute if entity @s[y_rotation=180,x_rotation=90] run setblock 4 -60 6 stone",
        "rotate @s facing entity @s eyes",
        "spreadplayers ~ ~ 0 1 false @e[type=pig]",
        "spreadplayers 0 0 0 1 under -64 false @e[type=cow,limit=1,sort=nearest]",
        "summon pig 4 -60 6 {Pos:[99d,12d,9d],Rotation:[45f,30f],Tags:['p'],NoAI:1b} ;; data get entity @e[tag=p,limit=1] Rotation",
        "summon item 4 -60 6 {Item:{id:'minecraft:stick',count:3},PickupDelay:37s,Age:19s} ;; data get entity @e[type=item,limit=1] PickupDelay",
        "summon pig 4 -60 6 {id:'minecraft:cow',Tags:['forced']} ;; execute if entity @e[type=pig,tag=forced]",
        "summon pig 4 -60 6 {Passengers:[{id:'example:absent'},{id:'minecraft:sheep',Tags:['child']}]} ;; execute as @e[tag=child] on vehicle if entity @s[type=pig]",
        "execute store result score #total result run random value -100..100 example:oracle",
        "random value 1..30 example:oracle ;; execute store result score #total result run random value 1..30 example:oracle",
        "random reset example:oracle 37 false false ;; execute store result score #total result run random value -7..42 example:oracle",
        "random value 1..10 example:a ;; random value 1..10 example:b ;; execute store result score #total result run random reset *",
        "random value ..2147483647",
        "stopwatch create example:clock ;; execute store result score #total result run stopwatch remove example:clock",
        "stopwatch create example:clock ;; stopwatch restart example:clock ;; execute unless stopwatch example:clock ..-1",
        "#owner transfer example.invalid",
        "#owner execute store result score #total result run transfer example.invalid 25566 @a",
        "#owner transfer example.invalid 0 @s",
        "#owner transfer example.invalid 25565 @a[name=Offline]",
        "ride @s mount @e[type=cow,limit=1,sort=nearest] ;; ride @s dismount",
        "ride @e[type=cow,limit=1,sort=nearest] dismount",
        "ride @e[type=cow,limit=1,sort=nearest] mount @e[type=cow,limit=1,sort=furthest]",
        "rotate @s 179 -10 ;; execute if entity @s[y_rotation=170..-170,x_rotation=350]",
        "rotate @s -15 5 ;; execute if entity @s[y_rotation=..20]",
        "rotate @s -90 -5 ;; execute if entity @s[y_rotation=250..,x_rotation=340..]",
        "#owner transfer example.invalid 65536",
        "#owner transfer example.invalid 65535 @s",
        "summon pig 4 -60 6 {Tags:['a','b','c','d','e','f','g','h','i','j','k','l','m']} ;; data merge entity @e[type=pig,limit=1] {Tags:['a']} ;; tag @e[type=pig] add p ;; data get entity @e[type=pig,limit=1] Tags",
        "#owner execute store result score #total result run kick Observer",
        "#owner execute store result score #total result run kick @a[name=Observer] Maintenance",
        "#owner kick @a[name=Absent]",
        "#owner execute store result score #total result run datapack list",
        "#owner execute store result score #total result run datapack list enabled",
        "#owner execute store result score #total result run datapack list available",
        "#owner execute store result score #total result run datapack disable \"file/active\"",
        "#owner execute store result score #total result run datapack disable \"file/extra\"",
        "#owner execute store result score #total result run datapack disable missing",
        "#owner execute store result score #total result run datapack enable minecart_improvements",
        "#owner execute store result score #total result run datapack enable trade_rebalance",
        "#owner execute store result score #total result run datapack enable redstone_experiments",
        "#owner execute store result score #total result run datapack disable trade_rebalance",
        "#owner execute store result score #total result run datapack enable vanilla",
        "#owner execute store result score #total result run datapack enable missing",
        "#owner execute store result score #total result run datapack enable \"file/extra\"",
        "#owner execute store result score #total result run datapack enable \"file/extra\" first",
        "#owner execute store result score #total result run datapack enable \"file/extra\" last",
        "#owner execute store result score #total result run datapack enable \"file/extra\" before vanilla",
        "#owner execute store result score #total result run datapack enable \"file/extra\" after vanilla",
        "#owner execute store result score #total result run datapack enable \"file/extra\" before missing",
        "#owner execute store result score #total result run datapack create new \"Hello\"",
        "#owner execute store result score #total result run datapack create active \"Already here\"",
        "#owner execute store result score #total result run datapack create \"a/b\" \"Invalid\"",
        "#owner execute store result score #total result run datapack create con.txt \"Reserved\"",
        "#owner execute store result score #total result run reload",
        "#owner execute store success score #total result run reload",
        "#owner datapack create new \"Hello\" ;; datapack list available",
        "#owner datapack create new \"Hello\" ;; reload",
        "#owner save-all",
        "#owner save-all flush",
        "#owner execute store result score #total result run save-all",
        "#owner save-off ;; execute store success score #total result run save-all flush",
        "#owner #save_failure save-all",
        "#owner #save_failure save-all flush",
        "#owner execute store result score #total result run save-off",
        "#owner save-off ;; execute store result score #total result run save-on",
        "#owner save-off ;; save-off",
        "#owner save-on",
        "#owner execute store result score #total result run setidletimeout 0",
        "#owner execute store result score #total result run setidletimeout 23",
        "#owner setidletimeout -1",
        "#owner execute store result score #total result run stop",
        "#owner execute store result score #total result run version",
        "damage @s -0.1",
        "damage @s -1",
        "spreadplayers ~ ~ 4 0 false @a",
        "summon pig ~ ~ ~ {Passengers:[}",
        "summon pig ~ ~ ~ {Passengers:[{id:'minecraft:sheep',Tags:['child'],Passengers:[{id:'minecraft:chicken',Tags:['baby']}]}]} ;; execute as @e[tag=baby] on vehicle if entity @s[tag=child]",
        "summon pig ~ ~ ~ {Health:5f,Age:-24000,Silent:1b,Invulnerable:1b,Tags:['test']} ;; data get entity @e[tag=test,limit=1] Health",
        "summon minecraft:item ~ ~ ~ {Item:{id:'minecraft:diamond',count:4,components:{'minecraft:custom_name':'Gem'}},Age:-32768s} ;; data get entity @e[type=item,limit=1] Age",
        "summon armor_stand 4 -60 6 {Small:1b,ShowArms:1b,NoBasePlate:1b,Tags:['stand']} ;; data get entity @e[tag=stand,limit=1] Small",
        "random roll 1..10 example:roll",
        "random value 1..1 example:roll",
        "stopwatch query example:missing",
        "stopwatch create example:clock ;; stopwatch create example:clock",
        "rotate @s 360 100 ;; execute if entity @s[y_rotation=0,x_rotation=90] run setblock 4 -60 6 stone",
        "locate structure example:missing",
        "locate biome example:missing",
        "locate poi example:missing",
        "place feature example:missing",
        "place structure example:missing",
        "place jigsaw example:missing example:target 1",
        "execute as @e[type=cow,limit=1,sort=nearest] run random roll 1..10 example:roll",
        "execute as @a[name=Observer] run random roll 1..10 example:roll",
        // `/test`：选择器在解析期按 `test_instance` 表核对，找不到时的反馈和上下文行；没有测试在跑
        // 时的 `stop` 和 `runfailed`。要放结构、查测试方块的子命令假世界里跑不了。
        // `/test`: selectors are checked against the `test_instance` table while parsing, with
        // the feedback and context line of a miss; `stop` and `runfailed` with nothing running.
        // The subcommands placing structures or looking up test blocks cannot run in the fake
        // level.
        "test run nothing:*",
        "test run minecraft:missing",
        "test locate nothing:*",
        "test verify nothing:*",
        "test stop",
        "test runfailed",
        "test runmultiple minecraft:missing 2",
        "execute store result score #total result run test stop",
        "execute store result score #total result run test run nothing:*",
        "test run missing",
        "test run *:nothing 2",
        "execute if entity @s run test verify nothing:*",
        "test run",
    };

    /** `/advancement` 的整条命令题：官方假世界里执行，比较返回值、反馈和进度状态。 */
    private static final String[] ADVANCEMENT_CASES = {
        "advancement grant @s only minecraft:story/root",
        "advancement grant @s only minecraft:story/root crafting_table",
        "advancement revoke @s everything ;; advancement grant @s only minecraft:story/root",
        "advancement revoke @s everything",
        "advancement grant @s from minecraft:story/root",
        "advancement revoke @s until minecraft:story/upgrade_tools",
        "advancement grant @s through minecraft:story/mine_stone",
        "advancement revoke @s only minecraft:story/mine_stone get_stone",
        "advancement grant @s only minecraft:story/root nope",
        "advancement grant @s only minecraft:does_not_exist",
        "advancement revoke @s everything ;; advancement revoke @s everything",
        "advancement grant @s only minecraft:story/root ;; advancement revoke @s only minecraft:story/root",
        // 失败反馈的参数：单个进度、单判据、多个进度。
        // Arguments of the failure messages: one advancement, one criterion, several
        // advancements.
        "advancement grant @s only minecraft:story/root ;; advancement grant @s only minecraft:story/root",
        "advancement grant @s only minecraft:story/root crafting_table ;; advancement grant @s only minecraft:story/root crafting_table",
        "advancement revoke @s only minecraft:story/mine_stone",
        "advancement revoke @s from minecraft:story/mine_stone",
        // 挑战边框和没有显示信息的进度（配方进度）。
        // A challenge frame and an advancement without display info (a recipe one).
        "advancement grant @s only minecraft:nether/all_potions",
        "advancement grant @s only minecraft:recipes/decorations/crafting_table",
        "advancement revoke @s only minecraft:recipes/decorations/crafting_table",
        "advancement grant @s only minecraft:recipes/decorations/crafting_table nope",
    };

    /**
     * 计分板题：`/trigger`、统计类准则和击杀类准则。一行里用 ` ;; ` 隔开多步，每步是一条
     * 命令，或者一条 `!` 开头的直接调用（见 `scoreboardOp`）。和 Rust 侧
     * `scoreboard_oracle.rs` 的 `SCENARIOS` 一致。
     *
     * Scoreboard cases: `/trigger`, stat criteria and kill criteria. Steps are separated
     * by ` ;; `; each is a command or a direct call starting with `!` (see
     * `scoreboardOp`). Must match `SCENARIOS` in `scoreboard_oracle.rs`.
     */
    private static final String[] SCOREBOARD_CASES = {
        "scoreboard objectives add t trigger ;; trigger t",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; trigger t",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; trigger t add 5",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; trigger t set -3",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; trigger t ;; trigger t",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; trigger t add 4 ;; scoreboard players enable @s t ;; trigger t add 6",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; scoreboard players enable @s t",
        "scoreboard objectives add t trigger ;; scoreboard players set @s t 7 ;; trigger t",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; scoreboard players set @s t 7 ;; trigger t add 2",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; trigger t set 2147483647 ;; scoreboard players enable @s t ;; trigger t add 1",
        "trigger result",
        "trigger nope",
        "scoreboard objectives add t trigger ;; scoreboard objectives add u trigger ;; scoreboard players enable @s t ;; trigger u",
        "scoreboard objectives add t trigger ;; scoreboard players enable @s t ;; scoreboard players reset @s t ;; trigger t",
        "scoreboard objectives add bow minecraft.used:minecraft.bow ;; !used bow 1 ;; !used bow 1 ;; !used egg 1",
        "scoreboard objectives add a minecraft.used:minecraft.bow ;; scoreboard objectives add b minecraft.used:minecraft.bow ;; scoreboard objectives add c minecraft.used:minecraft.egg ;; !used bow 1",
        "!used bow 1 ;; scoreboard objectives add bow minecraft.used:minecraft.bow ;; !used bow 1",
        "scoreboard objectives add resisted minecraft.custom:minecraft.damage_dealt_resisted ;; scoreboard objectives add absorbed minecraft.custom:minecraft.damage_dealt_absorbed ;; effect give @e[type=cow,limit=1,sort=nearest] resistance 30 ;; effect give @e[type=cow,limit=1,sort=nearest] absorption 30 ;; damage @e[type=cow,limit=1,sort=nearest] 5 minecraft:player_attack by @s ;; !stat damage_dealt_resisted ;; !stat damage_dealt_absorbed",
        "scoreboard objectives add resisted minecraft.custom:minecraft.damage_dealt_resisted ;; scoreboard objectives add absorbed minecraft.custom:minecraft.damage_dealt_absorbed ;; effect give @e[type=cow,limit=1,sort=nearest] absorption 30 ;; damage @e[type=cow,limit=1,sort=nearest] 0.25 minecraft:player_attack by @s ;; !stat damage_dealt_resisted ;; !stat damage_dealt_absorbed",
        "scoreboard objectives add resisted minecraft.custom:minecraft.damage_dealt_resisted ;; scoreboard objectives add absorbed minecraft.custom:minecraft.damage_dealt_absorbed ;; effect give @e[type=cow,limit=1,sort=nearest] resistance 30 ;; damage @e[type=cow,limit=1,sort=nearest] 5 minecraft:generic ;; !stat damage_dealt_resisted ;; !stat damage_dealt_absorbed",
        "scoreboard objectives add dealt minecraft.custom:minecraft.damage_dealt ;; !custom damage_dealt 35 ;; !custom damage_dealt 0 ;; !custom damage_dealt 7",
        "scoreboard objectives add dealt minecraft.custom:minecraft.damage_dealt ;; !custom damage_dealt 0",
        "scoreboard objectives add talk minecraft.custom:minecraft.talked_to_villager ;; scoreboard objectives add trade minecraft.custom:minecraft.traded_with_villager ;; !custom talked_to_villager 1 ;; !custom traded_with_villager 1 ;; !custom talked_to_villager 1",
        "scoreboard objectives add fall minecraft.custom:minecraft.fall_one_cm ;; !custom fall_one_cm 312 ;; !custom aviate_one_cm 40",
        "scoreboard objectives add table minecraft.custom:minecraft.interact_with_crafting_table ;; !custom interact_with_crafting_table 1 ;; !custom interact_with_crafting_table 2",
        "scoreboard objectives add bed minecraft.custom:minecraft.sleep_in_bed ;; !custom sleep_in_bed 1 ;; !reset sleep_in_bed ;; !custom sleep_in_bed 1",
        "scoreboard objectives add tune minecraft.custom:minecraft.tune_noteblock ;; scoreboard objectives add bed2 minecraft.custom:minecraft.sleep_in_bed ;; !custom tune_noteblock 3 ;; !custom sleep_in_bed 2",
        "scoreboard objectives add chest minecraft.custom:minecraft.open_chest ;; scoreboard objectives add barrel minecraft.custom:minecraft.open_barrel ;; !custom open_chest 2 ;; !custom open_barrel 1 ;; !custom open_chest 3",
        "scoreboard objectives add trapped minecraft.custom:minecraft.trigger_trapped_chest ;; scoreboard objectives add dropper minecraft.custom:minecraft.inspect_dropper ;; !custom trigger_trapped_chest 1 ;; !custom inspect_dropper 4 ;; !reset trigger_trapped_chest",
        "scoreboard objectives add ender minecraft.custom:minecraft.open_enderchest ;; scoreboard objectives add hopper minecraft.custom:minecraft.inspect_hopper ;; !custom open_enderchest 1 ;; !custom inspect_hopper 1 ;; !custom open_enderchest 1",
        "scoreboard objectives add rest minecraft.custom:minecraft.time_since_rest ;; !custom time_since_rest 9 ;; !reset time_since_rest",
        "scoreboard objectives add rest minecraft.custom:minecraft.time_since_rest ;; !reset time_since_rest",
        "scoreboard objectives add rest minecraft.custom:minecraft.time_since_rest ;; !reset time_since_death",
        "scoreboard objectives add big minecraft.custom:minecraft.damage_dealt ;; scoreboard players set @s big 2147483647 ;; !custom damage_dealt 1",
        "scoreboard objectives add all totalKillCount ;; scoreboard objectives add pk playerKillCount ;; scoreboard objectives add mobs minecraft.custom:minecraft.mob_kills ;; !killscore",
        "scoreboard objectives add by killedByTeam.blue ;; scoreboard objectives add red killedByTeam.red ;; team add hunters ;; team modify hunters color blue ;; team join hunters @s ;; !killscore ;; !value cow by ;; !value cow red ;; !value far by",
        "scoreboard objectives add by killedByTeam.blue ;; team add hunters ;; team join hunters @s ;; !killscore ;; !value cow by",
        "team add herd ;; team join herd @e[type=cow] ;; scoreboard objectives add points dummy ;; scoreboard players set @e[type=cow] points 4 ;; scoreboard objectives add by killedByTeam.red ;; team add hunters ;; team modify hunters color red ;; team join hunters @s ;; !killscore ;; !value cow by ;; !member cow ;; !discard ;; !value cow by ;; !value cow points ;; !member cow ;; !value far points ;; !member far ;; !member player",
        "team add herd ;; team join herd @e[type=cow] ;; scoreboard objectives add points dummy ;; scoreboard players set @e[type=cow] points 4 ;; !unload ;; !member cow ;; !value cow points",
        "scoreboard objectives add all totalKillCount ;; !killscore ;; !killscore",
        "scoreboard objectives add cows minecraft.killed:minecraft.cow ;; scoreboard objectives add pigs minecraft.killed:minecraft.pig ;; !killed ;; !killed",
        "scoreboard objectives add cows minecraft.killed:minecraft.cow ;; scoreboard objectives add all totalKillCount ;; !killscore ;; !killed",
        "scoreboard objectives add red teamkill.red ;; scoreboard objectives add blue teamkill.blue ;; team add herd ;; team modify herd color red ;; team join herd @e[type=cow,limit=1,sort=nearest] ;; !killscore",
        "scoreboard objectives add red teamkill.red ;; team add herd ;; team join herd @e[type=cow,limit=1,sort=nearest] ;; !killscore",
        "scoreboard objectives add red teamkill.red ;; team add herd ;; team modify herd color red ;; team join herd @e[type=cow,limit=1,sort=furthest] ;; !killscore",
        "scoreboard objectives add bow minecraft.used:minecraft.bow ;; scoreboard objectives modify bow displayautoupdate true ;; !used bow 1",
        "scoreboard objectives add by minecraft.killed_by:minecraft.player ;; scoreboard objectives add by2 minecraft.killed_by:minecraft.zombie ;; scoreboard objectives list",
        "scoreboard objectives add t trigger ;; scoreboard players enable @e[type=cow] t ;; scoreboard players set @e[type=cow,limit=1,sort=nearest] t 3",
        "team add red ;; team join red @s ;; team join red Other ;; !teamsallow player other ;; !teamsallow other player",
        "team add red ;; team join red @s ;; team join red Other ;; team modify red friendlyFire false ;; !teamsallow player other ;; !teamsallow other player ;; !teamsallow player player",
        "team add red ;; team add blue ;; team join red @s ;; team join blue Other ;; team modify red friendlyFire false ;; team modify blue friendlyFire false ;; !teamsallow player other ;; !teamsallow other player",
        "team add red ;; team join red @s ;; team modify red friendlyFire false ;; !teamsallow player other ;; !teamsallow other player",
        "team add red ;; team join red @s ;; team join red @e[type=cow,limit=1,sort=nearest] ;; team modify red friendlyFire false ;; !teamsallow player cow ;; !teamsallow cow player ;; !teamsallow player far",
        "team add red ;; team join red @s ;; team join red @e[type=cow,limit=1,sort=nearest] ;; !pushable player cow ;; !pushable far cow ;; !pushable cow far",
        "team add red ;; team join red @s ;; team join red @e[type=cow,limit=1,sort=nearest] ;; team modify red collisionRule never ;; !pushable player cow ;; !pushable far cow ;; !pushable cow far",
        "team add red ;; team add blue ;; team join red @s ;; team join blue @e[type=cow,limit=1,sort=nearest] ;; team modify red collisionRule never ;; !pushable player cow ;; !pushable far cow",
        "team add red ;; team add blue ;; team join red @s ;; team join blue @e[type=cow,limit=1,sort=nearest] ;; team modify blue collisionRule never ;; !pushable player cow ;; !pushable far cow ;; !pushable cow far",
        "team add red ;; team join red @s ;; team join red @e[type=cow,limit=1,sort=nearest] ;; team modify red collisionRule pushOtherTeams ;; !pushable player cow ;; !pushable far cow ;; !pushable cow far",
        "team add red ;; team add blue ;; team join red @s ;; team join blue @e[type=cow,limit=1,sort=nearest] ;; team modify red collisionRule pushOtherTeams ;; !pushable player cow ;; !pushable far cow",
        "team add red ;; team add blue ;; team join red @s ;; team join blue @e[type=cow,limit=1,sort=nearest] ;; team modify blue collisionRule pushOtherTeams ;; !pushable player cow ;; !pushable far cow ;; !pushable cow far",
        "team add red ;; team join red @s ;; team join red @e[type=cow,limit=1,sort=nearest] ;; team modify red collisionRule pushOwnTeam ;; !pushable player cow ;; !pushable far cow ;; !pushable cow far",
        "team add red ;; team add blue ;; team join red @s ;; team join blue @e[type=cow,limit=1,sort=nearest] ;; team modify red collisionRule pushOwnTeam ;; !pushable player cow ;; !pushable far cow",
        "team add red ;; team add blue ;; team join red @s ;; team join blue @e[type=cow,limit=1,sort=nearest] ;; team modify blue collisionRule pushOwnTeam ;; !pushable player cow ;; !pushable far cow ;; !pushable cow far",
        "team add red ;; team add blue ;; team join red @s ;; team join blue @e[type=cow,limit=1,sort=nearest] ;; team modify red collisionRule pushOwnTeam ;; team modify blue collisionRule pushOtherTeams ;; !pushable player cow",
        "team add red ;; team join red @s ;; team join red @e[type=cow,limit=1,sort=nearest] ;; team modify red collisionRule pushOwnTeam ;; team leave @e[type=cow,limit=1,sort=nearest] ;; !pushable player cow",
    };

    private ExecuteOracle() {
    }

    public static void main(String[] args) {
        PrintStream log = System.err;
        try {
            run(args, log);
        } catch (Exception | AssertionError error) {
            error.printStackTrace(log);
            System.exit(1);
        }
        System.exit(0);
    }

    private static void run(String[] args, PrintStream log) throws Exception {
        boolean ticks = args.length > 1 && args[0].equals("ticks");
        boolean itemMode = args.length > 1 && args[0].equals("items");
        boolean advancementMode = args.length == 1 && args[0].equals("advancements");
        boolean scoreboardMode = args.length == 1 && args[0].equals("scoreboard");
        boolean structureSave = args.length == 3 && args[0].equals("structure-save");
        boolean worldgenMode = args.length == 1 && args[0].equals("worldgen");
        boolean dialogMode = args.length == 1 && args[0].equals("dialogs");
        boolean commandBlockMode = args.length == 1 && args[0].equals("commandblocks");
        boolean giveClearMode = args.length == 1 && args[0].equals("giveclear");
        if (args.length != 0 && !advancementMode && !scoreboardMode && !worldgenMode
                && !commandBlockMode && !structureSave && !ticks && !itemMode && !dialogMode
                && !giveClearMode) {
            throw new IllegalArgumentException("unexpected arguments");
        }
        FileOutputStream stdout = new FileOutputStream(FileDescriptor.out);
        System.setOut(log);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
        repository.reload();
        repository.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                        new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected());
                Writer out = new BufferedWriter(
                        new OutputStreamWriter(stdout, StandardCharsets.UTF_8), 1 << 20)) {
            Official official = Official.load(resources);
            out.write("{\"type\":\"header\",\"version\":\"");
            out.write(SharedConstants.getCurrentVersion().id());
            out.write("\"}\n");
            if (ticks) {
                TickCommandCases.run(out, official, java.util.Arrays.copyOfRange(args, 1, args.length));
            } else if (itemMode) {
                for (int i = 1; i < args.length; i++) {
                    emit(out, official, args[i]);
                }
            } else if (advancementMode) {
                for (String line : ADVANCEMENT_CASES) {
                    emitAdvancement(out, official, line);
                }
            } else if (structureSave) {
                WorldgenCommandCases.structureSave(out, official, resources, java.nio.file.Path.of(args[1]), args[2]);
            } else if (worldgenMode) {
                WorldgenCommandCases.run(out, official, resources);
            } else if (dialogMode) {
                DialogCases.run(out, official);
            } else if (commandBlockMode) {
                CommandBlockCases.run(out, official);
            } else if (giveClearMode) {
                GiveClearCases.run(out, official);
            } else if (scoreboardMode) {
                for (String line : SCOREBOARD_CASES) {
                    emitScoreboard(out, official, line);
                }
            } else {
                for (String line : SCENARIOS) {
                    emit(out, official, line);
                }
                // 命令方块也在这里对拍（`CommandBlockCases`），行类型是 `command_block_case`。
                // Command blocks are compared here too (`CommandBlockCases`), as
                // `command_block_case` lines.
                CommandBlockCases.run(out, official);
                // 三个维度的题（`DimensionCommandCases`），行类型是 `dimension_case`。
                // The three-dimension cases (`DimensionCommandCases`), as `dimension_case`
                // lines.
                DimensionCommandCases.run(out, official);
                WaypointCommandCases.run(out, official);
                PostEffectCases.run(out, official);
                DialogCases.run(out, official);
                // `/give` 和 `/clear` 的背包、光标、掉落物和声音（`GiveClearCases`），行类型是
                // `give_clear`。
                // Inventory, cursor, drops and sounds of `/give` and `/clear`
                // (`GiveClearCases`), as `give_clear` lines.
                GiveClearCases.run(out, official);
            }
            out.write("{\"type\":\"end\"}\n");
            out.flush();
        }
    }

    private static net.minecraft.server.PlayerAdvancements installAdvancements(Official official, Scene scene) throws Exception {
        var playerAdvancements = official.server.getAdvancements();
        // 每条题从一份干净的 `PlayerAdvancements` 开始；用 Unsafe 造一个并只填
        // `award` / `revoke` 会读写的字段，不读存档、不发包。
        var state = allocate(net.minecraft.server.PlayerAdvancements.class);
        set(net.minecraft.server.PlayerAdvancements.class, state, "progress",
                new java.util.LinkedHashMap<>());
        set(net.minecraft.server.PlayerAdvancements.class, state, "visible",
                new java.util.HashSet<>());
        set(net.minecraft.server.PlayerAdvancements.class, state, "progressChanged",
                new java.util.HashSet<>());
        set(net.minecraft.server.PlayerAdvancements.class, state, "rootsToUpdate",
                new java.util.HashSet<>());
        set(net.minecraft.server.PlayerAdvancements.class, state, "activeTriggers",
                new java.util.IdentityHashMap<>());
        set(net.minecraft.server.PlayerAdvancements.class, state, "isFirstPacket", true);
        set(net.minecraft.server.PlayerAdvancements.class, state, "tree",
                playerAdvancements.tree());
        set(net.minecraft.server.PlayerAdvancements.class, state, "player", scene.player);
        // 官方 `award` 完成时的公告走 `playerList.broadcastSystemMessage`；
        // 直接改 GameRuleMap 把这条规则关掉（不走会广播通知的 GameRules.set）。
        var ruleMap = field(official.rules, "rules", Object.class);
        ((net.minecraft.world.level.gamerules.GameRuleMap) ruleMap).set(
                net.minecraft.world.level.gamerules.GameRules.SHOW_ADVANCEMENT_MESSAGES, false);
        set(net.minecraft.server.level.ServerPlayer.class, scene.player, "advancements", state);
        return state;
    }

    /** 官方 `AdvancementCommands` 在假玩家上跑整条命令，输出返回值、反馈和判据状态。 */
    private static void emitAdvancement(Writer out, Official official, String line)
            throws Exception {
        Scene scene = new Scene(official, true);
        var state = installAdvancements(official,scene);
        String setup = null;
        String command = line;
        int split = line.indexOf(" ;; ");
        if (split >= 0) {
            setup = line.substring(0, split);
            command = line.substring(split + 4);
        }
        List<String> setupFeedback = new ArrayList<>();
        if (setup != null) {
            CommandSourceStack setupSource = scene.source.withSource(new Recording(setupFeedback));
            official.commands.performCommand(
                    official.commands.getDispatcher().parse(setup, setupSource), setup);
        }
        List<String> feedback = new ArrayList<>();
        if (System.getenv("ADV_ORACLE_DEBUG") != null) {
            setStatic(SharedConstants.class, "IS_RUNNING_IN_IDE", true);
        }
        CommandSourceStack measured = scene.source.withSource(new Recording(feedback));
        int result = 0;
        try {
            official.commands.performCommand(
                    official.commands.getDispatcher().parse(command, measured), command);
            // `Commands.performCommand` 返回 void；官方的返回值是 `CommandSourceStack`
            // 里回调记下的成功次数，用反馈条数当可比的返回值。
            result = feedback.size();
        } catch (Throwable error) {
            feedback.add("throw:" + error.getClass().getSimpleName());
            if (System.getenv("ADV_ORACLE_DEBUG") != null) {
                error.printStackTrace(System.err);
            }
            result = -1;
        }
        @SuppressWarnings("unchecked")
        var progress = (java.util.Map<net.minecraft.advancements.AdvancementHolder,
                net.minecraft.advancements.AdvancementProgress>) field(state, "progress", Object.class);
        List<String> done = new ArrayList<>();
        for (var entry : progress.entrySet()) {
            if (entry.getValue().isDone()) {
                done.add(entry.getKey().id().toString());
            }
        }
        java.util.Collections.sort(done);
        out.write("{\"type\":\"advancement\",\"input\":" + quote(line)
                + ",\"result\":" + result
                + ",\"feedback\":" + quote(String.join("|", feedback))
                + ",\"done\":" + quote(String.join(",", done)) + "}\n");
    }

    /**
     * 一道计分板题：逐步执行，输出每一步的反馈（展开文本）和最后整张计分板。
     *
     * One scoreboard case: run the steps, then emit every step's feedback (decomposed
     * text) and the whole scoreboard at the end.
     */
    private static void emitScoreboard(Writer out, Official official, String line)
            throws Exception {
        Scene scene = new Scene(official, false, allocate(FakeLevel.class), allocate(FakeChunkCache.class),
                line.contains(" ;; damage "));
        // 队伍命令会 `getPlayerList().broadcastAll`：给一个没有玩家的名单。
        // Team commands call `getPlayerList().broadcastAll`: give them an empty list.
        var list = allocate(net.minecraft.server.dedicated.DedicatedPlayerList.class);
        set(net.minecraft.server.players.PlayerList.class, list, "players",
                new ArrayList<ServerPlayer>());
        official.server.setPlayerList(list);
        // `ServerPlayer.awardStat` 先写统计表再写计分板。
        // `ServerPlayer.awardStat` writes the stats table before the scoreboard.
        set(ServerPlayer.class, scene.player, "stats",
                new net.minecraft.stats.ServerStatsCounter(official.server,
                        java.nio.file.Path.of("scoreboard-oracle-no-such-stats.json")));
        // 第二名玩家 `Other`：只用来问队伍规则，够 `getTeam()` 用就行。
        // A second player `Other`, only asked about team rules; `getTeam()` is all it needs.
        ServerPlayer other = allocate(ServerPlayer.class);
        set(Entity.class, other, "level", scene.level);
        set(Entity.class, other, "type", EntityTypes.PLAYER);
        set(net.minecraft.world.entity.player.Player.class, other, "gameProfile",
                new com.mojang.authlib.GameProfile(
                        java.util.UUID.fromString("00000000-0000-0000-0000-000000000002"),
                        "Other"));
        List<String> feedback = new ArrayList<>();
        CommandSourceStack source = scene.source.withSource(new Recording(feedback));
        List<Entity> holders = List.copyOf(scene.tracked);
        set(ServerLevel.class, scene.level, "waypointManager", new net.minecraft.server.waypoints.ServerWaypointManager());
        for (String step : line.split(" ;; ")) {
            try {
                if (step.startsWith("!")) {
                    scoreboardOp(scene, other, holders, feedback, step.substring(1).split(" "));
                } else {
                    official.commands.performCommand(
                            official.commands.getDispatcher().parse(step, source), step);
                }
            } catch (Throwable error) {
                feedback.add("L[throw:" + error.getClass().getSimpleName() + "]");
                if (System.getenv("SCOREBOARD_ORACLE_DEBUG") != null) {
                    // `Bootstrap` 把 `System.err` 换成了日志流，这里直接写原来的标准错误。
                    // `Bootstrap` replaced `System.err` with a logging stream; write to the
                    // real standard error instead.
                    PrintStream raw = new PrintStream(new FileOutputStream(FileDescriptor.err), true);
                    raw.println("step failed: " + step);
                    error.printStackTrace(raw);
                }
            }
        }
        out.write("{\"type\":\"scoreboard\",\"input\":" + quote(line)
                + ",\"feedback\":" + quote(String.join("\n", feedback))
                + ",\"scores\":" + quote(scoreDump(scene)) + "}\n");
    }

    /**
     * 不经过命令、直接调官方方法的步骤：
     * `used <物品> <次数>` 是 `awardStat(Stats.ITEM_USED.get(item), n)`；
     * `custom <统计> <数量>` 是 `awardStat(Stats.CUSTOM.get(id), n)`；
     * `reset <统计>` 是 `resetStat(Stats.CUSTOM.get(id))`；
     * `killscore` 是 `ServerPlayer.awardKillScore(近处那头牛, null)`；
     * `killed` 是 `Player.killedEntity(level, 近处那头牛, null)`；
     * `teamsallow <甲> <乙>` 把 `甲.doTeamsAllowDamage(乙)` 的结果记进反馈
     * （`Player.canHarmPlayer` 的全部内容）；
     * `pushable <甲> <乙>` 把 `EntitySelector.pushableBy(甲).test(乙)` 的结果记进反馈。
     * 实体名：`player`、`other`、`cow`（近处的牛）、`far`（远处的牛）。
     *
     * Steps that call official methods directly instead of running a command.
     * `teamsallow a b` records `a.doTeamsAllowDamage(b)` (all of `Player.canHarmPlayer`)
     * and `pushable a b` records `EntitySelector.pushableBy(a).test(b)`. Entity names:
     * `player`, `other`, `cow` (the near cow) and `far` (the far cow).
     */
    private static void scoreboardOp(Scene scene, ServerPlayer other, List<Entity> holders, List<String> feedback,
            String[] words) {
        ServerPlayer player = scene.player;
        java.util.function.Function<String, Entity> named = name -> switch (name) {
            case "player" -> scene.player;
            case "other" -> other;
            case "cow" -> holders.get(2);
            case "far" -> holders.get(1);
            default -> throw new IllegalArgumentException("unknown entity " + name);
        };
        // 离玩家近的那头牛（6.5, -60, 6.5）。
        // The cow nearer to the player, at (6.5, -60, 6.5).
        LivingEntity cow = (LivingEntity) holders.get(2);
        switch (words[0]) {
            case "used" -> player.awardStat(
                    net.minecraft.stats.Stats.ITEM_USED.get(
                            net.minecraft.core.registries.BuiltInRegistries.ITEM.getValue(
                                    net.minecraft.resources.Identifier.withDefaultNamespace(words[1]))),
                    Integer.parseInt(words[2]));
            case "custom" -> player.awardStat(
                    net.minecraft.stats.Stats.CUSTOM.get(customStat(words[1])),
                    Integer.parseInt(words[2]));
            case "stat" -> feedback.add("L[stat:" + player.getStats().getValue(
                    net.minecraft.stats.Stats.CUSTOM.get(customStat(words[1]))) + "]");
            case "reset" -> player.resetStat(
                    net.minecraft.stats.Stats.CUSTOM.get(customStat(words[1])));
            case "discard" -> cow.discard();
            case "unload" -> cow.setRemoved(Entity.RemovalReason.UNLOADED_TO_CHUNK);
            case "member" -> {
                var team = scene.level.getScoreboard().getPlayersTeam(named.apply(words[1]).getScoreboardName());
                feedback.add("L[member:" + (team == null ? "-" : team.getName()) + "]");
            }
            case "value" -> {
                var board = scene.level.getScoreboard();
                var score = board.getPlayerScoreInfo(named.apply(words[1]),board.getObjective(words[2]));
                feedback.add("L[value:" + (score == null ? "None" : "Some(" + score.value() + ")") + "]");
            }
            case "killscore" -> player.awardKillScore(cow, null);
            case "killed" -> player.killedEntity(scene.level, cow, null);
            case "teamsallow" -> feedback.add("L[teamsallow:"
                    + named.apply(words[1]).doTeamsAllowDamage(named.apply(words[2])) + "]");
            case "pushable" -> feedback.add("L[pushable:"
                    + net.minecraft.world.entity.EntitySelector.pushableBy(named.apply(words[1]))
                            .test(named.apply(words[2])) + "]");
            default -> throw new IllegalArgumentException("unknown step " + words[0]);
        }
    }

    /**
     * `StatType` 按对象身份存统计，要拿注册表里那一个 `Identifier` 实例。
     *
     * `StatType` keys stats by identity, so use the registry's own `Identifier` instance.
     */
    private static net.minecraft.resources.Identifier customStat(String name) {
        net.minecraft.resources.Identifier id =
                net.minecraft.core.registries.BuiltInRegistries.CUSTOM_STAT.getValue(
                        net.minecraft.resources.Identifier.withDefaultNamespace(name));
        if (id == null) {
            throw new IllegalArgumentException("unknown custom stat " + name);
        }
        return id;
    }

    /**
     * 整张计分板：按目标名、再按持有者排序，每项是 `目标/持有者=分数/锁/显示名`。实体的
     * 计分板名字是随机 UUID，两边不一样，统一写成 `<entity>`。
     *
     * The whole scoreboard sorted by objective and then holder; each entry is
     * `objective/holder=score/lock/display`. An entity's scoreboard name is a random
     * UUID that differs between the two sides, so it is written as `<entity>`.
     */
    private static String scoreDump(Scene scene) {
        List<String> entries = new ArrayList<>();
        for (Objective objective : scene.board.getObjectives()) {
            for (var entry : scene.board.listPlayerScores(objective)) {
                var info = scene.board.getPlayerScoreInfo(
                        ScoreHolder.forNameOnly(entry.owner()), objective);
                String owner = entry.owner().length() == 36 && entry.owner().charAt(8) == '-'
                        ? "<entity>" : entry.owner();
                entries.add(objective.getName() + "/" + owner + "=" + entry.value()
                        + "/" + (info != null && info.isLocked() ? "L" : "U")
                        + "/" + (entry.display() != null ? "D" : "-"));
            }
        }
        java.util.Collections.sort(entries);
        return String.join(";", entries);
    }

    /** `/spreadplayers` 两边固定的随机种子，和 Rust 侧 `replay_execute` 一致。 */
    private static final long SPREAD_SEED = 0x5eedL;

    /**
     * 跑一条命令；`spreadplayers` 开头的改走 {@link #spreadPlayersPinned}。
     *
     * Run one command; one starting with `spreadplayers` goes through
     * {@link #spreadPlayersPinned} instead.
     */
    static void perform(Official official, CommandSourceStack source, String command)
            throws Exception {
        if (command.startsWith("spreadplayers ")
                && net.minecraft.commands.Commands.getParseException(
                        official.commands.getDispatcher().parse(command, source)) == null) {
            try {
                spreadPlayersPinned(official, source, command);
            } catch (com.mojang.brigadier.exceptions.CommandSyntaxException error) {
                source.sendFailure(net.minecraft.network.chat.ComponentUtils.fromMessage(
                        error.getRawMessage()));
            }
            return;
        }
        official.commands.performCommand(
                official.commands.getDispatcher().parse(command, source), command);
    }

    /**
     * `/spreadplayers` 用 `RandomSource.createThreadLocalInstance()`，种子是 Netty
     * `ThreadLocalRandom.current().nextLong()`；Netty 4.2 每次 `current()` 都新建一个，种子里有
     * `System.nanoTime()`，没法固定。这里用官方解析器解出同样的参数，按 `spreadPlayers` 的字节码
     * 顺序直接调官方的 `createInitialPositions` / `spreadPositions` / `setPlayerPositions`，
     * 只把随机源换成种子固定的 `SingleThreadedRandomSource`。
     *
     * `/spreadplayers` uses `RandomSource.createThreadLocalInstance()`, seeded by Netty's
     * `ThreadLocalRandom.current().nextLong()`; Netty 4.2 builds a new one on every
     * `current()` with `System.nanoTime()` in the seed, so it cannot be pinned. Parse the
     * same arguments with the official parser and call the official `createInitialPositions`
     * / `spreadPositions` / `setPlayerPositions` in `spreadPlayers`' bytecode order, with a
     * `SingleThreadedRandomSource` of a fixed seed as the only change.
     */
    private static void spreadPlayersPinned(Official official, CommandSourceStack source,
            String command) throws Exception {
        var context = official.commands.getDispatcher().parse(command, source).getContext()
                .build(command);
        Vec2 center = net.minecraft.commands.arguments.coordinates.Vec2Argument.getVec2(context, "center");
        float spreadDistance = com.mojang.brigadier.arguments.FloatArgumentType.getFloat(context, "spreadDistance");
        float maxRange = com.mojang.brigadier.arguments.FloatArgumentType.getFloat(context, "maxRange");
        boolean respectTeams = com.mojang.brigadier.arguments.BoolArgumentType.getBool(context, "respectTeams");
        var targets = net.minecraft.commands.arguments.EntityArgument.getEntities(context, "targets");
        ServerLevel level = source.getLevel();
        int maxHeight = context.getNodes().stream().anyMatch(node -> node.getNode().getName().equals("maxHeight"))
                ? com.mojang.brigadier.arguments.IntegerArgumentType.getInteger(context, "maxHeight")
                : level.getMaxY() + 1;
        Class<?> owner = net.minecraft.server.commands.SpreadPlayersCommand.class;
        int minY = level.getMinY();
        if (maxHeight < minY) {
            var invalid = owner.getDeclaredField("ERROR_INVALID_MAX_HEIGHT");
            invalid.setAccessible(true);
            throw ((com.mojang.brigadier.exceptions.Dynamic2CommandExceptionType) invalid.get(null))
                    .create(maxHeight, minY);
        }
        var random = new net.minecraft.world.level.levelgen.SingleThreadedRandomSource(SPREAD_SEED);
        double minX = (double) (center.x - maxRange);
        double minZ = (double) (center.y - maxRange);
        double maxX = (double) (center.x + maxRange);
        double maxZ = (double) (center.y + maxRange);
        var teams = owner.getDeclaredMethod("getNumberOfTeams", java.util.Collection.class);
        teams.setAccessible(true);
        int count = respectTeams ? (int) teams.invoke(null, targets) : targets.size();
        Class<?> position = Class.forName("net.minecraft.server.commands.SpreadPlayersCommand$Position");
        Class<?> positions = java.lang.reflect.Array.newInstance(position, 0).getClass();
        var create = owner.getDeclaredMethod("createInitialPositions", net.minecraft.util.RandomSource.class,
                int.class, double.class, double.class, double.class, double.class);
        create.setAccessible(true);
        Object points = create.invoke(null, random, count, minX, minZ, maxX, maxZ);
        var spread = owner.getDeclaredMethod("spreadPositions", Vec2.class, double.class, ServerLevel.class,
                net.minecraft.util.RandomSource.class, double.class, double.class, double.class, double.class,
                int.class, positions, boolean.class);
        spread.setAccessible(true);
        try {
            spread.invoke(null, center, (double) spreadDistance, level, random, minX, minZ, maxX, maxZ,
                    maxHeight, points, respectTeams);
        } catch (java.lang.reflect.InvocationTargetException error) {
            throw (Exception) error.getCause();
        }
        var place = owner.getDeclaredMethod("setPlayerPositions", java.util.Collection.class, ServerLevel.class,
                positions, int.class, boolean.class);
        place.setAccessible(true);
        double distance = (double) place.invoke(null, targets, level, points, maxHeight, respectTeams);
        int length = java.lang.reflect.Array.getLength(points);
        source.sendSuccess(() -> Component.translatable(
                "commands.spreadplayers.success." + (respectTeams ? "teams" : "entities"),
                length, center.x, center.y, String.format(java.util.Locale.ROOT, "%.2f", distance)), true);
    }

    /**
     * 传送执行者自己的题：`ServerPlayer.teleportTo` 读实体数据（姿势、骑乘），要一名用构造函数
     * 建的完整玩家。
     *
     * Cases that teleport the executor: `ServerPlayer.teleportTo` reads entity data (pose,
     * riding), so they need a fully constructed player.
     */
    private static boolean teleportsSelf(String line) {
        return line.contains("run tp ") || line.contains("run teleport ");
    }

    /** 只在玩家名单里的旁观者：名字、UUID、位置、生存模式和一条静默连接。 */
    private static ServerPlayer observer(Official official, Scene scene) {
        ServerPlayer observer = allocate(ServerPlayer.class);
        var profile = new com.mojang.authlib.GameProfile(
                java.util.UUID.fromString("00000000-0000-0000-0000-000000000002"), "Observer");
        set(ServerPlayer.class, observer, "server", official.server);
        set(net.minecraft.world.entity.player.Player.class, observer, "gameProfile", profile);
        set(Entity.class, observer, "type", EntityTypes.PLAYER);
        set(Entity.class, observer, "id", (1 << 24) + 100);
        set(Entity.class, observer, "level", scene.level);
        set(Entity.class, observer, "position", new Vec3(0.5, 64.0, 0.5));
        set(Entity.class, observer, "blockPosition", new BlockPos(0, 64, 0));
        set(Entity.class, observer, "tags", new java.util.HashSet<String>());
        set(Entity.class, observer, "passengers", com.google.common.collect.ImmutableList.of());
        set(LivingEntity.class, observer, "activeEffects", new java.util.HashMap<>());
        observer.setUUID(profile.id());
        var gameMode = allocate(net.minecraft.server.level.ServerPlayerGameMode.class);
        set(net.minecraft.server.level.ServerPlayerGameMode.class, gameMode,
                "gameModeForPlayer", net.minecraft.world.level.GameType.SURVIVAL);
        set(ServerPlayer.class, observer, "gameMode", gameMode);
        var connection = allocate(SilentListener.class);
        set(ServerGamePacketListenerImpl.class, connection, "player", observer);
        set(ServerCommonPacketListenerImpl.class, connection, "server", official.server);
        set(ServerCommonPacketListenerImpl.class, connection, "connection",
                new Connection(PacketFlow.CLIENTBOUND));
        set(ServerPlayer.class, observer, "connection", connection);
        return observer;
    }

    private static void emit(Writer out, Official official, String scenario) throws Exception {
        // `#owner ` 开头的题用 4 级权限跑（管理命令要 3 级），Bamboo 那边同样处理；输出仍用原题。
        // Cases starting with `#owner ` run at permission level 4 (admin commands need 3), as on
        // Bamboo's side; the output still uses the original case.
        boolean owner = scenario.startsWith("#owner ");
        String line = owner ? scenario.substring("#owner ".length()) : scenario;
        official.server.requests = new StringBuilder();
        boolean packs = line.contains("datapack ") || line.endsWith("run reload");
        official.server.failedSave = line.startsWith("#save_failure ");
        if (official.server.failedSave) line = line.substring("#save_failure ".length());
        // 每题一份新的游戏规则：`/gamerule` 的返回值题会改规则，不能漏到下一题。
        // Fresh game rules per case: the `/gamerule` result cases change rules, which must
        // not leak into the next case.
        set(FakeServer.class, official.server, "rules",
                new GameRules(FeatureFlags.DEFAULT_FLAGS));
        // `/loot` 的给予题（含 `mine` / `fish` 的工具参数和 `kill` 来源）也比背包 36 格。
        // The `/loot` give cases (with the `mine` / `fish` tool argument and the `kill`
        // source) compare the 36 inventory slots too.
        boolean inventory = line.startsWith("give @s ") || line.startsWith("loot give @s ")
                || line.contains(" mine ") || line.contains(" fish ")
                || line.contains("loot ") && line.contains(" kill @");
        Scene scene = new Scene(official, false, allocate(SlotLevel.class), allocate(FakeChunkCache.class),
                inventory || teleportsSelf(line) || line.startsWith("ride @s ") || line.startsWith("damage @s ")
                        || line.contains("is_sneaking") || line.contains("[tag=") || line.contains("nbt=") || line.contains("advancements=") || line.endsWith(" add cmd_selected") || line.contains("item replace") || line.contains("item modify") || line.equals("fetchprofile entity @s"));
        if (packs) official.server.installPacks();
        if (line.contains("stats:[")) {
            set(ServerPlayer.class, scene.player, "stats", new net.minecraft.stats.ServerStatsCounter(
                    official.server, java.nio.file.Path.of("scoreboard-oracle-no-such-stats.json")));
        }
        if (line.contains("advancements=")) installAdvancements(official,scene);
        if (inventory || line.contains("item replace") || line.contains("item modify")) {
            var player = scene.player;
            var menu = new net.minecraft.world.inventory.InventoryMenu(player.getInventory(), true, player);
            set(net.minecraft.world.entity.player.Player.class, player, "inventoryMenu", menu);
            set(net.minecraft.world.entity.player.Player.class, player, "containerMenu", menu);
        }
        // `/teammsg` 从玩家名单里找收件人，队伍命令会 `broadcastAll`：名单里只有这名玩家。
        // `/teammsg` finds recipients in the player list and team commands `broadcastAll`:
        // the list holds just this player.
        // Bamboo 的场景里还有一名生存模式的旁观者（`replay_execute` 的 `Observer`，在
        // (0.5, 64, 0.5)）：`@a`、`/list` 和全服广播都算上它。
        // Bamboo's scene also holds a survival observer (`replay_execute`'s `Observer` at
        // (0.5, 64, 0.5)): `@a`, `/list` and server-wide broadcasts count it.
        var list = allocate(net.minecraft.server.dedicated.DedicatedPlayerList.class);
        set(net.minecraft.server.players.PlayerList.class, list, "players",
                new ArrayList<ServerPlayer>(List.of(scene.player, observer(official, scene))));
        set(net.minecraft.server.players.PlayerList.class, list, "server", official.server);
        // 管理命令读写的四份名单：每题一份新的，放在一个只给这次运行用的临时目录里；
        // `getPlayer(uuid)` 认场景里的两名玩家。
        // The four lists the admin commands touch: fresh per case, in a scratch directory used
        // only by this run; `getPlayer(uuid)` knows the scene's two players.
        installAdminLists(official, list);
        official.server.setPlayerList(list);
        official.server.usingWhitelist = false;
        // ` ;; ` 隔开的最后一段是被比较的命令，前面每一段都是准备命令。
        // The last ` ;; `-separated part is the measured command; every earlier part is setup.
        String[] parts = line.split(" ;; ");
        String command = parts[parts.length - 1];
        CommandSourceStack source = owner
                ? scene.source.withPermission(LevelBasedPermissionSet.OWNER)
                : scene.source;
        for (int i = 0; i + 1 < parts.length; i++) {
            try {
                perform(official, source, parts[i]);
            } catch (Throwable ignored) {
            }
        }
        List<String> feedback = new ArrayList<>();
        var level = (FakeLevel) scene.level;
        boolean equipment = command.contains("item replace entity") && (command.contains(" armor.") || command.contains(" saddle "));
        level.measureSlots = equipment || line.contains("jukebox") || line.contains("_shelf ") || line.contains("chiseled_bookshelf") || line.contains("decorated_pot");
        level.measureComparator = level.measureSlots && !equipment;
        if (equipment) {
            for (Entity target : scene.tracked.subList(0, 3)) {
                set(Entity.class, target, "firstTick", false);
                target.getRandom().setSeed(177L);
            }
        }
        var recording = new Recording(feedback);
        recording.fullComponent = command.equals("fetchprofile entity @s");
        if (owner) {
            // 管理命令题照玩家来源通知管理员（`ServerPlayer.shouldInformAdmins` 看
            // `send_command_feedback`，默认开）；`broadcastToAdmins` 跳过来源自己，这里让执行者的
            // `commandSource()` 就是这个记录器，执行者也就被跳过，和 Bamboo 一样。
            // Admin-command cases inform admins like a player source does
            // (`ServerPlayer.shouldInformAdmins` reads `send_command_feedback`, on by default);
            // `broadcastToAdmins` skips the source itself, so the executor's `commandSource()` is
            // this recorder and the executor is skipped, as in Bamboo.
            recording.informAdmins = true;
            set(ServerPlayer.class, scene.player, "commandSource", recording);
        }
        CommandSourceStack measured = source.withSource(recording);
        if (DEBUG) {
            // 官方 `Commands.performCommand` 只在这个开关下把异常原因发给来源；只用来查假世界缺什么，
            // 开着时反馈会多一行，对拍结果不作数。
            // Official `Commands.performCommand` sends the exception text to the source only
            // under this switch. It is for finding what the fake world lacks; the extra
            // feedback line makes the comparison meaningless while it is on.
            setStatic(SharedConstants.class, "IS_RUNNING_IN_IDE", true);
        }
        SilentListener.chat = feedback;
        try {
            perform(official, measured, command);
        } catch (Throwable error) {
            feedback.add("L[throw:" + error.getClass().getSimpleName() + "]");
            if (DEBUG) {
                error.printStackTrace(RAW_ERR);
            }
        } finally {
            SilentListener.chat = null;
        }
        if (DEBUG) {
            RAW_ERR.println("java feedback: " + scenario + " => " + feedback);
        }
        if (packs) official.server.recordCreatedPack();
        int ran = feedback.stream().anyMatch(text -> text.contains("commands.setblock.success")) ? 1 : 0;
        var info = scene.board.getPlayerScoreInfo(ScoreHolder.forNameOnly("#total"),
                scene.board.getObjective("result"));
        int score = info == null ? 0 : info.value();
        out.write("{\"type\":\"case\",\"input\":" + quote(scenario)
                + ",\"stone_4_6\":" + stone(scene, TEST_POS)
                + ",\"stone_cow_a\":" + stone(scene, new BlockPos(2, -60, 2))
                + ",\"stone_cow_b\":" + stone(scene, new BlockPos(6, -60, 6))
                + ",\"score\":" + score
                + ",\"ran\":" + ran
                + ",\"feedback\":" + hash(feedback)
                + (line.endsWith(" add cmd_selected") ? ",\"selected\":" + selected(scene) : "")
                + (inventory ? ",\"inventory\":" + inventory(scene) : "")
                + (line.startsWith("setblock 2 -60 2 chest{") ? ",\"block_entities\":" + blockEntities(scene) : "")
                + ",\"effects\":" + effectState(scene)
                + "}\n");
    }

    private static String selected(Scene scene) {
        var selected = new ArrayList<String>();
        for (int i = 0; i < 3; i++) {
            if (scene.tracked.get(i).entityTags().contains("cmd_selected")) selected.add(quote(Integer.toString(i)));
        }
        return "[" + String.join(",", selected) + "]";
    }

    private static String blockEntities(Scene scene) {
        var result = new ArrayList<String>();
        for (BlockPos pos : List.of(new BlockPos(2, -60, 2), TEST_POS)) {
            var entity = scene.level.getBlockEntity(pos);
            result.add(quote(entity == null ? "" : entity.saveWithFullMetadata(scene.level.registryAccess()).toString()));
        }
        return "[" + String.join(",", result) + "]";
    }

    private static String inventory(Scene scene) {
        var stacks = new ArrayList<String>();
        var ops = scene.level.registryAccess().createSerializationContext(net.minecraft.nbt.NbtOps.INSTANCE);
        for (int slot = 0; slot < 36; slot++) {
            var stack = scene.player.getInventory().getItem(slot);
            stacks.add(quote(stack.isEmpty() ? "" : net.minecraft.world.item.ItemStack.CODEC
                    .encodeStart(ops, stack).getOrThrow().toString()));
        }
        return "[" + String.join(",", stacks) + "]";
    }

    /** 玩家 + 两头牛的 `activeEffects`：按实体 ID 和效果 ID 排序后逐字段哈希。 */
    private static int effectState(Scene scene) {
        var registry = scene.level.registryAccess().lookupOrThrow(Registries.MOB_EFFECT);
        StringBuilder all = new StringBuilder();
        // `tracked` 的顺序固定：玩家、牛 A、牛 B；两边都按这个顺序，
        // 不用实体 ID（多岛 / 全局分配器给牛的号两边本来就不同）。
        int index = 0;
        for (Entity entity : scene.tracked) {
            if (!(entity instanceof LivingEntity living)) continue;
            all.append(index++).append(':');
            List<MobEffectInstance> effects = new ArrayList<>(living.getActiveEffects());
            effects.sort(java.util.Comparator.comparingInt(
                    e -> registry.getId(e.getEffect().value())));
            for (MobEffectInstance e : effects) {
                all.append(registry.getId(e.getEffect().value())).append(',')
                        .append(e.getDuration()).append(',').append(e.getAmplifier())
                        .append(',').append(e.isAmbient() ? 1 : 0)
                        .append(',').append(e.isVisible() ? 1 : 0)
                        .append(',').append(e.showIcon() ? 1 : 0).append(';');
            }
            all.append('\n');
        }
        var level = (FakeLevel)scene.level;
        if (level.measureSlots) {
            all.append(level.itemPackets);
            if (level.shelfUpdate != null) {
                var be = level.getBlockEntity(level.shelfUpdate);
                var packet = (net.minecraft.network.protocol.game.ClientboundBlockEntityDataPacket)be.getUpdatePacket();
                all.append("shelf:").append(packet.getTag()).append(';');
            }
            all.append(level.slotEvents);
            if (level.measureComparator) {
                var pos = new BlockPos(2, -60, 2);
                all.append("comparator:").append(level.getBlockState(pos).getAnalogOutputSignal(level,pos,Direction.NORTH)).append(';');
            }
        }
        all.append(((FakeServer)scene.source.getServer()).requests);
        int hash = 0x811c9dc5;
        for (byte b : all.toString().getBytes(StandardCharsets.UTF_8)) {
            hash ^= b & 0xff;
            hash *= 0x01000193;
        }
        return hash;
    }

    private static int stone(Scene scene, BlockPos pos) {
        BlockState state = scene.blocks.get(pos.asLong());
        return state != null && state.is(Blocks.STONE) ? 1 : 0;
    }

    /** 递归展开 `Component`：翻译键 + 参数，字面文本，子组件；不查语言表。 */
    static String decompose(Component component) {
        StringBuilder out = new StringBuilder();
        decomposeInto(component, out);
        return out.toString();
    }

    private static void decomposeInto(Component component, StringBuilder out) {
        var contents = component.getContents();
        if (contents instanceof net.minecraft.network.chat.contents.TranslatableContents translated) {
            String key = translated.getKey();
            out.append("T[").append(key).append(']');
            Object[] args = translated.getArgs();
            // Bamboo 的 `Component.translate` 用 NBT 列表存参数，混合类型时
            // `unify_elements` 会把数字转成 `{text:"n"}`；这里对混合参数做
            // 同样的归一化，纯数字参数（如 `commands.setblock.success`）仍按 S[]。
            // 字符串参数在 Bamboo 里也是文本，所以「字符串 + 数字」同样算混合
            // （如 `commands.tag.add.success.multiple` 的标签名和个数）。
            // A string argument is text in Bamboo too, so "string + number" counts as
            // mixed as well (e.g. the tag name and count of
            // `commands.tag.add.success.multiple`).
            boolean hasComponent = false;
            boolean hasPlain = false;
            for (Object arg : args) {
                if (arg instanceof Component || arg instanceof net.minecraft.network.chat.contents.PlainTextContents
                        || arg instanceof String) {
                    hasComponent = true;
                } else {
                    hasPlain = true;
                }
            }
            // 新命令保留混合列表中的数值类型。 / New command feedback preserves numeric types.
            boolean mixed = hasComponent && hasPlain && !key.startsWith("command.compute.result.")
                    && !key.equals("commands.team.join.success.multiple")
                    && !key.equals("commands.waypoint.list.success");
            for (Object arg : args) {
                out.append('{');
                if (arg instanceof Component nested) {
                    decomposeInto(nested, out);
                } else if (arg instanceof net.minecraft.network.chat.contents.PlainTextContents plain) {
                    out.append("L[").append(plain.text()).append(']');
                } else if (arg instanceof String || mixed
                        || key.equals("arguments.nbtpath.nothing_found")
                        || key.equals("arguments.objective.notFound")) {
                    // Bamboo 的翻译参数里字符串一律是文本组件，数字才是原样的数。
                    // In Bamboo a string translation argument is always a text component;
                    // only numbers stay raw.
                    out.append("L[").append(String.valueOf(arg)).append(']');
                } else {
                    out.append("S[").append(String.valueOf(arg)).append(']');
                }
                out.append('}');
            }
        } else if (contents instanceof net.minecraft.network.chat.contents.PlainTextContents literal) {
            out.append("L[").append(literal.text()).append(']');
        } else {
            out.append("C[").append(contents.getClass().getSimpleName()).append(']');
        }
        for (Component sibling : component.getSiblings()) {
            out.append('+');
            decomposeInto(sibling, out);
        }
    }

    static int hash(List<String> lines) {
        // 输入是逐条反馈的「翻译键 + 参数 + 子组件」展开，Rust 侧按同样格式展开。
        int hash = 0x811c9dc5;
        for (String line : lines) {
            for (byte b : line.getBytes(StandardCharsets.UTF_8)) {
                hash ^= b & 0xff;
                hash *= 0x01000193;
            }
            hash ^= '\n';
            hash *= 0x01000193;
        }
        return hash;
    }

    /** 一个玩家、两头牛、一个空的方块表和一个计分板目标。 */
    static final class Scene {
        final Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        final List<Entity> tracked = new ArrayList<>();
        final ServerScoreboard board;
        final CommandSourceStack source;
        final ServerLevel level;
        final net.minecraft.server.level.ServerPlayer player;

        /**
         * `forAdvancements` 为真时给假玩家补一份全是 INT 槽的 `SynchedEntityData`，只够
         * `AdvancementRewards.grant` 读显示名。普通执行题不能装它：`effect give` 会往
         * 实体数据里写药水粒子列表这类非 INT 的值，类型对不上就会让整条命令失败。
         *
         * When `forAdvancements` is true the fake player gets an all-INT `SynchedEntityData`,
         * just enough for `AdvancementRewards.grant` to read the display name. The plain
         * execute cases must not install it: `effect give` writes non-INT values such as
         * the effect particle list, and the type mismatch fails the whole command.
         */
        Scene(Official official, boolean forAdvancements) throws Exception {
            this(official, forAdvancements, allocate(FakeLevel.class), allocate(FakeChunkCache.class));
        }

        Scene(Official official, boolean forAdvancements, FakeLevel fake, FakeChunkCache chunkCache)
                throws Exception {
            this(official, forAdvancements, fake, chunkCache, false);
        }

        Scene(Official official, boolean forAdvancements, FakeLevel fake, FakeChunkCache chunkCache,
                boolean itemCommands) throws Exception {
            level = fake;
            ((FakeServer)official.server).sequences = new net.minecraft.world.RandomSequences();
            fake.blocks = blocks;
            fake.blockEntities = new Long2ObjectOpenHashMap<>();
            fake.itemPackets = new StringBuilder();
            fake.slotEvents = new StringBuilder();
            fake.initEntities(tracked);
            fake.nextId = 1;
            set(Level.class, level, "dimensionTypeRegistration", official.overworld);
            set(Level.class, level, "dimension", Level.OVERWORLD);
            set(Level.class, level, "registryAccess", official.registries);
            set(Level.class, level, "palettedContainerFactory",
                    PalettedContainerFactory.create(official.registries));
            set(Level.class, level, "thread", Thread.currentThread());
            set(Level.class, level, "random", net.minecraft.util.RandomSource.create(1L));
            set(Level.class, level, "soundSeedGenerator", net.minecraft.util.RandomSource.create(1L));
            set(Level.class, level, "neighborUpdater",
                    new net.minecraft.world.level.redstone.CollectingNeighborUpdater(level, 1_000_000));
            // 官方 `SetBlockCommand` 在非 strict 模式还会更新邻居；这里只保留方块写入，
            // 不跑邻居更新（假世界没有邻域方块表）。
            set(ServerLevel.class, level, "server", official.server);
            set(ServerLevel.class, level, "players", new ArrayList<ServerPlayer>());
            // `/clone` 要搬计划刻（`getBlockTicks().copyAreaFrom`），`/damage` 要
            // `damageSources()`；Unsafe 分配的世界里这几个 final 字段是 null。
            // `/clone` copies scheduled ticks (`getBlockTicks().copyAreaFrom`) and `/damage`
            // needs `damageSources()`; these final fields are null on the Unsafe-allocated level.
            set(ServerLevel.class, level, "blockTicks",
                    new net.minecraft.world.ticks.LevelTicks<>(chunk -> true));
            set(ServerLevel.class, level, "fluidTicks",
                    new net.minecraft.world.ticks.LevelTicks<>(chunk -> true));
            set(Level.class, level, "damageSources",
                    new net.minecraft.world.damagesource.DamageSources(official.registries));
            set(ServerLevel.class, level, "gameEventDispatcher",
                    new net.minecraft.world.level.gameevent.GameEventDispatcher(level));
            // `BeehiveBlockEntity.releaseOccupant`（`/loot … mine` 的紧急放蜂）先读
            // `BEES_STAY_IN_HIVE`：给一层主世界维度类型的常量属性。
            // `BeehiveBlockEntity.releaseOccupant` (the emergency release of `/loot … mine`)
            // reads `BEES_STAY_IN_HIVE` first: give it the overworld dimension type's
            // constant layer.
            level.setEnvironmentAttributes(net.minecraft.world.attribute.EnvironmentAttributeSystem.builder()
                    .addConstantLayer(official.overworld.value().attributes())
                    .build());
            board = new ServerScoreboard(official.server);
            official.server.sharedScoreboard = board;
            official.server.currentLevel = level;
            var saved = UNSAFE.allocateInstance(net.minecraft.world.level.storage.SavedDataStorage.class);
            set(net.minecraft.world.level.storage.SavedDataStorage.class, saved, "dataFolder", java.nio.file.Path.of("empty-command-scene"));
            set(net.minecraft.world.level.storage.SavedDataStorage.class, saved, "cache",
                    new java.util.HashMap<>());
            official.server.stopwatches = FakeServer.emptyStopwatches();
            official.server.bossEvents = new net.minecraft.server.bossevents.CustomBossEvents();
            // `/weather` 写服务器的 `WeatherData`，`/worldborder` 从世界的 saved data 取边界：
            // 每题一份新的。
            // `/weather` writes the server's `WeatherData` and `/worldborder` takes the border
            // from the level's saved data: a fresh one per case.
            official.server.weather = new net.minecraft.world.level.saveddata.WeatherData();
            // `/difficulty`、`/defaultgamemode`、`/setworldspawn` 读写服务器的 `WorldData`，
            // `/seed` 读世界生成设置：每题一份新的，难度、默认模式和种子取 Bamboo 对拍场景的
            // 值（专用服务器默认 EASY、创造模式、种子 0）。世界生成题之后会换成自己的设置。
            // `/difficulty`, `/defaultgamemode` and `/setworldspawn` read and write the server's
            // `WorldData`, and `/seed` reads the world generation settings: a fresh one per
            // case, with the difficulty, default mode and seed of Bamboo's scene (dedicated
            // default EASY, creative, seed 0). Worldgen cases replace the settings afterwards.
            var worldData = new net.minecraft.world.level.storage.PrimaryLevelData(
                    new net.minecraft.world.level.LevelSettings("world",
                            net.minecraft.world.level.GameType.CREATIVE,
                            new net.minecraft.world.level.LevelSettings.DifficultySettings(
                                    Difficulty.EASY, false, false),
                            true, net.minecraft.world.level.WorldDataConfiguration.DEFAULT),
                    net.minecraft.world.level.storage.PrimaryLevelData.SpecialWorldProperty.NONE,
                    com.mojang.serialization.Lifecycle.stable());
            official.server.worldData = worldData;
            set(MinecraftServer.class, official.server, "worldData", worldData);
            official.server.commandWorldgen = sceneWorldgen(official);
            if (level.getLevelData() instanceof FixedLevelData fixed) {
                fixed.world = worldData;
            }
            ((FakeLevel) level).dataStorage =
                    (net.minecraft.world.level.storage.SavedDataStorage) saved;
            // `getWorldBorder` 直接读 `Level.levelData` 的游戏时间：填上假世界那份固定的。
            // `getWorldBorder` reads the game time straight from `Level.levelData`: fill in
            // the fake level's fixed one.
            if (level.getLevelData() instanceof net.minecraft.world.level.storage.WritableLevelData writable) {
                set(net.minecraft.world.level.Level.class, level, "levelData", writable);
            }
            // 队伍、显示位和 Boss 栏命令会 `getPlayerList().broadcastAll`：给一个没有玩家的名单。
            // Team, display-slot and boss-bar commands call `getPlayerList().broadcastAll`:
            // give them an empty list.
            var playerList = allocate(ScenePlayerList.class);
            set(net.minecraft.server.players.PlayerList.class, playerList, "players",
                    new ArrayList<ServerPlayer>());
            official.server.setPlayerList(playerList);
            official.server.commandStorage =
                    new net.minecraft.world.level.storage.CommandStorage(
                            (net.minecraft.world.level.storage.SavedDataStorage) saved);
            board.addObjective("result", ObjectiveCriteria.DUMMY, Component.literal("result"),
                    ObjectiveCriteria.RenderType.INTEGER, false, null);
            board.getOrCreatePlayerScore(ScoreHolder.forNameOnly("#total"),
                    board.getObjective("result")).set(0);
            fake.board = board;
            var chunkMap = allocate(net.minecraft.server.level.ChunkMap.class);
            set(net.minecraft.server.level.ChunkMap.class, chunkMap, "entityMap",
                    new it.unimi.dsi.fastutil.ints.Int2ObjectOpenHashMap<>());
            set(net.minecraft.server.level.ChunkMap.class, chunkMap, "visibleChunkMap",
                    new it.unimi.dsi.fastutil.longs.Long2ObjectLinkedOpenHashMap<>());
            // `/fillbiome` 改完群系 `resendBiomesForChunks` 遍历追踪区块的玩家：给一张空表。
            // After changing biomes `/fillbiome` walks the players tracking the chunks in
            // `resendBiomesForChunks`: give it an empty map.
            set(net.minecraft.server.level.ChunkMap.class, chunkMap, "playerMap",
                    new net.minecraft.server.level.PlayerMap());
            chunkCache.owner = fake;
            fake.chunkSource = chunkCache;
            set(net.minecraft.server.level.ServerChunkCache.class, fake.chunkSource, "chunkMap", chunkMap);
            set(ServerLevel.class, level, "chunkSource", fake.chunkSource);

            var profile = new com.mojang.authlib.GameProfile(
                    java.util.UUID.fromString("00000000-0000-0000-0000-000000000001"), "Kitten");
            ServerPlayer player = itemCommands ? new ServerPlayer(official.server, level, profile,
                    net.minecraft.server.level.ClientInformation.createDefault()) : allocate(ServerPlayer.class);
            this.player = player;
            set(net.minecraft.server.level.ServerPlayer.class, player, "server", official.server);
            // `allocate(ServerPlayer)` 不跑构造函数；`/effect` 的
            // `onEffectAdded` 会用到这些字段，逐个补最小初始化。
            var advancements = UNSAFE.allocateInstance(net.minecraft.server.PlayerAdvancements.class);
            set(net.minecraft.server.PlayerAdvancements.class, advancements, "activeTriggers",
                    new java.util.HashMap<>());
            set(ServerPlayer.class, player, "advancements", advancements);
            set(LivingEntity.class, player, "activeEffects", new java.util.HashMap<>());
            set(LivingEntity.class, player, "attributes",
                    new net.minecraft.world.entity.ai.attributes.AttributeMap(
                            LivingEntity.createLivingAttributes().build()));
            set(Entity.class, player, "type", EntityTypes.PLAYER);
            // `onEffectAdded` 会遍历 `getPassengers()` 把效果发给乘客，不能是 null。
            // `onEffectAdded` walks `getPassengers()` to send the effect to riders; it must not be null.
            set(Entity.class, player, "passengers", com.google.common.collect.ImmutableList.of());
            // `AdvancementRewards.grant` 走到 `ServerPlayer.getDisplayName` 时会读实体数据；
            // 补一个带空表的 `SynchedEntityData`。只在进度题里装，见构造函数说明。
            if (forAdvancements) {
            var dataClass = Class.forName("net.minecraft.network.syncher.SynchedEntityData$DataItem");
            var arrayType = java.lang.reflect.Array.newInstance(dataClass, 0).getClass();
            // 玩家实体数据的槽位从 0 开始，`ServerPlayer.getDisplayName` 读 18 号；
            // 造足够长的数组，每项都带一个该下标的 accessor 和 null 值。
            Object[] items = new Object[32];
            for (int i = 0; i < items.length; i++) {
                var accessor = new net.minecraft.network.syncher.EntityDataAccessor<>(i,
                        net.minecraft.network.syncher.EntityDataSerializers.INT);
                items[i] = dataClass
                        .getDeclaredConstructor(net.minecraft.network.syncher.EntityDataAccessor.class,
                                Object.class)
                        .newInstance(accessor, 0);
            }
            Object dataItems = java.lang.reflect.Array.newInstance(dataClass, items.length);
            for (int i = 0; i < items.length; i++) {
                java.lang.reflect.Array.set(dataItems, i, items[i]);
            }
            var dataCtor = net.minecraft.network.syncher.SynchedEntityData.class
                    .getDeclaredConstructor(net.minecraft.network.syncher.SyncedDataHolder.class,
                            arrayType);
            dataCtor.setAccessible(true);
            set(Entity.class, player, "entityData", dataCtor.newInstance(player, dataItems));
            }

            set(net.minecraft.world.entity.player.Player.class, player, "gameProfile",
                    new com.mojang.authlib.GameProfile(
                            java.util.UUID.fromString("00000000-0000-0000-0000-000000000001"),
                            "Kitten"));
            var connection = allocate(SilentListener.class);
            set(ServerGamePacketListenerImpl.class, connection, "player", player);
            set(ServerCommonPacketListenerImpl.class, connection, "server", official.server);
            set(ServerCommonPacketListenerImpl.class, connection, "connection",
                    new Connection(PacketFlow.CLIENTBOUND));
            set(ServerPlayer.class, player, "connection", connection);
            // 物品栏和 `LivingEntity.equipment` 共用一份装备（`/enchant` 读主手）。
            // The inventory and `LivingEntity.equipment` share one equipment (`/enchant`
            // reads the main hand).
            if (!itemCommands) {
                var equipment = new net.minecraft.world.entity.EntityEquipment();
                set(LivingEntity.class, player, "equipment", equipment);
                set(net.minecraft.world.entity.player.Player.class, player, "inventory",
                        new net.minecraft.world.entity.player.Inventory(player, equipment));
            }
            var inventoryMenu = UNSAFE.allocateInstance(
                    net.minecraft.world.inventory.InventoryMenu.class);
            set(net.minecraft.world.entity.player.Player.class, player, "inventoryMenu",
                    inventoryMenu);
            set(net.minecraft.world.entity.player.Player.class, player, "containerMenu",
                    inventoryMenu);
            // `PlayerPredicate` 读饥饿值和游戏模式；Rust 侧的玩家是创造模式。
            // `PlayerPredicate` reads food and game mode; the Rust-side player is in creative.
            set(net.minecraft.world.entity.player.Player.class, player, "foodData",
                    new net.minecraft.world.food.FoodData());
            var gameMode = UNSAFE.allocateInstance(
                    net.minecraft.server.level.ServerPlayerGameMode.class);
            set(net.minecraft.server.level.ServerPlayerGameMode.class, gameMode,
                    "gameModeForPlayer", net.minecraft.world.level.GameType.CREATIVE);
            set(ServerPlayer.class, player, "gameMode", gameMode);
            if (itemCommands) {
                net.minecraft.world.level.GameType.CREATIVE.updatePlayerAbilities(player.getAbilities());
            }
            set(Entity.class, player, "id", 1);
            set(Entity.class, player, "level", level);
            set(Entity.class, player, "position", new Vec3(8.5, -60.0, 8.5));
            // `ServerLevel.sendParticles` 读 `blockPosition()`；只设 `position` 字段时它是 null。
            // `ServerLevel.sendParticles` reads `blockPosition()`, which stays null when only
            // the `position` field is set.
            set(Entity.class, player, "blockPosition", new BlockPos(8, -60, 8));
            player.setUUID(java.util.UUID.fromString("00000000-0000-0000-0000-000000000001"));
            // Unsafe 分配的玩家没跑字段初始化：`/tag` 要 `Entity.tags`，`/recipe` 要配方书。
            // The Unsafe-allocated player skipped field initialisers: `/tag` needs
            // `Entity.tags` and `/recipe` needs the recipe book.
            set(Entity.class, player, "tags", new java.util.HashSet<String>());
            // `/rotate` 的 `forceSetRotation` 会碰插值器：按玩家自己的 `createInterpolationHandler` 建。
            // `/rotate`'s `forceSetRotation` touches the interpolation handler: build it with
            // the player's own `createInterpolationHandler`.
            var interpolation = Entity.class.getDeclaredMethod("createInterpolationHandler");
            interpolation.setAccessible(true);
            set(Entity.class, player, "interpolationHandler", interpolation.invoke(player));
            // `PositionMoveRotation.of` 读 `getKnownMovement()`，玩家给的是 `lastKnownClientMovement`。
            // `PositionMoveRotation.of` reads `getKnownMovement()`, which for a player is
            // `lastKnownClientMovement`.
            set(Entity.class, player, "deltaMovement", Vec3.ZERO);
            set(ServerPlayer.class, player, "lastKnownClientMovement", Vec3.ZERO);
            set(ServerPlayer.class, player, "recipeBook", new net.minecraft.stats.ServerRecipeBook(
                    (key, output) -> official.server.getRecipeManager()
                            .listDisplaysForRecipe(key, output)));
            level.players().add(player);
            level.addFreshEntity(player);
            for (int i = 0; i < 2; i++) {
                Cow cow = new Cow(EntityTypes.COW, level);
                cow.setId((1 << 24) + i);
                cow.setPos(i == 0 ? 2.5 : 6.5, -60.0, i == 0 ? 2.5 : 6.5);
                level.addFreshEntity(cow);
            }
            source = new CommandSourceStack(
                    CommandSource.NULL,
                    new Vec3(8.5, -60.0, 8.5),
                    Vec2.ZERO,
                    level,
                    LevelBasedPermissionSet.GAMEMASTER,
                    official.server,
                    player);
        }
    }

    private static java.nio.file.Path adminListDir;

    /**
     * 给名单装上新的官方 `UserBanList` / `IpBanList` / `ServerOpList` / `UserWhiteList`，按名字
     * 查玩家用 `GameTestServer` 的离线解析器（和 Bamboo 离线模式一样用 `OfflinePlayer:` UUID）。
     *
     * Give the list fresh official ban, IP ban, op and whitelist lists; name lookups use
     * `GameTestServer`'s offline resolver (`OfflinePlayer:` UUIDs, like Bamboo's offline mode).
     */
    private static void installAdminLists(Official official,
            net.minecraft.server.players.PlayerList list) throws Exception {
        if (adminListDir == null) {
            adminListDir = java.nio.file.Files.createTempDirectory("execute-oracle-lists");
            adminListDir.toFile().deleteOnExit();
        }
        var notifications = new net.minecraft.server.notifications.EmptyNotificationService();
        var dir = adminListDir;
        for (String name : new String[] {"banned-players.json", "banned-ips.json", "ops.json", "whitelist.json"}) {
            java.nio.file.Files.deleteIfExists(dir.resolve(name));
            dir.resolve(name).toFile().deleteOnExit();
        }
        set(net.minecraft.server.players.PlayerList.class, list, "bans",
                new net.minecraft.server.players.UserBanList(dir.resolve("banned-players.json").toFile(), notifications));
        set(net.minecraft.server.players.PlayerList.class, list, "ipBans",
                new net.minecraft.server.players.IpBanList(dir.resolve("banned-ips.json").toFile(), notifications));
        set(net.minecraft.server.players.PlayerList.class, list, "ops",
                new net.minecraft.server.players.ServerOpList(dir.resolve("ops.json").toFile(), notifications));
        set(net.minecraft.server.players.PlayerList.class, list, "whitelist",
                new net.minecraft.server.players.UserWhiteList(dir.resolve("whitelist.json").toFile(), notifications));
        var byUuid = new java.util.HashMap<java.util.UUID, ServerPlayer>();
        for (ServerPlayer player : list.getPlayers()) {
            byUuid.put(player.getUUID(), player);
        }
        set(net.minecraft.server.players.PlayerList.class, list, "playersByUUID", byUuid);
        var resolverClass = Class.forName("net.minecraft.gametest.framework.GameTestServer$MockUserNameToIdResolver");
        var constructor = resolverClass.getDeclaredConstructor();
        constructor.setAccessible(true);
        var resolver = (net.minecraft.server.players.UserNameToIdResolver) constructor.newInstance();
        // 在线玩家进服时官方 `placeNewPlayer` 把档案记进名字缓存：按名字找得到他们的 UUID。
        // Vanilla `placeNewPlayer` records online players in the name cache, so their names
        // resolve to their own UUIDs.
        for (ServerPlayer player : list.getPlayers()) {
            resolver.add(player.nameAndId());
        }
        set(MinecraftServer.class, official.server, "services",
                new net.minecraft.server.Services(null, null, null, resolver, null));
    }

    private static final class ScenePlayerList extends net.minecraft.server.dedicated.DedicatedPlayerList {
        private ScenePlayerList() { super(null, null, null); }

        @Override
        public net.minecraft.stats.ServerStatsCounter getPlayerStats(net.minecraft.world.entity.player.Player player) {
            return null;
        }

        @Override
        public net.minecraft.server.PlayerAdvancements getPlayerAdvancements(ServerPlayer player) {
            return null;
        }
    }

    /** `/effect` 发包用的空连接：`send` 什么都不做。 */
    static final class SilentListener extends ServerGamePacketListenerImpl {
        private SilentListener() {
            super(null, null, null, null);
        }

        @Override
        public void send(Packet<?> packet) {
            if (capture != null) capture.add(packet);
            recordChat(packet);
        }

        List<Packet<?>> capture;

        /** 封禁踢人：假连接不排队关闭，什么都不做。 / Ban kicks: the fake connection does nothing. */
        @Override
        public void disconnect(net.minecraft.network.DisconnectionDetails details) {
        }

        /**
         * 被比较的那条命令执行期间，发给任何玩家的系统消息按顺序记进反馈，和 Bamboo 的
         * `oracle_feedback`（`send_system_message` 记下发给每名玩家的系统消息）同一口径。
         *
         * While the measured command runs, system messages sent to any player go into the
         * feedback in order, the same scope as Bamboo's `oracle_feedback`.
         */
        static List<String> chat;

        private static void recordChat(Packet<?> packet) {
            if (chat != null
                    && packet instanceof net.minecraft.network.protocol.game.ClientboundSystemChatPacket message) {
                chat.add(decompose(message.content()));
            }
        }

        @Override
        public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener) {
            recordChat(packet);
        }
    }

    static final class Recording implements CommandSource {
        private final List<String> lines;
        boolean fullComponent;
        boolean informAdmins;

        Recording(List<String> lines) {
            this.lines = lines;
        }

        @Override
        public void sendSystemMessage(Component message) {
            lines.add(fullComponent ? net.minecraft.network.chat.ComponentSerialization.CODEC.encodeStart(net.minecraft.nbt.NbtOps.INSTANCE, message).getOrThrow().toString() : decompose(message));
        }

        @Override
        public boolean acceptsSuccess() {
            return true;
        }

        @Override
        public boolean acceptsFailure() {
            return true;
        }

        @Override
        public boolean shouldInformAdmins() {
            return informAdmins;
        }
    }

    static final class Official {
        final net.minecraft.core.RegistryAccess registries;
        final Holder<DimensionType> overworld;
        /** 三维度题（`DimensionCommandCases`）的下界和末地。 / The nether and end of the dimension cases. */
        final Holder<DimensionType> nether;
        final Holder<DimensionType> end;
        final FakeServer server;
        final Commands commands;
        final GameRules rules = new GameRules(FeatureFlags.DEFAULT_FLAGS);

        private Official(ReloadableServerResources managers) {
            this.registries = (net.minecraft.core.RegistryAccess) managers.fullRegistries().lookup();
            this.overworld = registries.lookupOrThrow(Registries.DIMENSION_TYPE)
                    .getOrThrow(BuiltinDimensionTypes.OVERWORLD);
            this.nether = registries.lookupOrThrow(Registries.DIMENSION_TYPE)
                    .getOrThrow(BuiltinDimensionTypes.NETHER);
            this.end = registries.lookupOrThrow(Registries.DIMENSION_TYPE)
                    .getOrThrow(BuiltinDimensionTypes.END);
            this.server = allocate(FakeServer.class);
            set(FakeServer.class, server, "managers", managers);
            // `GameRules.set` 通知 `notificationManager().onGameRuleChanged`。
            // `GameRules.set` notifies `notificationManager().onGameRuleChanged`.
            set(MinecraftServer.class, server, "notificationManager",
                    new net.minecraft.server.notifications.NotificationManager());
            set(FakeServer.class, server, "rules", rules);
            this.commands = managers.getCommands();
        }

        static Official load(CloseableResourceManager resources) throws Exception {
            LayeredRegistryAccess<RegistryLayer> initial = RegistryLayer.createRegistryAccess();
            List<Registry.PendingTags<?>> staticTags =
                    TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
            HolderLookup.Provider context = initial.getAccessForLoading(RegistryLayer.WORLD);
            List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(
                    (net.minecraft.core.RegistryAccess.Frozen) context, staticTags);
            net.minecraft.core.RegistryAccess.Frozen world = RegistryDataLoader
                    .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                    .join();
            LayeredRegistryAccess<RegistryLayer> layers = initial.replaceFrom(RegistryLayer.WORLD, world);
            ReloadableServerResources managers = ReloadableServerResources.loadResources(
                            resources, layers, staticTags, FeatureFlags.DEFAULT_FLAGS,
                            Commands.CommandSelection.DEDICATED, LevelBasedPermissionSet.GAMEMASTER,
                            ForkJoinPool.commonPool(), Runnable::run)
                    .get();
            managers.updateComponentsAndStaticRegistryTags();
            managers.getRecipeManager().finalizeRecipeLoading(FeatureFlags.DEFAULT_FLAGS);
            return new Official(managers);
        }
    }

    static final class FakeServer extends DedicatedServer {
        // 假服务器只跑命令逻辑，不关闭进程、不写服务器配置。
        // Only run command logic in the fixture. Do not shut down or write properties.
        StringBuilder requests;
        java.nio.file.Path packFolder;
        PackRepository packs;

        void installPacks() throws java.io.IOException {
            packFolder = java.nio.file.Files.createTempDirectory(java.nio.file.Path.of("."), "execute-packs-");
            packs = ServerPacksSource.createPackRepository(packFolder,
                    new net.minecraft.world.level.validation.DirectoryValidator(p -> false));
            // 先按世界启动流程选包，之后再放入新包。
            // Configure the world first, then introduce one new pack.
            writePack("active");
            worldData.setDataConfiguration(MinecraftServer.configurePackRepository(
                    packs, worldData.getDataConfiguration(), false, false));
            writePack("extra");
            packs.reload();
        }

        void writePack(String name) throws java.io.IOException {
            var folder = java.nio.file.Files.createDirectory(packFolder.resolve(name));
            java.nio.file.Files.writeString(folder.resolve("pack.mcmeta"),
                    "{\"pack\":{\"description\":\"x\",\"min_format\":121,\"max_format\":121}}");
        }

        @Override
        public PackRepository getPackRepository() {
            return packs != null ? packs : super.getPackRepository();
        }

        @Override
        public java.nio.file.Path getWorldPath(net.minecraft.world.level.storage.LevelResource resource) {
            // 没装夹具包的场景（建包对拍）用存档自己的目录。
            // Scenes without the fixture packs (the pack creation comparison) use the storage's
            // own folder.
            if (resource == net.minecraft.world.level.storage.LevelResource.DATAPACK_DIR && packFolder != null) {
                return packFolder;
            }
            return super.getWorldPath(resource);
        }

        @Override
        public java.util.concurrent.CompletableFuture<Void> reloadResources(java.util.Collection<String> ids) {
            requests.append("reload:").append(String.join(",", ids)).append(';');
            packs.setSelected(ids);
            return java.util.concurrent.CompletableFuture.completedFuture(null);
        }

        void recordCreatedPack() throws java.io.IOException {
            var file = packFolder.resolve("new/pack.mcmeta");
            if (java.nio.file.Files.isRegularFile(file)) {
                var meta = com.google.gson.JsonParser.parseString(java.nio.file.Files.readString(file)).getAsJsonObject();
                var pack = meta.getAsJsonObject("pack");
                requests.append("created:").append(new java.util.TreeMap<>(pack.asMap())).append(';');
            }
            if (DEBUG) RAW_ERR.println("java pack requests: " + requests);
            try (var paths = java.nio.file.Files.walk(packFolder)) {
                for (var entry : paths.sorted(java.util.Comparator.reverseOrder()).toList())
                    java.nio.file.Files.delete(entry);
            }
        }

        boolean failedSave;

        @Override
        public boolean saveEverything(boolean silent, boolean flush, boolean force) {
            if (!silent || !force) throw new IllegalStateException("unexpected save flags");
            requests.append(flush ? "save:flush;" : "save:normal;");
            return !failedSave;
        }

        @Override
        public void halt(boolean wait) {}

        @Override
        public void setPlayerIdleTimeout(int minutes) {}

        net.minecraft.world.RandomSequences sequences;

        @Override
        public net.minecraft.world.RandomSequences getRandomSequences() {
            return sequences;
        }

        @Override
        public RandomSource getRandomSequence(net.minecraft.resources.Identifier key) {
            return sequences.get(key, 0L);
        }

        ReloadableServerResources managers;
        GameRules rules;
        ServerScoreboard sharedScoreboard;
        ServerLevel currentLevel;
        CommandSourceStack tickReportSource;

        @Override
        public CommandSourceStack createCommandSourceStack() {
            return tickReportSource != null ? tickReportSource : super.createCommandSourceStack();
        }
        /** 三维度题时的 主世界、下界、末地；平时是 `null`，只有 `currentLevel`。 */
        List<ServerLevel> levels;
        net.minecraft.world.level.storage.CommandStorage commandStorage;
        net.minecraft.world.Stopwatches stopwatches;
        net.minecraft.world.level.storage.WorldData worldData;
        net.minecraft.world.level.saveddata.WeatherData weather;

        @Override
        public net.minecraft.world.level.saveddata.WeatherData getWeatherData() {
            return weather != null ? weather : super.getWeatherData();
        }
        /** 每题一张新的 Boss 栏表（`/bossbar` 的返回值题用）。One fresh table per case. */
        net.minecraft.server.bossevents.CustomBossEvents bossEvents;
        net.minecraft.world.level.levelgen.WorldGenSettings commandWorldgen;

        @Override
        public net.minecraft.world.level.levelgen.WorldGenSettings getWorldGenSettings() {
            return commandWorldgen != null ? commandWorldgen : super.getWorldGenSettings();
        }

        private FakeServer() {
            super(null, null, null, null, null, null, null, null, null, null);
        }

        @Override
        public net.minecraft.world.level.GameType getDefaultGameType() {
            return net.minecraft.world.level.GameType.CREATIVE;
        }

        @Override
        public GameRules getGameRules() {
            return rules;
        }

        /** 命令方块（`BaseCommandBlock.performCommand`）从服务端取命令树。 */
        @Override
        public Commands getCommands() {
            return managers.getCommands();
        }

        @Override
        public ReloadableServerRegistries.Holder reloadableRegistries() {
            return managers.fullRegistries();
        }

        @Override
        public net.minecraft.server.ServerAdvancementManager getAdvancements() {
            return managers.getAdvancements();
        }

        @Override
        public net.minecraft.world.item.crafting.RecipeManager getRecipeManager() {
            return managers.getRecipeManager();
        }

        @Override
        public ServerScoreboard getScoreboard() {
            return sharedScoreboard;
        }

        @Override
        public Iterable<ServerLevel> getAllLevels() {
            return levels != null ? levels : List.of(currentLevel);
        }

        @Override
        public net.minecraft.core.RegistryAccess.Frozen registryAccess() {
            return (net.minecraft.core.RegistryAccess.Frozen) managers.fullRegistries().lookup();
        }

        @Override
        public net.minecraft.world.level.storage.CommandStorage getCommandStorage() {
            return commandStorage;
        }

        @Override
        public net.minecraft.server.bossevents.CustomBossEvents getCustomBossEvents() {
            return bossEvents;
        }

        @Override
        public net.minecraft.world.level.storage.WorldData getWorldData() {
            return worldData;
        }

        boolean usingWhitelist;

        /** 白名单开关只记在内存里（官方写回 `server.properties`）。 / The switch stays in memory. */
        @Override
        public boolean isUsingWhitelist() {
            return usingWhitelist;
        }

        @Override
        public void setUsingWhitelist(boolean using) {
            usingWhitelist = using;
        }

        /** Bamboo 的默认 `enforce-whitelist=false`。 / Bamboo's default `enforce-whitelist=false`. */
        @Override
        public boolean isEnforceWhitelist() {
            return false;
        }

        /** Bamboo 的默认 `op-permission-level=4`。 / Bamboo's default `op-permission-level=4`. */
        @Override
        public LevelBasedPermissionSet operatorUserPermissions() {
            return LevelBasedPermissionSet.OWNER;
        }

        /** `/list` 问名单上限：和 Bamboo 对拍场景的 20 一样。The `/list` cap, 20 like Bamboo's scene. */
        @Override
        public int getMaxPlayers() {
            return 20;
        }

        /**
         * 平时只有主世界；三维度题时按维度找。别的名字官方 `DimensionArgument` 报
         * `argument.dimension.invalid`。
         */
        @Override
        public ServerLevel getLevel(net.minecraft.resources.ResourceKey<Level> dimension) {
            if (levels != null) {
                for (ServerLevel level : levels) {
                    if (level.dimension() == dimension) {
                        return level;
                    }
                }
                return null;
            }
            return dimension == Level.OVERWORLD ? currentLevel : null;
        }

        /** 每题一张新的空秒表表，`/stopwatch` 和 `if stopwatch` 共用。One fresh table per case. */
        @Override
        public net.minecraft.world.Stopwatches getStopwatches() {
            return stopwatches;
        }

        static net.minecraft.world.Stopwatches emptyStopwatches() {
            try {
                var constructor = net.minecraft.world.Stopwatches.class.getDeclaredConstructor();
                constructor.setAccessible(true);
                return constructor.newInstance();
            } catch (ReflectiveOperationException error) {
                throw new IllegalStateException(error);
            }
        }

        @Override
        public void sendSystemMessage(Component message) {
        }

        /** `ServerPlayer` 构造函数问强制游戏模式；假世界没有 server.properties。 */
        @Override
        public net.minecraft.world.level.GameType getForcedGameType() {
            return null;
        }
    }

    /** `if loaded` 和 `Level.isLoaded` 要问的区块源：区块都在，状态是 ENTITY_TICKING。 */
    static class FakeChunkCache extends net.minecraft.server.level.ServerChunkCache {
        FakeLevel owner;

        FakeChunkCache() {
            super(null, null, null, null, null, null, 0, 0, false, null);
        }

        @Override
        public net.minecraft.world.level.chunk.LevelChunk getChunkNow(int x, int z) {
            return owner.getChunk(x, z);
        }

        @Override
        public boolean hasChunk(int x, int z) {
            return true;
        }
    }

    static final class SlotLevel extends FakeLevel {
        @Override
        public void updateNeighbourForOutputSignal(BlockPos pos, net.minecraft.world.level.block.Block block) {}

        @Override
        public void updateNeighborsAt(BlockPos pos, net.minecraft.world.level.block.Block block) {}

    }

    static class FakeLevel extends ServerLevel {
        Long2ObjectOpenHashMap<BlockState> blocks;
        Long2ObjectOpenHashMap<net.minecraft.world.level.block.entity.BlockEntity> blockEntities;
        StringBuilder itemPackets;
        StringBuilder slotEvents;
        boolean measureSlots;
        boolean measureComparator;
        BlockPos shelfUpdate;
        List<Entity> tracked;
        ServerScoreboard board;
        net.minecraft.server.level.ServerChunkCache chunkSource;
        // 这个类是 Unsafe 分配的，字段初始化不会跑，用到时再建。
        // The class is Unsafe-allocated, so field initializers never run; build it on first use.
        it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap<
                net.minecraft.world.level.chunk.ChunkAccess> chunkCache;
        int nextId = 1;
        // Unsafe 分配的实例不跑字段初始化器，第一次用到时再建。
        // Unsafe-allocated instances skip field initializers; build on first use.
        LevelData fixedLevelData;
        net.minecraft.world.level.storage.SavedDataStorage dataStorage;

        @Override
        public net.minecraft.world.level.storage.SavedDataStorage getDataStorage() {
            return dataStorage != null ? dataStorage : super.getDataStorage();
        }

        void initEntities(List<Entity> entities) {
            tracked = entities;
            // 命令按实体管理器的真实 UUID 索引预检，再逐个加入载具和乘客。
            // The command checks the actual UUID index before inserting each tree member.
            var callbacks = new net.minecraft.world.level.entity.LevelCallback<Entity>() {
                public void onCreated(Entity entity) { tracked.add(entity); }
                public void onDestroyed(Entity entity) {
                    tracked.remove(entity);
                    if (board != null) board.entityRemoved(entity);
                }
                public void onTickingStart(Entity entity) {}
                public void onTickingEnd(Entity entity) {}
                public void onTrackingStart(Entity entity) {}
                public void onTrackingEnd(Entity entity) {}
                public void onSectionChange(Entity entity) {}
            };
            set(ServerLevel.class, this, "entityManager",
                    new net.minecraft.world.level.entity.PersistentEntitySectionManager<>(Entity.class, callbacks, null));
        }

        FakeLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        @Override
        public BlockState getBlockState(BlockPos pos) {
            BlockState edited = blocks.get(pos.asLong());
            return edited != null ? edited : flatLayer(pos.getY());
        }

        /**
         * 没改过的位置是默认超平坦：-64 基岩、-63 和 -62 泥土、-61 草方块，再往上是空气；
         * 和 `getHeight` 的 -60 以及 Rust 侧 `replay_execute` 的无限超平坦区块一致。
         *
         * Unedited positions are the default superflat: bedrock at -64, dirt at -63 and -62,
         * grass at -61, air above; consistent with `getHeight`'s -60 and the infinite flat
         * chunks of the Rust-side `replay_execute`.
         */
        private static BlockState flatLayer(int y) {
            return switch (y) {
                case -64 -> Blocks.BEDROCK.defaultBlockState();
                case -63, -62 -> Blocks.DIRT.defaultBlockState();
                case -61 -> Blocks.GRASS_BLOCK.defaultBlockState();
                default -> Blocks.AIR.defaultBlockState();
            };
        }

        @Override
        public int getHeight(net.minecraft.world.level.levelgen.Heightmap.Types type, int x, int z) {
            // 假世界只记录修改；未编辑列按超平坦的地面高度，用原版高度图谓词检查修改。
            // The fake world records edits only; start at flat ground and use vanilla's
            // heightmap predicate to test the edits.
            int height = -60;
            var entries = blocks.long2ObjectEntrySet().fastIterator();
            while (entries.hasNext()) {
                var entry = entries.next();
                var pos = BlockPos.of(entry.getLongKey());
                if (pos.getX() == x && pos.getZ() == z && type.isOpaque().test(entry.getValue())) {
                    height = Math.max(height, pos.getY() + 1);
                }
            }
            return height;
        }

        @Override
        public net.minecraft.world.level.block.entity.BlockEntity getBlockEntity(BlockPos pos) {
            var state = getBlockState(pos);
            if (!(state.getBlock() instanceof net.minecraft.world.level.block.EntityBlock block)) return null;
            return blockEntities.computeIfAbsent(pos.asLong(), key -> {
                var entity = block.newBlockEntity(pos, state);
                if (entity != null) entity.setLevel(this);
                return entity;
            });
        }

        @Override
        public void sendBlockUpdated(BlockPos pos, BlockState oldState, BlockState state, int flags) {
            if (measureSlots && state.getBlock() instanceof net.minecraft.world.level.block.ShelfBlock) shelfUpdate = pos;
        }

        @Override
        public void blockEntityChanged(BlockPos pos) {}

        @Override
        public void gameEvent(Holder<net.minecraft.world.level.gameevent.GameEvent> event, Vec3 pos, net.minecraft.world.level.gameevent.GameEvent.Context context) {
            if (measureSlots) slotEvents.append("event:").append(event.unwrapKey().orElseThrow().identifier().getPath())
                    .append('/').append(Long.toHexString(Double.doubleToLongBits(pos.x)))
                    .append('/').append(Long.toHexString(Double.doubleToLongBits(pos.y)))
                    .append('/').append(Long.toHexString(Double.doubleToLongBits(pos.z)))
                    .append('/').append(context.sourceEntity() == null ? 0 : 1).append('/').append(context.affectedState() == null ? -1 : Block.getId(context.affectedState())).append(';');
        }

        @Override
        public void playSeededSound(Entity except, double x, double y, double z,
                Holder<net.minecraft.sounds.SoundEvent> sound, net.minecraft.sounds.SoundSource source,
                float volume, float pitch, long seed) {
            if (!measureSlots) return;
            var buffer = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), registryAccess());
            try {
                var packet = new net.minecraft.network.protocol.game.ClientboundSoundPacket(sound,source,x,y,z,volume,pitch,seed);
                net.minecraft.network.protocol.game.ClientboundSoundPacket.STREAM_CODEC.encode(buffer,packet);
                itemPackets.append("sound:").append(io.netty.buffer.ByteBufUtil.hexDump(buffer)).append(';');
            } finally {
                buffer.release();
            }
        }

        @Override
        public void levelEvent(Entity source, int type, BlockPos pos, int data) {
            if (measureSlots) itemPackets.append("level:").append(type).append('/').append(data).append(';');
        }

        @Override
        public boolean setBlock(BlockPos pos, BlockState state, int flags, int recursion) {
            // 官方 `Level.setBlock`：状态没变返回 false（`/setblock` 据此报 `commands.setblock.failed`）。
            // Official `Level.setBlock` returns false when the state does not change, which is
            // what makes `/setblock` report `commands.setblock.failed`.
            BlockState previous = blocks.put(pos.asLong(), state);
            if (previous == null || previous.getBlock() != state.getBlock()) {
                blockEntities.remove(pos.asLong());
            } else if (blockEntities.containsKey(pos.asLong())) {
                blockEntities.get(pos.asLong()).setBlockState(state);
            }
            return state != (previous == null ? flatLayer(pos.getY()) : previous);
        }

        @Override
        protected LevelEntityGetter<Entity> getEntities() {
            return new Tracked(tracked);
        }

        @Override
        public boolean hasChunk(int x, int z) {
            return true;
        }

        @Override
        public net.minecraft.world.flag.FeatureFlagSet enabledFeatures() {
            return FeatureFlags.DEFAULT_FLAGS;
        }

        @Override
        public net.minecraft.world.level.chunk.LevelChunk getChunk(int x, int z) {
            return (net.minecraft.world.level.chunk.LevelChunk) getChunk(x, z,
                    net.minecraft.world.level.chunk.status.ChunkStatus.FULL, false);
        }

        @Override
        public net.minecraft.world.level.chunk.ChunkAccess getChunk(int x, int z,
                net.minecraft.world.level.chunk.status.ChunkStatus status, boolean load) {
            if (chunkCache == null) {
                chunkCache = new it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap<>();
            }
            long key = net.minecraft.world.level.ChunkPos.pack(x, z);
            net.minecraft.world.level.chunk.ChunkAccess cached = chunkCache.get(key);
            if (cached != null) {
                return cached;
            }
            net.minecraft.world.level.chunk.LevelChunk chunk =
                    new net.minecraft.world.level.chunk.LevelChunk(
                            this, new net.minecraft.world.level.ChunkPos(x, z));
            chunk.setFullStatus(() -> net.minecraft.server.level.FullChunkStatus.ENTITY_TICKING);
            chunkCache.put(key, chunk);
            return chunk;
        }

        @Override
        public LevelData getLevelData() {
            if (fixedLevelData == null) {
                fixedLevelData = new FixedLevelData();
            }
            return fixedLevelData;
        }

        /** 假世界是一整片平原，和 Rust 侧的超平坦世界一样。 */
        @Override
        public Holder<net.minecraft.world.level.biome.Biome> getBiome(BlockPos pos) {
            return registryAccess().lookupOrThrow(Registries.BIOME)
                    .getOrThrow(net.minecraft.world.level.biome.Biomes.PLAINS);
        }

        /** 方块存在假世界自己的表里，流体状态从那里的方块状态取。 */
        @Override
        public net.minecraft.world.level.material.FluidState getFluidState(BlockPos pos) {
            return getBlockState(pos).getFluidState();
        }

        @Override
        public boolean areEntitiesLoaded(long chunkKey) {
            return true;
        }

        @Override
        public RandomSource getRandom() {
            return RandomSource.create();
        }

        @Override
        public DifficultyInstance getCurrentDifficultyAt(BlockPos pos) {
            return new DifficultyInstance(Difficulty.NORMAL, 0L, 0L, 0.0F);
        }

        // `location_check` 的 `structures` 要 `level.structureManager()`；Unsafe 分配的
        // 实例那个 final 字段是 null，补一个只依赖 registryAccess 和 getChunk 的即可。
        // `location_check` `structures` needs `level.structureManager()`; the final
        // field is null on the Unsafe-allocated instance, so supply one that only
        // uses registryAccess and getChunk.
        private StructureManager structureManager;

        @Override
        public StructureManager structureManager() {
            if (structureManager == null) {
                structureManager = new StructureManager(this, null, null);
            }
            return structureManager;
        }

        @Override
        public ServerScoreboard getScoreboard() {
            return board;
        }

        /** 强制加载的区块（`/forceload`）：假世界没有票表，记在这里。 */
        it.unimi.dsi.fastutil.longs.LongSet forced;

        @Override
        public it.unimi.dsi.fastutil.longs.LongSet getForceLoadedChunks() {
            if (forced == null) {
                forced = new it.unimi.dsi.fastutil.longs.LongOpenHashSet();
            }
            return forced;
        }

        /** 官方 `ServerLevel.setChunkForced`：集合变了返回真（票表的部分假世界没有）。 */
        @Override
        public boolean setChunkForced(int x, int z, boolean add) {
            long key = net.minecraft.world.level.ChunkPos.pack(x, z);
            return add ? getForceLoadedChunks().add(key) : getForceLoadedChunks().remove(key);
        }

        /** `LivingEntity.isPushable` 会问这一格的实体在不在 tick；假世界里都在。 */
        @Override
        public boolean isPositionEntityTicking(BlockPos pos) {
            return true;
        }
    }

    private static final class Tracked implements LevelEntityGetter<Entity> {
        private final List<Entity> entities;

        Tracked(List<Entity> entities) {
            this.entities = entities;
        }

        @Override
        public Entity get(int id) {
            for (Entity entity : entities) {
                if (entity.getId() == id) {
                    return entity;
                }
            }
            return null;
        }

        @Override
        public Entity get(java.util.UUID id) {
            for (Entity entity : entities) {
                if (entity.getUUID().equals(id)) {
                    return entity;
                }
            }
            return null;
        }

        @Override
        public <U extends Entity> void get(
                net.minecraft.world.level.entity.EntityTypeTest<Entity, U> test,
                AbortableIterationConsumer<U> consumer) {
            for (Entity entity : entities) {
                U cast = test.tryCast(entity);
                if (cast != null && consumer.accept(cast).shouldAbort()) {
                    return;
                }
            }
        }

        @Override
        public void get(net.minecraft.world.phys.AABB box, java.util.function.Consumer<Entity> output) {
            for (Entity entity : entities) {
                if (entity.getBoundingBox().intersects(box)) {
                    output.accept(entity);
                }
            }
        }

        @Override
        public <U extends Entity> void get(
                net.minecraft.world.level.entity.EntityTypeTest<Entity, U> test,
                net.minecraft.world.phys.AABB box,
                AbortableIterationConsumer<U> consumer) {
            for (Entity entity : entities) {
                U cast = test.tryCast(entity);
                if (cast != null && entity.getBoundingBox().intersects(box)
                        && consumer.accept(cast).shouldAbort()) {
                    return;
                }
            }
        }

        @Override
        public Iterable<Entity> getAll() {
            return entities;
        }
    }

    private static net.minecraft.world.level.levelgen.WorldGenSettings sceneWorldgen;

    /** 种子 0 的世界生成设置，只建一次。World generation settings with seed 0, built once. */
    static net.minecraft.world.level.levelgen.WorldGenSettings sceneWorldgen(Official official) {
        if (sceneWorldgen == null) {
            sceneWorldgen = new net.minecraft.world.level.levelgen.WorldGenSettings(
                    new net.minecraft.world.level.levelgen.WorldOptions(0L, true, false),
                    net.minecraft.world.level.levelgen.presets.WorldPresets
                            .createNormalWorldDimensions(official.registries));
        }
        return sceneWorldgen;
    }

    /**
     * 函数对拍的「过一刻」里 `ServerLevel.tickTime` 那一半：游戏时间加一，返回新的时间。
     *
     * The `ServerLevel.tickTime` half of the function oracle's tick: add one to the game
     * time and return the new time.
     */
    static long advanceGameTime(Level level) {
        var data = (FixedLevelData) level.getLevelData();
        data.gameTime++;
        return data.gameTime;
    }

    private static final class FixedLevelData
            implements net.minecraft.world.level.storage.WritableLevelData {
        /**
         * 题目场景里服务器的世界数据：难度跟着它（官方 `ServerLevel` 的 `levelData` 就是
         * `worldData.overworldData()`，`/difficulty` 改的是同一份）。没有时按普通难度。
         *
         * The scene server's world data: the difficulty follows it (vanilla `ServerLevel`'s
         * `levelData` is `worldData.overworldData()`, the same object `/difficulty` changes).
         * Normal difficulty without one.
         */
        net.minecraft.world.level.storage.WorldData world;

        @Override
        public void setSpawn(LevelData.RespawnData respawn) {}

        @Override
        public LevelData.RespawnData getRespawnData() {
            return LevelData.RespawnData.of(Level.OVERWORLD, new BlockPos(8, 0, 8), 0.0F, 0.0F);
        }

        /** 游戏时间：函数对拍的「过一刻」才往前走。 / Game time; only the function oracle's ticks advance it. */
        long gameTime;

        @Override
        public long getGameTime() {
            return gameTime;
        }

        @Override
        public boolean isHardcore() {
            return world != null && world.isHardcore();
        }

        @Override
        public Difficulty getDifficulty() {
            return world != null ? world.getDifficulty() : Difficulty.NORMAL;
        }

        @Override
        public boolean isDifficultyLocked() {
            return world != null && world.isDifficultyLocked();
        }
    }

    static void setStatic(Class<?> owner, String name, Object value) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            field.set(null, value);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static Object field(Object owner, String name, Class<?> type) {
        try {
            Field field = owner.getClass().getDeclaredField(name);
            field.setAccessible(true);
            return type.cast(field.get(owner));
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    static void set(Class<?> owner, Object target, String name, Object value) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            field.set(target, value);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    @SuppressWarnings("unchecked")
    static <T> T allocate(Class<T> type) {
        try {
            return (T) UNSAFE.allocateInstance(type);
        } catch (InstantiationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static Unsafe loadUnsafe() {
        try {
            Field field = Unsafe.class.getDeclaredField("theUnsafe");
            field.setAccessible(true);
            return (Unsafe) field.get(null);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    static String quote(String text) {
        StringBuilder out = new StringBuilder("\"");
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            switch (c) {
                case '"' -> out.append("\\\"");
                case '\\' -> out.append("\\\\");
                case '\n' -> out.append("\\n");
                default -> out.append(c);
            }
        }
        return out.append('"').toString();
    }
}
