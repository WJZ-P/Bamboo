import io.netty.buffer.Unpooled;
import it.unimi.dsi.fastutil.ints.Int2ObjectOpenHashMap;
import java.io.BufferedWriter;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.IdentityHashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ForkJoinPool;
import java.util.function.Consumer;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.google.gson.JsonPrimitive;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.Registries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtOps;
import net.minecraft.nbt.Tag;
import net.minecraft.nbt.TagParser;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.game.ClientboundBossEventPacket;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.level.ChunkMap;
import net.minecraft.server.level.FullChunkStatus;
import net.minecraft.server.level.ServerBossEvent;
import net.minecraft.server.level.ServerChunkCache;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.level.TicketType;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.AbortableIterationConsumer;
import net.minecraft.util.RandomSource;
import net.minecraft.world.damagesource.DamageSources;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.boss.enderdragon.EndCrystal;
import net.minecraft.world.entity.boss.enderdragon.EnderDragon;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.entity.TheEndGatewayBlockEntity;
import net.minecraft.world.level.block.entity.TheEndPortalBlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.dimension.end.EnderDragonFight;
import net.minecraft.world.level.entity.EntityTypeTest;
import net.minecraft.world.level.entity.LevelEntityGetter;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.feature.EndSpikeFeature;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;
import sun.misc.Unsafe;

/**
 * 官方 `EnderDragonFight` 在假末地里逐刻跑：每个场景先打一行场景描述（地形、加载情况、水晶、龙、
 * 存档），再每刻打一行（这一刻的输入：玩家、动作；这一刻的输出：状态字段、票、方块写入、掉落、
 * 世界事件、生成 / 丢掉的龙、发给每名玩家的血条包、水晶状态），最后一行是存档。另有一组 codec
 * 解码题。Bamboo 一侧按同样的输入重放 `mc_bamboo_game::dragon_fight`。
 *
 * <p>The official `EnderDragonFight` ticked in a fake end: one scene line,
 * one line per tick (inputs and outputs) and a save line per scene, plus
 * codec decode cases. Bamboo replays the same inputs.
 */
public final class DragonFightOracle {
    private static final Unsafe UNSAFE = loadUnsafe();

    public static void main(String[] args) {
        PrintStream log = System.err;
        try {
            run(log);
        } catch (Throwable error) {
            error.printStackTrace(log);
            System.exit(1);
        }
        System.exit(0);
    }

    private static void run(PrintStream log) throws Exception {
        FileOutputStream stdout = new FileOutputStream(FileDescriptor.out);
        System.setOut(log);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
        repository.reload();
        repository.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                        new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected());
                Writer out = new BufferedWriter(new OutputStreamWriter(stdout, StandardCharsets.UTF_8))) {
            Official official = Official.load(resources);
            int lines = 0;
            lines += freshScene(official, out);
            lines += legacyPortalScene(official, out);
            lines += legacyDragonScene(official, out);
            lines += portalAndDragonScene(official, out);
            lines += arenaScene(official, out);
            lines += crystalScene(official, out);
            lines += abortScene(official, out);
            lines += gatewayScene(official, out);
            lines += respawnScene(official, out);
            lines += respawnAbortScene(official, out);
            lines += respawnResumeScene(official, out);
            lines += respawnFinishScene(official, out);
            lines += respawnFindPortalScene(official, out);
            lines += respawnNewPortalScene(official, out);
            lines += decodeCases(official, out);
            out.write("{\"type\":\"end\",\"lines\":" + lines + "}\n");
            out.flush();
        }
    }

    // ---------------------------------------------------------------- 场景

    /** 末地石地面：x、z 在 [-24, 24)，y 在 [40, 60)，顶面 60。 */
    private static void ground(FakeLevel level) {
        BlockState stone = Blocks.END_STONE.defaultBlockState();
        for (int x = -24; x < 24; x++) {
            for (int z = -24; z < 24; z++) {
                for (int y = 40; y < 60; y++) {
                    level.blocks.put(BlockPos.asLong(x, y, z), stone);
                }
            }
        }
    }

    /** 新世界：一名玩家在场，第二名玩家第 5 刻进来、第 25 刻死掉；第一名第 45 刻走远、第 50 刻回来；第 60 刻龙死。 */
    private static int freshScene(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "fresh", 11L, 3L, null);
        ground(scene.level);
        scene.describe(out);
        Player one = scene.player(1, 3.0, 60.0, 3.0);
        Player two = null;
        for (int tick = 0; tick < 80; tick++) {
            String action = null;
            if (tick == 5) {
                two = scene.player(2, 150.0, 60.0, 0.0);
            }
            if (tick == 25 && two != null) {
                two.entity.alive = false;
            }
            if (tick == 45) {
                one.move(300.0, 60.0, 0.0);
            }
            if (tick == 50) {
                one.move(-4.0, 61.0, 7.5);
            }
            if (tick == 60) {
                EnderDragon dragon = scene.createdDragon(0);
                action = "kill:" + scene.dragonLabel(dragon.getUUID());
                scene.fight.setDragonKilled(dragon);
            }
            scene.tick(out, action);
        }
        scene.save(out);
        return scene.lines;
    }

    /** 老存档：已经有激活的出口门（`previouslyKilled` 置真），没有龙。 */
    private static int legacyPortalScene(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "legacy_portal", 12L, 4L, null);
        ground(scene.level);
        scene.placePodium(new BlockPos(0, 60, 0), true);
        scene.describe(out);
        scene.player(1, 10.0, 60.0, -10.0);
        for (int tick = 0; tick < 30; tick++) {
            scene.tick(out, null);
        }
        scene.save(out);
        return scene.lines;
    }

    /** 没有出口门却有一条龙：龙被丢掉，再生成一条。 */
    private static int legacyDragonScene(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "legacy_dragon", 13L, 5L, null);
        ground(scene.level);
        scene.dragon(new UUID(0x1111L, 0x2222L), new Vec3(10.0, 90.0, 10.0));
        scene.describe(out);
        scene.player(1, 0.0, 61.0, 0.0);
        for (int tick = 0; tick < 25; tick++) {
            scene.tick(out, null);
        }
        scene.save(out);
        return scene.lines;
    }

    /** 激活的出口门和一条龙都在：认下这条龙。 */
    private static int portalAndDragonScene(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "portal_and_dragon", 14L, 6L, null);
        ground(scene.level);
        scene.placePodium(new BlockPos(0, 60, 0), true);
        scene.dragon(new UUID(0x3333L, 0x4444L), new Vec3(-20.0, 100.0, 5.0));
        scene.describe(out);
        scene.player(1, 0.0, 61.0, 40.0);
        for (int tick = 0; tick < 25; tick++) {
            scene.tick(out, null);
        }
        scene.save(out);
        return scene.lines;
    }

    /**
     * 竞技场没加载好：(0, 1) 第 5 刻才加载实体，(2, 8) 第 10 刻才到方块 tick；(3, -8) 和 (-8, 0) 一直没好，
     * 但官方的 z 循环只查 cz + 8 那一行，不管它们。
     */
    private static int arenaScene(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "arena", 15L, 7L, null);
        ground(scene.level);
        scene.level.notTicking.add(ChunkPos.pack(2, 8));
        scene.level.notTicking.add(ChunkPos.pack(3, -8));
        scene.level.notTicking.add(ChunkPos.pack(-8, 0));
        scene.level.entitiesUnloaded.add(ChunkPos.pack(0, 1));
        scene.describe(out);
        scene.player(1, 0.0, 61.0, 0.0);
        for (int tick = 0; tick < 25; tick++) {
            if (tick == 5) {
                scene.level.entitiesUnloaded.remove(ChunkPos.pack(0, 1));
            }
            if (tick == 10) {
                scene.level.notTicking.remove(ChunkPos.pack(2, 8));
            }
            scene.tick(out, tick == 5 ? "entities:0:1" : tick == 10 ? "ticking:2:8" : null);
        }
        scene.save(out);
        return scene.lines;
    }

    /**
     * 柱顶水晶：前四根柱子各一颗，外加一颗不在柱子上；第 100 刻左右数一遍，第 103 刻打掉一颗。存档里的
     * 龙不在世界里（龙本体收到 `onCrystalDestroyed` 是第 2 期的事，这里不让它出现）。
     */
    private static int crystalScene(Official official, Writer out) throws Exception {
        String saved = "{needs_state_scanning:0b,dragon_killed:0b,previously_killed:0b,respawn_time:0,"
                + "dragon_uuid:[I;0,1,0,2]}";
        Scene scene = Scene.start(official, "crystals", 16L, 8L, saved);
        ground(scene.level);
        List<EndSpikeFeature.EndSpike> spikes = EndSpikeFeature.getSpikesForLevel(scene.level);
        for (int i = 0; i < 4; i++) {
            EndSpikeFeature.EndSpike spike = spikes.get(i);
            scene.crystal(new UUID(0x50L + i, 0x60L + i),
                    new Vec3(spike.getCenterX() + 0.5, spike.getHeight() + 1, spike.getCenterZ() + 0.5),
                    true, new BlockPos(0, 128, 0));
        }
        scene.crystal(new UUID(0x99L, 0x99L), new Vec3(5.5, 61.0, 5.5), false, null);
        scene.describe(out);
        scene.player(1, 0.0, 61.0, 0.0);
        for (int tick = 0; tick < 110; tick++) {
            String action = null;
            if (tick == 103) {
                EndCrystal crystal = scene.crystals.get(1);
                action = "crystal_destroyed:" + crystal.getUUID();
                scene.level.tracked.remove(crystal);
                crystal.discard();
                scene.fight.onCrystalDestroyed(crystal, scene.level.damageSources().generic());
            }
            scene.tick(out, action);
        }
        scene.save(out);
        return scene.lines;
    }

    /** 重生到一半的存档，重生水晶已经没了：中止（柱顶水晶去掉无敌和光束、激活出口门）。 */
    private static int abortScene(Official official, Writer out) throws Exception {
        String saved = "{needs_state_scanning:0b,dragon_killed:1b,previously_killed:1b,"
                + "respawn_stage:\"summoning_pillars\",respawn_time:40,"
                + "exit_portal_location:[I;0,60,0],respawn_crystals:[[I;0,0,0,77]],gateways:[3,9,1]}";
        Scene scene = Scene.start(official, "abort", 17L, 9L, saved);
        ground(scene.level);
        scene.placePodium(new BlockPos(0, 60, 0), false);
        List<EndSpikeFeature.EndSpike> spikes = EndSpikeFeature.getSpikesForLevel(scene.level);
        for (int i = 0; i < 3; i++) {
            EndSpikeFeature.EndSpike spike = spikes.get(i);
            scene.crystal(new UUID(0x70L + i, 0x80L + i),
                    new Vec3(spike.getCenterX() + 0.5, spike.getHeight() + 1, spike.getCenterZ() + 0.5),
                    true, new BlockPos(0, 64, 0));
        }
        scene.describe(out);
        scene.player(1, 0.0, 61.0, 20.0);
        for (int tick = 0; tick < 5; tick++) {
            scene.tick(out, null);
        }
        scene.save(out);
        return scene.lines;
    }

    /** 同一条龙「死」二十一次：二十个折跃门依次生成，第一次放龙蛋，第二十一次什么也不放。 */
    private static int gatewayScene(Official official, Writer out) throws Exception {
        UUID dragon = new UUID(0xAAAAL, 0xBBBBL);
        String saved = "{needs_state_scanning:0b,dragon_killed:0b,previously_killed:0b,respawn_time:0,"
                + "dragon_uuid:[I;0,43690,0,48059]}";
        Scene scene = Scene.start(official, "gateways", 18L, 10L, saved);
        ground(scene.level);
        scene.describe(out);
        EnderDragon body = EntityTypes.ENDER_DRAGON.create(scene.level, EntitySpawnReason.EVENT);
        body.setUUID(dragon);
        for (int tick = 0; tick < 22; tick++) {
            String action = null;
            if (tick > 0) {
                action = "kill:" + scene.dragonLabel(dragon);
                scene.fight.setDragonKilled(body);
            }
            scene.tick(out, action);
        }
        scene.save(out);
        return scene.lines;
    }

    // ---------------------------------------------------------------- 重生龙

    /** 龙已经打死过的存档：出口门在 (0, 60, 0)，带一组折跃门。 */
    private static final String KILLED =
            "{needs_state_scanning:0b,dragon_killed:1b,previously_killed:1b,respawn_time:0,"
                    + "exit_portal_location:[I;0,60,0],gateways:[4,8,15,16,23]}";

    /** 出口门上面一格往 `direction` 数三格那一格的底心。 */
    private static Vec3 respawnSpot(BlockPos exit, net.minecraft.core.Direction direction) {
        return respawnSpot(exit, direction, 3);
    }

    /** 出口门上面一格往 `direction` 数 `distance` 格那一格的底心。 */
    private static Vec3 respawnSpot(BlockPos exit, net.minecraft.core.Direction direction, int distance) {
        BlockPos cell = exit.above(1).relative(direction, distance);
        return new Vec3(cell.getX() + 0.5, cell.getY(), cell.getZ() + 0.5);
    }

    /** 场景中途放一颗水晶（`EndCrystalItem.useOn` 的那颗），返回动作串。 */
    private static String addCrystal(Scene scene, UUID uuid, Vec3 at) {
        EndCrystal crystal = new EndCrystal(scene.level, at.x, at.y, at.z);
        crystal.setUUID(uuid);
        crystal.setShowBottom(false);
        scene.level.tracked.add(crystal);
        scene.crystals.add(crystal);
        return "add_crystal:" + uuid + ":" + at.x + ":" + at.y + ":" + at.z;
    }

    /** 打掉一颗水晶（`EndCrystal.onDestroyedBy`），返回动作串。 */
    private static String destroyCrystal(Scene scene, EndCrystal crystal) {
        scene.level.tracked.remove(crystal);
        crystal.discard();
        scene.fight.onCrystalDestroyed(crystal, scene.level.damageSources().generic());
        return "crystal_destroyed:" + crystal.getUUID();
    }

    /**
     * 完整的重生：先放三边（`tryRespawn` 不动），再放第四边和北边多一颗（重生水晶五颗）；第 2 根柱子
     * 顶上留着一颗老水晶。一直跑到新龙出来以后十几刻。
     */
    private static int respawnScene(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "respawn", 21L, 31L, KILLED);
        ground(scene.level);
        scene.placePodium(new BlockPos(0, 60, 0), true);
        EndSpikeFeature.EndSpike old = EndSpikeFeature.getSpikesForLevel(scene.level).get(1);
        scene.crystal(new UUID(0x0DL, 0x01L),
                new Vec3(old.getCenterX() + 0.5, old.getHeight() + 1, old.getCenterZ() + 0.5), false, null);
        scene.describe(out);
        scene.player(1, 0.0, 61.0, 20.0);
        BlockPos exit = new BlockPos(0, 60, 0);
        for (int tick = 0; tick < 625; tick++) {
            String action = null;
            if (tick == 2) {
                action = addCrystal(scene, new UUID(0x10L, 1L), respawnSpot(exit, net.minecraft.core.Direction.NORTH))
                        + ";" + addCrystal(scene, new UUID(0x10L, 2L), respawnSpot(exit, net.minecraft.core.Direction.EAST))
                        + ";" + addCrystal(scene, new UUID(0x10L, 3L), respawnSpot(exit, net.minecraft.core.Direction.SOUTH))
                        + ";try_respawn";
                scene.fight.tryRespawn();
            }
            if (tick == 4) {
                action = addCrystal(scene, new UUID(0x10L, 4L), respawnSpot(exit, net.minecraft.core.Direction.WEST))
                        + ";" + addCrystal(scene, new UUID(0x10L, 5L), new Vec3(1.25, 61.0, -2.5))
                        + ";try_respawn";
                scene.fight.tryRespawn();
            }
            scene.tick(out, action);
        }
        scene.save(out);
        return scene.lines;
    }

    /** 重生进行到第 4 根柱子时打掉一颗重生水晶：中止，柱顶水晶去掉无敌、出口门重新激活。 */
    private static int respawnAbortScene(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "respawn_abort", 22L, 32L, KILLED);
        ground(scene.level);
        scene.placePodium(new BlockPos(0, 60, 0), true);
        scene.describe(out);
        scene.player(1, 0.0, 61.0, 20.0);
        BlockPos exit = new BlockPos(0, 60, 0);
        EndCrystal victim = null;
        for (int tick = 0; tick < 240; tick++) {
            String action = null;
            if (tick == 1) {
                StringBuilder all = new StringBuilder();
                long n = 1;
                for (net.minecraft.core.Direction direction : net.minecraft.core.Direction.Plane.HORIZONTAL) {
                    all.append(addCrystal(scene, new UUID(0x20L, n++), respawnSpot(exit, direction))).append(';');
                }
                all.append("try_respawn");
                action = all.toString();
                scene.fight.tryRespawn();
                victim = scene.crystals.get(2);
            }
            if (tick == 230) {
                action = destroyCrystal(scene, victim);
            }
            scene.tick(out, action);
        }
        scene.save(out);
        return scene.lines;
    }

    /** 读档续上：存档停在第一根柱子的最后一刻之前，两颗重生水晶还在（一颗已经没了）。 */
    private static int respawnResumeScene(Official official, Writer out) throws Exception {
        String saved = "{needs_state_scanning:0b,dragon_killed:1b,previously_killed:1b,"
                + "respawn_stage:\"summoning_pillars\",respawn_time:37,exit_portal_location:[I;0,60,0],"
                + "respawn_crystals:[[I;0,48,0,1],[I;0,48,0,2],[I;0,48,0,3]],gateways:[2,7]}";
        Scene scene = Scene.start(official, "respawn_resume", 23L, 33L, saved);
        ground(scene.level);
        scene.placePodium(new BlockPos(0, 60, 0), false);
        BlockPos exit = new BlockPos(0, 60, 0);
        scene.crystal(new UUID(0x30L, 1L), respawnSpot(exit, net.minecraft.core.Direction.NORTH), false,
                new BlockPos(0, 128, 0));
        scene.crystal(new UUID(0x30L, 3L), respawnSpot(exit, net.minecraft.core.Direction.SOUTH), false,
                new BlockPos(0, 128, 0));
        scene.describe(out);
        scene.player(1, 0.0, 61.0, 20.0);
        for (int tick = 0; tick < 6; tick++) {
            scene.tick(out, null);
        }
        scene.save(out);
        return scene.lines;
    }

    /** 读档续上收尾：`summoning_dragon` 第 97 刻，四颗重生水晶都在；第 4 刻生成新龙。 */
    private static int respawnFinishScene(Official official, Writer out) throws Exception {
        String saved = "{needs_state_scanning:0b,dragon_killed:1b,previously_killed:1b,"
                + "respawn_stage:\"summoning_dragon\",respawn_time:97,exit_portal_location:[I;0,60,0],"
                + "respawn_crystals:[[I;0,64,0,1],[I;0,64,0,2],[I;0,64,0,3],[I;0,64,0,4]],gateways:[2,7]}";
        Scene scene = Scene.start(official, "respawn_finish", 24L, 34L, saved);
        ground(scene.level);
        scene.placePodium(new BlockPos(0, 60, 0), false);
        BlockPos exit = new BlockPos(0, 60, 0);
        long n = 1;
        for (net.minecraft.core.Direction direction : net.minecraft.core.Direction.Plane.HORIZONTAL) {
            scene.crystal(new UUID(0x40L, n++), respawnSpot(exit, direction), false, new BlockPos(0, 128, 0));
        }
        List<EndSpikeFeature.EndSpike> spikes = EndSpikeFeature.getSpikesForLevel(scene.level);
        for (int i = 0; i < 2; i++) {
            EndSpikeFeature.EndSpike spike = spikes.get(i);
            scene.crystal(new UUID(0x41L, i),
                    new Vec3(spike.getCenterX() + 0.5, spike.getHeight() + 1, spike.getCenterZ() + 0.5),
                    true, new BlockPos(0, 128, 0));
        }
        scene.describe(out);
        scene.player(1, 0.0, 61.0, 20.0);
        scene.player(2, 0.0, 61.0, -30.0);
        for (int tick = 0; tick < 25; tick++) {
            scene.tick(out, null);
        }
        scene.save(out);
        return scene.lines;
    }

    /**
     * 存档里没有出口门的位置：`tryRespawn` 先找到地上那个激活的门，再看四边。水晶放在往外再一格的
     * 地方：2 × 2 的碰撞箱照样碰到数三格的那一格，官方也认。
     */
    private static int respawnFindPortalScene(Official official, Writer out) throws Exception {
        String saved = "{needs_state_scanning:0b,dragon_killed:1b,previously_killed:1b,respawn_time:0}";
        Scene scene = Scene.start(official, "respawn_find_portal", 25L, 35L, saved);
        ground(scene.level);
        scene.placePodium(new BlockPos(2, 60, -1), true);
        scene.describe(out);
        scene.player(1, 0.0, 61.0, 20.0);
        BlockPos exit = new BlockPos(2, 60, -1);
        for (int tick = 0; tick < 8; tick++) {
            String action = null;
            if (tick == 1) {
                StringBuilder all = new StringBuilder();
                long n = 1;
                for (net.minecraft.core.Direction direction : net.minecraft.core.Direction.Plane.HORIZONTAL) {
                    all.append(addCrystal(scene, new UUID(0x50L, n++), respawnSpot(exit, direction, 4))).append(';');
                }
                all.append("try_respawn");
                action = all.toString();
                scene.fight.tryRespawn();
            }
            scene.tick(out, action);
        }
        scene.save(out);
        return scene.lines;
    }

    /** 存档里没有出口门，地上也没有：`tryRespawn` 先放一个激活的门，水晶已经摆在它四边。 */
    private static int respawnNewPortalScene(Official official, Writer out) throws Exception {
        String saved = "{needs_state_scanning:0b,dragon_killed:1b,previously_killed:1b,respawn_time:0}";
        Scene scene = Scene.start(official, "respawn_new_portal", 26L, 36L, saved);
        ground(scene.level);
        scene.describe(out);
        scene.player(1, 0.0, 61.0, 20.0);
        BlockPos exit = new BlockPos(0, 59, 0);
        for (int tick = 0; tick < 8; tick++) {
            String action = null;
            if (tick == 1) {
                StringBuilder all = new StringBuilder();
                long n = 1;
                for (net.minecraft.core.Direction direction : net.minecraft.core.Direction.Plane.HORIZONTAL) {
                    all.append(addCrystal(scene, new UUID(0x60L, n++), respawnSpot(exit, direction))).append(';');
                }
                all.append("try_respawn");
                action = all.toString();
                scene.fight.tryRespawn();
            }
            scene.tick(out, action);
        }
        scene.save(out);
        return scene.lines;
    }

    // ---------------------------------------------------------------- codec

    private static int decodeCases(Official official, Writer out) throws Exception {
        String[] inputs = {
            "{}",
            "{needs_state_scanning:0b,dragon_killed:1b,previously_killed:1b,respawn_stage:\"end\",respawn_time:7,"
                    + "dragon_uuid:[I;1,2,3,4],exit_portal_location:[I;0,61,0],gateways:[5,4,3],"
                    + "respawn_crystals:[[I;9,9,9,9],[I;8,8,8,8]]}",
            "{respawn_stage:\"bogus\"}",
            "{dragon_uuid:[I;1,2]}",
            "{exit_portal_location:\"here\"}",
            "{gateways:[1,\"x\",3]}",
            "{gateways:[I;7,6]}",
            "{respawn_crystals:[\"nope\"]}",
            "{needs_state_scanning:\"yes\"}",
            "{needs_state_scanning:0,dragon_killed:1s,respawn_time:3b}",
            "{dragon_uuid:[1,2,3,4],exit_portal_location:[0,64,0]}",
        };
        int lines = 0;
        for (String input : inputs) {
            CompoundTag tag = TagParser.parseCompoundFully(input);
            JsonObject line = new JsonObject();
            line.addProperty("type", "decode");
            line.addProperty("input", input);
            var result = EnderDragonFight.CODEC.parse(NbtOps.INSTANCE, tag);
            if (result.isError()) {
                line.addProperty("ok", false);
            } else {
                EnderDragonFight fight = result.getOrThrow();
                FakeLevel level = FakeLevel.create(official, 1L, 21L);
                fight.init(level, 21L, BlockPos.ZERO);
                line.addProperty("ok", true);
                line.addProperty("output", encode(fight).toString());
            }
            out.write(line + "\n");
            lines++;
        }
        return lines;
    }

    private static Tag encode(EnderDragonFight fight) {
        return EnderDragonFight.CODEC.encodeStart(NbtOps.INSTANCE, fight).getOrThrow();
    }

    // ---------------------------------------------------------------- 场景驱动

    /** 场景里的一名玩家。 */
    private static final class Player {
        final int id;
        final FightPlayer entity;

        Player(int id, FightPlayer entity) {
            this.id = id;
            this.entity = entity;
        }

        void move(double x, double y, double z) {
            put(entity, Entity.class, "position", new Vec3(x, y, z));
        }
    }

    private static final class Scene {
        final String name;
        final long seed;
        final long levelSeed;
        final String saved;
        final FakeLevel level;
        EnderDragonFight fight;
        final List<Player> players = new ArrayList<>();
        final List<EndCrystal> crystals = new ArrayList<>();
        final List<EnderDragon> placedDragons = new ArrayList<>();
        int tickIndex;
        int lines;

        private Scene(String name, long seed, long levelSeed, String saved, FakeLevel level) {
            this.name = name;
            this.seed = seed;
            this.levelSeed = levelSeed;
            this.saved = saved;
            this.level = level;
        }

        static Scene start(Official official, String name, long seed, long levelSeed, String saved)
                throws Exception {
            FakeLevel level = FakeLevel.create(official, levelSeed, seed);
            Scene scene = new Scene(name, seed, levelSeed, saved, level);
            return scene;
        }

        void placePodium(BlockPos origin, boolean active) {
            // 直接用官方地物摆好，再清掉这次的记录（场景描述里会带上最后的方块）。
            var feature = level.registryAccess().getOrThrow(active
                    ? net.minecraft.data.worldgen.features.EndFeatures.END_PODIUM_ACTIVE
                    : net.minecraft.data.worldgen.features.EndFeatures.END_PODIUM_INACTIVE);
            feature.value().place(level, null, RandomSource.create(0L), origin);
            level.clearRecords();
        }

        void dragon(UUID uuid, Vec3 position) {
            EnderDragon dragon = EntityTypes.ENDER_DRAGON.create(level, EntitySpawnReason.EVENT);
            dragon.setUUID(uuid);
            dragon.snapTo(position.x, position.y, position.z, 0.0F, 0.0F);
            level.tracked.add(dragon);
            placedDragons.add(dragon);
        }

        void crystal(UUID uuid, Vec3 position, boolean invulnerable, BlockPos beam) {
            EndCrystal crystal = new EndCrystal(level, position.x, position.y, position.z);
            crystal.setUUID(uuid);
            crystal.setPermanentlyInvulnerable(invulnerable);
            crystal.setBeamTarget(beam);
            level.tracked.add(crystal);
            crystals.add(crystal);
        }

        Player player(int id, double x, double y, double z) {
            FightPlayer entity = FightPlayer.create(level, id, x, y, z);
            Player player = new Player(id, entity);
            players.add(player);
            level.playerIds.put(entity, id);
            level.playersList().add(entity);
            return player;
        }

        /** 第 n 条龙战自己生成的龙。 */
        EnderDragon createdDragon(int n) {
            return level.created.get(n);
        }

        /** 场景描述，然后照官方新建 / 读回龙战再 `init`。 */
        void describe(Writer out) throws Exception {
            if (saved == null) {
                fight = EnderDragonFight.createDefault();
            } else {
                fight = EnderDragonFight.CODEC
                        .parse(NbtOps.INSTANCE, TagParser.parseCompoundFully(saved))
                        .getOrThrow();
            }
            fight.init(level, seed, BlockPos.ZERO);
            level.dragonFight = fight;
            JsonObject line = new JsonObject();
            line.addProperty("type", "scene");
            line.addProperty("name", name);
            line.addProperty("seed", seed);
            line.addProperty("level_seed", levelSeed);
            if (saved != null) {
                line.addProperty("saved", saved);
            }
            JsonArray blocks = new JsonArray();
            List<Long> keys = new ArrayList<>(level.blocks.keySet());
            keys.sort(null);
            for (long key : keys) {
                blocks.add(arr(BlockPos.getX(key), BlockPos.getY(key), BlockPos.getZ(key),
                        Block.getId(level.blocks.get(key))));
            }
            line.add("blocks", blocks);
            line.add("not_ticking", chunkArray(level.notTicking));
            line.add("entities_unloaded", chunkArray(level.entitiesUnloaded));
            JsonArray crystalArray = new JsonArray();
            for (EndCrystal crystal : crystals) {
                JsonArray entry = new JsonArray();
                entry.add(uuidArray(crystal.getUUID()));
                entry.add(crystal.getX());
                entry.add(crystal.getY());
                entry.add(crystal.getZ());
                crystalArray.add(entry);
            }
            line.add("crystals", crystalArray);
            line.add("crystal_states", crystalStates());
            JsonArray dragons = new JsonArray();
            for (EnderDragon dragon : placedDragons) {
                dragons.add(uuidArray(dragon.getUUID()));
            }
            line.add("dragons", dragons);
            out.write(line + "\n");
            lines++;
        }

        /** 场景放的水晶、再是龙战重放柱子时造的：(无敌, 光束, 还在)。 */
        JsonArray crystalStates() {
            JsonArray states = new JsonArray();
            List<EndCrystal> all = new ArrayList<>(crystals);
            all.addAll(level.spawnedCrystals);
            for (EndCrystal crystal : all) {
                JsonArray entry = new JsonArray();
                entry.add(crystal.isPermanentlyInvulnerable());
                BlockPos beam = crystal.getBeamTarget();
                entry.add(beam == null ? null : arr(beam.getX(), beam.getY(), beam.getZ()));
                entry.add(!crystal.isRemoved());
                states.add(entry);
            }
            return states;
        }

        void tick(Writer out, String action) throws Exception {
            JsonArray playerInputs = new JsonArray();
            for (Player player : players) {
                Vec3 position = player.entity.position();
                JsonArray entry = new JsonArray();
                entry.add(player.id);
                entry.add(position.x);
                entry.add(position.y);
                entry.add(position.z);
                entry.add(player.entity.alive);
                playerInputs.add(entry);
            }
            fight.tick();
            JsonObject line = new JsonObject();
            line.addProperty("type", "tick");
            line.addProperty("scene", name);
            line.addProperty("index", tickIndex++);
            line.add("players", playerInputs);
            if (action != null) {
                line.addProperty("action", action);
            }
            line.add("state", state());
            line.add("records", level.records());
            line.add("crystal_states", crystalStates());
            level.clearRecords();
            out.write(line + "\n");
            lines++;
        }

        void save(Writer out) throws Exception {
            JsonObject line = new JsonObject();
            line.addProperty("type", "save");
            line.addProperty("scene", name);
            line.addProperty("snbt", encode(fight).toString());
            line.addProperty("dragon", dragonLabel((UUID) read(fight, "dragonUUID")));
            out.write(line + "\n");
            lines++;
        }

        JsonObject state() {
            JsonObject state = new JsonObject();
            state.addProperty("needs_state_scanning", (boolean) read(fight, "needsStateScanning"));
            state.addProperty("dragon_killed", (boolean) read(fight, "dragonKilled"));
            state.addProperty("previously_killed", (boolean) read(fight, "hasPreviouslyKilledDragon"));
            Object stage = read(fight, "respawnStage");
            state.addProperty("respawn_stage", stage == null ? null : stage.toString());
            state.addProperty("respawn_time", (int) read(fight, "respawnTime"));
            UUID dragon = (UUID) read(fight, "dragonUUID");
            state.addProperty("dragon", dragonLabel(dragon));
            BlockPos exit = (BlockPos) read(fight, "exitPortalLocation");
            state.add("exit_portal_location", exit == null ? null : arr(exit.getX(), exit.getY(), exit.getZ()));
            JsonArray gateways = new JsonArray();
            for (Object gateway : (List<?>) read(fight, "gateways")) {
                gateways.add((Integer) gateway);
            }
            state.add("gateways", gateways);
            state.addProperty("ticks_since_dragon_seen", (int) read(fight, "ticksSinceDragonSeen"));
            state.addProperty("alive_crystals", (int) read(fight, "aliveCrystals"));
            state.addProperty("ticks_since_crystals_scanned", (int) read(fight, "ticksSinceCrystalsScanned"));
            state.addProperty("ticks_since_last_player_scan", (int) read(fight, "ticksSinceLastPlayerScan"));
            ServerBossEvent event = (ServerBossEvent) read(fight, "dragonEvent");
            state.addProperty("bar_visible", event.isVisible());
            state.addProperty("bar_progress", event.getProgress());
            List<Integer> ids = new ArrayList<>();
            for (ServerPlayer player : event.getPlayers()) {
                ids.add(level.playerIds.get(player));
            }
            ids.sort(null);
            JsonArray players = new JsonArray();
            ids.forEach(players::add);
            state.add("bar_players", players);
            return state;
        }

        /** 龙的 UUID 换成场景里的标签：龙战生成的第 n 条是 `created:n`，场景放的照原样。 */
        String dragonLabel(UUID uuid) {
            if (uuid == null) {
                return null;
            }
            for (int i = 0; i < level.created.size(); i++) {
                if (level.created.get(i).getUUID().equals(uuid)) {
                    return "created:" + i;
                }
            }
            return uuid.toString();
        }
    }

    // ---------------------------------------------------------------- 假世界

    private static final class Official {
        final RegistryAccess registries;
        final Holder<DimensionType> end;
        final DamageSources damageSources;
        final FakeServer server;
        final GameRules gameRules = new GameRules(FeatureFlags.DEFAULT_FLAGS);

        private Official(ReloadableServerResources managers) {
            this.registries = (RegistryAccess) managers.fullRegistries().lookup();
            this.end = registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.END);
            this.damageSources = new DamageSources(registries);
            this.server = FakeServer.create(managers, gameRules);
        }

        static Official load(CloseableResourceManager resources) throws Exception {
            var initial = RegistryLayer.createRegistryAccess();
            List<Registry.PendingTags<?>> staticTags =
                    TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
            RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
            List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
            RegistryAccess.Frozen world = RegistryDataLoader
                    .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                    .join();
            var layers = initial.replaceFrom(RegistryLayer.WORLD, world);
            ReloadableServerResources managers = ReloadableServerResources
                    .loadResources(
                            resources,
                            layers,
                            staticTags,
                            FeatureFlags.DEFAULT_FLAGS,
                            net.minecraft.commands.Commands.CommandSelection.DEDICATED,
                            LevelBasedPermissionSet.GAMEMASTER,
                            ForkJoinPool.commonPool(),
                            Runnable::run)
                    .get();
            managers.updateComponentsAndStaticRegistryTags();
            return new Official(managers);
        }
    }

    private static final class FakeServer extends DedicatedServer {
        private ReloadableServerResources managers;
        private GameRules rules;

        private FakeServer() {
            super(null, null, null, null, null, null, null, null, null, null);
        }

        static FakeServer create(ReloadableServerResources managers, GameRules rules) {
            FakeServer server = allocate(FakeServer.class);
            server.managers = managers;
            server.rules = rules;
            return server;
        }

        @Override
        public RegistryAccess.Frozen registryAccess() {
            return (RegistryAccess.Frozen) managers.fullRegistries().lookup();
        }

        /** 重生出的龙给血条上的玩家触发 `SUMMONED_ENTITY`，建战利品上下文要问它。 */
        @Override
        public net.minecraft.server.ReloadableServerRegistries.Holder reloadableRegistries() {
            return managers.fullRegistries();
        }

        @Override
        public GameRules getGameRules() {
            return rules;
        }
    }

    /** 记下票操作，`waitForLightBeforeSending` 什么也不做。 */
    private static final class FakeChunkCache extends ServerChunkCache {
        FakeLevel level;

        private FakeChunkCache() {
            super(null, null, null, null, null, null, 0, 0, false, null);
        }

        @Override
        public void addTicketWithRadius(TicketType type, ChunkPos pos, int radius) {
            level.tickets.add(arr(1, pos.x(), pos.z(), radius));
        }

        @Override
        public void removeTicketWithRadius(TicketType type, ChunkPos pos, int radius) {
            level.tickets.add(arr(0, pos.x(), pos.z(), radius));
        }

        @Override
        public net.minecraft.world.level.chunk.ChunkGenerator getGenerator() {
            return null;
        }
    }

    private static final class FakeChunkMap extends ChunkMap {
        private FakeChunkMap() {
            super(null, null, null, null, null, null, null, null, null, null, 0, false);
        }

        @Override
        public void waitForLightBeforeSending(ChunkPos pos, int radius) {}
    }

    /** 一个区块：方块实体从方块表里现算，状态按场景给。 */
    private static final class FakeChunk extends LevelChunk {
        FakeLevel level;
        int x;
        int z;

        private FakeChunk() {
            super(null, null);
        }

        @Override
        public Map<BlockPos, BlockEntity> getBlockEntities() {
            Map<BlockPos, BlockEntity> found = new HashMap<>();
            for (Map.Entry<Long, BlockState> entry : level.blocks.entrySet()) {
                long key = entry.getKey();
                BlockPos pos = BlockPos.of(key);
                if (pos.getX() >> 4 != x || pos.getZ() >> 4 != z) {
                    continue;
                }
                BlockState state = entry.getValue();
                if (state.is(Blocks.END_PORTAL)) {
                    found.put(pos, new TheEndPortalBlockEntity(pos, state));
                } else if (state.is(Blocks.END_GATEWAY)) {
                    found.put(pos, new TheEndGatewayBlockEntity(pos, state));
                }
            }
            return found;
        }

        @Override
        public FullChunkStatus getFullStatus() {
            return level.notTicking.contains(ChunkPos.pack(x, z)) ? FullChunkStatus.FULL : FullChunkStatus.ENTITY_TICKING;
        }
    }

    /** 假玩家：位置、活没活、收包的连接。 */
    private static final class FightPlayer extends ServerPlayer {
        boolean alive = true;

        private FightPlayer() {
            super(null, null, null, null);
        }

        static FightPlayer create(FakeLevel level, int id, double x, double y, double z) {
            FightPlayer player = allocate(FightPlayer.class);
            // `Entity.hashCode` 读编号，`ServerBossEvent.players` 是散列集合。
            // `Entity.hashCode` reads the id; the bar's players live in a hash set.
            player.setId(id);
            // `allocateInstance` 不跑字段初始化。 / `allocateInstance` skips field initializers.
            player.alive = true;
            put(player, Entity.class, "position", new Vec3(x, y, z));
            put(player, Entity.class, "level", level);
            Recorder connection = allocate(Recorder.class);
            connection.level = level;
            connection.player = player;
            put(player, ServerPlayer.class, "connection", connection);
            TriggerRecorder advancements = allocate(TriggerRecorder.class);
            advancements.level = level;
            advancements.id = id;
            player.advancements = advancements;
            return player;
        }

        TriggerRecorder advancements;

        @Override
        public boolean isAlive() {
            return alive;
        }

        @Override
        public net.minecraft.server.PlayerAdvancements getAdvancements() {
            return advancements;
        }
    }

    /** 记下触发了 `SUMMONED_ENTITY` 的玩家（重生出的龙），别的触发器不管。 */
    private static final class TriggerRecorder extends net.minecraft.server.PlayerAdvancements {
        FakeLevel level;
        int id;

        private TriggerRecorder() {
            super(null, null, null, null, null);
        }

        @Override
        public <T extends net.minecraft.advancements.CriterionTriggerInstance>
                Map<net.minecraft.server.PlayerAdvancements.TriggerInstanceKey, T> getTriggerMapForType(
                        net.minecraft.advancements.triggers.CriterionTrigger<T> type) {
            if (type == net.minecraft.advancements.triggers.CriteriaTriggers.SUMMONED_ENTITY) {
                level.summoned.add(id);
            }
            return null;
        }
    }

    /** 记下发给玩家的血条包（官方 `STREAM_CODEC` 编出的包体）。 */
    private static final class Recorder extends ServerGamePacketListenerImpl {
        FakeLevel level;
        FightPlayer player;

        private Recorder() {
            super(null, null, null, null);
        }

        @Override
        public void send(Packet<?> packet) {
            if (!(packet instanceof ClientboundBossEventPacket boss)) {
                throw new IllegalStateException("unexpected packet " + packet);
            }
            RegistryFriendlyByteBuf buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), level.registryAccess());
            ClientboundBossEventPacket.STREAM_CODEC.encode(buffer, boss);
            byte[] bytes = new byte[buffer.readableBytes()];
            buffer.readBytes(bytes);
            StringBuilder hex = new StringBuilder();
            for (byte b : bytes) {
                hex.append(String.format("%02x", b));
            }
            level.packets.add(arr(level.playerIds.get(player), hex.toString()));
        }
    }

    private static final class FakeLevel extends ServerLevel {
        Official official;
        long seed;
        Map<Long, BlockState> blocks;
        Set<Long> notTicking;
        Set<Long> entitiesUnloaded;
        List<Entity> tracked;
        Map<ServerPlayer, Integer> playerIds;
        List<EnderDragon> created;
        FakeChunkCache chunkSource;
        EnderDragonFight dragonFight;
        Map<Long, FakeChunk> chunks;
        JsonArray tickets;
        JsonArray writes;
        JsonArray destroyed;
        JsonArray events;
        JsonArray packets;
        JsonArray createdNow;
        JsonArray discarded;
        JsonArray explosions;
        JsonArray spawnedNow;
        JsonArray summoned;
        List<EndCrystal> spawnedCrystals;

        private FakeLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        static FakeLevel create(Official official, long levelSeed, long seed) {
            FakeLevel level = allocate(FakeLevel.class);
            level.official = official;
            level.seed = seed;
            level.blocks = new HashMap<>();
            level.notTicking = new HashSet<>();
            level.entitiesUnloaded = new HashSet<>();
            level.tracked = new ArrayList<>();
            level.playerIds = new IdentityHashMap<>();
            level.created = new ArrayList<>();
            level.chunks = new HashMap<>();
            level.spawnedCrystals = new ArrayList<>();
            level.nextId = 100;
            level.clearRecords();
            FakeChunkCache cache = allocate(FakeChunkCache.class);
            cache.level = level;
            FakeChunkMap map = allocate(FakeChunkMap.class);
            put(map, ChunkMap.class, "entityMap", new Int2ObjectOpenHashMap<>());
            put(cache, ServerChunkCache.class, "chunkMap", map);
            level.chunkSource = cache;
            put(level, Level.class, "random", RandomSource.create(levelSeed));
            put(level, Level.class, "dimensionTypeRegistration", official.end);
            put(level, Level.class, "dimension", Level.END);
            put(level, Level.class, "registryAccess", official.registries);
            put(level, Level.class, "damageSources", official.damageSources);
            put(level, Level.class, "thread", Thread.currentThread());
            put(level, Level.class, "palettedContainerFactory",
                    net.minecraft.world.level.chunk.PalettedContainerFactory.create(official.registries));
            put(level, ServerLevel.class, "players", new ArrayList<ServerPlayer>());
            put(level, ServerLevel.class, "server", official.server);
            put(level, ServerLevel.class, "chunkSource", cache);
            put(level, ServerLevel.class, "dragonParts", new Int2ObjectOpenHashMap<>());
            put(level, ServerLevel.class, "waypointManager",
                    new net.minecraft.server.waypoints.ServerWaypointManager());
            return level;
        }

        @SuppressWarnings("unchecked")
        List<ServerPlayer> playersList() {
            return (List<ServerPlayer>) read(this, ServerLevel.class, "players");
        }

        void clearRecords() {
            tickets = new JsonArray();
            writes = new JsonArray();
            destroyed = new JsonArray();
            events = new JsonArray();
            packets = new JsonArray();
            createdNow = new JsonArray();
            discarded = new JsonArray();
            explosions = new JsonArray();
            spawnedNow = new JsonArray();
            summoned = new JsonArray();
        }

        JsonObject records() {
            JsonObject records = new JsonObject();
            records.add("tickets", tickets);
            records.add("writes", writes);
            records.add("destroyed", destroyed);
            records.add("events", events);
            records.add("packets", packets);
            records.add("created", createdNow);
            records.add("discarded", discarded);
            records.add("explosions", explosions);
            records.add("spawned", spawnedNow);
            records.add("summoned", summoned);
            return records;
        }

        int nextId = 100;

        @Override
        public int getNextEntityId() {
            return nextId++;
        }

        @Override
        public long getSeed() {
            return seed;
        }

        /** 只有这一个维度：`EntityReference.getEntity` 在这里找。 */
        @Override
        public Entity getEntityInAnyDimension(UUID uuid) {
            return getEntities().get(uuid);
        }

        @Override
        public int getMinY() {
            return 0;
        }

        @Override
        public int getHeight() {
            return 256;
        }

        @Override
        public BlockState getBlockState(BlockPos pos) {
            if (isOutsideBuildHeight(pos)) {
                return Blocks.VOID_AIR.defaultBlockState();
            }
            BlockState state = blocks.get(pos.asLong());
            return state != null ? state : Blocks.AIR.defaultBlockState();
        }

        @Override
        public net.minecraft.world.level.material.FluidState getFluidState(BlockPos pos) {
            return getBlockState(pos).getFluidState();
        }

        @Override
        public boolean setBlock(BlockPos pos, BlockState state, int flags, int limit) {
            if (isOutsideBuildHeight(pos)) {
                return false;
            }
            writes.add(arr(pos.getX(), pos.getY(), pos.getZ(), Block.getId(state)));
            if (state.isAir()) {
                blocks.remove(pos.asLong());
            } else {
                blocks.put(pos.asLong(), state);
            }
            return true;
        }

        @Override
        public boolean destroyBlock(BlockPos pos, boolean drop, Entity breaker, int limit) {
            destroyed.add(arr(pos.getX(), pos.getY(), pos.getZ()));
            blocks.remove(pos.asLong());
            return true;
        }

        @Override
        public void levelEvent(Entity source, int type, BlockPos pos, int data) {
            events.add(arr(type, pos.getX(), pos.getY(), pos.getZ(), data));
        }

        @Override
        public int getHeight(Heightmap.Types type, int x, int z) {
            for (int y = 255; y >= 0; y--) {
                BlockState state = blocks.get(BlockPos.asLong(x, y, z));
                if (state != null && type.isOpaque().test(state)) {
                    return y + 1;
                }
            }
            return 0;
        }

        @Override
        public BlockPos getHeightmapPos(Heightmap.Types type, BlockPos pos) {
            return new BlockPos(pos.getX(), getHeight(type, pos.getX(), pos.getZ()), pos.getZ());
        }

        @Override
        public boolean hasChunk(int x, int z) {
            return true;
        }

        FakeChunk chunk(int x, int z) {
            return chunks.computeIfAbsent(ChunkPos.pack(x, z), key -> {
                FakeChunk chunk = allocate(FakeChunk.class);
                chunk.level = this;
                chunk.x = x;
                chunk.z = z;
                return chunk;
            });
        }

        @Override
        public LevelChunk getChunk(int x, int z) {
            return chunk(x, z);
        }

        @Override
        public ChunkAccess getChunk(int x, int z, ChunkStatus status, boolean load) {
            return chunk(x, z);
        }

        @Override
        public boolean areEntitiesLoaded(long chunk) {
            return !entitiesUnloaded.contains(chunk);
        }

        @Override
        public ServerChunkCache getChunkSource() {
            return chunkSource;
        }

        @Override
        public GameRules getGameRules() {
            return official.gameRules;
        }

        @Override
        public DedicatedServer getServer() {
            return official.server;
        }

        @Override
        public EnderDragonFight getDragonFight() {
            return dragonFight;
        }

        @Override
        public net.minecraft.world.flag.FeatureFlagSet enabledFeatures() {
            return FeatureFlags.DEFAULT_FLAGS;
        }

        @Override
        public boolean addFreshEntity(Entity entity) {
            tracked.add(entity);
            if (entity instanceof EnderDragon dragon) {
                created.add(dragon);
                createdNow.add(arr(dragon.getX(), dragon.getY(), dragon.getZ(), (double) dragon.getYRot()));
            }
            if (entity instanceof EndCrystal crystal) {
                // 重放柱子造的柱顶水晶：朝向取自一次性的随机源，不比。
                spawnedCrystals.add(crystal);
                BlockPos beam = crystal.getBeamTarget();
                JsonArray entry = arr(crystal.getX(), crystal.getY(), crystal.getZ(),
                        crystal.isPermanentlyInvulnerable());
                entry.add(beam == null ? null : arr(beam.getX(), beam.getY(), beam.getZ()));
                spawnedNow.add(entry);
            }
            return true;
        }

        /** 只记下来：(来源水晶的 UUID 或 null, 中心, 强度, 带火, 交互)。 */
        @Override
        public void explode(Entity source, net.minecraft.world.damagesource.DamageSource damage,
                net.minecraft.world.level.ExplosionDamageCalculator calculator, double x, double y, double z,
                float radius, boolean fire, Level.ExplosionInteraction interaction,
                net.minecraft.core.particles.ParticleOptions small, net.minecraft.core.particles.ParticleOptions large,
                net.minecraft.util.random.WeightedList<net.minecraft.core.particles.ExplosionParticleInfo> particles,
                Holder<net.minecraft.sounds.SoundEvent> sound) {
            JsonArray entry = new JsonArray();
            entry.add(source == null ? null : source.getUUID().toString());
            entry.add(x);
            entry.add(y);
            entry.add(z);
            entry.add((double) radius);
            entry.add(fire);
            entry.add(interaction.name());
            explosions.add(entry);
        }

        @Override
        protected LevelEntityGetter<Entity> getEntities() {
            return new TrackedEntities(this);
        }

        @Override
        public void gameEvent(Holder<net.minecraft.world.level.gameevent.GameEvent> gameEvent, Vec3 position,
                net.minecraft.world.level.gameevent.GameEvent.Context context) {}
    }

    /** 实体表：丢掉的龙记一笔并从表里拿掉。 */
    private static final class TrackedEntities implements LevelEntityGetter<Entity> {
        private final FakeLevel level;

        TrackedEntities(FakeLevel level) {
            this.level = level;
        }

        private List<Entity> live() {
            List<Entity> live = new ArrayList<>();
            for (Entity entity : new ArrayList<>(level.tracked)) {
                if (entity.isRemoved()) {
                    level.tracked.remove(entity);
                    if (entity instanceof EnderDragon dragon) {
                        level.discarded.add(dragon.getUUID().toString());
                    }
                } else {
                    live.add(entity);
                }
            }
            return live;
        }

        @Override
        public Entity get(int id) {
            for (Entity entity : live()) {
                if (entity.getId() == id) {
                    return entity;
                }
            }
            return null;
        }

        @Override
        public Entity get(UUID id) {
            for (Entity entity : live()) {
                if (entity.getUUID().equals(id)) {
                    return entity;
                }
            }
            return null;
        }

        @Override
        public Iterable<Entity> getAll() {
            return live();
        }

        @Override
        public <U extends Entity> void get(EntityTypeTest<Entity, U> type, AbortableIterationConsumer<U> consumer) {
            for (Entity entity : live()) {
                U cast = type.tryCast(entity);
                if (cast != null && consumer.accept(cast).shouldAbort()) {
                    return;
                }
            }
        }

        @Override
        public void get(AABB box, Consumer<Entity> output) {
            for (Entity entity : live()) {
                if (entity.getBoundingBox().intersects(box)) {
                    output.accept(entity);
                }
            }
        }

        @Override
        public <U extends Entity> void get(EntityTypeTest<Entity, U> type, AABB box, AbortableIterationConsumer<U> consumer) {
            for (Entity entity : live()) {
                U cast = type.tryCast(entity);
                if (cast != null && entity.getBoundingBox().intersects(box) && consumer.accept(cast).shouldAbort()) {
                    return;
                }
            }
        }
    }

    // ---------------------------------------------------------------- 工具

    private static JsonArray arr(Object... values) {
        JsonArray array = new JsonArray();
        for (Object value : values) {
            if (value instanceof Integer number) {
                array.add(number);
            } else if (value instanceof Long number) {
                array.add(number);
            } else if (value instanceof Double number) {
                array.add(number);
            } else if (value instanceof String text) {
                array.add(text);
            } else if (value instanceof Boolean flag) {
                array.add(flag);
            } else {
                throw new IllegalArgumentException(String.valueOf(value));
            }
        }
        return array;
    }

    private static JsonArray chunkArray(Set<Long> chunks) {
        List<Long> sorted = new ArrayList<>(chunks);
        sorted.sort(null);
        JsonArray array = new JsonArray();
        for (long packed : sorted) {
            array.add(arr(ChunkPos.getX(packed), ChunkPos.getZ(packed)));
        }
        return array;
    }

    private static JsonArray uuidArray(UUID uuid) {
        long most = uuid.getMostSignificantBits();
        long least = uuid.getLeastSignificantBits();
        return arr((int) (most >> 32), (int) most, (int) (least >> 32), (int) least);
    }

    private static Object read(Object target, String name) {
        return read(target, target.getClass(), name);
    }

    private static Object read(Object target, Class<?> owner, String name) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            return field.get(target);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static void put(Object target, Class<?> owner, String name, Object value) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            if (value != null && !field.getType().isInstance(value)) {
                throw new IllegalStateException(owner.getName() + "." + name);
            }
            UNSAFE.putObject(target, UNSAFE.objectFieldOffset(field), value);
        } catch (ReflectiveOperationException error) {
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

    @SuppressWarnings("unchecked")
    private static <T> T allocate(Class<T> type) {
        try {
            return (T) UNSAFE.allocateInstance(type);
        } catch (InstantiationException error) {
            throw new IllegalStateException(error);
        }
    }
}
