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
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.Random;
import java.util.concurrent.ForkJoinPool;
import java.util.function.Predicate;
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
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ServerTickRateManager;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.level.ServerChunkCache;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.level.TicketType;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.sounds.SoundEvent;
import net.minecraft.sounds.SoundSource;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.BlockUtil;
import net.minecraft.util.ProblemReporter;
import net.minecraft.util.RandomSource;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.Difficulty;
import net.minecraft.world.TickRateManager;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityDimensions;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.PortalProcessor;
import net.minecraft.world.entity.ai.village.poi.PoiManager;
import net.minecraft.world.entity.ai.village.poi.PoiType;
import net.minecraft.world.entity.ai.village.poi.PoiTypes;
import net.minecraft.world.entity.animal.pig.Pig;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.flag.FeatureFlagSet;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.BlockGetter;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.LevelReader;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.NetherPortalBlock;
import net.minecraft.world.level.block.SlabBlock;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.entity.TheEndGatewayBlockEntity;
import net.minecraft.world.level.block.state.properties.SlabType;
import net.minecraft.world.level.border.WorldBorder;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.chunk.storage.ChunkIOErrorReporter;
import net.minecraft.world.level.chunk.storage.RegionStorageInfo;
import net.minecraft.world.level.storage.TagValueInput;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.level.portal.PortalForcer;
import net.minecraft.world.level.portal.PortalShape;
import net.minecraft.world.level.storage.LevelData;
import net.minecraft.world.level.storage.PrimaryLevelData;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.phys.shapes.VoxelShape;
import sun.misc.Unsafe;

/**
 * 下界传送门的对拍（多维度 D7 及后续补全）：
 * 1. `create`：按种子造地形，跑官方 `PortalForcer.createPortal`、`BlockUtil.getLargestRectangleAround`
 *    和 `PortalShape.getRelativePosition`；
 * 2. `closest`：在假 `PoiManager` 上跑官方 `PortalForcer.findClosestPortalPosition`（距离平方、Y、边界、
 *    半径 16/128、水平轴属性和 POI 类型过滤）；
 * 3. `free`：在障碍物布局上跑官方 `PortalShape.findCollisionFreePosition`（出口防卡位）；
 * 4. `entity`：物品（`ItemEntity`）与生物（`Pig`）从下界穿到主世界（出口轴旋转 90°）的逐刻状态。
 * 带参数 `end-gateway` 时只跑折跃门方块实体的出口解析和存档往返（`runGateways`）。
 *
 * Nether portal oracle: vanilla `createPortal`, `findClosestPortalPosition`,
 * `findCollisionFreePosition`, and tick-by-tick entity travel (item and pig).
 * With the `end-gateway` argument it only runs the end gateway exit and
 * save round-trip cases (`runGateways`).
 */
public final class PortalOracle {
    private static final Unsafe UNSAFE = loadUnsafe();
    static final int CREATE_CASES = 64;
    static final int CLOSEST_CASES = 32;
    static final int FREE_CASES = 32;
    static final int ENTITY_TICKS = 8;
    static final long SEED = 7_000_003L;
    static final long CLOSEST_SEED = 9_000_011L;
    static final long FREE_SEED = 11_000_023L;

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
            } else {
                runCreateCases(out, registries, overworld, nether);
                runClosestCases(out, registries, overworld, nether);
                runFreeCases(out, registries, overworld, nether);
                runEntityCase(out, registries, overworld, nether, "item");
                runEntityCase(out, registries, overworld, nether, "pig");
            }
            out.flush();
        }
    }

    /** 1. 建门、最大矩形与相对位置。 */
    private static void runCreateCases(Writer out, RegistryAccess registries,
            Holder<DimensionType> overworld, Holder<DimensionType> nether) throws Exception {
        for (int index = 0; index < CREATE_CASES; index++) {
            Random random = new Random(SEED + index * 0x9E3779B97F4A7C15L);
            boolean inNether = random.nextInt(2) == 0;
            FakeLevel level = FakeLevel.create(null, registries, inNether ? nether : overworld,
                    inNether ? Level.NETHER : Level.OVERWORLD, null);
            Scene scene = Scene.build(random, level, inNether);
            level.writes.clear();
            Optional<BlockUtil.FoundRectangle> rect =
                    new PortalForcer(level).createPortal(scene.target, scene.axis);
            StringBuilder line = new StringBuilder();
            line.append("{\"type\":\"create\",\"case\":").append(index)
                    .append(",\"dim\":\"").append(inNether ? "nether" : "overworld").append('"')
                    .append(",\"target\":").append(pos(scene.target))
                    .append(",\"axis\":\"").append(scene.axis.getName()).append('"')
                    .append(",\"writes\":[").append(String.join(",", level.writes)).append(']');
            if (rect.isPresent()) {
                BlockUtil.FoundRectangle found = rect.get();
                line.append(",\"rect\":").append(rectangle(found));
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
            line.append("}\n");
            out.write(line.toString());
        }
    }

    /** 2. `PortalForcer.findClosestPortalPosition`（距离平方、Y、边界、半径 16/128、方块属性与 POI 类型）。 */
    private static void runClosestCases(Writer out, RegistryAccess registries,
            Holder<DimensionType> overworld, Holder<DimensionType> nether) throws Exception {
        Holder<PoiType> portalPoi = registries.lookupOrThrow(Registries.POINT_OF_INTEREST_TYPE)
                .getOrThrow(PoiTypes.NETHER_PORTAL);
        Holder<PoiType> homePoi = registries.lookupOrThrow(Registries.POINT_OF_INTEREST_TYPE)
                .getOrThrow(PoiTypes.HOME);
        Path dir = Files.createTempDirectory("bamboo-portal-closest");
        try {
            for (int index = 0; index < CLOSEST_CASES; index++) {
                Random random = new Random(CLOSEST_SEED + index * 0x9E3779B97F4A7C15L);
                boolean toNether = random.nextInt(2) == 0;
                int radius = toNether ? 16 : 128;
                Holder<DimensionType> dimType = toNether ? nether : overworld;
                ResourceKey<Level> dimKey = toNether ? Level.NETHER : Level.OVERWORLD;
                LevelHeightAccessor height = LevelHeightAccessor.create(
                        dimType.value().minY(), dimType.value().height());
                try (InMemoryPoiManager poi = new InMemoryPoiManager(dimKey, dir.resolve("c" + index),
                        registries, height)) {
                    FakeLevel level = FakeLevel.create(null, registries, dimType, dimKey, poi);
                    int ox = random.nextInt(200) - 100;
                    int oy = toNether ? 20 + random.nextInt(80) : -20 + random.nextInt(140);
                    int oz = random.nextInt(200) - 100;
                    BlockPos origin = new BlockPos(ox, oy, oz);
                    WorldBorder border = new WorldBorder();
                    boolean shrunk = random.nextInt(3) == 0;
                    if (shrunk) {
                        double cx = ox + random.nextInt(21) - 10;
                        double cz = oz + random.nextInt(21) - 10;
                        double size = (toNether ? 10 : 60) + random.nextInt(toNether ? 24 : 180);
                        border.setCenter(cx, cz);
                        border.setSize(size);
                    }
                    int count = 6 + random.nextInt(7);
                    boolean forceEmpty = index % 8 == 7;
                    for (int i = 0; i < count; i++) {
                        int dx;
                        int dy;
                        int dz;
                        if (i == 0 && !forceEmpty) {
                            // 刻意放一对等距、不同 Y 的候选，钉住 `thenComparingInt(getY)`。
                            int d = 2 + random.nextInt(Math.max(2, radius / 4));
                            int hy = 1 + random.nextInt(6);
                            BlockPos high = new BlockPos(ox + d, oy + hy, oz);
                            BlockPos low = new BlockPos(ox + d, oy - hy, oz);
                            BlockState ps = Blocks.NETHER_PORTAL.defaultBlockState();
                            level.blocks.put(high.asLong(), ps);
                            level.blocks.put(low.asLong(), ps);
                            poi.add(high, portalPoi);
                            poi.add(low, portalPoi);
                            continue;
                        } else if (i == 1) {
                            // 恰好在半径边界外 1 格，确认不会选中。
                            dx = radius + 1;
                            dy = 0;
                            dz = 0;
                        } else if (i == 2 && !forceEmpty) {
                            // 恰好在半径边界上（|dx| == radius），确认会被包含。
                            dx = radius;
                            dy = 0;
                            dz = 0;
                        } else {
                            int span = radius + 6;
                            dx = random.nextInt(span * 2 + 1) - span;
                            dy = random.nextInt(31) - 15;
                            dz = random.nextInt(span * 2 + 1) - span;
                        }
                        BlockPos at = new BlockPos(ox + dx, oy + dy, oz + dz);
                        int kind = random.nextInt(6);
                        if (forceEmpty) {
                            // 全部给石头（无 HORIZONTAL_AXIS）或 HOME POI，确保返回空。
                            kind = (i % 2 == 0) ? 4 : 5;
                        }
                        if (kind == 4) {
                            // 有传送门 POI 但方块是石头（缺 HORIZONTAL_AXIS）。
                            level.blocks.put(at.asLong(), Blocks.STONE.defaultBlockState());
                            poi.add(at, portalPoi);
                        } else if (kind == 5) {
                            // 非传送门 POI（HOME），即使方块是传送门也不应入选。
                            level.blocks.put(at.asLong(), Blocks.NETHER_PORTAL.defaultBlockState());
                            poi.add(at, homePoi);
                        } else {
                            Direction.Axis ax = (kind % 2 == 0) ? Direction.Axis.X : Direction.Axis.Z;
                            level.blocks.put(at.asLong(),
                                    Blocks.NETHER_PORTAL.defaultBlockState().setValue(NetherPortalBlock.AXIS, ax));
                            poi.add(at, portalPoi);
                        }
                    }
                    Optional<BlockPos> found =
                            new PortalForcer(level).findClosestPortalPosition(origin, toNether, border);
                    StringBuilder line = new StringBuilder();
                    line.append("{\"type\":\"closest\",\"case\":").append(index)
                            .append(",\"nether\":").append(toNether)
                            .append(",\"origin\":").append(pos(origin))
                            .append(",\"found\":").append(found.map(PortalOracle::pos).orElse("null"))
                            .append("}\n");
                    out.write(line.toString());
                }
            }
        } finally {
            deleteTree(dir);
        }
    }

    /** 3. `PortalShape.findCollisionFreePosition`（出口防卡位）。 */
    private static void runFreeCases(Writer out, RegistryAccess registries,
            Holder<DimensionType> overworld, Holder<DimensionType> nether) throws Exception {
        float[][] sizes = {
                {0.25F, 0.25F},
                {0.6F, 1.8F},
                {0.9F, 0.9F},
                {1.4F, 2.7F},
                {4.5F, 1.8F},
                {0.6F, 4.5F},
        };
        BlockState[] obstacles = {
                Blocks.STONE.defaultBlockState(),
                Blocks.OBSIDIAN.defaultBlockState(),
                Blocks.STONE_SLAB.defaultBlockState().setValue(SlabBlock.TYPE, SlabType.BOTTOM),
                Blocks.STONE_SLAB.defaultBlockState().setValue(SlabBlock.TYPE, SlabType.TOP),
                Blocks.OAK_FENCE.defaultBlockState(),
        };
        for (int index = 0; index < FREE_CASES; index++) {
            Random random = new Random(FREE_SEED + index * 0x9E3779B97F4A7C15L);
            FakeLevel level = FakeLevel.create(null, registries, overworld, Level.OVERWORLD, null);
            int bx = random.nextInt(40) - 20;
            int by = 64;
            int bz = random.nextInt(40) - 20;
            int style = index % 6;
            float[] size = sizes[random.nextInt(sizes.length)];
            double px = bx + 0.1 + random.nextDouble() * 0.8;
            double py = by + random.nextDouble() * 0.4;
            double pz = bz + 0.1 + random.nextDouble() * 0.8;
            // 地板。
            for (int dx = -3; dx <= 3; dx++) {
                for (int dz = -3; dz <= 3; dz++) {
                    level.blocks.put(BlockPos.asLong(bx + dx, by - 1, bz + dz), Blocks.STONE.defaultBlockState());
                }
            }
            if (style == 1) {
                // 单侧实心墙紧贴出口。
                int side = random.nextInt(4);
                int ox = side == 0 ? 1 : side == 1 ? -1 : 0;
                int oz = side == 2 ? 1 : side == 3 ? -1 : 0;
                for (int dy = 0; dy <= 3; dy++) {
                    level.blocks.put(BlockPos.asLong(bx + ox, by + dy, bz + oz), Blocks.OBSIDIAN.defaultBlockState());
                }
            } else if (style == 2) {
                // 矮天花板或顶部半砖。
                BlockState roof = obstacles[random.nextInt(obstacles.length)];
                for (int dx = -1; dx <= 1; dx++) {
                    for (int dz = -1; dz <= 1; dz++) {
                        level.blocks.put(BlockPos.asLong(bx + dx, by + 2, bz + dz), roof);
                    }
                }
            } else if (style == 3) {
                // 随机散落障碍物（含半砖、栅栏、方块）。
                for (int k = 0; k < 10; k++) {
                    int dx = random.nextInt(5) - 2;
                    int dy = random.nextInt(4);
                    int dz = random.nextInt(5) - 2;
                    BlockState block = obstacles[random.nextInt(obstacles.length)];
                    level.blocks.put(BlockPos.asLong(bx + dx, by + dy, bz + dz), block);
                }
            } else if (style == 4) {
                // 完全封死（没有空位，应原样返回）。
                for (int dx = -2; dx <= 2; dx++) {
                    for (int dy = 0; dy <= 4; dy++) {
                        for (int dz = -2; dz <= 2; dz++) {
                            level.blocks.put(BlockPos.asLong(bx + dx, by + dy, bz + dz),
                                    Blocks.STONE.defaultBlockState());
                        }
                    }
                }
            } else if (style == 5) {
                // 脚下台阶或墙角卡位。
                level.blocks.put(BlockPos.asLong(bx, by, bz),
                        Blocks.STONE_SLAB.defaultBlockState().setValue(SlabBlock.TYPE, SlabType.BOTTOM));
                level.blocks.put(BlockPos.asLong(bx + 1, by, bz), Blocks.OBSIDIAN.defaultBlockState());
                level.blocks.put(BlockPos.asLong(bx + 1, by + 1, bz), Blocks.OBSIDIAN.defaultBlockState());
            }
            Vec3 input = new Vec3(px, py, pz);
            Vec3 free = PortalShape.findCollisionFreePosition(input, level, null,
                    EntityDimensions.scalable(size[0], size[1]));
            StringBuilder line = new StringBuilder();
            line.append("{\"type\":\"free\",\"case\":").append(index)
                    .append(",\"pos\":[").append(free.x).append(',').append(free.y).append(',').append(free.z)
                    .append("]}\n");
            out.write(line.toString());
        }
    }

    /** 4. 实体过门逐刻结果：物品或猪，从下界穿到主世界（出口轴旋转 90°）。 */
    private static void runEntityCase(Writer out, RegistryAccess registries,
            Holder<DimensionType> overworldType, Holder<DimensionType> netherType, String kind) throws Exception {
        Holder<PoiType> portalPoi = registries.lookupOrThrow(Registries.POINT_OF_INTEREST_TYPE)
                .getOrThrow(PoiTypes.NETHER_PORTAL);
        Path dir = Files.createTempDirectory("bamboo-portal-entity-" + kind);
        try {
            FakeServer server = allocate(FakeServer.class);
            put(MinecraftServer.class, server, "tickRateManager", new ServerTickRateManager(server));
            put(MinecraftServer.class, server, "debugSubscribers",
                    new net.minecraft.util.debug.ServerDebugSubscribers(server));
            LevelHeightAccessor overworldHeight = LevelHeightAccessor.create(
                    overworldType.value().minY(), overworldType.value().height());
            LevelHeightAccessor netherHeight = LevelHeightAccessor.create(
                    netherType.value().minY(), netherType.value().height());
            try (InMemoryPoiManager owPoi = new InMemoryPoiManager(Level.OVERWORLD, dir.resolve("ow"),
                            registries, overworldHeight);
                    InMemoryPoiManager nePoi = new InMemoryPoiManager(Level.NETHER, dir.resolve("ne"),
                            registries, netherHeight)) {
                FakeLevel ow = FakeLevel.create(server, registries, overworldType, Level.OVERWORLD, owPoi);
                FakeLevel ne = FakeLevel.create(server, registries, netherType, Level.NETHER, nePoi);
                Map<ResourceKey<Level>, ServerLevel> levels = new LinkedHashMap<>();
                levels.put(Level.OVERWORLD, ow);
                levels.put(Level.NETHER, ne);
                put(MinecraftServer.class, server, "levels", levels);

                // 下界：y=63 地狱岩，(2, 64..66, 0..1) 沿 Z 轴门。
                for (int x = -8; x <= 8; x++) {
                    for (int z = -8; z <= 8; z++) {
                        ne.blocks.put(BlockPos.asLong(x, 63, z), Blocks.NETHERRACK.defaultBlockState());
                    }
                }
                BlockState nePortal = Blocks.NETHER_PORTAL.defaultBlockState()
                        .setValue(NetherPortalBlock.AXIS, Direction.Axis.Z);
                for (int z = -1; z <= 2; z++) {
                    for (int y = 63; y <= 67; y++) {
                        BlockPos at = new BlockPos(2, y, z);
                        if (z == -1 || z == 2 || y == 63 || y == 67) {
                            ne.blocks.put(at.asLong(), Blocks.OBSIDIAN.defaultBlockState());
                        } else {
                            ne.blocks.put(at.asLong(), nePortal);
                            nePoi.add(at, portalPoi);
                        }
                    }
                }
                // 主世界：y=63 石头，(16..17, 64..66, 0) 沿 X 轴门（转 90°）。
                for (int x = 8; x <= 24; x++) {
                    for (int z = -8; z <= 8; z++) {
                        ow.blocks.put(BlockPos.asLong(x, 63, z), Blocks.STONE.defaultBlockState());
                    }
                }
                BlockState owPortal = Blocks.NETHER_PORTAL.defaultBlockState()
                        .setValue(NetherPortalBlock.AXIS, Direction.Axis.X);
                for (int x = 15; x <= 18; x++) {
                    for (int y = 63; y <= 67; y++) {
                        BlockPos at = new BlockPos(x, y, 0);
                        if (x == 15 || x == 18 || y == 63 || y == 67) {
                            ow.blocks.put(at.asLong(), Blocks.OBSIDIAN.defaultBlockState());
                        } else {
                            ow.blocks.put(at.asLong(), owPortal);
                            owPoi.add(at, portalPoi);
                        }
                    }
                }

                Entity current;
                if ("item".equals(kind)) {
                    ItemEntity item = new ItemEntity(ne, 1.3, 64.5, 0.5, new ItemStack(Items.STONE, 1), 0.25, 0.0, 0.0);
                    item.setYRot(0.0F);
                    item.yRotO = 0.0F;
                    item.setPickUpDelay(0);
                    put(Entity.class, item, "random", RandomSource.create(12_345L));
                    current = item;
                } else {
                    Pig pig = EntityTypes.PIG.create(ne, EntitySpawnReason.COMMAND);
                    if (pig == null) {
                        throw new IllegalStateException("failed to create pig");
                    }
                    pig.setPos(1.1, 64.0, 0.5);
                    pig.setDeltaMovement(0.35, 0.0, 0.0);
                    pig.setYRot(-90.0F);
                    pig.yRotO = -90.0F;
                    pig.yHeadRot = -90.0F;
                    pig.yHeadRotO = -90.0F;
                    pig.yBodyRot = -90.0F;
                    pig.yBodyRotO = -90.0F;
                    pig.setOnGround(true);
                    pig.setOldPosAndRot();
                    put(Entity.class, pig, "random", RandomSource.create(12_345L));
                    current = pig;
                }
                ne.activeEntity = current;

                StringBuilder ticksJson = new StringBuilder();
                ticksJson.append('[');
                for (int tick = 0; tick < ENTITY_TICKS; tick++) {
                    // 官方顺序：主世界先 tick，下界后 tick。
                    if (ow.activeEntity != null) {
                        Entity e = ow.activeEntity;
                        e.tick();
                        if (e.isRemoved() && ow.activeEntity == e) {
                            ow.activeEntity = null;
                        }
                    }
                    if (ne.activeEntity != null) {
                        Entity e = ne.activeEntity;
                        e.tick();
                        if (e.isRemoved() && ne.activeEntity == e) {
                            ne.activeEntity = null;
                        }
                    }
                    Entity live = ow.activeEntity != null ? ow.activeEntity : ne.activeEntity;
                    if (live == null) {
                        throw new IllegalStateException("entity disappeared at tick " + tick);
                    }
                    if (live != current) {
                        // 官方过门是在目标维度新建一个实体（`Entity.teleportCrossDimension` 里的
                        // `EntityType.create`），新实体的随机数没有种子。猪过门以后每刻都跑一遍目标
                        // 选择（这里直接调 `tick()`，`tickCount` 一直是 0），`RandomStrollGoal`
                        // 每刻有 1/60 的机会触发，假世界没有光照引擎，一触发就空指针。把固定种子的
                        // 那条随机数流接到新实体上：它还没有 tick 过，两侧比的仍是同一段过门运动。
                        // Vanilla travel builds a new entity in the target dimension
                        // (`EntityType.create` in `Entity.teleportCrossDimension`) and its
                        // random source is unseeded. After the trip the pig runs goal selection
                        // every tick (`tick()` is called directly, so `tickCount` stays 0), giving
                        // `RandomStrollGoal` a 1 in 60 chance per tick, and the fake level has no
                        // light engine to answer it. Hand the seeded stream over to the new entity:
                        // it has not ticked yet, and both sides still compare the same trip.
                        put(Entity.class, live, "random", get(Entity.class, current, "random"));
                        current = live;
                    }
                    if (live instanceof Pig pig && !pig.getNavigation().isDone()) {
                        // 种子是固定的，这 8 刻里猪不会自己走；哪天改了刻数或种子让它走起来，
                        // 这里直接说明原因，而不是报一个对不上的坐标。
                        // The seed is fixed and the pig does not walk on its own in these ticks.
                        // If a change to the tick count or the seed ever makes it walk, say so
                        // here instead of reporting a position that does not match.
                        throw new IllegalStateException("the pig started walking on its own at tick " + tick);
                    }
                    String dimName = live.level().dimension().equals(Level.OVERWORLD) ? "overworld" : "nether";
                    PortalProcessor proc = (PortalProcessor) get(Entity.class, live, "portalProcess");
                    Vec3 p = live.position();
                    Vec3 v = live.getDeltaMovement();
                    if (tick > 0) {
                        ticksJson.append(',');
                    }
                    ticksJson.append("{\"tick\":").append(tick)
                            .append(",\"dim\":\"").append(dimName).append('"')
                            .append(",\"pos\":[").append(p.x).append(',').append(p.y).append(',').append(p.z).append(']')
                            .append(",\"vel\":[").append(v.x).append(',').append(v.y).append(',').append(v.z).append(']')
                            .append(",\"yaw\":").append(live.getYRot())
                            .append(",\"cooldown\":").append(live.getPortalCooldown())
                            .append(",\"in_portal\":").append(proc != null)
                            .append('}');
                }
                ticksJson.append(']');
                out.write("{\"type\":\"entity\",\"kind\":\"" + kind + "\",\"ticks\":" + ticksJson + "}\n");
            }
        } finally {
            deleteTree(dir);
        }
    }

    private static void deleteTree(Path root) {
        if (!Files.exists(root)) {
            return;
        }
        try (var stream = Files.walk(root)) {
            stream.sorted(java.util.Comparator.reverseOrder()).forEach(path -> {
                try {
                    Files.deleteIfExists(path);
                } catch (Exception ignored) {
                }
            });
        } catch (Exception ignored) {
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
            FakeLevel level = FakeLevel.create(null, registries, inEnd ? end : overworld,
                    inEnd ? Level.END : Level.OVERWORLD, null);
            level.sections = new Long2ObjectOpenHashMap<>();
            level.gateways = new Long2ObjectOpenHashMap<>();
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
                                FeatureFlags.DEFAULT_FLAGS,
                                net.minecraft.commands.Commands.CommandSelection.DEDICATED,
                                net.minecraft.server.permissions.LevelBasedPermissionSet.GAMEMASTER,
                                ForkJoinPool.commonPool(),
                                Runnable::run)
                        .get();
        managers.updateComponentsAndStaticRegistryTags();
        return (RegistryAccess) managers.fullRegistries().lookup();
    }

    /** 不碰真实区块的 `PoiManager`：只覆盖 `ensureLoadedAndValid` 为空操作。 */
    private static final class InMemoryPoiManager extends PoiManager {
        InMemoryPoiManager(ResourceKey<Level> dim, Path dir, RegistryAccess registries,
                LevelHeightAccessor height) {
            super(
                    new RegionStorageInfo("oracle", dim, "poi"),
                    dir,
                    DataFixers.getDataFixer(),
                    false,
                    registries,
                    new ChunkIOErrorReporter() {
                        @Override
                        public void reportChunkLoadFailure(Throwable error, RegionStorageInfo info, ChunkPos pos) {
                        }

                        @Override
                        public void reportChunkSaveFailure(Throwable error, RegionStorageInfo info, ChunkPos pos) {
                        }
                    },
                    height);
        }

        @Override
        public void ensureLoadedAndValid(LevelReader level, BlockPos center, int radius) {
            // 假世界没有真实区块存储，POI 都已直接 add 进内存。
        }
    }

    /** 只接受传送门票的假 `ServerChunkCache`。 */
    private static final class FakeChunkCache extends ServerChunkCache {
        private FakeChunkCache() {
            super(null, null, null, null, null, null, 0, 0, false, null);
        }

        @Override
        public void addTicketWithRadius(TicketType type, ChunkPos pos, int radius) {
        }

        @Override
        public boolean hasChunk(int x, int z) {
            return true;
        }

        @Override
        public boolean hasEntityWithId(int id) {
            return false;
        }

        /**
         * 折跃门放地物时要取生成器，稀疏布局用不到它。
         * Gateway features ask for the generator; sparse layouts never use it.
         */
        @Override
        public ChunkGenerator getGenerator() {
            return null;
        }
    }

    /** 只提供维度查找与刻速率的假 `DedicatedServer`。 */
    private static final class FakeServer extends DedicatedServer {
        private FakeServer() {
            super(null, null, null, null, null, null, null, null, null, null);
        }
    }

    /** 支持方块、POI、边界、碰撞与实体跨维度的 `ServerLevel`。 */
    private static final class FakeLevel extends ServerLevel {
        private Long2ObjectOpenHashMap<BlockState> blocks;
        private WorldBorder border;
        private List<String> writes;
        private PoiManager poiManager;
        private PortalForcer forcer;
        private FakeChunkCache chunkCache;
        private GameRules rules;
        private MinecraftServer fakeServer;
        private net.minecraft.server.ServerScoreboard scoreboard;
        Entity activeEntity;
        private Long2ObjectOpenHashMap<LevelChunk> sections;
        private Long2ObjectOpenHashMap<TheEndGatewayBlockEntity> gateways;

        private FakeLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        static FakeLevel create(MinecraftServer server, RegistryAccess registries, Holder<DimensionType> type,
                ResourceKey<Level> key, PoiManager poi) {
            FakeLevel level = allocate(FakeLevel.class);
            level.blocks = new Long2ObjectOpenHashMap<>();
            level.border = new WorldBorder();
            level.writes = new ArrayList<>();
            level.poiManager = poi;
            level.forcer = new PortalForcer(level);
            level.chunkCache = allocate(FakeChunkCache.class);
            level.rules = new GameRules(FeatureFlags.DEFAULT_FLAGS);
            level.fakeServer = server;
            level.scoreboard = new net.minecraft.server.ServerScoreboard(server);
            LevelData data = allocate(PrimaryLevelData.class);
            put(Level.class, level, "levelData", data);
            put(Level.class, level, "dimensionTypeRegistration", type);
            put(Level.class, level, "dimension", key);
            put(Level.class, level, "registryAccess", registries);
            put(Level.class, level, "damageSources",
                    new net.minecraft.world.damagesource.DamageSources(registries));
            put(Level.class, level, "random", RandomSource.create(1L));
            put(Level.class, level, "thread", Thread.currentThread());
            put(ServerLevel.class, level, "server", server);
            put(ServerLevel.class, level, "portalForcer", level.forcer);
            put(ServerLevel.class, level, "chunkSource", level.chunkCache);
            put(ServerLevel.class, level, "waypointManager",
                    new net.minecraft.server.waypoints.ServerWaypointManager());
            return level;
        }

        @Override
        public MinecraftServer getServer() {
            return fakeServer;
        }

        @Override
        public net.minecraft.server.ServerScoreboard getScoreboard() {
            return scoreboard;
        }

        @Override
        public GameRules getGameRules() {
            return rules;
        }

        @Override
        public FeatureFlagSet enabledFeatures() {
            return FeatureFlags.DEFAULT_FLAGS;
        }

        @Override
        public Difficulty getDifficulty() {
            return Difficulty.NORMAL;
        }

        @Override
        public TickRateManager tickRateManager() {
            return fakeServer != null ? fakeServer.tickRateManager() : super.tickRateManager();
        }

        @Override
        public PoiManager getPoiManager() {
            return poiManager;
        }

        @Override
        public PortalForcer getPortalForcer() {
            return forcer;
        }

        @Override
        public ServerChunkCache getChunkSource() {
            return chunkCache;
        }

        @Override
        public BlockGetter getChunkForCollisions(int chunkX, int chunkZ) {
            return this;
        }

        @Override
        public boolean isLoaded(BlockPos pos) {
            return true;
        }

        @Override
        public boolean hasChunk(int chunkX, int chunkZ) {
            return true;
        }

        @Override
        public boolean isPositionEntityTicking(BlockPos pos) {
            return true;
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
        public ChunkAccess getChunk(int x, int z, ChunkStatus status, boolean load) {
            if (sections == null) return null;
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
        public WorldBorder getWorldBorder() {
            return border;
        }

        @Override
        public void addDuringTeleport(Entity entity) {
            this.activeEntity = entity;
        }

        @Override
        public void resetEmptyTime() {
        }

        @Override
        public List<ServerPlayer> players() {
            return List.of();
        }

        @Override
        public List<Entity> getEntities(Entity except, AABB area, Predicate<? super Entity> predicate) {
            return List.of();
        }

        @Override
        public <T extends Entity> void getEntities(
                net.minecraft.world.level.entity.EntityTypeTest<Entity, T> type,
                AABB area,
                Predicate<? super T> predicate,
                List<? super T> output,
                int limit) {
        }

        @Override
        public List<VoxelShape> getEntityCollisions(Entity entity, AABB box) {
            return List.of();
        }

        @Override
        public void playSound(Entity source, double x, double y, double z, SoundEvent sound, SoundSource category,
                float volume, float pitch) {
        }

        @Override
        public void playSeededSound(Entity source, double x, double y, double z, Holder<SoundEvent> sound,
                SoundSource category, float volume, float pitch, long seed) {
        }

        @Override
        public void levelEvent(Entity source, int type, BlockPos pos, int data) {
        }

        @Override
        public void gameEvent(Holder<GameEvent> event, Vec3 pos, GameEvent.Context context) {
        }

        @Override
        public void broadcastEntityEvent(Entity entity, byte event) {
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

    private static Object get(Class<?> owner, Object target, String name) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            return field.get(target);
        } catch (ReflectiveOperationException error) {
            try {
                Field field = owner.getDeclaredField(name);
                return UNSAFE.getObject(target, UNSAFE.objectFieldOffset(field));
            } catch (ReflectiveOperationException again) {
                throw new IllegalStateException(again);
            }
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
