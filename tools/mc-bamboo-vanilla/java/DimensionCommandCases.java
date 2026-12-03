// 三个维度的命令对拍（`ExecuteOracle.java` 的缺省模式里跑，行类型 `dimension_case`）。
// 在 `ExecuteOracle` 的假服务端上再搭下界、末地两个假世界（`getAllLevels()` 按 主世界、下界、
// 末地 的顺序），下界里放一头牛，用官方 `Commands.performCommand` 以主世界的玩家为来源跑整条
// 命令，输出三个维度里几个格子是不是石头、三头牛还活着没有、下界有几头牛、两个维度的强制
// 加载区块数、计分板和反馈的哈希。Rust 侧 `mc_bamboo_game::replay_dimension_command` 照同样的
// 场景重放。
//
// Commands across the three dimensions (run in `ExecuteOracle.java`'s default mode, as
// `dimension_case` lines). On top of the `ExecuteOracle` fake server it adds a fake nether
// and end (`getAllLevels()` lists overworld, nether, end), puts a cow in the nether, runs each
// command through the official `Commands.performCommand` with the overworld player as the
// source, and emits whether a few cells in each dimension are stone, which cows are alive, how
// many cows the nether holds, the force-loaded chunk counts of two dimensions, the scoreboard
// and a hash of the feedback. The Rust side `mc_bamboo_game::replay_dimension_command` replays
// the same scene.

import it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap;
import java.io.Writer;
import java.util.ArrayList;
import java.util.List;
import net.minecraft.commands.CommandSourceStack;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.animal.cow.Cow;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.scores.ScoreHolder;

/** 三维度题，见文件头。 / The three-dimension cases, see the file header. */
final class DimensionCommandCases {
    /** 和 Rust 侧 `execute_oracle::DIMENSION_SCENARIOS` 同一份。 / Same list as the Rust side. */
    static final String[] CASES = {
        "execute in minecraft:the_nether run waypoint modify @s color red ;; execute in minecraft:the_nether store result score #total result run waypoint list",
        "execute in minecraft:the_nether run setblock 4 64 6 stone",
        "execute in minecraft:the_end run setblock 4 64 6 stone",
        "execute in minecraft:the_nether run setblock 4 -60 6 stone",
        "execute in minecraft:the_nether if dimension minecraft:the_nether run setblock 4 64 6 stone",
        "execute in minecraft:the_nether unless dimension minecraft:overworld run setblock 4 64 6 stone",
        "execute as @e[type=cow] at @s run setblock ~ ~1 ~ stone",
        "execute as @e[type=cow,limit=2] at @s run setblock ~ ~1 ~ stone",
        "execute as @e[type=cow,sort=furthest,limit=1] at @s run setblock ~ ~1 ~ stone",
        "execute in minecraft:the_nether positioned 2 64 2 as @e[type=cow,sort=nearest,limit=1] at @s run setblock ~ ~1 ~ stone",
        "execute in minecraft:the_nether if entity @e[type=cow,distance=..1000] run setblock 4 64 6 stone",
        "execute in minecraft:the_nether store result score #total result if entity @e[type=cow]",
        "execute in minecraft:the_nether store result score #total result if entity @e[type=cow,distance=..1000]",
        "execute store result score #total result if entity @e[type=cow,distance=..1000]",
        "execute at @e[type=cow,sort=furthest,limit=1] if dimension minecraft:the_nether run setblock 4 64 6 stone",
        "execute as @e[type=cow,sort=furthest,limit=1] if dimension minecraft:the_nether run setblock 4 64 6 stone",
        "execute in minecraft:the_nether run summon minecraft:cow 1 64 1",
        "execute in minecraft:the_nether run forceload add 0 0",
        "execute in minecraft:the_nether run forceload add 0 0 ;; forceload query 0 0",
        "execute in minecraft:the_nether run forceload add 0 0 ;; execute in minecraft:the_nether run forceload query 0 0",
        "execute in minecraft:the_nether run forceload add 0 0 ;; execute in minecraft:the_nether run forceload query",
        "execute in minecraft:the_nether run setblock 2 64 2 stone ;; clone from minecraft:the_nether 2 64 2 2 64 2 to minecraft:overworld 4 -60 6",
        "execute in minecraft:the_nether run setblock 2 64 2 stone ;; clone from minecraft:the_nether 2 64 2 2 64 2 4 -60 6",
        "setblock 4 -60 6 stone ;; clone 4 -60 6 4 -60 6 to minecraft:the_nether 4 64 6",
        "execute in minecraft:the_nether run clone 2 64 2 2 64 2 to minecraft:the_end 4 64 6",
        "execute in minecraft:the_nether run time query time",
    };

    private DimensionCommandCases() {}

    static void run(Writer out, ExecuteOracle.Official official) throws Exception {
        for (String line : CASES) {
            emit(out, official, line);
        }
        official.server.levels = null;
    }

    /** 一份和 `Scene` 里的主世界同样搭法的假世界，换成别的维度。 */
    static ExecuteOracle.FakeLevel level(ExecuteOracle.Official official,
            ExecuteOracle.Scene scene, ResourceKey<Level> key, Holder<DimensionType> type)
            throws Exception {
        ExecuteOracle.FakeLevel level = ExecuteOracle.allocate(ExecuteOracle.FakeLevel.class);
        ExecuteOracle.FakeChunkCache cache =
                ExecuteOracle.allocate(ExecuteOracle.FakeChunkCache.class);
        level.blocks = new Long2ObjectOpenHashMap<>();
        level.blockEntities = new Long2ObjectOpenHashMap<>();
        level.initEntities(new ArrayList<>());
        level.nextId = 1;
        ExecuteOracle.set(Level.class, level, "dimensionTypeRegistration", type);
        ExecuteOracle.set(Level.class, level, "dimension", key);
        ExecuteOracle.set(Level.class, level, "registryAccess", official.registries);
        ExecuteOracle.set(Level.class, level, "palettedContainerFactory",
                PalettedContainerFactory.create(official.registries));
        ExecuteOracle.set(Level.class, level, "thread", Thread.currentThread());
        ExecuteOracle.set(Level.class, level, "random", net.minecraft.util.RandomSource.create(1L));
        ExecuteOracle.set(Level.class, level, "soundSeedGenerator",
                net.minecraft.util.RandomSource.create(1L));
        ExecuteOracle.set(Level.class, level, "neighborUpdater",
                new net.minecraft.world.level.redstone.CollectingNeighborUpdater(level, 1_000_000));
        ExecuteOracle.set(ServerLevel.class, level, "server", official.server);
        ExecuteOracle.set(ServerLevel.class, level, "players", new ArrayList<ServerPlayer>());
        ExecuteOracle.set(ServerLevel.class, level, "blockTicks",
                new net.minecraft.world.ticks.LevelTicks<>(chunk -> true));
        ExecuteOracle.set(ServerLevel.class, level, "fluidTicks",
                new net.minecraft.world.ticks.LevelTicks<>(chunk -> true));
        ExecuteOracle.set(Level.class, level, "damageSources",
                new net.minecraft.world.damagesource.DamageSources(official.registries));
        ExecuteOracle.set(ServerLevel.class, level, "gameEventDispatcher",
                new net.minecraft.world.level.gameevent.GameEventDispatcher(level));
        level.board = scene.board;
        var chunkMap = ExecuteOracle.allocate(net.minecraft.server.level.ChunkMap.class);
        ExecuteOracle.set(net.minecraft.server.level.ChunkMap.class, chunkMap, "entityMap",
                new it.unimi.dsi.fastutil.ints.Int2ObjectOpenHashMap<>());
        cache.owner = level;
        level.chunkSource = cache;
        ExecuteOracle.set(net.minecraft.server.level.ServerChunkCache.class, level.chunkSource,
                "chunkMap", chunkMap);
        ExecuteOracle.set(ServerLevel.class, level, "chunkSource", level.chunkSource);
        return level;
    }

    private static void emit(Writer out, ExecuteOracle.Official official, String line)
            throws Exception {
        ExecuteOracle.set(ExecuteOracle.FakeServer.class, official.server, "rules",
                new GameRules(FeatureFlags.DEFAULT_FLAGS));
        official.server.levels = null;
        ExecuteOracle.Scene scene = new ExecuteOracle.Scene(official, line.contains("waypoint"));
        var list = ExecuteOracle.allocate(net.minecraft.server.dedicated.DedicatedPlayerList.class);
        ExecuteOracle.set(net.minecraft.server.players.PlayerList.class, list, "players",
                new ArrayList<ServerPlayer>(List.of(scene.player)));
        official.server.setPlayerList(list);
        ExecuteOracle.FakeLevel nether = level(official, scene, Level.NETHER, official.nether);
        ExecuteOracle.FakeLevel end = level(official, scene, Level.END, official.end);
        official.server.levels = List.of(scene.level, nether, end);
        if (line.contains("waypoint")) {
            ExecuteOracle.set(ServerLevel.class, nether, "waypointManager", new net.minecraft.server.waypoints.ServerWaypointManager());
            ExecuteOracle.set(net.minecraft.world.entity.LivingEntity.class, scene.player, "locatorBarIcon", new net.minecraft.world.waypoints.Waypoint.Icon());
        }
        Cow cow = new Cow(EntityTypes.COW, nether);
        cow.setId((1 << 24) + 2);
        cow.setPos(2.5, 64.0, 2.5);
        nether.addFreshEntity(cow);
        List<Entity> overworldCows = new ArrayList<>();
        for (Entity entity : scene.tracked) {
            if (entity instanceof Cow) {
                overworldCows.add(entity);
            }
        }

        String[] parts = line.split(" ;; ");
        String command = parts[parts.length - 1];
        CommandSourceStack source = scene.source;
        for (int i = 0; i + 1 < parts.length; i++) {
            try {
                ExecuteOracle.perform(official, source, parts[i]);
            } catch (Throwable ignored) {
            }
        }
        List<String> feedback = new ArrayList<>();
        CommandSourceStack measured = source.withSource(new ExecuteOracle.Recording(feedback));
        try {
            ExecuteOracle.perform(official, measured, command);
        } catch (Throwable error) {
            feedback.add("L[throw:" + error.getClass().getSimpleName() + "]");
        }
        var info = scene.board.getPlayerScoreInfo(ScoreHolder.forNameOnly("#total"),
                scene.board.getObjective("result"));
        int score = info == null ? 0 : info.value();
        int overworldCowStones = stone(scene.level, new BlockPos(2, -59, 2))
                | stone(scene.level, new BlockPos(6, -59, 6)) << 1;
        int netherStones = stone(nether, new BlockPos(4, 64, 6))
                | stone(nether, new BlockPos(2, 65, 2)) << 1
                | stone(nether, new BlockPos(2, 64, 2)) << 2;
        int alive = (overworldCows.get(0).isAlive() ? 1 : 0)
                | (overworldCows.get(1).isAlive() ? 2 : 0)
                | (cow.isAlive() ? 4 : 0);
        int netherCows = 0;
        for (Entity entity : nether.tracked) {
            if (entity instanceof Cow) {
                netherCows++;
            }
        }
        int forced = scene.level.getForceLoadedChunks().size()
                + 100 * nether.getForceLoadedChunks().size();
        out.write("{\"type\":\"dimension_case\",\"input\":" + ExecuteOracle.quote(line)
                + ",\"overworld\":" + stone(scene.level, new BlockPos(4, -60, 6))
                + ",\"overworld_cows\":" + overworldCowStones
                + ",\"nether\":" + netherStones
                + ",\"end\":" + stone(end, new BlockPos(4, 64, 6))
                + ",\"alive\":" + alive
                + ",\"nether_cows\":" + netherCows
                + ",\"forced\":" + forced
                + ",\"score\":" + score
                + ",\"feedback\":" + ExecuteOracle.hash(feedback)
                + "}\n");
        official.server.levels = null;
    }

    private static int stone(ServerLevel level, BlockPos pos) {
        BlockState state = level.getBlockState(pos);
        return state.is(Blocks.STONE) ? 1 : 0;
    }

}
