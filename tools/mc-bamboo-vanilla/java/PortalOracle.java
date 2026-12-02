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
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.BlockUtil;
import net.minecraft.world.entity.EntityDimensions;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.NetherPortalBlock;
import net.minecraft.world.level.block.state.BlockState;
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
            RegistryAccess registries = load(resources);
            Holder<DimensionType> overworld =
                    registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.OVERWORLD);
            Holder<DimensionType> nether =
                    registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.NETHER);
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
            return true;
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
