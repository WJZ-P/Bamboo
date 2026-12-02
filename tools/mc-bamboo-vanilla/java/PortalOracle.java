import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.Random;
import java.util.concurrent.ForkJoinPool;
import it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.TagParser;
import net.minecraft.core.Direction;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerChunkCache;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.BlockUtil;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.entity.EntityDimensions;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.NetherPortalBlock;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.entity.TheEndGatewayBlockEntity;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.storage.TagValueInput;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.level.portal.PortalForcer;
import net.minecraft.world.level.portal.PortalShape;
import net.minecraft.world.phys.Vec3;
import sun.misc.Unsafe;

/**
 * 下界传送门的对拍（多维度 D7）：在假世界里按种子造一片地形（和 Rust 一侧用同一个
 * `java.util.Random` 序列造），跑官方 `PortalForcer.createPortal`，记下按顺序写的方块和返回的
 * 矩形；再在建好的门里取一个实体位置，跑 `BlockUtil.getLargestRectangleAround` 和
 * `PortalShape.getRelativePosition`。每个场景一行 JSON。
 *
 * Nether portal oracle (multi-dimension D7): builds seeded terrain in a fake
 * world (the Rust side replays the same `java.util.Random` sequence), runs
 * vanilla `PortalForcer.createPortal` and records the writes in order and the
 * rectangle, then the largest rectangle and relative position of an entity
 * inside the new portal. One JSON line per case.
 */
public final class PortalOracle {
    private static final Unsafe UNSAFE = loadUnsafe();
    static final int CASES = 64;
    static final long SEED = 7_000_003L;

    public static void main(String[] args) throws Exception {
        PrintStream log = new PrintStream(new FileOutputStream(FileDescriptor.err), true, StandardCharsets.UTF_8);
        FileOutputStream stdout = new FileOutputStream(FileDescriptor.out);
        System.setOut(log);
        try {
            run(stdout, args.length > 0 && args[0].equals("end-gateway"));
        } catch (Throwable error) {
            error.printStackTrace(log);
            System.exit(1);
        }
        System.exit(0);
    }

    private static void run(FileOutputStream stdout, boolean gateways) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
        repository.reload();
        repository.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                        new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected());
                Writer out = new OutputStreamWriter(stdout, StandardCharsets.UTF_8)) {
            RegistryAccess registries = load(resources);
            Holder<DimensionType> overworld =
                    registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.OVERWORLD);
            Holder<DimensionType> nether =
                    registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.NETHER);
            if (gateways) {
                runGateways(registries, overworld, out);
                return;
            }
            for (int index = 0; index < CASES; index++) {
                // 连续的种子第一个 `nextInt(2)` 几乎一样，先打散。
                // Consecutive seeds give nearly the same first `nextInt(2)`; spread them.
                Random random = new Random(SEED + index * 0x9E3779B97F4A7C15L);
                boolean inNether = random.nextInt(2) == 0;
                FakeLevel level = FakeLevel.create(registries, inNether ? nether : overworld,
                        inNether ? Level.NETHER : Level.OVERWORLD);
                Scene scene = Scene.build(random, level, inNether);
                level.writes.clear();
                Optional<BlockUtil.FoundRectangle> rect =
                        new PortalForcer(level).createPortal(scene.target, scene.axis);
                StringBuilder line = new StringBuilder();
                line.append("{\"case\":").append(index)
                        .append(",\"dim\":\"").append(inNether ? "nether" : "overworld").append('"')
                        .append(",\"target\":").append(pos(scene.target))
                        .append(",\"axis\":\"").append(scene.axis.getName()).append('"')
                        .append(",\"writes\":[").append(String.join(",", level.writes)).append(']');
                if (rect.isPresent()) {
                    BlockUtil.FoundRectangle found = rect.get();
                    line.append(",\"rect\":").append(rectangle(found));
                    // 门里任取一格，量最大矩形；再取一个实体位置量相对位置。
                    // Pick a cell of the portal for the rectangle, then an entity spot.
                    BlockPos cell = found.minCorner.relative(scene.axis, random.nextInt(2)).above(random.nextInt(3));
                    BlockState state = level.getBlockState(cell);
                    BlockUtil.FoundRectangle around = BlockUtil.getLargestRectangleAround(cell, scene.axis, 21,
                            Direction.Axis.Y, 21, at -> level.getBlockState(at) == state);
                    Vec3 spot = new Vec3(cell.getX() + random.nextDouble(), cell.getY() + random.nextDouble(),
                            cell.getZ() + random.nextDouble());
                    float width = 0.25F + random.nextInt(8) * 0.25F;
                    float height = 0.5F + random.nextInt(8) * 0.5F;
                    Vec3 relative = PortalShape.getRelativePosition(around, scene.axis, spot,
                            EntityDimensions.scalable(width, height));
                    line.append(",\"around\":").append(rectangle(around))
                            .append(",\"relative\":[").append(relative.x).append(',').append(relative.y)
                            .append(',').append(relative.z).append(']');
                } else {
                    line.append(",\"rect\":null");
                }
                line.append('}');
                out.write(line.toString());
                out.write('\n');
            }
        }
    }

    /**
     * 在稀疏布局里直接运行折跃门方块实体的出口解析和存档往返。
     * Resolve end gateway exits and round-trip their save data on sparse terrain.
     */
    private static void runGateways(RegistryAccess registries, Holder<DimensionType> overworld,
            Writer out) throws Exception {
        var end = registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.END);
        String[] data = {
            "{}", "{}", "{}", "{Age:79L}", "{}", "{}",
            "{Age:2401L,exit_portal:[I;-1041,84,1],ExactTeleport:1b}",
            "{Age:210,exit_portal:[1056,84,0],ExactTeleport:0b}",
            "{Age:-19L,exit_portal:[I;30000000,7,0],ExactTeleport:1b}",
            "{exit_portal:[I;1,2]}",
            "{exit_portal:[B;1b,67b,-2b],ExactTeleport:1b}",
            "{exit_portal:[L;1L,67L,-2L],ExactTeleport:1b}",
            "{exit_portal:[I;-30000000,20000000,0],ExactTeleport:1b}",
            "{exit_portal:[I;1056,84,0],ExactTeleport:1}",
            "{exit_portal:[I;1056,84,0,91],ExactTeleport:1b}",
            "{Age:-1.5d,exit_portal:[1056.0d,84.0d,-0.3d],ExactTeleport:256}",
            "{Age:-1.5f,exit_portal:[I;-30000000,-20000000,0],ExactTeleport:-0.5f}",
        };
        for (int index = 0; index < data.length; index++) {
            boolean inEnd = index < 8 && index != 6;
            BlockPos entry = switch (index) {
                case 1 -> new BlockPos(93, 75, -55);
                case 5 -> new BlockPos(0, 75, 0);
                default -> new BlockPos(96, 75, 0);
            };
            FakeLevel level = FakeLevel.create(registries, inEnd ? end : overworld,
                    inEnd ? Level.END : Level.OVERWORLD);
            level.sections = new Long2ObjectOpenHashMap<>();
            level.gateways = new Long2ObjectOpenHashMap<>();
            level.chunkSource = allocate(GatewayChunks.class);
            put(Level.class, level, "palettedContainerFactory", PalettedContainerFactory.create(registries));
            level.setBlockAndUpdate(entry, Blocks.END_GATEWAY.defaultBlockState());
            TheEndGatewayBlockEntity gateway = level.gateways.get(entry.asLong());
            gateway.loadCustomOnly(TagValueInput.create(ProblemReporter.DISCARDING,
                    registries, TagParser.parseCompoundFully(data[index])));
            if (index == 2) {
                level.setBlockAndUpdate(new BlockPos(1024, 54, 0), Blocks.END_STONE.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1008, 60, 0), Blocks.END_STONE.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1008, 60, 2), Blocks.END_STONE.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1007, 72, 0), Blocks.BEDROCK.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1007, 68, 1), Blocks.END_STONE.defaultBlockState());
            } else if (index == 3 || index == 7) {
                level.setBlockAndUpdate(new BlockPos(1056, 50, 0), Blocks.END_STONE.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1056, 51, 0), Blocks.STONE.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1057, 51, 3), Blocks.END_STONE.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1058, 50, 0), Blocks.END_STONE.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1058, 74, 0), Blocks.BEDROCK.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1056, 81, 0), Blocks.STONE.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1055, 76, -1), Blocks.STONE.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1055, 76, 1), Blocks.END_STONE.defaultBlockState());
                level.setBlockAndUpdate(new BlockPos(1055, 79, -1), Blocks.GLASS_PANE.defaultBlockState());
            } else if (index == 4) {
                for (int x = 1024; x >= 768; x -= 16) {
                    level.setBlockAndUpdate(new BlockPos(x, 54, 0), Blocks.END_STONE.defaultBlockState());
                }
            } else if (index == 5) {
                level.setBlockAndUpdate(new BlockPos(3, 5, 2), Blocks.BEDROCK.defaultBlockState());
            }
            JsonObject result = new JsonObject();
            result.addProperty("case", index);
            result.addProperty("end", inEnd);
            result.add("entry", JsonParser.parseString(pos(entry)));
            result.addProperty("inputTag", data[index]);
            result.add("terrain", writes(level));
            level.writes.clear();
            result.addProperty("loadedTag", gateway.getUpdateTag(registries).toString());
            result.add("landing", vector(gateway.getPortalPosition(level, entry)));
            result.add("writes", writes(level));
            CompoundTag saved = gateway.getUpdateTag(registries);
            result.addProperty("entryTag", saved.toString());
            var returning = new JsonArray();
            level.gateways.long2ObjectEntrySet().stream()
                    .filter(gate -> gate.getLongKey() != entry.asLong())
                    .forEach(gate -> {
                        var linked = new JsonObject();
                        linked.add("pos", JsonParser.parseString(pos(BlockPos.of(gate.getLongKey()))));
                        linked.addProperty("tag", gate.getValue().getUpdateTag(registries).toString());
                        returning.add(linked);
                    });
            result.add("returning", returning);
            var copy = new TheEndGatewayBlockEntity(entry, Blocks.END_GATEWAY.defaultBlockState());
            copy.loadCustomOnly(TagValueInput.create(ProblemReporter.DISCARDING, registries, saved));
            level.writes.clear();
            result.add("roundTrip", vector(copy.getPortalPosition(level, entry)));
            result.add("roundTripWrites", writes(level));
            result.addProperty("roundTripTag", copy.getUpdateTag(registries).toString());
            out.write(result.toString());
            out.write('\n');
        }
    }

    private static JsonArray writes(FakeLevel level) {
        return JsonParser.parseString("[" + String.join(",", level.writes) + "]").getAsJsonArray();
    }

    private static com.google.gson.JsonElement vector(Vec3 point) {
        if (point == null) return com.google.gson.JsonNull.INSTANCE;
        return JsonParser.parseString("[" + point.x + "," + point.y + "," + point.z + "]");
    }

    private static final class GatewayChunks extends ServerChunkCache {
        private GatewayChunks() {
            super(null, null, null, null, null, null, 0, 0, false, null);
        }

        @Override
        public ChunkGenerator getGenerator() { return null; }
    }

    /** 场景：地形和目标点。和 Rust 一侧的 `Scene::build` 取随机数的顺序一模一样。 */
    private record Scene(BlockPos target, Direction.Axis axis) {
        static Scene build(Random random, FakeLevel level, boolean inNether) {
            int tx = random.nextInt(200) - 100;
            int tz = random.nextInt(200) - 100;
            int base = inNether ? 30 + random.nextInt(60) : 50 + random.nextInt(30);
            int ty = random.nextInt(260) - 80;
            Direction.Axis axis = random.nextBoolean() ? Direction.Axis.X : Direction.Axis.Z;
            int style = random.nextInt(4);
            BlockState ground = inNether ? Blocks.NETHERRACK.defaultBlockState() : Blocks.STONE.defaultBlockState();
            BlockState fluid = inNether ? Blocks.LAVA.defaultBlockState() : Blocks.WATER.defaultBlockState();
            for (int x = tx - 20; x <= tx + 20; x++) {
                for (int z = tz - 20; z <= tz + 20; z++) {
                    int top = style == 1 ? base + random.nextInt(5) : style == 3 ? base + 40 : base;
                    for (int y = top - 6; y <= top; y++) {
                        level.blocks.put(BlockPos.asLong(x, y, z), ground);
                    }
                    if (style == 2) {
                        for (int y = top + 1; y <= top + 3; y++) {
                            level.blocks.put(BlockPos.asLong(x, y, z), fluid);
                        }
                    }
                    if (inNether) {
                        level.blocks.put(BlockPos.asLong(x, 127, z), Blocks.BEDROCK.defaultBlockState());
                    }
                }
            }
            return new Scene(new BlockPos(tx, ty, tz), axis);
        }
    }

    static String pos(BlockPos pos) {
        return "[" + pos.getX() + "," + pos.getY() + "," + pos.getZ() + "]";
    }

    static String rectangle(BlockUtil.FoundRectangle rect) {
        return "[" + rect.minCorner.getX() + "," + rect.minCorner.getY() + "," + rect.minCorner.getZ() + ","
                + rect.axis1Size + "," + rect.axis2Size + "]";
    }

    static String describe(BlockState state) {
        String name = BuiltInRegistries.BLOCK.getKey(state.getBlock()).toString();
        if (state.hasProperty(NetherPortalBlock.AXIS)) {
            name += "[axis=" + state.getValue(NetherPortalBlock.AXIS).getName() + "]";
        }
        return name;
    }

    /** 和别的对拍一样整套加载，方块标签（`blocks_motion_in_heightmap` 等）才绑上。 */
    private static RegistryAccess load(CloseableResourceManager resources) throws Exception {
        var initial = RegistryLayer.createRegistryAccess();
        List<Registry.PendingTags<?>> staticTags =
                TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
        RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
        List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
        RegistryAccess.Frozen world = RegistryDataLoader.load(
                        resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                .join();
        var layers = initial.replaceFrom(RegistryLayer.WORLD, world);
        net.minecraft.server.ReloadableServerResources managers =
                net.minecraft.server.ReloadableServerResources.loadResources(
                                resources,
                                layers,
                                staticTags,
                                net.minecraft.world.flag.FeatureFlags.DEFAULT_FLAGS,
                                net.minecraft.commands.Commands.CommandSelection.DEDICATED,
                                net.minecraft.server.permissions.LevelBasedPermissionSet.GAMEMASTER,
                                ForkJoinPool.commonPool(),
                                Runnable::run)
                        .get();
        managers.updateComponentsAndStaticRegistryTags();
        return (RegistryAccess) managers.fullRegistries().lookup();
    }

    /** 只有方块表和边界的 `ServerLevel`，记下每次写方块。 */
    private static final class FakeLevel extends ServerLevel {
        private Long2ObjectOpenHashMap<BlockState> blocks;
        private net.minecraft.world.level.border.WorldBorder border;
        private List<String> writes;
        private Long2ObjectOpenHashMap<LevelChunk> sections;
        private Long2ObjectOpenHashMap<TheEndGatewayBlockEntity> gateways;
        private ServerChunkCache chunkSource;

        private FakeLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        static FakeLevel create(RegistryAccess registries, Holder<DimensionType> type, ResourceKey<Level> key) {
            FakeLevel level = allocate(FakeLevel.class);
            level.blocks = new Long2ObjectOpenHashMap<>();
            level.border = new net.minecraft.world.level.border.WorldBorder();
            level.writes = new ArrayList<>();
            put(Level.class, level, "dimensionTypeRegistration", type);
            put(Level.class, level, "dimension", key);
            put(Level.class, level, "registryAccess", registries);
            put(Level.class, level, "random", net.minecraft.util.RandomSource.create(1L));
            put(Level.class, level, "thread", Thread.currentThread());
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
            writes.add("[" + pos.getX() + "," + pos.getY() + "," + pos.getZ() + ",\"" + describe(state) + "\","
                    + flags + "]");
            blocks.put(pos.asLong(), state);
            if (gateways != null) {
                if (state.is(Blocks.END_GATEWAY)) {
                    gateways.computeIfAbsent(pos.asLong(),
                            ignored -> new TheEndGatewayBlockEntity(pos.immutable(), state));
                } else {
                    gateways.remove(pos.asLong());
                }
                LevelChunk loaded = sections.get(ChunkPos.pack(pos.getX() >> 4, pos.getZ() >> 4));
                if (loaded != null) setChunkBlock(loaded, pos, state);
            }
            return true;
        }

        @Override
        public BlockEntity getBlockEntity(BlockPos pos) {
            return gateways == null ? super.getBlockEntity(pos) : gateways.get(pos.asLong());
        }

        @Override
        public ServerChunkCache getChunkSource() {
            return chunkSource == null ? super.getChunkSource() : chunkSource;
        }

        @Override
        public ChunkAccess getChunk(int x, int z, ChunkStatus status, boolean load) {
            if (sections == null) return super.getChunk(x, z, status, load);
            return sections.computeIfAbsent(ChunkPos.pack(x, z), ignored -> {
                var chunk = new LevelChunk(this, new ChunkPos(x, z));
                blocks.forEach((packed, state) -> {
                    var pos = BlockPos.of(packed);
                    if (pos.getX() >> 4 == x && pos.getZ() >> 4 == z) setChunkBlock(chunk, pos, state);
                });
                return chunk;
            });
        }

        private static void setChunkBlock(LevelChunk chunk, BlockPos pos, BlockState state) {
            int index = chunk.getSectionIndex(pos.getY());
            if (index >= 0 && index < chunk.getSectionsCount()) {
                chunk.getSection(index).setBlockState(
                        pos.getX() & 15, pos.getY() & 15, pos.getZ() & 15, state, false);
            }
        }

        @Override
        public int getHeight(Heightmap.Types type, int x, int z) {
            for (int y = getMaxY(); y >= getMinY(); y--) {
                if (type.isOpaque().test(getBlockState(new BlockPos(x, y, z)))) {
                    return y + 1;
                }
            }
            return getMinY();
        }

        @Override
        public net.minecraft.world.level.border.WorldBorder getWorldBorder() {
            return border;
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
}
