import com.mojang.authlib.GameProfile;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.ForkJoinPool;
import it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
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
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.BlockGetter;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.BedBlock;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.RespawnAnchorBlock;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.BedPart;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.level.portal.TeleportTransition;
import net.minecraft.world.level.storage.LevelData;
import net.minecraft.world.phys.Vec3;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.PlayerAdvancements;
import sun.misc.Unsafe;

/**
 * 换维度的对拍（多维度 D5）：在假世界里直接跑官方 `ServerPlayer.teleport(TeleportTransition)`，
 * 记下发给玩家的包（类型和关键字段）和之后的状态；再跑官方
 * `ServerPlayer.findRespawnAndUseSpawnBlock` 找床 / 重生锚 / 强制点的重生位置，记下位置、朝向和
 * 锚的充能。一行一个 JSON。不启动服务端、不接受 EULA。
 *
 * 假世界里替身了这几处（只为不碰真的区块 / 实体管理器）：`removePlayerImmediately` 不发包
 * （旧维度的 forget / remove 由 Bamboo 有意不发）；`addDuringTeleport` 只发 `ChunkMap.addEntity`
 * 会发的区块中心；`sendPlayerPermissionLevel` 只记一个标记；时钟表是空的。
 *
 * Dimension-change oracle (multi-dimension D5): runs the official
 * `ServerPlayer.teleport(TeleportTransition)` and
 * `ServerPlayer.findRespawnAndUseSpawnBlock` in a fake world and prints the
 * packets and states as JSON lines. No server, no EULA.
 */
public final class DimensionChangeOracle {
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
            list.stats = new net.minecraft.stats.ServerStatsCounter(server,
                    java.nio.file.Path.of("dimension-change-oracle-stats.json"));
            int overworldSea = registries.lookupOrThrow(Registries.NOISE_SETTINGS)
                    .getOrThrow(NoiseGeneratorSettings.OVERWORLD).value().seaLevel();
            int netherSea = registries.lookupOrThrow(Registries.NOISE_SETTINGS)
                    .getOrThrow(NoiseGeneratorSettings.NETHER).value().seaLevel();
            Holder<DimensionType> overworldType =
                    registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.OVERWORLD);
            Holder<DimensionType> netherType =
                    registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.NETHER);

            teleport(out, server, registries, "overworld_to_nether",
                    FakeLevel.create(server, registries, overworldType, Level.OVERWORLD, overworldSea, false),
                    FakeLevel.create(server, registries, netherType, Level.NETHER, netherSea, false),
                    new Vec3(0.5, 64.0, 0.5), new Vec3(100.5, 70.0, 100.5), 30.0F, 10.0F, null, null);
            teleport(out, server, registries, "nether_to_overworld",
                    FakeLevel.create(server, registries, netherType, Level.NETHER, netherSea, false),
                    FakeLevel.create(server, registries, overworldType, Level.OVERWORLD, overworldSea, false),
                    new Vec3(12.5, 70.0, 4.5), new Vec3(1600.5, 64.0, 40.5), -90.0F, 0.0F,
                    new Vec3(800.5, 64.0, 32.5), null);
            teleport(out, server, registries, "into_rain_with_an_effect",
                    FakeLevel.create(server, registries, netherType, Level.NETHER, netherSea, false),
                    FakeLevel.create(server, registries, overworldType, Level.OVERWORLD, overworldSea, true),
                    new Vec3(12.5, 70.0, 4.5), new Vec3(8.5, 64.0, 8.5), 45.0F, -20.0F, null, 1);

            teleport(out, server, registries, "remote_pearl",
                    FakeLevel.create(server, registries, netherType, Level.NETHER, netherSea, false),
                    FakeLevel.create(server, registries, overworldType, Level.OVERWORLD, overworldSea, false),
                    new Vec3(12.5, 70.0, 4.5), new Vec3(5.5, 65.0, 5.5), 77.0F, 13.0F, null, null);

            BlockPos at = new BlockPos(8, 64, 8);
            BlockState anchor = Blocks.RESPAWN_ANCHOR.defaultBlockState();
            respawn(out, server, registries, netherType, Level.NETHER, netherSea, "anchor_charged",
                    at, anchor.setValue(RespawnAnchorBlock.CHARGE, 2), null, false, true);
            respawn(out, server, registries, netherType, Level.NETHER, netherSea, "anchor_kept",
                    at, anchor.setValue(RespawnAnchorBlock.CHARGE, 2), null, false, false);
            respawn(out, server, registries, netherType, Level.NETHER, netherSea, "anchor_empty",
                    at, anchor.setValue(RespawnAnchorBlock.CHARGE, 0), null, false, true);
            respawn(out, server, registries, netherType, Level.NETHER, netherSea, "anchor_forced_empty",
                    at, anchor.setValue(RespawnAnchorBlock.CHARGE, 0), null, true, true);
            respawn(out, server, registries, overworldType, Level.OVERWORLD, overworldSea, "anchor_in_the_overworld",
                    at, anchor.setValue(RespawnAnchorBlock.CHARGE, 3), null, false, true);
            BlockState bed = Blocks.BED.asList().get(14).defaultBlockState().setValue(BedBlock.FACING, Direction.EAST);
            respawn(out, server, registries, overworldType, Level.OVERWORLD, overworldSea, "bed_head",
                    at, bed.setValue(BedBlock.PART, BedPart.HEAD), bed.setValue(BedBlock.PART, BedPart.FOOT), false, true);
            respawn(out, server, registries, netherType, Level.NETHER, netherSea, "bed_in_the_nether",
                    at, bed.setValue(BedBlock.PART, BedPart.HEAD), bed.setValue(BedBlock.PART, BedPart.FOOT), false, true);
            respawn(out, server, registries, overworldType, Level.OVERWORLD, overworldSea, "forced_air",
                    at, Blocks.AIR.defaultBlockState(), null, true, true);
            respawn(out, server, registries, overworldType, Level.OVERWORLD, overworldSea, "forced_stone",
                    at, Blocks.STONE.defaultBlockState(), null, true, true);
            respawn(out, server, registries, overworldType, Level.OVERWORLD, overworldSea, "unforced_air",
                    at, Blocks.AIR.defaultBlockState(), null, false, true);
            out.write("{\"type\":\"end\"}\n");
            out.flush();
        }
    }

    /** 一次 `ServerPlayer.teleport`，打一行 JSON。 */
    private static void teleport(Writer out, FakeServer server, RegistryAccess registries, String name,
            FakeLevel from, FakeLevel to, Vec3 start, Vec3 target, float yaw, float pitch,
            Vec3 enteredNether, Integer effect) throws Exception {
        ServerPlayer player = new ServerPlayer(server, from,
                new GameProfile(new java.util.UUID(1L, 2L), "Oracle0"), ClientInformation.createDefault());
        player.setPos(start);
        if (enteredNether != null) {
            put(ServerPlayer.class, player, "enteredNetherPosition", enteredNether);
        }
        if (effect != null) {
            var holder = registries.lookupOrThrow(Registries.MOB_EFFECT).get(effect).orElseThrow();
            player.getActiveEffectsMap().put(holder, new MobEffectInstance(holder, 600, 0));
        }
        Recording connection = allocate(Recording.class);
        put(ServerGamePacketListenerImpl.class, connection, "player", player);
        put(net.minecraft.server.network.ServerCommonPacketListenerImpl.class, connection, "server", server);
        connection.packets = new ArrayList<>();
        player.connection = connection;
        // `PlayerList.placeNewPlayer` 里的 `initInventoryMenu`：物品栏菜单接上同步器，之后
        // `sendAllPlayerInfo` 才会发整套物品栏。进服那一包不算。
        // `initInventoryMenu` from `PlayerList.placeNewPlayer` hooks the inventory menu
        // to its synchronizer so `sendAllPlayerInfo` sends it; the join packet is dropped.
        player.initInventoryMenu();
        connection.packets.clear();
        to.recording = connection;
        java.util.Map<ResourceKey<Level>, ServerLevel> levels = new java.util.LinkedHashMap<>();
        levels.put(from.dimension(), from);
        levels.put(to.dimension(), to);
        put(MinecraftServer.class, server, "levels", levels);
        if (name.equals("remote_pearl")) {
            player.setYRot(yaw);
            player.setXRot(pitch);
            player.setDeltaMovement(0.25, -0.5, 1.25);
            var pearl = new LandingPearl(to, player);
            pearl.setOldPosAndRot(target, 0, 0);
            pearl.setPos(target.add(0, -1, 0));
            pearl.land();
            if (player.level() != to || !pearl.isRemoved()) throw new IllegalStateException("pearl did not land");
        } else {
            player.teleport(new TeleportTransition(to, target, Vec3.ZERO, yaw, pitch, Set.of(),
                    TeleportTransition.DO_NOTHING));
        }
        StringBuilder line = new StringBuilder();
        line.append("{\"type\":\"teleport\",\"name\":\"").append(name).append("\",\"packets\":[");
        for (int index = 0; index < connection.packets.size(); index += 1) {
            if (index > 0) line.append(',');
            line.append(connection.packets.get(index));
        }
        line.append("],\"entered\":");
        Vec3 entered = (Vec3) get(ServerPlayer.class, player, "enteredNetherPosition");
        line.append(entered == null ? "null" : vec(entered));
        line.append(",\"lastSentExp\":").append((int) get(ServerPlayer.class, player, "lastSentExp"));
        line.append(",\"lastSentFood\":").append((int) get(ServerPlayer.class, player, "lastSentFood"));
        line.append(",\"dimension\":\"").append(player.level().dimension().identifier()).append('"');
        line.append("}\n");
        out.write(line.toString());
    }

    /** 一次 `ServerPlayer.findRespawnAndUseSpawnBlock`，打一行 JSON。 */
    private static void respawn(Writer out, FakeServer server, RegistryAccess registries,
            Holder<DimensionType> type, ResourceKey<Level> key, int sea, String name, BlockPos pos,
            BlockState block, BlockState other, boolean forced, boolean consume) throws Exception {
        FakeLevel level = FakeLevel.create(server, registries, type, key, sea, false);
        for (int dx = -2; dx <= 2; dx += 1) {
            for (int dz = -2; dz <= 2; dz += 1) {
                level.blocks.put(pos.offset(dx, -1, dz).asLong(), Blocks.OBSIDIAN.defaultBlockState());
            }
        }
        level.blocks.put(pos.asLong(), block);
        if (other != null) {
            level.blocks.put(pos.relative(Direction.WEST).asLong(), other);
        }
        var config = new ServerPlayer.RespawnConfig(LevelData.RespawnData.of(key, pos, 12.0F, 5.0F), forced);
        Method find = ServerPlayer.class.getDeclaredMethod("findRespawnAndUseSpawnBlock",
                ServerLevel.class, ServerPlayer.RespawnConfig.class, boolean.class);
        find.setAccessible(true);
        @SuppressWarnings("unchecked")
        var found = (java.util.Optional<Object>) find.invoke(null, level, config, consume);
        StringBuilder line = new StringBuilder();
        line.append("{\"type\":\"respawn\",\"name\":\"").append(name).append("\",\"found\":");
        if (found.isPresent()) {
            Object angle = found.get();
            Vec3 position = (Vec3) call(angle, "position");
            float yaw = (float) call(angle, "yaw");
            float pitch = (float) call(angle, "pitch");
            line.append("{\"pos\":").append(vec(position))
                    .append(",\"yaw\":").append(Float.floatToRawIntBits(yaw))
                    .append(",\"pitch\":").append(Float.floatToRawIntBits(pitch)).append('}');
        } else {
            line.append("null");
        }
        BlockState after = level.getBlockState(pos);
        int charge = after.hasProperty(RespawnAnchorBlock.CHARGE) ? after.getValue(RespawnAnchorBlock.CHARGE) : -1;
        line.append(",\"charge\":").append(charge);
        line.append("}\n");
        out.write(line.toString());
    }

    private static Object call(Object target, String name) throws ReflectiveOperationException {
        Method method = target.getClass().getDeclaredMethod(name);
        method.setAccessible(true);
        return method.invoke(target);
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
                    .append(",\"keep\":").append(respawn.dataToKeep())
                    .append(",\"flat\":").append(info.isFlat())
                    .append(",\"sea\":").append(info.seaLevel());
        } else if (packet instanceof ClientboundPlayerPositionPacket position) {
            Vec3 at = position.change().position();
            json.append(",\"pos\":").append(vec(at))
                    .append(",\"motion\":").append(vec(position.change().deltaMovement()))
                    .append(",\"yaw\":").append(Float.floatToRawIntBits(position.change().yRot()))
                    .append(",\"pitch\":").append(Float.floatToRawIntBits(position.change().xRot()))
                    .append(",\"relative\":").append(net.minecraft.world.entity.Relative.pack(position.relatives()));
        } else if (packet instanceof ClientboundGameEventPacket event) {
            json.append(",\"event\":").append(gameEventId(event.getEvent()));
        } else if (packet instanceof ClientboundSetChunkCacheCenterPacket center) {
            json.append(",\"x\":").append(center.getX()).append(",\"z\":").append(center.getZ());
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

    /** 调用真正的珍珠命中入口。 / Expose the pearl's protected impact entry. */
    private static final class LandingPearl extends net.minecraft.world.entity.projectile.throwableitemprojectile.ThrownEnderpearl {
        LandingPearl(ServerLevel level, ServerPlayer owner) {
            super(level, owner, new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.ENDER_PEARL));
            getRandom().setSeed(0L);
        }

        void land() {
            onHit(net.minecraft.world.phys.BlockHitResult.miss(position(), Direction.UP, blockPosition()));
        }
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
        public boolean isAcceptingMessages() { return true; }

        @Override
        public boolean hasClientLoaded() { return false; }

        @Override
        protected boolean isSingleplayerOwner() {
            return false;
        }
    }

    private static final class FakeServer extends DedicatedServer {
        private ReloadableServerResources managers;
        private StubList list;
        private net.minecraft.world.clock.ServerClockManager clocks;

        private FakeServer() {
            super(null, null, null, null, null, null, null, null, null, null);
        }

        @Override
        public DedicatedPlayerList getPlayerList() {
            return list;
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

    /** 只有方块表、边界、天气和维度事实的 `ServerLevel`。 */
    private static final class FakeLevel extends ServerLevel {
        private Long2ObjectOpenHashMap<BlockState> blocks;
        private net.minecraft.world.level.border.WorldBorder border;
        private int sea;
        private boolean raining;
        private Recording recording;
        private net.minecraft.world.level.gamerules.GameRules gameRules;

        private FakeLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        static FakeLevel create(FakeServer server, RegistryAccess registries, Holder<DimensionType> type,
                ResourceKey<Level> key, int sea, boolean raining) {
            FakeLevel level = allocate(FakeLevel.class);
            level.blocks = new Long2ObjectOpenHashMap<>();
            level.gameRules = new net.minecraft.world.level.gamerules.GameRules(net.minecraft.world.flag.FeatureFlags.DEFAULT_FLAGS);
            put(Level.class, level, "damageSources", new net.minecraft.world.damagesource.DamageSources(registries));
            level.border = new net.minecraft.world.level.border.WorldBorder();
            level.sea = sea;
            level.raining = raining;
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
            blocks.put(pos.asLong(), state);
            return true;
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
            return new LevelData() {
                @Override
                public LevelData.RespawnData getRespawnData() {
                    return LevelData.RespawnData.DEFAULT;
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
            return LevelData.RespawnData.DEFAULT;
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
        public void playSound(Entity except, double x, double y, double z, net.minecraft.sounds.SoundEvent sound,
                net.minecraft.sounds.SoundSource source) {}

        @Override
        public net.minecraft.world.level.gamerules.GameRules getGameRules() { return gameRules; }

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
        public void addDuringTeleport(Entity entity) {
            if (recording != null) {
                recording.send(new ClientboundSetChunkCacheCenterPacket(
                        net.minecraft.core.SectionPos.blockToSectionCoord(entity.getBlockX()),
                        net.minecraft.core.SectionPos.blockToSectionCoord(entity.getBlockZ())));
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
