import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.mojang.authlib.GameProfile;
import it.unimi.dsi.fastutil.ints.Int2ObjectOpenHashMap;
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
import java.util.Arrays;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.ForkJoinPool;
import java.util.concurrent.atomic.AtomicLong;
import java.util.function.Consumer;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ReloadableServerRegistries;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.ServerScoreboard;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.level.ChunkMap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerChunkCache;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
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
import net.minecraft.world.Difficulty;
import net.minecraft.world.RandomSequences;
import net.minecraft.world.TickRateManager;
import net.minecraft.world.damagesource.DamageSource;
import net.minecraft.world.damagesource.DamageSources;
import net.minecraft.world.entity.AreaEffectCloud;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.ExperienceOrb;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.boss.enderdragon.EndCrystal;
import net.minecraft.world.entity.boss.enderdragon.EnderDragon;
import net.minecraft.world.entity.boss.enderdragon.EnderDragonPart;
import net.minecraft.world.entity.boss.enderdragon.phases.EnderDragonPhase;
import net.minecraft.world.entity.projectile.hurtingprojectile.DragonFireball;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.dimension.end.EnderDragonFight;
import net.minecraft.world.level.entity.EntityTypeTest;
import net.minecraft.world.level.entity.LevelEntityGetter;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.storage.LevelData;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;
import sun.misc.Unsafe;

/**
 * 官方 `EnderDragon` 在假末地里逐刻跑：每个场景先打一行描述（地面方块、规则、龙战、龙的起始
 * 状态和随机源、玩家、水晶），再每刻一行（这一刻的动作，跑完以后龙的位置 / 速度 / 朝向 /
 * 阶段 / 血量 / 扇翅 / 随机源、八个分体、世界事件、拆掉的方块、龙战通知、对玩家的伤害和推动、
 * 经验、龙息弹和龙息云）。Bamboo 一侧照同样的输入重放 `mc_bamboo_blocks` 的龙。
 *
 * <p>The official ender dragon ticked in a fake end, one scene line and one
 * line per tick; Bamboo replays the same inputs.
 */
public final class DragonOracle {
    private static final Unsafe UNSAFE = loadUnsafe();
    private static final int MIN_Y = 0;
    private static final int HEIGHT = 256;
    private static final int FIRST_ID = 1 << 24;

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

    private static void installPlayerList(Official official) throws Exception {
        stats = new net.minecraft.stats.ServerStatsCounter(official.server,
                java.nio.file.Path.of("dragon-oracle-stats.json"));
        advancements = allocate(net.minecraft.server.PlayerAdvancements.class);
        put(advancements, net.minecraft.server.PlayerAdvancements.class, "activeTriggers",
                new java.util.IdentityHashMap<>());
        StubList stub = allocate(StubList.class);
        put(stub, net.minecraft.server.players.PlayerList.class, "players", new ArrayList<ServerPlayer>());
        put(stub, net.minecraft.server.players.PlayerList.class, "playersByUUID", new java.util.HashMap<>());
        put(stub, net.minecraft.server.players.PlayerList.class, "stats", new java.util.HashMap<>());
        put(stub, net.minecraft.server.players.PlayerList.class, "advancements", new java.util.HashMap<>());
        put(stub, net.minecraft.server.players.PlayerList.class, "server", official.server);
        official.server.setPlayerList(stub);
    }

    // 复用独立龙场景的末地世界和逐刻状态格式，保留生物场景共用的注册表。
    // Reuse the End level and frame format with the mob suite's registries.
    static void behavior(ReloadableServerResources managers, Writer out, String name) throws Exception {
        Official official = new Official(managers);
        installPlayerList(official);
        boolean flight = name.equals("activity_dragon_crystal");
        Scene scene = Scene.start(official, name, flight ? 808L : 505L);
        island(scene, 70, 60);
        scene.fight(flight ? 3 : 0, false);
        if (flight) {
            scene.player(new Vec3(40.5, 60.0, -30.5), false);
            scene.dragon(new Vec3(10.0, 100.0, 10.0), 45.0F, EnderDragonPhase.HOLDING_PATTERN, 150.0F, scene.fight);
            scene.crystal(new Vec3(30.5, 90.0, 0.5));
            scene.crystal(new Vec3(-25.5, 95.0, 20.5));
            scene.crystal(new Vec3(5.5, 105.0, -35.5));
        } else {
            scene.player(new Vec3(7.5, 60.0, 3.5), false);
            scene.dragon(new Vec3(0.5, 60.0, 0.5), 0.0F, EnderDragonPhase.SITTING_SCANNING, 200.0F, scene.fight);
        }
        var frames = new java.io.StringWriter();
        scene.describe(frames);
        boolean hurt = false, healed = false, flamed = false;
        for (int tick = 0; tick < (flight ? 500 : 300); tick++) {
            float before = scene.dragon.getHealth();
            if (flight && (tick == 12 || tick == 35)) scene.attack(0, tick == 12 ? 0 : 2, 9.0F);
            scene.tick(frames);
            hurt |= scene.dragon.getHealth() < before;
            healed |= scene.dragon.getHealth() > before && scene.dragon.nearestCrystal != null;
            flamed |= scene.dragon.getPhaseManager().getCurrentPhase().getPhase() == EnderDragonPhase.SITTING_FLAMING;
        }
        if (flight ? !hurt || !healed : !flamed) throw new AssertionError(name + " missed its behavior");
        out.write("{\"type\":\"dragonBehavior\",\"name\":\"" + name + "\",\"frames\":["
                + frames.toString().strip().replace("\n", ",") + "]}\n");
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
            installPlayerList(official);
            int lines = 0;
            lines += holdingFree(official, out);
            lines += holdingFight(official, out);
            lines += strafe(official, out);
            lines += landingFlame(official, out);
            lines += charge(official, out);
            lines += death(official, out);
            lines += deathSitting(official, out);
            lines += crystalHeal(official, out);
            lines += crystalDestroyed(official, out);
            lines += walls(official, out, true);
            lines += walls(official, out, false);
            out.write("{\"type\":\"end\",\"lines\":" + lines + "}\n");
            out.flush();
        }
    }

    // ---------------------------------------------------------------- 场景

    /** 末地石圆台：半径 `radius` 以内、y 在 [top - 3, top)。 */
    private static void island(Scene scene, int radius, int top) {
        BlockState stone = Blocks.END_STONE.defaultBlockState();
        for (int x = -radius; x <= radius; x++) {
            for (int z = -radius; z <= radius; z++) {
                if (x * x + z * z > radius * radius) {
                    continue;
                }
                for (int y = top - 3; y < top; y++) {
                    scene.level.blocks.put(BlockPos.asLong(x, y, z), stone);
                }
            }
        }
    }

    /** 没有龙战、没有玩家：盘旋阶段只走内圈。 */
    private static int holdingFree(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "holding_free", 101L);
        island(scene, 70, 60);
        scene.dragon(new Vec3(10.5, 110.0, -3.5), 30.0F, EnderDragonPhase.HOLDING_PATTERN, 200.0F, null);
        scene.describe(out);
        for (int tick = 0; tick < 400; tick++) {
            scene.tick(out);
        }
        return scene.lines;
    }

    /** 绑了龙战（10 颗水晶，没杀过）、没有玩家：盘旋、降落、坐着扫视、起飞轮着来。 */
    private static int holdingFight(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "holding_fight", 202L);
        island(scene, 70, 60);
        scene.fight(10, false);
        scene.dragon(new Vec3(0.0, 128.0, 0.0), 211.0F, EnderDragonPhase.HOLDING_PATTERN, 200.0F, scene.fight);
        scene.describe(out);
        for (int tick = 0; tick < 1500; tick++) {
            scene.tick(out);
        }
        return scene.lines;
    }

    /** 水晶全没了、地上有一名玩家：盘旋到点后扫射，喷龙息弹，落地成云。 */
    private static int strafe(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "strafe", 303L);
        island(scene, 70, 60);
        scene.fight(0, true);
        scene.player(new Vec3(25.5, 60.0, 18.5), false);
        scene.dragon(new Vec3(-20.0, 95.0, 30.0), 75.0F, EnderDragonPhase.HOLDING_PATTERN, 200.0F, scene.fight);
        scene.describe(out);
        for (int tick = 0; tick < 900; tick++) {
            scene.tick(out);
        }
        return scene.lines;
    }

    /** 降落接近，旁边有一名玩家：降落、扫视、吼叫、喷火（龙息云）、翅膀击退和头部伤害。 */
    private static int landingFlame(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "landing_flame", 404L);
        island(scene, 70, 60);
        scene.fight(4, false);
        scene.player(new Vec3(7.5, 60.0, 3.5), false);
        scene.dragon(new Vec3(30.0, 90.0, 20.0), 140.0F, EnderDragonPhase.LANDING_APPROACH, 200.0F, scene.fight);
        scene.describe(out);
        for (int tick = 0; tick < 1400; tick++) {
            if (tick == 600) {
                scene.move(0, new Vec3(-12.5, 60.0, -9.5));
            }
            scene.tick(out);
        }
        return scene.lines;
    }

    /** 坐着扫视，玩家在 20 格外：100 刻后起飞冲向玩家。 */
    private static int charge(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "charge", 505L);
        island(scene, 70, 60);
        scene.fight(2, false);
        scene.player(new Vec3(40.5, 60.0, -30.5), false);
        scene.dragon(new Vec3(0.5, 60.0, 0.5), 0.0F, EnderDragonPhase.SITTING_SCANNING, 200.0F, scene.fight);
        scene.describe(out);
        for (int tick = 0; tick < 500; tick++) {
            scene.tick(out);
        }
        return scene.lines;
    }

    /** 飞着被玩家打：头和身体轮流挨打，打到 0 进 `DYING`，飞回领奖台，死亡动画放经验。 */
    private static int death(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "death", 606L);
        island(scene, 70, 60);
        scene.fight(0, false);
        scene.player(new Vec3(60.5, 60.0, 60.5), false);
        scene.dragon(new Vec3(-10.0, 100.0, 15.0), 300.0F, EnderDragonPhase.HOLDING_PATTERN, 60.0F, scene.fight);
        scene.describe(out);
        for (int tick = 0; tick < 700; tick++) {
            if (tick % 12 == 3 && tick < 200) {
                scene.attack(0, tick % 24 == 3 ? 0 : 2, 9.0F);
            }
            scene.tick(out);
        }
        return scene.lines;
    }

    /** 坐着被打死：不进 `DYING`，血量留在 0，直接死亡动画。 */
    private static int deathSitting(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "death_sitting", 707L);
        island(scene, 70, 60);
        scene.fight(0, true);
        scene.player(new Vec3(50.5, 60.0, 0.5), false);
        scene.dragon(new Vec3(0.5, 60.0, 0.5), 90.0F, EnderDragonPhase.SITTING_SCANNING, 12.0F, scene.fight);
        scene.describe(out);
        for (int tick = 0; tick < 260; tick++) {
            if (tick == 5) {
                scene.attack(0, 0, 8.0F);
            }
            if (tick == 30) {
                scene.attack(0, 0, 20.0F);
            }
            scene.tick(out);
        }
        return scene.lines;
    }

    /** 血不满、附近有水晶：找最近的水晶，每 10 刻回 1 点。 */
    private static int crystalHeal(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "crystal_heal", 808L);
        island(scene, 70, 60);
        scene.fight(3, false);
        scene.dragon(new Vec3(10.0, 100.0, 10.0), 45.0F, EnderDragonPhase.HOLDING_PATTERN, 150.0F, scene.fight);
        scene.crystal(new Vec3(30.5, 90.0, 0.5));
        scene.crystal(new Vec3(-25.5, 95.0, 20.5));
        scene.crystal(new Vec3(5.5, 105.0, -35.5));
        scene.describe(out);
        for (int tick = 0; tick < 500; tick++) {
            scene.tick(out);
        }
        return scene.lines;
    }

    /**
     * 盘旋时打掉水晶：先由玩家打掉龙正在吸的那颗（龙头挨 10 点爆炸伤害、转去扫射那名玩家），
     * 再无来源地打掉另一颗（取离水晶最近的玩家）。
     */
    private static int crystalDestroyed(Official official, Writer out) throws Exception {
        Scene scene = Scene.start(official, "crystal_destroyed", 1010L);
        island(scene, 70, 60);
        scene.fight(2, false);
        scene.player(new Vec3(12.5, 60.0, -20.5), false);
        scene.dragon(new Vec3(5.0, 95.0, 5.0), 120.0F, EnderDragonPhase.HOLDING_PATTERN, 180.0F, scene.fight);
        scene.crystal(new Vec3(20.5, 92.0, 4.5));
        scene.crystal(new Vec3(-15.5, 98.0, -10.5));
        scene.describe(out);
        for (int tick = 0; tick < 400; tick++) {
            if (tick == 80) {
                EndCrystal nearest = scene.dragon.nearestCrystal;
                scene.destroyCrystal(nearest == null ? 0 : scene.crystals.indexOf(nearest), 0);
            }
            if (tick == 260) {
                for (int i = 0; i < scene.crystals.size(); i++) {
                    if (!scene.crystals.get(i).isRemoved()) {
                        scene.destroyCrystal(i, -1);
                        break;
                    }
                }
            }
            scene.tick(out);
        }
        return scene.lines;
    }

    /**
     * 一堵石墙（中间一段黑曜石）横在外圈第 6 个路径点 (-60, *, 0) 上：`mob_griefing` 开着拆石头、
     * 撞黑曜石，关着只撞墙。
     */
    private static int walls(Official official, Writer out, boolean griefing) throws Exception {
        Scene scene = Scene.start(official, griefing ? "walls_griefing" : "walls_kept", 909L);
        island(scene, 70, 60);
        BlockState stone = Blocks.STONE.defaultBlockState();
        BlockState obsidian = Blocks.OBSIDIAN.defaultBlockState();
        for (int x = -76; x <= -44; x++) {
            for (int y = 60; y <= 112; y++) {
                for (int z = -1; z <= 1; z++) {
                    scene.level.blocks.put(BlockPos.asLong(x, y, z), y >= 84 && y <= 89 ? obsidian : stone);
                }
            }
        }
        scene.official.gameRules.set(GameRules.MOB_GRIEFING, griefing, null);
        scene.fight(1, false);
        scene.dragon(new Vec3(40.0, 88.0, -45.0), 330.0F, EnderDragonPhase.HOLDING_PATTERN, 200.0F, scene.fight);
        scene.describe(out);
        for (int tick = 0; tick < 400; tick++) {
            scene.tick(out);
        }
        scene.official.gameRules.set(GameRules.MOB_GRIEFING, true, null);
        return scene.lines;
    }

    // ---------------------------------------------------------------- 场景框架

    private static final class Scene {
        final Official official;
        final String name;
        final long seed;
        final FakeLevel level;
        final List<OraclePlayer> players = new ArrayList<>();
        final List<EndCrystal> crystals = new ArrayList<>();
        FakeFight fight;
        EnderDragon dragon;
        JsonArray actions = new JsonArray();
        JsonObject start;
        int tickIndex;
        int lines;

        private Scene(Official official, String name, long seed, FakeLevel level) {
            this.official = official;
            this.name = name;
            this.seed = seed;
            this.level = level;
        }

        static Scene start(Official official, String name, long seed) {
            return new Scene(official, name, seed, FakeLevel.create(official));
        }

        void fight(int alive, boolean previous) {
            fight = allocate(FakeFight.class);
            fight.alive = alive;
            fight.previous = previous;
            fight.records = level;
            level.dragonFight = fight;
        }

        void dragon(Vec3 position, float yRot, EnderDragonPhase<?> phase, float health, FakeFight bound) {
            dragon = EntityTypes.ENDER_DRAGON.create(level, EntitySpawnReason.COMMAND);
            dragon.setUUID(new UUID(0L, 77L));
            dragon.snapTo(position.x, position.y, position.z, yRot, 0.0F);
            dragon.setYHeadRot(yRot);
            dragon.yBodyRot = yRot;
            setRandom(dragon, seed);
            dragon.getPhaseManager().setPhase(phase);
            dragon.setHealth(health);
            if (bound != null) {
                bound.uuid = dragon.getUUID();
                dragon.setDragonFight(bound);
            }
            level.add(dragon);
            start = new JsonObject();
            start.add("position", arr(bits(position.x), bits(position.y), bits(position.z)));
            start.addProperty("yRot", Float.floatToRawIntBits(yRot));
            start.addProperty("phase", phase.getId());
            start.addProperty("health", Float.floatToRawIntBits(health));
            start.addProperty("seed", randomSeed(dragon.getRandom()));
            start.addProperty("id", dragon.getId());
            start.addProperty("bound", bound != null);
        }

        void player(Vec3 position, boolean creative) {
            OraclePlayer player = OraclePlayer.create(official, level, players.size());
            player.setPos(position.x, position.y, position.z);
            player.creative = creative;
            // 玩家在服务器上待了一阵：翅膀的「两刻内没被生物打过」才判得出来。
            // The player has been around: the wings' two-tick check needs a tick count.
            player.tickCount = 100;
            players.add(player);
            level.playersList().add(player);
            level.tracked.add(player);
        }

        void crystal(Vec3 position) {
            EndCrystal crystal = new EndCrystal(level, position.x, position.y, position.z);
            crystals.add(crystal);
            level.add(crystal);
        }

        void move(int player, Vec3 position) {
            players.get(player).setPos(position.x, position.y, position.z);
            actions.add(arr("move", player, bits(position.x), bits(position.y), bits(position.z)));
        }

        /** 玩家打龙的一个分体（官方从 `ServerGamePacketListenerImpl.handleInteract` 一路到 `hurtServer`）。 */
        void attack(int player, int part, float amount) {
            EnderDragonPart target = dragon.getSubEntities()[part];
            DamageSource source = level.damageSources().playerAttack(players.get(player));
            boolean hurt = target.hurtServer(level, source, amount);
            actions.add(arr("attack", player, part, Float.floatToRawIntBits(amount), hurt));
        }

        /** 水晶被打掉：`remove(KILLED)`，再 `EnderDragonFight.onCrystalDestroyed(crystal, source)`。 */
        void destroyCrystal(int index, int player) {
            EndCrystal crystal = crystals.get(index);
            DamageSource source = player < 0
                    ? level.damageSources().generic()
                    : level.damageSources().playerAttack(players.get(player));
            crystal.remove(Entity.RemovalReason.KILLED);
            fight.onCrystalDestroyed(crystal, source);
            actions.add(arr("crystal", index, player));
        }

        void describe(Writer out) throws Exception {
            JsonObject line = new JsonObject();
            line.addProperty("type", "scene");
            line.addProperty("name", name);
            JsonArray blocks = new JsonArray();
            long[] keys = level.blocks.keySet().toLongArray();
            Arrays.sort(keys);
            for (long key : keys) {
                blocks.add(arr(BlockPos.getX(key), BlockPos.getY(key), BlockPos.getZ(key),
                        Block.getId(level.blocks.get(key))));
            }
            line.add("blocks", blocks);
            line.addProperty("griefing", official.gameRules.get(GameRules.MOB_GRIEFING));
            if (fight != null) {
                line.add("fight", arr(fight.alive, fight.previous));
            }
            line.add("dragon", start);
            JsonArray playerArray = new JsonArray();
            for (OraclePlayer player : players) {
                playerArray.add(arr(bits(player.getX()), bits(player.getY()), bits(player.getZ()),
                        player.creative, player.getId()));
            }
            line.add("players", playerArray);
            JsonArray crystalArray = new JsonArray();
            for (EndCrystal crystal : crystals) {
                crystalArray.add(arr(bits(crystal.getX()), bits(crystal.getY()), bits(crystal.getZ()),
                        crystal.getId()));
            }
            line.add("crystals", crystalArray);
            out.write(line + "\n");
            lines++;
            level.clearRecords();
        }

        void tick(Writer out) throws Exception {
            level.gameTime++;
            // `ServerLevel.tick` 的实体循环：按进表顺序，`checkDespawn` 之后 `commonTick` + `tick`。
            for (Entity entity : new ArrayList<>(level.tracked)) {
                if (entity.isRemoved() || entity instanceof ServerPlayer || entity instanceof EndCrystal) {
                    continue;
                }
                if (entity instanceof net.minecraft.world.entity.Mob mob) {
                    mob.checkDespawn();
                }
                if (entity.isRemoved()) {
                    continue;
                }
                entity.commonTick();
                entity.tick();
            }
            level.tracked.removeIf(Entity::isRemoved);
            JsonObject line = new JsonObject();
            line.addProperty("type", "tick");
            line.addProperty("scene", name);
            line.addProperty("index", tickIndex++);
            line.add("actions", actions);
            actions = new JsonArray();
            line.add("dragon", dragonFrame());
            JsonArray parts = new JsonArray();
            for (EnderDragonPart part : dragon.getSubEntities()) {
                parts.add(arr(bits(part.getX()), bits(part.getY()), bits(part.getZ())));
            }
            line.add("parts", parts);
            line.add("events", level.events);
            JsonArray entities = new JsonArray();
            for (Entity entity : level.tracked) {
                if (entity instanceof DragonFireball fireball) {
                    entities.add(arr("fireball", bits(fireball.getX()), bits(fireball.getY()), bits(fireball.getZ()),
                            bits(fireball.getDeltaMovement().x), bits(fireball.getDeltaMovement().y),
                            bits(fireball.getDeltaMovement().z)));
                } else if (entity instanceof AreaEffectCloud cloud) {
                    entities.add(arr("cloud", bits(cloud.getX()), bits(cloud.getY()), bits(cloud.getZ()),
                            Float.floatToRawIntBits(cloud.getRadius()), cloud.getDuration(),
                            cloud.getOwner() != null));
                }
            }
            line.add("entities", entities);
            line.addProperty("xp", level.experience);
            out.write(line + "\n");
            lines++;
            level.clearRecords();
        }

        JsonArray dragonFrame() {
            Vec3 delta = dragon.getDeltaMovement();
            return arr(
                    bits(dragon.getX()), bits(dragon.getY()), bits(dragon.getZ()),
                    bits(delta.x), bits(delta.y), bits(delta.z),
                    Float.floatToRawIntBits(dragon.getYRot()),
                    Float.floatToRawIntBits(dragon.getXRot()),
                    Float.floatToRawIntBits(dragon.getYHeadRot()),
                    Float.floatToRawIntBits(dragon.yBodyRot),
                    Float.floatToRawIntBits(dragon.getHealth()),
                    dragon.getPhaseManager().getCurrentPhase().getPhase().getId(),
                    Float.floatToRawIntBits(dragon.yRotA),
                    Float.floatToRawIntBits(dragon.flapTime),
                    dragon.inWall,
                    dragon.dragonDeathTime,
                    randomSeed(dragon.getRandom()),
                    dragon.nearestCrystal == null ? -1 : dragon.nearestCrystal.getId(),
                    dragon.isRemoved(),
                    dragon.hurtTime);
        }
    }

    /** 龙战：只给龙看水晶数、杀没杀过，记下 `updateDragon` 和 `setDragonKilled`。 */
    private static final class FakeFight extends EnderDragonFight {
        int alive;
        boolean previous;
        UUID uuid;
        FakeLevel records;

        private FakeFight() {
            super(false, false, false, java.util.Optional.empty(), 0, java.util.Optional.empty(),
                    java.util.Optional.empty(), List.of(), List.of());
        }

        @Override
        public int aliveCrystals() {
            return alive;
        }

        @Override
        public boolean hasPreviouslyKilledDragon() {
            return previous;
        }

        @Override
        public UUID dragonUUID() {
            return uuid;
        }

        @Override
        public void updateDragon(EnderDragon dragon) {
            if (dragon.getUUID().equals(uuid)) {
                records.events.add(arr("fight", Float.floatToRawIntBits(dragon.getHealth() / dragon.getMaxHealth()), false));
            }
        }

        /** 官方重数水晶（这里少一颗），再交给这一场的龙。 */
        @Override
        public void onCrystalDestroyed(EndCrystal crystal, DamageSource source) {
            alive--;
            Entity dragon = records.getEntities().get(uuid);
            if (dragon instanceof EnderDragon found) {
                found.onCrystalDestroyed(records, crystal, crystal.blockPosition(), source);
            }
        }

        @Override
        public void setDragonKilled(EnderDragon dragon) {
            if (dragon.getUUID().equals(uuid)) {
                records.events.add(arr("fight", Float.floatToRawIntBits(dragon.getHealth() / dragon.getMaxHealth()), true));
            }
        }
    }

    /** 玩家：真的 `ServerPlayer`，挨打和被推只记下来。 */
    private static final class OraclePlayer extends ServerPlayer {
        int index;
        boolean creative;
        FakeLevel records;

        OraclePlayer(Official official, FakeLevel level, int index) {
            super(official.server, level, new GameProfile(new UUID(1L, 2L + index), "Oracle" + index),
                    ClientInformation.createDefault());
        }

        static OraclePlayer create(Official official, FakeLevel level, int index) {
            OraclePlayer player = new OraclePlayer(official, level, index);
            player.index = index;
            player.records = level;
            player.setId(FIRST_ID - 100 + index);
            ServerGamePacketListenerImpl connection = allocate(SilentListener.class);
            put(connection, ServerGamePacketListenerImpl.class, "player", player);
            put(connection, net.minecraft.server.network.ServerCommonPacketListenerImpl.class, "server", official.server);
            put(player, ServerPlayer.class, "connection", connection);
            return player;
        }

        @Override
        public boolean isCreative() {
            return creative;
        }

        @Override
        public boolean isSpectator() {
            return false;
        }

        @Override
        public boolean hurtServer(ServerLevel level, DamageSource source, float amount) {
            records.events.add(arr("hurt", index, source.typeHolder().unwrapKey().orElseThrow().identifier().getPath(),
                    Float.floatToRawIntBits(amount)));
            return true;
        }

        @Override
        public void push(double x, double y, double z) {
            records.events.add(arr("push", index, bits(x), bits(y), bits(z)));
        }

        @Override
        public void awardKillScore(Entity victim, DamageSource source) {}
    }

    private static net.minecraft.stats.ServerStatsCounter stats;
    private static net.minecraft.server.PlayerAdvancements advancements;

    /** 玩家列表桩：`ServerPlayer` 构造要统计和进度。 */
    private static final class StubList extends net.minecraft.server.dedicated.DedicatedPlayerList {
        private StubList() {
            super(null, null, null);
        }

        @Override
        public net.minecraft.stats.ServerStatsCounter getPlayerStats(net.minecraft.world.entity.player.Player player) {
            return stats;
        }

        @Override
        public net.minecraft.server.PlayerAdvancements getPlayerAdvancements(ServerPlayer player) {
            return advancements;
        }

        @Override
        public java.util.List<ServerPlayer> getPlayers() {
            return java.util.List.of();
        }
    }

    private static final class SilentListener extends ServerGamePacketListenerImpl {
        private SilentListener() {
            super(null, null, null, null);
        }

        @Override
        public void send(net.minecraft.network.protocol.Packet<?> packet) {}

        @Override
        public void send(net.minecraft.network.protocol.Packet<?> packet, io.netty.channel.ChannelFutureListener listener) {}
    }

    // ---------------------------------------------------------------- 假世界

    @SuppressWarnings("unchecked")
    private static final class Official {
        final RegistryAccess registries;
        final Holder<DimensionType> end;
        final DamageSources damageSources;
        final FakeServer server;
        final GameRules gameRules = new GameRules(FeatureFlags.DEFAULT_FLAGS);
        final net.minecraft.world.level.border.WorldBorder border = new net.minecraft.world.level.border.WorldBorder();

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
            RegistryAccess.Frozen world = RegistryDataLoader.load(
                            resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                    .join();
            var layers = initial.replaceFrom(RegistryLayer.WORLD, world);
            ReloadableServerResources managers = ReloadableServerResources.loadResources(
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
        private RandomSequences sequences;

        private FakeServer() {
            super(null, null, null, null, null, null, null, null, null, null);
        }

        static FakeServer create(ReloadableServerResources managers, GameRules rules) {
            FakeServer server = allocate(FakeServer.class);
            server.managers = managers;
            server.rules = rules;
            server.sequences = new RandomSequences();
            return server;
        }

        @Override
        public RegistryAccess.Frozen registryAccess() {
            return (RegistryAccess.Frozen) managers.fullRegistries().lookup();
        }

        @Override
        public ReloadableServerRegistries.Holder reloadableRegistries() {
            return managers.fullRegistries();
        }

        @Override
        public RandomSource getRandomSequence(Identifier key) {
            return sequences.get(key, 0L);
        }

        @Override
        public GameRules getGameRules() {
            return rules;
        }

        @Override
        public net.minecraft.world.level.storage.WorldData getWorldData() {
            return (net.minecraft.world.level.storage.WorldData) java.lang.reflect.Proxy.newProxyInstance(
                    net.minecraft.world.level.storage.WorldData.class.getClassLoader(),
                    new Class<?>[] {net.minecraft.world.level.storage.WorldData.class},
                    (proxy, method, args) -> {
                        if (method.getName().equals("getGameType")) return net.minecraft.world.level.GameType.SURVIVAL;
                        Class<?> type = method.getReturnType();
                        if (type == boolean.class) return false;
                        if (type == int.class) return 0;
                        if (type == long.class) return 0L;
                        return null;
                    });
        }

        @Override
        public net.minecraft.server.permissions.LevelBasedPermissionSet getProfilePermissions(
                net.minecraft.server.players.NameAndId name) {
            return net.minecraft.server.permissions.LevelBasedPermissionSet.GAMEMASTER;
        }

        @Override
        public void sendSystemMessage(net.minecraft.network.chat.Component message) {}

        @Override
        public void execute(Runnable task) {
            task.run();
        }

        @Override
        public boolean allowFlight() {
            return false;
        }

        @Override
        public net.minecraft.world.level.GameType getDefaultGameType() {
            return net.minecraft.world.level.GameType.SURVIVAL;
        }

        @Override
        public net.minecraft.world.level.GameType getForcedGameType() {
            return null;
        }

        @Override
        public boolean forceGameMode() {
            return false;
        }

        @Override
        public net.minecraft.util.debug.ServerDebugSubscribers debugSubscribers() {
            return new net.minecraft.util.debug.ServerDebugSubscribers(this);
        }
    }

    private static final class FakeLevelData implements LevelData {
        FakeLevel level;

        @Override
        public LevelData.RespawnData getRespawnData() {
            return LevelData.RespawnData.DEFAULT;
        }

        @Override
        public long getGameTime() {
            return level.gameTime;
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

    private static final class FakeChunkCache extends ServerChunkCache {
        private FakeChunkCache() {
            super(null, null, null, null, null, null, 0, 0, false, null);
        }

        @Override
        public net.minecraft.world.level.chunk.ChunkGenerator getGenerator() {
            return null;
        }
    }

    private static final class FakeLevel extends ServerLevel {
        Official official;
        Long2ObjectOpenHashMap<BlockState> blocks;
        Long2ObjectOpenHashMap<net.minecraft.world.level.chunk.LevelChunk> chunkCache;
        List<Entity> tracked;
        Int2ObjectOpenHashMap<EnderDragonPart> parts;
        EnderDragonFight dragonFight;
        FakeChunkCache chunkSource;
        FakeLevelData levelData;
        ServerScoreboard scoreboard;
        TickRateManager tickRate;
        JsonArray events;
        int experience;
        long gameTime;
        int nextId;

        private FakeLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        static FakeLevel create(Official official) {
            FakeLevel level = allocate(FakeLevel.class);
            level.official = official;
            level.blocks = new Long2ObjectOpenHashMap<>();
            level.chunkCache = new Long2ObjectOpenHashMap<>();
            level.tracked = new ArrayList<>();
            level.parts = new Int2ObjectOpenHashMap<>();
            level.events = new JsonArray();
            level.nextId = FIRST_ID;
            level.gameTime = 1000L;
            FakeChunkCache cache = allocate(FakeChunkCache.class);
            ChunkMap map = allocate(ChunkMap.class);
            put(map, ChunkMap.class, "entityMap", new Int2ObjectOpenHashMap<>());
            put(cache, ServerChunkCache.class, "chunkMap", map);
            level.chunkSource = cache;
            level.levelData = new FakeLevelData();
            level.levelData.level = level;
            level.scoreboard = new ServerScoreboard(official.server);
            level.tickRate = new TickRateManager();
            put(level, Level.class, "random", RandomSource.create(1L));
            put(level, Level.class, "soundSeedGenerator", RandomSource.create(12345L));
            put(level, Level.class, "dimensionTypeRegistration", official.end);
            put(level, Level.class, "dimension", Level.END);
            put(level, Level.class, "registryAccess", official.registries);
            put(level, Level.class, "damageSources", official.damageSources);
            put(level, Level.class, "thread", Thread.currentThread());
            put(level, Level.class, "palettedContainerFactory",
                    net.minecraft.world.level.chunk.PalettedContainerFactory.create(official.registries));
            put(level, Level.class, "levelData", level.levelData);
            put(level, ServerLevel.class, "players", new ArrayList<ServerPlayer>());
            put(level, ServerLevel.class, "server", official.server);
            put(level, ServerLevel.class, "chunkSource", cache);
            put(level, ServerLevel.class, "dragonParts", level.parts);
            put(level, ServerLevel.class, "waypointManager",
                    new net.minecraft.server.waypoints.ServerWaypointManager());
            return level;
        }

        void clearRecords() {
            events = new JsonArray();
        }

        void add(Entity entity) {
            tracked.add(entity);
            if (entity instanceof EnderDragon dragon) {
                for (EnderDragonPart part : dragon.getSubEntities()) {
                    parts.put(part.getId(), part);
                }
            }
        }

        @SuppressWarnings("unchecked")
        List<ServerPlayer> playersList() {
            return (List<ServerPlayer>) read(this, ServerLevel.class, "players");
        }

        @Override
        public int getNextEntityId() {
            return nextId++;
        }

        @Override
        public int getMinY() {
            return MIN_Y;
        }

        @Override
        public int getHeight() {
            return HEIGHT;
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
            BlockState old = getBlockState(pos);
            if (old == state) {
                return false;
            }
            events.add(arr("set", pos.getX(), pos.getY(), pos.getZ(), Block.getId(state)));
            chunkCache.clear();
            if (state.isAir()) {
                blocks.remove(pos.asLong());
            } else {
                blocks.put(pos.asLong(), state);
            }
            return true;
        }

        @Override
        public void levelEvent(Entity source, int type, BlockPos pos, int data) {
            events.add(arr("level", type, pos.getX(), pos.getY(), pos.getZ(), data));
        }

        @Override
        public void globalLevelEvent(int type, BlockPos pos, int data) {
            events.add(arr("global", type, pos.getX(), pos.getY(), pos.getZ(), data));
        }

        @Override
        public int getHeight(Heightmap.Types type, int x, int z) {
            for (int y = MIN_Y + HEIGHT - 1; y >= MIN_Y; y--) {
                BlockState state = blocks.get(BlockPos.asLong(x, y, z));
                if (state != null && type.isOpaque().test(state)) {
                    return y + 1;
                }
            }
            return MIN_Y;
        }

        @Override
        public BlockPos getHeightmapPos(Heightmap.Types type, BlockPos pos) {
            return new BlockPos(pos.getX(), getHeight(type, pos.getX(), pos.getZ()), pos.getZ());
        }

        @Override
        public boolean hasChunk(int x, int z) {
            return true;
        }

        /** 区块按方块表现建、缓存到下一次写方块：流体、碰撞都从这里读。 */
        @Override
        public net.minecraft.world.level.chunk.ChunkAccess getChunk(int chunkX, int chunkZ,
                net.minecraft.world.level.chunk.status.ChunkStatus status, boolean load) {
            long key = net.minecraft.world.level.ChunkPos.pack(chunkX, chunkZ);
            net.minecraft.world.level.chunk.LevelChunk cached = chunkCache.get(key);
            if (cached != null) {
                return cached;
            }
            net.minecraft.world.level.chunk.LevelChunk chunk =
                    new net.minecraft.world.level.chunk.LevelChunk(this, new net.minecraft.world.level.ChunkPos(chunkX, chunkZ));
            blocks.forEach((packed, state) -> {
                BlockPos pos = BlockPos.of(packed);
                if (pos.getX() >> 4 == chunkX && pos.getZ() >> 4 == chunkZ) {
                    chunk.getSection(chunk.getSectionIndex(pos.getY()))
                            .setBlockState(pos.getX() & 15, pos.getY() & 15, pos.getZ() & 15, state, false);
                }
            });
            chunkCache.put(key, chunk);
            return chunk;
        }

        @Override
        public net.minecraft.world.level.BlockGetter getChunkForCollisions(int chunkX, int chunkZ) {
            return this;
        }

        @Override
        public boolean isLoaded(BlockPos pos) {
            return !isOutsideBuildHeight(pos);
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
        public net.minecraft.world.level.border.WorldBorder getWorldBorder() {
            return official.border;
        }

        @Override
        public LevelData getLevelData() {
            return levelData;
        }

        @Override
        public long getGameTime() {
            return gameTime;
        }

        @Override
        public Difficulty getDifficulty() {
            return Difficulty.NORMAL;
        }

        @Override
        public DedicatedServer getServer() {
            return official.server;
        }

        @Override
        public ServerScoreboard getScoreboard() {
            return scoreboard;
        }

        @Override
        public TickRateManager tickRateManager() {
            return tickRate;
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
            if (entity instanceof ExperienceOrb orb) {
                // 经验球不进表（不合并）：每一份按值累加。
                experience += orb.getValue();
                return true;
            }
            add(entity);
            return true;
        }

        @Override
        public java.util.Collection<EnderDragonPart> dragonParts() {
            return parts.values();
        }

        @Override
        protected LevelEntityGetter<Entity> getEntities() {
            return new TrackedEntities(tracked);
        }

        @Override
        public void gameEvent(Holder<GameEvent> gameEvent, Vec3 position, GameEvent.Context context) {}

        @Override
        public void sendBlockUpdated(BlockPos pos, BlockState old, BlockState current, int flags) {}

        @Override
        public void broadcastEntityEvent(Entity entity, byte event) {}

        @Override
        public void broadcastDamageEvent(Entity entity, DamageSource source) {}

        @Override
        public void playSeededSound(Entity except, double x, double y, double z,
                Holder<net.minecraft.sounds.SoundEvent> sound, net.minecraft.sounds.SoundSource source,
                float volume, float pitch, long seed) {}

        @Override
        public void playSeededSound(Entity except, Entity sourceEntity,
                Holder<net.minecraft.sounds.SoundEvent> sound, net.minecraft.sounds.SoundSource source,
                float volume, float pitch, long seed) {}

        @Override
        public void updatePOIOnBlockStateChange(BlockPos pos, BlockState oldState, BlockState newState) {}
    }

    private static final class TrackedEntities implements LevelEntityGetter<Entity> {
        private final List<Entity> entities;

        TrackedEntities(List<Entity> entities) {
            this.entities = entities;
        }

        @Override
        public Entity get(int id) {
            for (Entity entity : entities) {
                if (entity.getId() == id && !entity.isRemoved()) {
                    return entity;
                }
            }
            return null;
        }

        @Override
        public Entity get(UUID id) {
            for (Entity entity : entities) {
                if (entity.getUUID().equals(id)) {
                    return entity;
                }
            }
            return null;
        }

        @Override
        public Iterable<Entity> getAll() {
            return entities;
        }

        @Override
        public <U extends Entity> void get(EntityTypeTest<Entity, U> type, AbortableIterationConsumer<U> consumer) {
            for (Entity entity : new ArrayList<>(entities)) {
                if (entity.isRemoved()) {
                    continue;
                }
                U cast = type.tryCast(entity);
                if (cast != null && consumer.accept(cast).shouldAbort()) {
                    return;
                }
            }
        }

        @Override
        public void get(AABB box, Consumer<Entity> output) {
            for (Entity entity : new ArrayList<>(entities)) {
                if (!entity.isRemoved() && entity.getBoundingBox().intersects(box)) {
                    output.accept(entity);
                }
            }
        }

        @Override
        public <U extends Entity> void get(EntityTypeTest<Entity, U> type, AABB box, AbortableIterationConsumer<U> consumer) {
            for (Entity entity : new ArrayList<>(entities)) {
                if (entity.isRemoved()) {
                    continue;
                }
                U cast = type.tryCast(entity);
                if (cast != null && entity.getBoundingBox().intersects(box) && consumer.accept(cast).shouldAbort()) {
                    return;
                }
            }
        }
    }

    // ---------------------------------------------------------------- 工具

    private static long bits(double value) {
        return Double.doubleToRawLongBits(value);
    }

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

    private static long randomSeed(RandomSource random) {
        try {
            Field field = random.getClass().getDeclaredField("seed");
            field.setAccessible(true);
            return ((AtomicLong) field.get(random)).get();
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static void setRandom(Entity entity, long seed) {
        try {
            Field field = Entity.class.getDeclaredField("random");
            field.setAccessible(true);
            field.set(entity, RandomSource.create(seed));
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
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

    private DragonOracle() {}
}
