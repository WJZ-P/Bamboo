// 命令方块的官方对拍（`ExecuteOracle.java commandblocks`）。
// 在 `ExecuteOracle` 的假服务端上搭一个带邻居更新、方块实体和官方 `LevelTicks` 的假世界，
// 按脚本放方块、用 `/data merge block` 写命令方块、按刻通电，每刻跑官方的计划刻
// （`ServerLevel.tickBlock` → `CommandBlock.tick`），逐刻输出方块、计分板、命令方块字段和
// 比较器读数。Rust 侧 `mc_bamboo_game::replay_command_blocks` 照同一份脚本重放。
//
// The official command block comparison (`ExecuteOracle.java commandblocks`). On top of the
// `ExecuteOracle` fake server it builds a fake level with neighbour updates, block entities
// and the official `LevelTicks`, places blocks from a script, writes command blocks with
// `/data merge block`, powers them on given ticks, runs the official scheduled ticks
// (`ServerLevel.tickBlock` → `CommandBlock.tick`) every tick, and emits blocks, the
// scoreboard, the command block fields and comparator readings per tick. The Rust side
// `mc_bamboo_game::replay_command_blocks` replays the same script.

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap;
import java.io.Writer;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.List;
import net.minecraft.commands.CommandSourceStack;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.network.chat.Component;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.Difficulty;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.BaseCommandBlock;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.EntityBlock;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.entity.CommandBlockEntity;
import net.minecraft.world.level.block.entity.ComparatorBlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.material.Fluid;
import net.minecraft.world.level.storage.LevelData;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.scores.ScoreHolder;
import net.minecraft.world.ticks.LevelChunkTicks;
import net.minecraft.world.ticks.LevelTicks;
import net.minecraft.world.ticks.ScheduledTick;

/** 命令方块场景，见文件头。 / Command block scenes, see the file header. */
final class CommandBlockCases {
    /** 官方 `MinecraftServer` 每刻最多跑的计划刻数。 */
    private static final int MAX_TICKS_PER_TICK = 65536;
    private static final Method TICK_BLOCK = privateMethod(ServerLevel.class, "tickBlock", BlockPos.class, Block.class);

    /**
     * 一道题。`script` 用 ` ;; ` 隔开：普通的一段在第 0 刻之前跑，`@N 命令` 在第 N 刻的
     * 计划刻之前跑（和玩家在那一刻发的命令一样，时钟还没走）。三组坐标是逐刻采样的位置。
     *
     * One case. `script` is split on ` ;; `: a plain part runs before tick 0, `@N command`
     * runs before the scheduled ticks of tick N (like a player's command that tick, before the
     * clock moves). The three position lists are sampled every tick.
     */
    record Case(String name, int ticks, String script, int[][] commandBlocks, int[][] blocks,
            int[][] comparators) {
    }

    private static final int[][] NONE = {};

    static final Case[] CASES = {
        // 红石块激活脉冲方块执行 setblock；一直通电不再跑，断电再通电又跑一次。
        new Case("impulse_setblock", 12,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"setblock 4 -60 16 stone\"}"
                        + " ;; setblock 3 -60 12 comparator[facing=west]"
                        + " ;; @2 setblock 1 -60 12 redstone_block"
                        + " ;; @6 setblock 1 -60 12 air"
                        + " ;; @7 setblock 4 -60 16 air"
                        + " ;; @8 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}}, new int[][] {{4, -60, 16}, {3, -60, 12}},
                new int[][] {{3, -60, 12}}),
        // 三格连锁，中间条件型，前一格成功。
        new Case("chain_conditional_success", 3,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; setblock 3 -60 12 chain_command_block[facing=east,conditional=true]"
                        + " ;; setblock 4 -60 12 chain_command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"scoreboard players add #total result 1\"}"
                        + " ;; data merge block 3 -60 12 {Command:\"scoreboard players add #total result 10\",auto:1b}"
                        + " ;; data merge block 4 -60 12 {Command:\"scoreboard players add #total result 100\",auto:1b}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}, {3, -60, 12}, {4, -60, 12}}, NONE, NONE),
        // 同上，前一格失败。
        new Case("chain_conditional_failure", 3,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; setblock 3 -60 12 chain_command_block[facing=east,conditional=true]"
                        + " ;; setblock 4 -60 12 chain_command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"scoreboard players get #missing result\"}"
                        + " ;; data merge block 3 -60 12 {Command:\"scoreboard players add #total result 10\",auto:1b}"
                        + " ;; data merge block 4 -60 12 {Command:\"scoreboard players add #total result 100\",auto:1b}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}, {3, -60, 12}, {4, -60, 12}}, NONE, NONE),
        // 循环方块通电时每刻加一，断电后排着的那一刻还跑。
        new Case("repeating_powered", 8,
                "setblock 2 -60 12 repeating_command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"scoreboard players add #total result 1\"}"
                        + " ;; @1 setblock 1 -60 12 redstone_block"
                        + " ;; @5 setblock 1 -60 12 air",
                new int[][] {{2, -60, 12}}, NONE, NONE),
        // 自动的循环方块：`/data merge` 里的 `setAutomatic` 排第一刻；关掉自动后停下。
        new Case("repeating_auto", 7,
                "setblock 2 -60 12 repeating_command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"scoreboard players add #total result 1\",auto:1b}"
                        + " ;; @4 data merge block 2 -60 12 {auto:0b}",
                new int[][] {{2, -60, 12}}, NONE, NONE),
        // 条件型的循环方块看身后的脉冲方块。
        new Case("repeating_conditional", 5,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; setblock 3 -60 12 repeating_command_block[facing=east,conditional=true]"
                        + " ;; data merge block 2 -60 12 {Command:\"scoreboard players add #total result 1\"}"
                        + " ;; data merge block 3 -60 12 {Command:\"scoreboard players add #total result 10\",auto:1b}"
                        + " ;; @2 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}, {3, -60, 12}}, NONE, NONE),
        // 连锁长度超过上限。
        new Case("chain_too_long", 2,
                "gamerule max_command_sequence_length 2"
                        + " ;; setblock 2 -60 12 command_block[facing=east]"
                        + " ;; setblock 3 -60 12 chain_command_block[facing=east]"
                        + " ;; setblock 4 -60 12 chain_command_block[facing=east]"
                        + " ;; setblock 5 -60 12 chain_command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"scoreboard players add #total result 1\"}"
                        + " ;; data merge block 3 -60 12 {Command:\"scoreboard players add #total result 10\",auto:1b}"
                        + " ;; data merge block 4 -60 12 {Command:\"scoreboard players add #total result 100\",auto:1b}"
                        + " ;; data merge block 5 -60 12 {Command:\"scoreboard players add #total result 1000\",auto:1b}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}, {3, -60, 12}, {4, -60, 12}, {5, -60, 12}}, NONE, NONE),
        // 连锁绕回来：同一刻里跑过的那一格不再跑。
        new Case("chain_loop_once", 2,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; setblock 3 -60 12 chain_command_block[facing=south]"
                        + " ;; setblock 3 -60 13 chain_command_block[facing=east]"
                        + " ;; setblock 4 -60 13 chain_command_block[facing=north]"
                        + " ;; setblock 4 -60 12 chain_command_block[facing=west]"
                        + " ;; data merge block 3 -60 12 {Command:\"scoreboard players add #total result 1\",auto:1b}"
                        + " ;; data merge block 3 -60 13 {Command:\"scoreboard players add #total result 10\",auto:1b}"
                        + " ;; data merge block 4 -60 13 {Command:\"scoreboard players add #total result 100\",auto:1b}"
                        + " ;; data merge block 4 -60 12 {Command:\"scoreboard players add #total result 1000\",auto:1b}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}, {3, -60, 12}, {3, -60, 13}, {4, -60, 13}, {4, -60, 12}}, NONE,
                NONE),
        // 不记 `LastExecution` 时绕回来的连锁一直跑到长度上限。
        new Case("chain_loop_without_last_execution", 2,
                "gamerule max_command_sequence_length 10"
                        + " ;; setblock 2 -60 12 command_block[facing=east]"
                        + " ;; setblock 3 -60 12 chain_command_block[facing=south]"
                        + " ;; setblock 3 -60 13 chain_command_block[facing=east]"
                        + " ;; setblock 4 -60 13 chain_command_block[facing=north]"
                        + " ;; setblock 4 -60 12 chain_command_block[facing=west]"
                        + " ;; data merge block 3 -60 12 {Command:\"scoreboard players add #total result 1\",auto:1b,UpdateLastExecution:0b}"
                        + " ;; data merge block 3 -60 13 {Command:\"scoreboard players add #total result 10\",auto:1b,UpdateLastExecution:0b}"
                        + " ;; data merge block 4 -60 13 {Command:\"scoreboard players add #total result 100\",auto:1b,UpdateLastExecution:0b}"
                        + " ;; data merge block 4 -60 12 {Command:\"scoreboard players add #total result 1000\",auto:1b,UpdateLastExecution:0b}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{3, -60, 12}, {3, -60, 13}, {4, -60, 13}, {4, -60, 12}}, NONE, NONE),
        // `/setblock` 放下的连锁方块是自动的（`newBlockEntity` 里 `setAutomatic(true)`）。
        new Case("chain_fresh_is_automatic", 2,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; setblock 3 -60 12 chain_command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"scoreboard players add #total result 1\"}"
                        + " ;; data merge block 3 -60 12 {Command:\"scoreboard players add #total result 10\"}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}, {3, -60, 12}}, NONE, NONE),
        // 不是自动也没通电的连锁方块不跑；给它通电以后跟着跑。
        new Case("chain_needs_power", 4,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; setblock 3 -60 12 chain_command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"scoreboard players add #total result 1\"}"
                        + " ;; data merge block 3 -60 12 {Command:\"scoreboard players add #total result 10\",auto:0b}"
                        + " ;; @1 setblock 1 -60 12 redstone_block"
                        + " ;; @2 setblock 3 -60 13 redstone_block"
                        + " ;; @3 setblock 1 -60 12 air"
                        + " ;; @4 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}, {3, -60, 12}}, NONE, NONE),
        // 成功的分支数进 `SuccessCount` 和比较器；改成会失败的命令后重新通电，读数回到 0。
        new Case("failed_command_comparator", 12,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; setblock 3 -60 12 comparator[facing=west]"
                        + " ;; data merge block 2 -60 12 {Command:\"execute as @e[type=cow] run scoreboard players add #total result 1\"}"
                        + " ;; @1 setblock 2 -60 11 redstone_block"
                        + " ;; @5 data merge block 2 -60 12 {Command:\"scoreboard players get #missing result\"}"
                        + " ;; @6 setblock 2 -60 11 air"
                        + " ;; @7 setblock 2 -60 11 redstone_block",
                new int[][] {{2, -60, 12}}, new int[][] {{3, -60, 12}}, new int[][] {{3, -60, 12}}),
        // 每个成功分支立即更新命令方块，第二次读取会看见第一次的回调。
        // The second branch observes the first branch's callback on the block.
        new Case("read_own_success", 3,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {SuccessCount:7,Command:\"execute as @e[type=cow] store result score #total result run data get block 2 -60 12 SuccessCount\"}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}}, NONE, NONE),
        new Case("read_own_output", 3,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"execute as @e[type=cow] run data merge block 2 -60 12 {LastOutput:'seed'}\"}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}}, NONE, NONE),
        // 同一刻到期的两个命令方块：前一个把后一个拆了，后一个就不跑（命令当场执行）。
        new Case("same_tick_removal", 2,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; setblock 2 -60 14 command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"setblock 2 -60 14 air\"}"
                        + " ;; data merge block 2 -60 14 {Command:\"scoreboard players add #total result 1\"}"
                        + " ;; @1 setblock 2 -60 13 redstone_block",
                new int[][] {{2, -60, 12}}, new int[][] {{2, -60, 14}}, NONE),
        // 同一刻里排在命令方块后面的计划刻读得到命令的改动：同一个包阶段里先给命令方块通电、
        // 再让仙人掌旁边多一块石头（仙人掌排 1 刻后检查能不能活），命令把石头拆掉，仙人掌的刻
        // 在同一刻里跑在后面，看到石头已经没了，活下来。
        new Case("same_tick_later_tick_sees_command", 2,
                "setblock 6 -61 12 sand"
                        + " ;; setblock 6 -60 12 cactus"
                        + " ;; setblock 2 -60 12 command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"setblock 7 -60 12 air\"}"
                        + " ;; @1 setblock 1 -60 12 redstone_block"
                        + " ;; @1 setblock 7 -60 12 stone",
                new int[][] {{2, -60, 12}}, new int[][] {{6, -60, 12}, {7, -60, 12}}, NONE),
        // `Searge` 彩蛋。
        new Case("searge", 2,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"Searge\"}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}}, NONE, NONE),
        // 不跟踪输出：没有 `LastOutput`。
        new Case("untracked_output", 2,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"setblock 4 -60 16 stone\",TrackOutput:0b}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}}, new int[][] {{4, -60, 16}}, NONE),
        // `command_blocks_work` 关掉时不跑，`SuccessCount` 清零，`LastExecution` 照记。
        new Case("command_blocks_disabled", 2,
                "gamerule command_blocks_work false"
                        + " ;; setblock 2 -60 12 command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"setblock 4 -60 16 stone\",SuccessCount:3}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}}, new int[][] {{4, -60, 16}}, NONE),
        // `/say` 没有发给来源的反馈，`LastOutput` 是空的。
        new Case("say", 2,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"say hi\"}"
                        + " ;; @1 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}}, NONE, NONE),
        // 不是命令方块也一样：`/data merge block` 改箱子，`BlockDataAccessor.setData` 的
        // `setChanged` 通知比较器，两刻后读数变成 1；再清空，读数回到 0。
        // Not only command blocks: `/data merge block` on a chest, and the `setChanged` of
        // `BlockDataAccessor.setData` notifies the comparator, which reads 1 two ticks later;
        // emptying it brings the reading back to 0.
        new Case("data_merge_chest_comparator", 8,
                "setblock 2 -60 12 chest"
                        + " ;; setblock 3 -60 12 comparator[facing=west]"
                        + " ;; @2 data merge block 2 -60 12 {Items:[{Slot:0b,id:\"minecraft:stone\",count:64}]}"
                        + " ;; @5 data merge block 2 -60 12 {Items:[]}",
                NONE, new int[][] {{3, -60, 12}}, new int[][] {{3, -60, 12}}),
        // `/clone` 放好方块后给新实体 `loadCustomOnly`：自动、没通电的脉冲方块排第一刻，条件型看
        // 身后（已经复制过去、`SuccessCount` 是 1 的那一格），带着 `powered` 的不排。
        // `/clone` runs `loadCustomOnly` on each new entity after placing the blocks: an
        // automatic, unpowered impulse block schedules its first tick, a conditional one looks
        // behind (the already copied cell with `SuccessCount` 1), and a powered one does not.
        new Case("clone_automatic", 7,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; setblock 3 -60 12 command_block[facing=east,conditional=true]"
                        + " ;; setblock 4 -60 12 command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"scoreboard players add #total result 1\",auto:1b}"
                        + " ;; data merge block 3 -60 12 {Command:\"scoreboard players add #total result 10\",auto:1b}"
                        + " ;; data merge block 4 -60 12 {Command:\"scoreboard players add #total result 100\",powered:1b,auto:1b}"
                        + " ;; @3 clone 2 -60 12 4 -60 12 2 -60 14",
                new int[][] {{2, -60, 12}, {3, -60, 12}, {4, -60, 12}, {2, -60, 14}, {3, -60, 14}, {4, -60, 14}},
                NONE, NONE),
        // `clone … move` 清空源区时写空气带邻居更新：旁边的命令方块断电（`powered` 变假），
        // 之后再通电又跑一次。
        // `clone … move` writes air with neighbour updates while clearing the source: the
        // command block next to it loses power (`powered` turns false) and runs again when
        // powered anew.
        new Case("clone_move_neighbor", 8,
                "setblock 2 -60 12 command_block[facing=east]"
                        + " ;; data merge block 2 -60 12 {Command:\"scoreboard players add #total result 1\"}"
                        + " ;; @1 setblock 3 -60 12 redstone_block"
                        + " ;; @3 clone 3 -60 12 3 -60 12 3 -60 15 replace move"
                        + " ;; @5 setblock 1 -60 12 redstone_block",
                new int[][] {{2, -60, 12}},
                new int[][] {{1, -60, 12}, {3, -60, 12}, {3, -60, 15}}, NONE),
        // 同样的邻居更新让比较器重读身后的箱子：读数不变，不会掉成 0。
        // The same neighbour update makes a comparator read the chest behind it again: the
        // reading stays and does not drop to 0.
        new Case("clone_move_comparator", 7,
                "setblock 5 -60 12 chest"
                        + " ;; data merge block 5 -60 12 {Items:[{Slot:0b,id:\"minecraft:stone\",count:64}]}"
                        + " ;; setblock 4 -60 12 comparator[facing=west]"
                        + " ;; setblock 3 -60 12 stone"
                        + " ;; @3 clone 3 -60 12 3 -60 12 3 -60 15 replace move",
                NONE, new int[][] {{3, -60, 12}, {3, -60, 15}}, new int[][] {{4, -60, 12}}),
    };

    static void run(Writer out, ExecuteOracle.Official official) throws Exception {
        if (System.getenv("EXECUTE_ORACLE_TRACE") != null) {
            // 和 `ExecuteOracle` 一样：只用来查假世界缺什么，开着时输出多一行，对拍结果不作数。
            // As in `ExecuteOracle`: only for finding what the fake world lacks; the extra
            // output makes the comparison meaningless while it is on.
            ExecuteOracle.setStatic(net.minecraft.SharedConstants.class, "IS_RUNNING_IN_IDE", true);
        }
        for (Case c : CASES) {
            emit(out, official, c);
        }
    }

    private static void emit(Writer out, ExecuteOracle.Official official, Case c) throws Exception {
        ExecuteOracle.set(ExecuteOracle.FakeServer.class, official.server, "rules",
                new GameRules(FeatureFlags.DEFAULT_FLAGS));
        CommandLevel level = ExecuteOracle.allocate(CommandLevel.class);
        level.init();
        var scene = new ExecuteOracle.Scene(official, false, level,
                ExecuteOracle.allocate(ExecuteOracle.FakeChunkCache.class));
        // `/say` 的 `PlayerList.broadcastChatMessage` 先 `server.logChatMessage`；Unsafe 分配的名单没有服务端。
        // `/say`'s `PlayerList.broadcastChatMessage` starts with `server.logChatMessage`; the
        // Unsafe-allocated list has no server.
        ExecuteOracle.set(net.minecraft.server.players.PlayerList.class, official.server.getPlayerList(),
                "server", official.server);
        ExecuteOracle.set(ServerLevel.class, level, "blockTicks", level.blockTicks);
        ExecuteOracle.set(ServerLevel.class, level, "fluidTicks", level.fluidTicks);
        String[] parts = c.script().split(" ;; ");
        JsonArray samples = new JsonArray();
        for (int tick = 0; tick <= c.ticks(); tick++) {
            for (String part : parts) {
                int at = 0;
                String command = part;
                if (part.startsWith("@")) {
                    int space = part.indexOf(' ');
                    at = Integer.parseInt(part.substring(1, space));
                    command = part.substring(space + 1);
                }
                if (at == tick) {
                    perform(official, scene.source, command);
                }
            }
            if (tick > 0) {
                level.data.gameTime++;
                ExecuteOracle.set(ServerLevel.class, level, "handlingTick", true);
                level.blockTicks.tick(level.getGameTime(), MAX_TICKS_PER_TICK, level::tickBlock);
                level.fluidTicks.tick(level.getGameTime(), MAX_TICKS_PER_TICK, (pos, fluid) -> {
                });
                ExecuteOracle.set(ServerLevel.class, level, "handlingTick", false);
            }
            samples.add(sample(level, scene, c));
        }
        JsonObject line = new JsonObject();
        line.addProperty("type", "command_block_case");
        line.addProperty("name", c.name());
        line.addProperty("script", c.script());
        line.addProperty("ticks", c.ticks());
        line.add("command_blocks", positions(c.commandBlocks()));
        line.add("blocks", positions(c.blocks()));
        line.add("comparators", positions(c.comparators()));
        line.add("samples", samples);
        out.write(line.toString());
        out.write('\n');
    }

    private static void perform(ExecuteOracle.Official official, CommandSourceStack source, String command) {
        official.commands.performCommand(official.commands.getDispatcher().parse(command, source), command);
    }

    private static JsonObject sample(CommandLevel level, ExecuteOracle.Scene scene, Case c) {
        JsonObject sample = new JsonObject();
        JsonArray blocks = new JsonArray();
        for (int[] at : c.blocks()) {
            blocks.add(Block.getId(level.getBlockState(pos(at))));
        }
        sample.add("blocks", blocks);
        var info = scene.board.getPlayerScoreInfo(ScoreHolder.forNameOnly("#total"),
                scene.board.getObjective("result"));
        sample.addProperty("score", info == null ? 0 : info.value());
        JsonArray commandBlocks = new JsonArray();
        for (int[] at : c.commandBlocks()) {
            if (!(level.getBlockEntity(pos(at)) instanceof CommandBlockEntity entity)) {
                commandBlocks.add(com.google.gson.JsonNull.INSTANCE);
                continue;
            }
            BaseCommandBlock base = entity.getCommandBlock();
            JsonObject fields = new JsonObject();
            fields.addProperty("success", base.getSuccessCount());
            Component output = (Component) read(BaseCommandBlock.class, base, "lastOutput");
            fields.addProperty("output", output == null ? "" : stripTime(ExecuteOracle.decompose(output)));
            fields.addProperty("powered", entity.isPowered());
            fields.addProperty("condition_met", entity.wasConditionMet());
            fields.addProperty("auto", entity.isAutomatic());
            fields.addProperty("last_execution", (long) read(BaseCommandBlock.class, base, "lastExecution"));
            commandBlocks.add(fields);
        }
        sample.add("command_blocks", commandBlocks);
        JsonArray comparators = new JsonArray();
        for (int[] at : c.comparators()) {
            comparators.add(level.getBlockEntity(pos(at)) instanceof ComparatorBlockEntity comparator
                    ? comparator.getOutputSignal()
                    : -1);
        }
        sample.add("comparators", comparators);
        return sample;
    }

    /** `[HH:mm:ss] ` 前缀换成固定的 `[TT:TT:TT] `，两边的时钟不一样。 */
    static String stripTime(String decomposed) {
        String prefix = "L[[";
        if (decomposed.startsWith(prefix) && decomposed.length() >= prefix.length() + 8
                && decomposed.charAt(prefix.length() + 2) == ':'
                && decomposed.charAt(prefix.length() + 5) == ':') {
            return prefix + "TT:TT:TT" + decomposed.substring(prefix.length() + 8);
        }
        return decomposed;
    }

    private static JsonArray positions(int[][] positions) {
        JsonArray out = new JsonArray();
        for (int[] at : positions) {
            JsonArray pos = new JsonArray();
            for (int value : at) {
                pos.add(value);
            }
            out.add(pos);
        }
        return out;
    }

    private static BlockPos pos(int[] at) {
        return new BlockPos(at[0], at[1], at[2]);
    }

    private static Object read(Class<?> owner, Object target, String name) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            return field.get(target);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static Method privateMethod(Class<?> owner, String name, Class<?>... parameters) {
        try {
            Method method = owner.getDeclaredMethod(name, parameters);
            method.setAccessible(true);
            return method;
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    /** 官方 `LevelTicks`，区块的容器在第一次排刻时才建，哪里都排得进去。 */
    static final class OnDemandTicks<T> extends LevelTicks<T> {
        private final Long2ObjectOpenHashMap<LevelChunkTicks<T>> containers = new Long2ObjectOpenHashMap<>();

        OnDemandTicks() {
            super(chunk -> true);
        }

        @Override
        public void schedule(ScheduledTick<T> tick) {
            containers.computeIfAbsent(ChunkPos.pack(tick.pos()), key -> {
                LevelChunkTicks<T> container = new LevelChunkTicks<>();
                addContainer(ChunkPos.unpack(key), container);
                return container;
            });
            super.schedule(tick);
        }
    }

    /** 时间可以往前走的 `LevelData`（`ServerLevel.tickTime` 里的 `setGameTime(gameTime + 1)`）。 */
    static final class TickingLevelData implements LevelData {
        long gameTime;

        @Override
        public LevelData.RespawnData getRespawnData() {
            return LevelData.RespawnData.of(Level.OVERWORLD, new BlockPos(8, 0, 8), 0.0F, 0.0F);
        }

        @Override
        public long getGameTime() {
            return gameTime;
        }

        @Override
        public boolean isHardcore() {
            return false;
        }

        @Override
        public Difficulty getDifficulty() {
            return Difficulty.NORMAL;
        }

        @Override
        public boolean isDifficultyLocked() {
            return false;
        }
    }

    /**
     * `ExecuteOracle` 的假世界再加上 `Level.setBlock` / `LevelChunk.setBlockState`（去掉光照、高度图和区块段）、
     * 方块实体表和官方计划刻队列。Unsafe 分配，字段在 {@link #init} 里建。
     *
     * The `ExecuteOracle` fake level plus `Level.setBlock` / `LevelChunk.setBlockState` (without
     * light, heightmaps and sections), a block entity table and the official tick queues.
     * Unsafe-allocated; fields are built in {@link #init}.
     */
    static final class CommandLevel extends ExecuteOracle.FakeLevel {
        Long2ObjectOpenHashMap<BlockEntity> blockEntities;
        OnDemandTicks<Block> blockTicks;
        OnDemandTicks<Fluid> fluidTicks;
        TickingLevelData data;

        CommandLevel() {
            super();
        }

        void init() {
            blockEntities = new Long2ObjectOpenHashMap<>();
            blockTicks = new OnDemandTicks<>();
            fluidTicks = new OnDemandTicks<>();
            data = new TickingLevelData();
        }

        /** `ServerLevel.tickBlock`：到期时这一格还是那个方块才跑。 */
        void tickBlock(BlockPos pos, Block block) {
            try {
                TICK_BLOCK.invoke(this, pos, block);
            } catch (InvocationTargetException error) {
                if (error.getCause() instanceof RuntimeException runtime) {
                    throw runtime;
                }
                throw new IllegalStateException(error.getCause());
            } catch (IllegalAccessException error) {
                throw new IllegalStateException(error);
            }
        }

        @Override
        public LevelData getLevelData() {
            return data;
        }

        @Override
        public LevelTicks<Block> getBlockTicks() {
            return blockTicks;
        }

        @Override
        public LevelTicks<Fluid> getFluidTicks() {
            return fluidTicks;
        }

        /** `Level.setBlock`。 */
        @Override
        public boolean setBlock(BlockPos pos, BlockState state, int flags, int recursion) {
            if (!isInValidBounds(pos)) {
                return false;
            }
            Block block = state.getBlock();
            BlockState oldState = setBlockInChunk(pos, state, flags);
            if (oldState == null) {
                return false;
            }
            if (getBlockState(pos) == state) {
                if ((flags & 1) != 0) {
                    updateNeighborsAt(pos, oldState.getBlock());
                    if (state.hasAnalogOutputSignal()) {
                        updateNeighbourForOutputSignal(pos, block);
                    }
                }
                if ((flags & 16) == 0 && recursion > 0) {
                    int neighbourFlags = flags & -34;
                    oldState.updateIndirectNeighbourShapes(this, pos, neighbourFlags, recursion - 1);
                    state.updateNeighbourShapes(this, pos, neighbourFlags, recursion - 1);
                    state.updateIndirectNeighbourShapes(this, pos, neighbourFlags, recursion - 1);
                }
            }
            return true;
        }

        /** `LevelChunk.setBlockState`，去掉光照、高度图和区块段。 */
        private BlockState setBlockInChunk(BlockPos pos, BlockState state, int flags) {
            BlockState oldState = getBlockState(pos);
            if (oldState == state) {
                return null;
            }
            blocks.put(pos.asLong(), state);
            Block newBlock = state.getBlock();
            boolean blockChanged = !oldState.is(newBlock);
            boolean movedByPiston = (flags & 64) != 0;
            boolean sideEffects = (flags & 256) == 0;
            if (blockChanged && oldState.hasBlockEntity() && !state.shouldChangedStateKeepBlockEntity(oldState)) {
                if (sideEffects) {
                    BlockEntity entity = getBlockEntity(pos);
                    if (entity != null) {
                        entity.preRemoveSideEffects(pos, oldState);
                    }
                }
                removeBlockEntity(pos);
            }
            if (blockChanged && ((flags & 1) != 0 || movedByPiston)) {
                oldState.affectNeighborsAfterRemoval(this, pos, movedByPiston);
            }
            if (!getBlockState(pos).is(newBlock)) {
                return null;
            }
            if ((flags & 512) == 0) {
                state.onPlace(this, pos, oldState, movedByPiston);
            }
            if (state.hasBlockEntity() && getBlockState(pos).is(newBlock)) {
                BlockEntity entity = existing(pos);
                if (entity != null && !entity.isValidBlockState(state)) {
                    removeBlockEntity(pos);
                    entity = null;
                }
                if (entity == null) {
                    entity = ((EntityBlock) newBlock).newBlockEntity(pos.immutable(), state);
                    if (entity != null) {
                        setBlockEntity(entity);
                    }
                } else {
                    entity.setBlockState(state);
                }
            }
            return oldState;
        }

        private BlockEntity existing(BlockPos pos) {
            BlockEntity entity = blockEntities.get(pos.asLong());
            if (entity != null && entity.isRemoved()) {
                blockEntities.remove(pos.asLong());
                return null;
            }
            return entity;
        }

        /** `Level.getBlockEntity`（`IMMEDIATE`）：没有时按当前状态建一个。 */
        @Override
        public BlockEntity getBlockEntity(BlockPos pos) {
            if (!isInValidBounds(pos)) {
                return null;
            }
            BlockEntity entity = existing(pos);
            if (entity != null) {
                return entity;
            }
            BlockState state = getBlockState(pos);
            if (!state.hasBlockEntity()) {
                return null;
            }
            entity = ((EntityBlock) state.getBlock()).newBlockEntity(pos.immutable(), state);
            if (entity != null) {
                setBlockEntity(entity);
            }
            return entity;
        }

        @Override
        public void setBlockEntity(BlockEntity entity) {
            BlockPos pos = entity.getBlockPos();
            BlockState state = getBlockState(pos);
            if (!state.hasBlockEntity()) {
                return;
            }
            if (state != entity.getBlockState()) {
                if (!entity.getType().isValid(state)) {
                    return;
                }
                entity.setBlockState(state);
            }
            entity.setLevel(this);
            entity.clearRemoved();
            BlockEntity previous = blockEntities.put(pos.asLong(), entity);
            if (previous != null && previous != entity) {
                previous.setRemoved();
            }
        }

        @Override
        public void removeBlockEntity(BlockPos pos) {
            BlockEntity removed = blockEntities.remove(pos.asLong());
            if (removed != null) {
                removed.setRemoved();
            }
        }

        @Override
        public void blockEntityChanged(BlockPos pos) {
        }

        @Override
        public void sendBlockUpdated(BlockPos pos, BlockState old, BlockState current, int flags) {
        }

        @Override
        public void updatePOIOnBlockStateChange(BlockPos pos, BlockState oldState, BlockState newState) {
        }

        @Override
        public void gameEvent(Holder<GameEvent> event, Vec3 position, GameEvent.Context context) {
        }

        @Override
        public void levelEvent(Entity source, int type, BlockPos pos, int data) {
        }
    }
}
