import com.mojang.authlib.GameProfile;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ForkJoinPool;
import it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.Registries;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.game.ClientboundGameEventPacket;
import net.minecraft.network.protocol.game.ClientboundPlayerPositionPacket;
import net.minecraft.network.protocol.game.ClientboundRespawnPacket;
import net.minecraft.network.protocol.game.ClientboundSetChunkCacheCenterPacket;
import net.minecraft.network.protocol.game.ClientboundSetDefaultSpawnPositionPacket;
import net.minecraft.network.protocol.game.ClientboundSetExperiencePacket;
import net.minecraft.network.protocol.game.ClientboundUpdateMobEffectPacket;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.ServerTickRateManager;
import net.minecraft.server.dedicated.DedicatedPlayerList;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.server.players.PlayerList;
import net.minecraft.server.RegistryLayer;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.Difficulty;
import net.minecraft.world.effect.MobEffectInstance;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.PositionMoveRotation;
import net.minecraft.world.entity.Relative;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.BlockGetter;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.EndPortalBlock;
import net.minecraft.world.level.block.RespawnAnchorBlock;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.feature.EndPlatformFeature;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.level.portal.TeleportTransition;
import net.minecraft.world.level.storage.LevelData;
import net.minecraft.world.phys.Vec3;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.PlayerAdvancements;
import sun.misc.Unsafe;

/**
 * 末地传送门的对拍（多维度 D8）：在假世界里直接跑官方
 * `EndPlatformFeature.createEndPlatform`、`EndPortalBlock.getPortalDestination`（进末地、出末地的
 * 玩家和非玩家实体）、`ServerPlayer.showEndCredits` 和 `PlayerList.respawn(player, true,
 * CHANGED_DIMENSION)`，一行一个 JSON：补平台的调用序列、落点和到达以后的朝向 / 速度、回程的落点、
 * 片尾前后发给玩家的包。不启动服务端、不接受 EULA。
 *
 * 假世界的替身（只为不碰真的区块 / 实体管理器）：`destroyBlock` 只记下调用、换成流体的方块，
 * 不掉落；`removePlayerImmediately` 不发包（官方给本人的 forget / remove 由 Bamboo 有意不发）；
 * `addRespawnedPlayer` 只发 `ChunkMap.addEntity` 会发的区块中心；`sendPlayerPermissionLevel` 只记
 * 一个标记；`getChunkAt` 的高度图按假世界的方块现算；回世界出生点的玩家的 `adjustSpawnLocation`
 * 换成原样返回（`PlayerSpawnFinder` 要真的区块加载）。
 *
 * End portal oracle (multi-dimension D8): runs the official platform,
 * portal destination, credits and respawn code in a fake world and prints
 * JSON lines. No server, no EULA.
 */
public final class EndPortalOracle {
    private static final Unsafe UNSAFE = loadUnsafe();

    public static void main(String[] args) throws Exception {
        PrintStream log = new PrintStream(new FileOutputStream(FileDescriptor.err), true, StandardCharsets.UTF_8);
        FileOutputStream stdout = new FileOutputStream(FileDescriptor.out);
        System.setOut(log);
        try {
            run(stdout);
        } catch (Throwable error) {
            error.printStackTrace(log);
            System.exit(1);
        }
        System.exit(0);
    }

    /**
     * 实体碰到的那格门（`getPortalDestination` 不看它）。不放在静态字段里：`BlockPos` 的类初始化会
     * 先把日志接到原来的标准输出上。
     *
     * The portal cell touched (unused by `getPortalDestination`). Not a static
     * field: initialising `BlockPos` would bind logging to the original stdout.
     */
    private static BlockPos entry() {
        return new BlockPos(0, 64, 0);
    }

    private static final class World {
        FakeServer server;
        RegistryAccess registries;
        Holder<DimensionType> overworldType;
        Holder<DimensionType> netherType;
        Holder<DimensionType> endType;
        int overworldSea;
        int netherSea;
        int endSea;

        FakeLevel level(ResourceKey<Level> key) {
            if (key == Level.NETHER) {
                return FakeLevel.create(server, registries, netherType, key, netherSea);
            }
            if (key == Level.END) {
                return FakeLevel.create(server, registries, endType, key, endSea);
            }
            return FakeLevel.create(server, registries, overworldType, key, overworldSea);
        }

        void levels(FakeLevel... levels) {
            Map<ResourceKey<Level>, ServerLevel> map = new java.util.LinkedHashMap<>();
            for (FakeLevel level : levels) {
                map.put(level.dimension(), level);
            }
            put(MinecraftServer.class, server, "levels", map);
        }
    }

    private static void run(FileOutputStream stdout) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
        repository.reload();
        repository.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                        new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected());
                Writer out = new OutputStreamWriter(stdout, StandardCharsets.UTF_8)) {
            ReloadableServerResources managers = load(resources);
            RegistryAccess registries = (RegistryAccess) managers.fullRegistries().lookup();
            FakeServer server = allocate(FakeServer.class);
            server.managers = managers;
            put(MinecraftServer.class, server, "tickRateManager", new ServerTickRateManager(server));
            StubList list = allocate(StubList.class);
            list.advancements = allocate(PlayerAdvancements.class);
            put(PlayerAdvancements.class, list.advancements, "activeTriggers", new IdentityHashMap<>());
            server.list = list;
            put(PlayerList.class, list, "server", server);
            put(PlayerList.class, list, "players", new ArrayList<ServerPlayer>());
            put(PlayerList.class, list, "playersByUUID", new HashMap<java.util.UUID, ServerPlayer>());
            list.stats = new net.minecraft.stats.ServerStatsCounter(server,
                    java.nio.file.Path.of("end-portal-oracle-stats.json"));
            World world = new World();
            world.server = server;
            world.registries = registries;
            var noise = registries.lookupOrThrow(Registries.NOISE_SETTINGS);
            world.overworldSea = noise.getOrThrow(NoiseGeneratorSettings.OVERWORLD).value().seaLevel();
            world.netherSea = noise.getOrThrow(NoiseGeneratorSettings.NETHER).value().seaLevel();
            world.endSea = noise.getOrThrow(NoiseGeneratorSettings.END).value().seaLevel();
            var types = registries.lookupOrThrow(Registries.DIMENSION_TYPE);
            world.overworldType = types.getOrThrow(BuiltinDimensionTypes.OVERWORLD);
            world.netherType = types.getOrThrow(BuiltinDimensionTypes.NETHER);
            world.endType = types.getOrThrow(BuiltinDimensionTypes.END);

            // 补平台：空地、已经是平台、挡着各种方块。 / The platform over various ground.
            BlockPos origin = new BlockPos(100, 49, 0);
            platform(out, world, "empty", origin, Map.of());
            Map<BlockPos, BlockState> complete = new HashMap<>();
            for (int dz = -2; dz <= 2; dz += 1) {
                for (int dx = -2; dx <= 2; dx += 1) {
                    complete.put(origin.offset(dx, -1, dz), Blocks.OBSIDIAN.defaultBlockState());
                }
            }
            platform(out, world, "complete", origin, complete);
            Map<BlockPos, BlockState> mixed = new HashMap<>(complete);
            mixed.put(origin.offset(-2, -1, -2), Blocks.CRYING_OBSIDIAN.defaultBlockState());
            mixed.put(origin.offset(1, -1, 0), Blocks.END_STONE.defaultBlockState());
            mixed.remove(origin.offset(0, -1, 2));
            mixed.put(origin.offset(0, 0, 0), Blocks.CAVE_AIR.defaultBlockState());
            mixed.put(origin.offset(2, 2, 2), Blocks.STONE.defaultBlockState());
            mixed.put(origin.offset(-1, 1, 1), Blocks.OAK_PLANKS.defaultBlockState());
            mixed.put(origin.offset(0, 3, 0), Blocks.STONE.defaultBlockState());
            mixed.put(origin.offset(3, 0, 0), Blocks.STONE.defaultBlockState());
            platform(out, world, "mixed", origin, mixed);
            platform(out, world, "shifted", new BlockPos(-7, 3, 15), mixed);

            // 进末地：玩家和猪，从主世界、下界。 / Into the end.
            enter(out, world, "player_from_overworld", Level.OVERWORLD, true,
                    new Vec3(0.5, 64.0, 0.5), -135.0F, 33.0F, new Vec3(0.1, -0.2, 0.05));
            enter(out, world, "player_from_the_nether", Level.NETHER, true,
                    new Vec3(10.5, 70.0, -3.5), 45.0F, -95.0F, Vec3.ZERO);
            enter(out, world, "pig_from_overworld", Level.OVERWORLD, false,
                    new Vec3(0.25, 64.4, 0.75), 200.0F, 12.5F, new Vec3(0.3, 0.0, -0.1));

            // 出末地的非玩家实体：世界出生点那一列的地面。 / Out of the end onto the spawn column.
            Map<BlockPos, BlockState> column = new HashMap<>();
            for (int y = 60; y <= 70; y += 1) {
                column.put(new BlockPos(8, y, -24), Blocks.STONE.defaultBlockState());
            }
            column.put(new BlockPos(8, 71, -24), Blocks.OAK_LEAVES.defaultBlockState());
            column.put(new BlockPos(8, 72, -24), Blocks.OAK_LEAVES.defaultBlockState());
            column.put(new BlockPos(9, 75, -24), Blocks.STONE.defaultBlockState());
            returnEntity(out, world, "pig_onto_leafy_column", column,
                    LevelData.RespawnData.of(Level.OVERWORLD, new BlockPos(8, 64, -24), 30.0F, 10.0F),
                    -170.0F, 85.0F);
            Map<BlockPos, BlockState> water = new HashMap<>(column);
            water.put(new BlockPos(8, 73, -24), Blocks.WATER.defaultBlockState());
            returnEntity(out, world, "pig_onto_water", water,
                    LevelData.RespawnData.of(Level.OVERWORLD, new BlockPos(8, 64, -24), -45.0F, 0.0F),
                    10.0F, -20.0F);
            returnEntity(out, world, "pig_onto_empty_column", Map.of(),
                    LevelData.RespawnData.of(Level.OVERWORLD, new BlockPos(-3, 64, 5), 0.0F, 0.0F),
                    10.0F, -20.0F);

            // 出末地的玩家：重生点（不扣电）或失效。 / Players out of the end.
            BlockPos at = new BlockPos(8, 64, 8);
            BlockState anchor = Blocks.RESPAWN_ANCHOR.defaultBlockState();
            returnPlayer(out, world, "forced_air", Level.OVERWORLD, at, Blocks.AIR.defaultBlockState(), true);
            returnPlayer(out, world, "anchor_charged", Level.NETHER, at,
                    anchor.setValue(RespawnAnchorBlock.CHARGE, 2), false);
            returnPlayer(out, world, "anchor_empty", Level.NETHER, at,
                    anchor.setValue(RespawnAnchorBlock.CHARGE, 0), false);
            returnPlayer(out, world, "unforced_air", Level.OVERWORLD, at, Blocks.AIR.defaultBlockState(), false);
            returnPlayer(out, world, "no_point", null, at, Blocks.AIR.defaultBlockState(), false);

            // 片尾前后的包。 / Packets around the credits.
            credits(out, world, "credits", false);
            credits(out, world, "credits_with_effect_in_rain", true);
            out.write("{\"type\":\"end\"}\n");
            out.flush();
        }
    }

    /** 方块表的 JSON：`[[x,y,z,状态编号],...]`，按位置排。 */
    private static String blocksJson(Map<BlockPos, BlockState> blocks) {
        List<BlockPos> keys = new ArrayList<>(blocks.keySet());
        keys.sort(java.util.Comparator.comparingLong(BlockPos::asLong));
        StringBuilder json = new StringBuilder("[");
        for (int index = 0; index < keys.size(); index += 1) {
            BlockPos pos = keys.get(index);
            if (index > 0) json.append(',');
            json.append('[').append(pos.getX()).append(',').append(pos.getY()).append(',').append(pos.getZ())
                    .append(',').append(Block.getId(blocks.get(pos))).append(']');
        }
        return json.append(']').toString();
    }

    private static String opsJson(List<String> ops) {
        return "[" + String.join(",", ops) + "]";
    }

    /** 一次 `createEndPlatform(level, origin, true)`。 */
    private static void platform(Writer out, World world, String name, BlockPos origin,
            Map<BlockPos, BlockState> blocks) throws Exception {
        FakeLevel level = world.level(Level.END);
        for (var entry : blocks.entrySet()) {
            level.blocks.put(entry.getKey().asLong(), entry.getValue());
        }
        level.ops = new ArrayList<>();
        EndPlatformFeature.createEndPlatform(level, origin, true);
        out.write("{\"type\":\"platform\",\"name\":\"" + name + "\",\"origin\":[" + origin.getX() + ','
                + origin.getY() + ',' + origin.getZ() + "],\"blocks\":" + blocksJson(blocks)
                + ",\"ops\":" + opsJson(level.ops) + "}\n");
    }

    private static String relativesJson(Set<Relative> relatives) {
        List<String> names = new ArrayList<>();
        for (Relative relative : relatives) {
            names.add('"' + relative.name() + '"');
        }
        names.sort(null);
        return "[" + String.join(",", names) + "]";
    }

    /** 传送以后的状态：`calculateAbsolute(旧, transition, relatives)`，俯仰再照 `setXRot`。 */
    private static String arrivalJson(Entity entity, TeleportTransition transition) {
        PositionMoveRotation after = PositionMoveRotation.calculateAbsolute(
                PositionMoveRotation.of(entity), PositionMoveRotation.of(transition), transition.relatives());
        float pitch = Math.clamp(after.xRot() % 360.0F, -90.0F, 90.0F);
        return "\"dimension\":\"" + transition.newLevel().dimension().identifier() + "\""
                + ",\"pos\":" + vec(after.position())
                + ",\"yaw\":" + Float.floatToRawIntBits(after.yRot())
                + ",\"pitch\":" + Float.floatToRawIntBits(pitch)
                + ",\"delta\":" + vec(after.deltaMovement())
                + ",\"relatives\":" + relativesJson(transition.relatives())
                + ",\"missing\":" + transition.missingRespawnBlock();
    }

    private static ServerPlayer newPlayer(World world, FakeLevel level) {
        return new ServerPlayer(world.server, level,
                new GameProfile(new java.util.UUID(1L, 2L), "Oracle0"), ClientInformation.createDefault());
    }

    /** 一次进末地的 `getPortalDestination`，打一行 JSON：落点、到达后的朝向和速度、末地补平台的调用。 */
    private static void enter(Writer out, World world, String name, ResourceKey<Level> from, boolean player,
            Vec3 start, float yaw, float pitch, Vec3 delta) throws Exception {
        FakeLevel source = world.level(from);
        FakeLevel end = world.level(Level.END);
        world.levels(source, end);
        Entity entity = player ? newPlayer(world, source) : net.minecraft.world.entity.EntityTypes.PIG.create(source, EntitySpawnReason.COMMAND);
        entity.setPos(start);
        entity.setYRot(yaw);
        entity.setXRot(pitch);
        entity.setDeltaMovement(delta);
        end.ops = new ArrayList<>();
        TeleportTransition transition =
                ((EndPortalBlock) Blocks.END_PORTAL).getPortalDestination(source, entity, entry());
        out.write("{\"type\":\"enter\",\"name\":\"" + name + "\",\"player\":" + player
                + ",\"old\":{\"yaw\":" + Float.floatToRawIntBits(entity.getYRot())
                + ",\"pitch\":" + Float.floatToRawIntBits(entity.getXRot())
                + ",\"delta\":" + vec(entity.getDeltaMovement()) + "},"
                + arrivalJson(entity, transition)
                + ",\"ops\":" + opsJson(end.ops) + "}\n");
    }

    /** 一次非玩家实体出末地的 `getPortalDestination`。 */
    private static void returnEntity(Writer out, World world, String name, Map<BlockPos, BlockState> blocks,
            LevelData.RespawnData spawn, float yaw, float pitch) throws Exception {
        FakeLevel end = world.level(Level.END);
        FakeLevel overworld = world.level(Level.OVERWORLD);
        end.respawn = spawn;
        overworld.respawn = spawn;
        for (var entry : blocks.entrySet()) {
            overworld.blocks.put(entry.getKey().asLong(), entry.getValue());
        }
        world.levels(overworld, end);
        Entity pig = net.minecraft.world.entity.EntityTypes.PIG.create(end, EntitySpawnReason.COMMAND);
        pig.setPos(new Vec3(0.5, 64.0, 0.5));
        pig.setYRot(yaw);
        pig.setXRot(pitch);
        pig.setDeltaMovement(new Vec3(-0.2, 0.1, 0.0));
        TeleportTransition transition =
                ((EndPortalBlock) Blocks.END_PORTAL).getPortalDestination(end, pig, entry());
        out.write("{\"type\":\"return_entity\",\"name\":\"" + name + "\",\"blocks\":" + blocksJson(blocks)
                + ",\"spawn\":[" + spawn.pos().getX() + ',' + spawn.pos().getY() + ',' + spawn.pos().getZ() + ']'
                + ",\"spawnYaw\":" + Float.floatToRawIntBits(spawn.yaw())
                + ",\"spawnPitch\":" + Float.floatToRawIntBits(spawn.pitch())
                + ",\"old\":{\"yaw\":" + Float.floatToRawIntBits(yaw)
                + ",\"pitch\":" + Float.floatToRawIntBits(pitch)
                + ",\"delta\":" + vec(pig.getDeltaMovement()) + "},"
                + arrivalJson(pig, transition) + "}\n");
    }

    /** 回世界出生点的玩家：`adjustSpawnLocation` 原样返回，免得跑真的出生点搜索。 */
    private static final class ReturningPlayer extends ServerPlayer {
        ReturningPlayer(World world, FakeLevel level) {
            super(world.server, level, new GameProfile(new java.util.UUID(1L, 2L), "Oracle0"),
                    ClientInformation.createDefault());
        }

        @Override
        public BlockPos adjustSpawnLocation(ServerLevel level, BlockPos pos) {
            return pos;
        }
    }

    /** 一次玩家出末地的 `getPortalDestination`（`findRespawnPositionAndUseSpawnBlock(false, …)`）。 */
    private static void returnPlayer(Writer out, World world, String name, ResourceKey<Level> pointDim,
            BlockPos at, BlockState block, boolean forced) throws Exception {
        FakeLevel end = world.level(Level.END);
        FakeLevel overworld = world.level(Level.OVERWORLD);
        FakeLevel nether = world.level(Level.NETHER);
        LevelData.RespawnData spawn = LevelData.RespawnData.of(Level.OVERWORLD, new BlockPos(-5, 70, 3), 0.0F, 0.0F);
        for (FakeLevel level : new FakeLevel[] {end, overworld, nether}) {
            level.respawn = spawn;
        }
        world.levels(overworld, nether, end);
        server(world).respawnLevel = overworld;
        FakeLevel target = pointDim == Level.NETHER ? nether : overworld;
        for (int dx = -2; dx <= 2; dx += 1) {
            for (int dz = -2; dz <= 2; dz += 1) {
                target.blocks.put(at.offset(dx, -1, dz).asLong(), Blocks.OBSIDIAN.defaultBlockState());
            }
        }
        target.blocks.put(at.asLong(), block);
        ServerPlayer player = new ReturningPlayer(world, end);
        player.setPos(new Vec3(0.5, 64.0, 0.5));
        if (pointDim != null) {
            player.setRespawnPosition(new ServerPlayer.RespawnConfig(
                    LevelData.RespawnData.of(pointDim, at, 12.0F, 5.0F), forced), false);
        }
        TeleportTransition transition =
                ((EndPortalBlock) Blocks.END_PORTAL).getPortalDestination(end, player, entry());
        BlockState after = target.getBlockState(at);
        int charge = after.hasProperty(RespawnAnchorBlock.CHARGE) ? after.getValue(RespawnAnchorBlock.CHARGE) : -1;
        out.write("{\"type\":\"return_player\",\"name\":\"" + name + "\""
                + ",\"point\":" + (pointDim == null ? "null" : "\"" + pointDim.identifier() + "\"")
                + ",\"at\":[" + at.getX() + ',' + at.getY() + ',' + at.getZ() + ']'
                + ",\"block\":" + Block.getId(block) + ",\"forced\":" + forced
                + ",\"transitionPos\":" + vec(transition.position())
                + ",\"transitionYaw\":" + Float.floatToRawIntBits(transition.yRot())
                + ",\"transitionPitch\":" + Float.floatToRawIntBits(transition.xRot())
                + ",\"charge\":" + charge + ',' + arrivalJson(player, transition) + "}\n");
    }

    private static FakeServer server(World world) {
        return world.server;
    }

    /**
     * 片尾：玩家在末地 `showEndCredits`，记下发的包；再 `PlayerList.respawn(player, true,
     * CHANGED_DIMENSION)`，重生点是主世界 (8, 64, 8) 的强制点，记下发的包。
     */
    private static void credits(Writer out, World world, String name, boolean extras) throws Exception {
        FakeLevel end = world.level(Level.END);
        FakeLevel overworld = world.level(Level.OVERWORLD);
        overworld.raining = extras;
        BlockPos at = new BlockPos(8, 64, 8);
        for (int dx = -2; dx <= 2; dx += 1) {
            for (int dz = -2; dz <= 2; dz += 1) {
                overworld.blocks.put(at.offset(dx, -1, dz).asLong(), Blocks.OBSIDIAN.defaultBlockState());
            }
        }
        world.levels(overworld, end);
        server(world).respawnLevel = overworld;
        ServerPlayer player = newPlayer(world, end);
        player.setPos(new Vec3(100.5, 49.0, 0.5));
        player.setRespawnPosition(new ServerPlayer.RespawnConfig(
                LevelData.RespawnData.of(Level.OVERWORLD, at, 12.0F, 5.0F), true), false);
        player.experienceLevel = 7;
        player.totalExperience = 123;
        player.experienceProgress = 0.25F;
        if (extras) {
            var holder = world.registries.lookupOrThrow(Registries.MOB_EFFECT).get(1).orElseThrow();
            player.getActiveEffectsMap().put(holder, new MobEffectInstance(holder, 600, 1));
        }
        Recording connection = allocate(Recording.class);
        put(ServerGamePacketListenerImpl.class, connection, "player", player);
        put(net.minecraft.server.network.ServerCommonPacketListenerImpl.class, connection, "server", world.server);
        connection.packets = new ArrayList<>();
        player.connection = connection;
        player.initInventoryMenu();
        connection.packets.clear();
        overworld.recording = connection;
        StubList list = world.server.list;
        list.getPlayers().clear();
        list.getPlayers().add(player);
        player.showEndCredits();
        List<String> before = new ArrayList<>(connection.packets);
        boolean wonGame = player.wonGame;
        boolean seen = (boolean) get(ServerPlayer.class, player, "seenCredits");
        connection.packets.clear();
        ServerPlayer respawned = list.respawn(player, true, Entity.RemovalReason.CHANGED_DIMENSION);
        List<String> after = new ArrayList<>(connection.packets);
        out.write("{\"type\":\"credits\",\"name\":\"" + name + "\",\"extras\":" + extras
                + ",\"before\":[" + String.join(",", before) + "]"
                + ",\"wonGame\":" + wonGame + ",\"seenCredits\":" + seen
                + ",\"after\":[" + String.join(",", after) + "]"
                + ",\"respawnedWonGame\":" + respawned.wonGame
                + ",\"respawnedSeenCredits\":" + get(ServerPlayer.class, respawned, "seenCredits")
                + ",\"dimension\":\"" + respawned.level().dimension().identifier() + "\""
                + ",\"pos\":" + vec(respawned.position()) + "}\n");
    }

    private static String vec(Vec3 vec) {
        return String.format(Locale.ROOT, "[%s,%s,%s]",
                Double.doubleToRawLongBits(vec.x), Double.doubleToRawLongBits(vec.y), Double.doubleToRawLongBits(vec.z));
    }

    /** 包的 JSON：类型（`PacketType` 的路径）和关键字段。 */
    static String describe(Packet<?> packet) {
        String type = packet.type().id().getPath();
        StringBuilder json = new StringBuilder("{\"type\":\"").append(type).append('"');
        if (packet instanceof ClientboundRespawnPacket respawn) {
            var info = respawn.commonPlayerSpawnInfo();
            json.append(",\"dimension\":\"").append(info.dimension().identifier()).append('"')
                    .append(",\"keep\":").append(respawn.dataToKeep());
        } else if (packet instanceof ClientboundPlayerPositionPacket position) {
            Vec3 at = position.change().position();
            json.append(",\"pos\":").append(vec(at))
                    .append(",\"yaw\":").append(Float.floatToRawIntBits(position.change().yRot()))
                    .append(",\"pitch\":").append(Float.floatToRawIntBits(position.change().xRot()))
                    .append(",\"relative\":").append(position.relatives().size());
        } else if (packet instanceof ClientboundGameEventPacket event) {
            json.append(",\"event\":").append(gameEventId(event.getEvent()))
                    .append(",\"param\":").append(Float.floatToRawIntBits(event.getParam()));
        } else if (packet instanceof ClientboundSetExperiencePacket experience) {
            json.append(",\"progress\":").append(Float.floatToRawIntBits(experience.getExperienceProgress()))
                    .append(",\"total\":").append(experience.getTotalExperience())
                    .append(",\"level\":").append(experience.getExperienceLevel());
        } else if (packet instanceof ClientboundUpdateMobEffectPacket effect) {
            json.append(",\"effect\":").append(
                            net.minecraft.core.registries.BuiltInRegistries.MOB_EFFECT.getId(effect.getEffect().value()))
                    .append(",\"amplifier\":").append(effect.getEffectAmplifier())
                    .append(",\"duration\":").append(effect.getEffectDurationTicks());
        } else if (packet instanceof ClientboundSetDefaultSpawnPositionPacket spawn) {
            var data = spawn.respawnData();
            json.append(",\"dimension\":\"").append(data.dimension().identifier()).append('"')
                    .append(",\"at\":[").append(data.pos().getX()).append(',').append(data.pos().getY())
                    .append(',').append(data.pos().getZ()).append(']');
        }
        return json.append('}').toString();
    }

    private static int gameEventId(ClientboundGameEventPacket.Type type) {
        try {
            Field field = ClientboundGameEventPacket.Type.class.getDeclaredField("id");
            field.setAccessible(true);
            return field.getInt(type);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static ReloadableServerResources load(CloseableResourceManager resources) throws Exception {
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
        return managers;
    }

    /** 记下每个发出去的包。 */
    private static final class Recording extends ServerGamePacketListenerImpl {
        private List<String> packets;

        private Recording() {
            super(null, null, null, null);
        }

        @Override
        public void send(Packet<?> packet) {
            packets.add(describe(packet));
        }

        @Override
        public void send(Packet<?> packet, io.netty.channel.ChannelFutureListener listener) {
            send(packet);
        }

        @Override
        protected boolean isSingleplayerOwner() {
            return false;
        }
    }

    private static final class FakeServer extends DedicatedServer {
        private ReloadableServerResources managers;
        private StubList list;
        private ServerLevel respawnLevel;
        private net.minecraft.world.clock.ServerClockManager clocks;

        private FakeServer() {
            super(null, null, null, null, null, null, null, null, null, null);
        }

        @Override
        public DedicatedPlayerList getPlayerList() {
            return list;
        }

        @Override
        public ServerLevel findRespawnDimension() {
            return respawnLevel;
        }

        @Override
        public net.minecraft.world.clock.ServerClockManager clockManager() {
            if (clocks == null) {
                try {
                    var constructor = net.minecraft.world.clock.ServerClockManager.class
                            .getDeclaredConstructor(net.minecraft.world.clock.PackedClockStates.class);
                    constructor.setAccessible(true);
                    clocks = constructor.newInstance(net.minecraft.world.clock.PackedClockStates.EMPTY);
                    put(net.minecraft.world.clock.ServerClockManager.class, clocks, "server", this);
                } catch (ReflectiveOperationException error) {
                    throw new IllegalStateException(error);
                }
            }
            return clocks;
        }

        @Override
        public GameType getDefaultGameType() {
            return GameType.SURVIVAL;
        }

        @Override
        public GameType getForcedGameType() {
            return null;
        }

        @Override
        public boolean forceGameMode() {
            return false;
        }
    }

    private static final class StubList extends DedicatedPlayerList {
        private PlayerAdvancements advancements;

        private StubList() {
            super(null, null, null);
        }

        private net.minecraft.stats.ServerStatsCounter stats;

        @Override
        public PlayerAdvancements getPlayerAdvancements(ServerPlayer player) {
            return advancements;
        }

        @Override
        public net.minecraft.stats.ServerStatsCounter getPlayerStats(net.minecraft.world.entity.player.Player player) {
            return stats;
        }

        /** 权限包和命令树要整套命令系统；这里只记它在序列里的位置。 */
        @Override
        public void sendPlayerPermissionLevel(ServerPlayer player) {
            ((Recording) player.connection).packets.add("{\"type\":\"permission_level\"}");
        }
    }

    /** 高度图按假世界的方块现算的区块。 / A chunk whose heightmaps read the fake blocks. */
    private static final class FakeChunk extends LevelChunk {
        private FakeLevel level;

        private FakeChunk() {
            super(null, null);
        }

        @Override
        public int getHeight(Heightmap.Types type, int x, int z) {
            for (int y = level.getMaxY(); y >= level.getMinY(); y -= 1) {
                if (type.isOpaque().test(level.getBlockState(new BlockPos(x, y, z)))) {
                    return y;
                }
            }
            return level.getMinY() - 1;
        }
    }

    /** 只有方块表、边界、天气、出生点和维度事实的 `ServerLevel`。 */
    private static final class FakeLevel extends ServerLevel {
        private Long2ObjectOpenHashMap<BlockState> blocks;
        private net.minecraft.world.level.border.WorldBorder border;
        private int sea;
        private boolean raining;
        private Recording recording;
        private LevelData.RespawnData respawn;
        /** 补平台时记下的 `destroyBlock` / `setBlock` 调用。 */
        private List<String> ops;

        private FakeLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        static FakeLevel create(FakeServer server, RegistryAccess registries, Holder<DimensionType> type,
                ResourceKey<Level> key, int sea) {
            FakeLevel level = allocate(FakeLevel.class);
            level.blocks = new Long2ObjectOpenHashMap<>();
            level.border = new net.minecraft.world.level.border.WorldBorder();
            level.sea = sea;
            level.respawn = LevelData.RespawnData.DEFAULT;
            put(Level.class, level, "dimensionTypeRegistration", type);
            put(Level.class, level, "dimension", key);
            put(Level.class, level, "registryAccess", registries);
            put(Level.class, level, "random", net.minecraft.util.RandomSource.create(1L));
            put(Level.class, level, "thread", Thread.currentThread());
            put(ServerLevel.class, level, "players", new ArrayList<ServerPlayer>());
            put(ServerLevel.class, level, "server", server);
            put(ServerLevel.class, level, "chunkSource", allocate(StubChunks.class));
            level.setEnvironmentAttributes(net.minecraft.world.attribute.EnvironmentAttributeSystem.builder()
                    .addConstantLayer(type.value().attributes())
                    .build());
            return level;
        }

        private static String at(BlockPos pos) {
            return pos.getX() + "," + pos.getY() + "," + pos.getZ();
        }

        @Override
        public BlockState getBlockState(BlockPos pos) {
            BlockState state = blocks.get(pos.asLong());
            return state != null ? state : Blocks.AIR.defaultBlockState();
        }

        @Override
        public FluidState getFluidState(BlockPos pos) {
            return getBlockState(pos).getFluidState();
        }

        @Override
        public boolean setBlock(BlockPos pos, BlockState state, int flags, int limit) {
            if (ops != null) {
                ops.add("[\"set\"," + at(pos) + "," + Block.getId(state) + "," + flags + "]");
            }
            blocks.put(pos.asLong(), state);
            return true;
        }

        /** 只记下调用，换成这一格的流体方块，不掉落、不发事件。 */
        @Override
        public boolean destroyBlock(BlockPos pos, boolean drop, Entity breaker, int limit) {
            BlockState state = getBlockState(pos);
            if (ops != null) {
                ops.add("[\"destroy\"," + at(pos) + "," + Block.getId(state) + "," + drop + "]");
            }
            blocks.put(pos.asLong(), getFluidState(pos).createLegacyBlock());
            return !state.isAir();
        }

        @Override
        public LevelChunk getChunkAt(BlockPos pos) {
            FakeChunk chunk = allocate(FakeChunk.class);
            chunk.level = this;
            return chunk;
        }

        @Override
        public BlockGetter getChunkForCollisions(int chunkX, int chunkZ) {
            FakeLevel level = this;
            return new BlockGetter() {
                @Override
                public BlockEntity getBlockEntity(BlockPos pos) {
                    return null;
                }

                @Override
                public BlockState getBlockState(BlockPos pos) {
                    return level.getBlockState(pos);
                }

                @Override
                public FluidState getFluidState(BlockPos pos) {
                    return level.getFluidState(pos);
                }

                @Override
                public int getHeight() {
                    return level.getHeight();
                }

                @Override
                public int getMinY() {
                    return level.getMinY();
                }
            };
        }

        @Override
        public List<net.minecraft.world.phys.shapes.VoxelShape> getEntityCollisions(Entity entity,
                net.minecraft.world.phys.AABB box) {
            return List.of();
        }

        @Override
        public net.minecraft.world.level.border.WorldBorder getWorldBorder() {
            return border;
        }

        @Override
        public LevelData getLevelData() {
            FakeLevel level = this;
            return new LevelData() {
                @Override
                public LevelData.RespawnData getRespawnData() {
                    return level.respawn;
                }

                @Override
                public long getGameTime() {
                    return 0L;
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
            };
        }

        @Override
        public LevelData.RespawnData getRespawnData() {
            return respawn;
        }

        @Override
        public net.minecraft.world.flag.FeatureFlagSet enabledFeatures() {
            return FeatureFlags.DEFAULT_FLAGS;
        }

        @Override
        public long getSeed() {
            return 0L;
        }

        @Override
        public long getGameTime() {
            return 0L;
        }

        @Override
        public boolean isFlat() {
            return false;
        }

        @Override
        public int getSeaLevel() {
            return sea;
        }

        @Override
        public boolean isRaining() {
            return raining;
        }

        @Override
        public float getRainLevel(float partial) {
            return raining ? 1.0F : 0.0F;
        }

        @Override
        public float getThunderLevel(float partial) {
            return 0.0F;
        }

        /** 旧维度的 forget / remove 不记（Bamboo 有意不发）。 */
        @Override
        public void removePlayerImmediately(ServerPlayer player, Entity.RemovalReason reason) {}

        /** `ChunkMap.addEntity` → `updatePlayerStatus` → `applyChunkTrackingView` 发的区块中心。 */
        @Override
        public void addRespawnedPlayer(ServerPlayer player) {
            if (recording != null) {
                recording.send(new ClientboundSetChunkCacheCenterPacket(
                        net.minecraft.core.SectionPos.blockToSectionCoord(player.getBlockX()),
                        net.minecraft.core.SectionPos.blockToSectionCoord(player.getBlockZ())));
            }
        }
    }

    /** 区块源只回答「这个实体编号有没有人用」。 / A chunk source that only answers entity id lookups. */
    private static final class StubChunks extends net.minecraft.server.level.ServerChunkCache {
        private StubChunks() {
            super(null, null, null, null, null, null, 0, 0, false, null);
        }

        @Override
        public boolean hasEntityWithId(int id) {
            return false;
        }

        @Override
        public void move(ServerPlayer player) {}

        @Override
        public void addEntity(Entity entity) {}

        @Override
        public void removeEntity(Entity entity) {}
    }

    @SuppressWarnings("unchecked")
    private static <T> T allocate(Class<T> type) {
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

    private static void put(Class<?> owner, Object target, String name, Object value) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            field.set(target, value);
        } catch (ReflectiveOperationException error) {
            try {
                Field field = owner.getDeclaredField(name);
                UNSAFE.putObject(target, UNSAFE.objectFieldOffset(field), value);
            } catch (ReflectiveOperationException again) {
                throw new IllegalStateException(again);
            }
        }
    }

    private static Object get(Class<?> owner, Object target, String name) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            return field.get(target);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }
}
