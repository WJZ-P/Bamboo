// 官方 26.3 每种实体的同步数据表：逐个实体类型 `EntityType.create`，读 `SynchedEntityData`
// 的 `itemsById`，输出每个槽位的序列化器 ID 和 `defineSynchedData` 定下的初始值
// （`DataItem.initialValue`）按 `DataValue.write` 编出的字节。Bamboo 一侧
// （`mc-bamboo-vanilla entity-data`）拿它核对两件事：配对时发的每一项序列化器对得上，
// 某一项从非默认回到默认时发的值和官方初始值逐字节相同。序列化器对不上时，原版客户端的
// `SynchedEntityData.assignValue` 直接抛 `IllegalStateException` 断线。
// 只加载官方类，不启动服务端、不接受 EULA、不抄反编译代码。
//
// The official 26.3 synched data table of every entity type: create each type with
// `EntityType.create`, read `SynchedEntityData.itemsById`, and print every slot's
// serializer id plus the bytes of its `defineSynchedData` initial value
// (`DataItem.initialValue`) written by `DataValue.write`. The Bamboo side
// (`mc-bamboo-vanilla entity-data`) checks that every pairing item uses the right
// serializer and that a slot returning to its default sends the official initial
// value byte for byte. A serializer mismatch makes the vanilla client's
// `SynchedEntityData.assignValue` throw and disconnect. Official classes only.

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.mojang.authlib.GameProfile;
import com.mojang.serialization.Lifecycle;
import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import it.unimi.dsi.fastutil.ints.Int2ObjectOpenHashMap;
import java.io.BufferedWriter;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.BlockPos;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.syncher.EntityDataAccessor;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ReloadableServerRegistries;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.ServerScoreboard;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.level.ChunkMap;
import net.minecraft.server.level.ServerChunkCache;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.RandomSource;
import net.minecraft.util.debug.ServerDebugSubscribers;
import net.minecraft.world.Difficulty;
import net.minecraft.world.attribute.EnvironmentAttributeSystem;
import net.minecraft.world.damagesource.DamageSources;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.material.Fluid;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.level.material.Fluids;
import net.minecraft.world.level.redstone.CollectingNeighborUpdater;
import net.minecraft.world.level.storage.LevelData;
import net.minecraft.world.level.storage.PrimaryLevelData;
import net.minecraft.world.level.storage.WorldData;
import net.minecraft.world.level.storage.loot.LootTable;
import net.minecraft.world.ticks.LevelTicks;
import sun.misc.Unsafe;

public final class EntityDataOracle {
    private static final Unsafe UNSAFE = unsafe();
    /** 判断初始值是否随机时，每种实体再多建几只。 / Extra instances per type for the randomness check. */
    private static final int STABILITY_ROUNDS = 4;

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
            LayeredRegistryAccess<RegistryLayer> initial = RegistryLayer.createRegistryAccess();
            List<Registry.PendingTags<?>> staticTags =
                    TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
            RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
            List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
            RegistryAccess.Frozen world = RegistryDataLoader
                    .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                    .join();
            LayeredRegistryAccess<RegistryLayer> layers = initial.replaceFrom(RegistryLayer.WORLD, world);
            ReloadableServerResources managers = ReloadableServerResources
                    .loadResources(resources, layers, staticTags, FeatureFlags.DEFAULT_FLAGS,
                            Commands.CommandSelection.DEDICATED, LevelBasedPermissionSet.GAMEMASTER,
                            ForkJoinPool.commonPool(), Runnable::run)
                    .get();
            managers.updateComponentsAndStaticRegistryTags();
            RegistryAccess.Frozen registries = layers.compositeAccess();
            FakeLevel level = FakeLevel.create(managers, registries);

            Field itemsById = field(SynchedEntityData.class, "itemsById");
            Field initialValue = field(SynchedEntityData.DataItem.class, "initialValue");
            HexFormat hex = HexFormat.of();
            for (EntityType<?> type : BuiltInRegistries.ENTITY_TYPE) {
                JsonObject line = new JsonObject();
                line.addProperty("name", BuiltInRegistries.ENTITY_TYPE.getKey(type).toString());
                Entity entity;
                try {
                    entity = create(type, level);
                } catch (Throwable error) {
                    line.addProperty("error", error.toString());
                    out.write(line.toString());
                    out.write('\n');
                    continue;
                }
                if (entity == null) {
                    line.addProperty("error", "EntityType.create returned null");
                    out.write(line.toString());
                    out.write('\n');
                    continue;
                }
                SynchedEntityData.DataItem<?>[] items =
                        (SynchedEntityData.DataItem<?>[]) itemsById.get(entity.getEntityData());
                // 有的初始值每个实例随机（僵尸村民的职业取自 `initializeZombieVillagerData`），
                // 多建几只比一比，变了的槽位标成不稳定，Bamboo 一侧只核对序列化器。
                // Some initial values are random per instance (a zombie villager's profession
                // comes from `initializeZombieVillagerData`); create a few more and mark the
                // slots that change as unstable, where the Bamboo side checks the serializer only.
                List<SynchedEntityData.DataItem<?>[]> others = new ArrayList<>();
                for (int round = 0; round < STABILITY_ROUNDS; round += 1) {
                    others.add((SynchedEntityData.DataItem<?>[]) itemsById.get(create(type, level).getEntityData()));
                }
                JsonArray slots = new JsonArray();
                for (int index = 0; index < items.length; index += 1) {
                    JsonObject slot = slot(items[index], initialValue.get(items[index]), registries, hex);
                    boolean stable = true;
                    for (SynchedEntityData.DataItem<?>[] other : others) {
                        JsonObject again = slot(other[index], initialValue.get(other[index]), registries, hex);
                        stable &= again.get("initial").equals(slot.get("initial"));
                    }
                    slot.addProperty("stable", stable);
                    slots.add(slot);
                }
                line.add("slots", slots);
                out.write(line.toString());
                out.write('\n');
            }
        }
    }

    private static Entity create(EntityType<?> type, FakeLevel level) {
        if (type == EntityTypes.PLAYER) {
            return new Player(level, new GameProfile(UUID.randomUUID(), "Schema")) {
                @Override
                public GameType gameMode() {
                    return GameType.CREATIVE;
                }
            };
        }
        return type.create(level, EntitySpawnReason.LOAD);
    }

    /** 一个槽位：ID、序列化器 ID、初始值按 `DataValue.write` 编出的字节。 */
    @SuppressWarnings("unchecked")
    private static <T> JsonObject slot(
            SynchedEntityData.DataItem<T> item, Object initial, RegistryAccess registries, HexFormat hex) {
        EntityDataAccessor<T> accessor = item.getAccessor();
        ByteBuf raw = Unpooled.buffer();
        RegistryFriendlyByteBuf buffer = new RegistryFriendlyByteBuf(raw, registries);
        SynchedEntityData.DataValue.create(accessor, (T) initial).write(buffer);
        byte[] bytes = new byte[raw.readableBytes()];
        raw.readBytes(bytes);
        raw.release();
        JsonObject slot = new JsonObject();
        slot.addProperty("id", accessor.id());
        slot.addProperty("serializer", EntityDataSerializers.getSerializedId(accessor.serializer()));
        slot.addProperty("initial", hex.formatHex(bytes));
        slot.addProperty("text", String.valueOf(initial));
        return slot;
    }

    private static final class FakeServer extends DedicatedServer {
        private ReloadableServerResources managers;
        private GameRules rules;
        private ServerDebugSubscribers debugSubscribers;

        private FakeServer() {
            super(null, null, null, null, null, null, null, null, null, null);
        }

        @Override
        public ServerDebugSubscribers debugSubscribers() {
            return debugSubscribers;
        }

        @Override
        public net.minecraft.world.item.crafting.RecipeManager getRecipeManager() {
            return managers.getRecipeManager();
        }

        @Override
        public ReloadableServerRegistries.Holder reloadableRegistries() {
            return new ReloadableServerRegistries.Holder(managers.fullRegistries().lookup()) {
                @Override
                public LootTable getLootTable(net.minecraft.resources.ResourceKey<LootTable> key) {
                    return LootTable.EMPTY;
                }
            };
        }

        @Override
        public GameRules getGameRules() {
            return rules;
        }

        @Override
        public WorldData getWorldData() {
            LevelSettings settings = new LevelSettings("entity-data", GameType.CREATIVE,
                    LevelSettings.DifficultySettings.DEFAULT, true, WorldDataConfiguration.DEFAULT);
            return new PrimaryLevelData(settings, PrimaryLevelData.SpecialWorldProperty.NONE, Lifecycle.stable());
        }
    }

    private static final class FakeLevel extends ServerLevel {
        private LevelTicks<Block> blockTicks;
        private LevelTicks<Fluid> fluidTicks;
        private ServerScoreboard scoreboard;

        private FakeLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        static FakeLevel create(ReloadableServerResources managers, RegistryAccess.Frozen registries) {
            FakeServer server = allocate(FakeServer.class);
            server.managers = managers;
            server.rules = new GameRules(FeatureFlags.DEFAULT_FLAGS);
            server.debugSubscribers = new ServerDebugSubscribers(server);
            FakeLevel level = allocate(FakeLevel.class);
            level.blockTicks = new LevelTicks<>(key -> true);
            level.fluidTicks = new LevelTicks<>(key -> true);
            level.scoreboard = new ServerScoreboard(server);
            ServerChunkCache source = allocate(ServerChunkCache.class);
            ChunkMap map = allocate(ChunkMap.class);
            set(ChunkMap.class, map, "entityMap", new Int2ObjectOpenHashMap<>());
            set(ServerChunkCache.class, source, "chunkMap", map);
            set(Level.class, level, "neighborUpdater", new CollectingNeighborUpdater(level, 1_000_000));
            set(Level.class, level, "random", RandomSource.create(0L));
            set(Level.class, level, "soundSeedGenerator", RandomSource.create(0L));
            set(Level.class, level, "dimensionTypeRegistration",
                    registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.OVERWORLD));
            set(Level.class, level, "dimension", Level.OVERWORLD);
            set(Level.class, level, "registryAccess", registries);
            set(Level.class, level, "palettedContainerFactory", PalettedContainerFactory.create(registries));
            set(Level.class, level, "damageSources", new DamageSources(registries));
            set(Level.class, level, "thread", Thread.currentThread());
            set(ServerLevel.class, level, "players", new ArrayList<ServerPlayer>());
            set(ServerLevel.class, level, "server", server);
            set(ServerLevel.class, level, "chunkSource", source);
            set(ServerLevel.class, level, "environmentAttributes",
                    EnvironmentAttributeSystem.builder().addStaticLayers(level).build());
            return level;
        }

        @Override
        public int getSeaLevel() {
            return 63;
        }

        @Override
        public ServerScoreboard getScoreboard() {
            return scoreboard;
        }

        @Override
        public LevelData getLevelData() {
            return new LevelData() {
                @Override
                public RespawnData getRespawnData() {
                    return RespawnData.DEFAULT;
                }

                @Override
                public long getGameTime() {
                    return 0;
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
        public Difficulty getDifficulty() {
            return Difficulty.NORMAL;
        }

        @Override
        public BlockState getBlockState(BlockPos pos) {
            return Blocks.AIR.defaultBlockState();
        }

        @Override
        public FluidState getFluidState(BlockPos pos) {
            return Fluids.EMPTY.defaultFluidState();
        }

        @Override
        public LevelTicks<Block> getBlockTicks() {
            return blockTicks;
        }

        @Override
        public LevelTicks<Fluid> getFluidTicks() {
            return fluidTicks;
        }
    }

    private static Field field(Class<?> owner, String name) throws ReflectiveOperationException {
        Field field = owner.getDeclaredField(name);
        field.setAccessible(true);
        return field;
    }

    private static Unsafe unsafe() {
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

    private static void set(Class<?> owner, Object target, String name, Object value) {
        try {
            field(owner, name).set(target, value);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(owner.getName() + "." + name, error);
        }
    }
}
