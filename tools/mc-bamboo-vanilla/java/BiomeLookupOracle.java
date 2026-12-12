// 官方 `ServerLevel.getBiome(pos)` 的逐格对拍，不启动服务端、不读存档、不接受 EULA。
//
// 每个种子挑几个「窗口」：中心区块周围 5×5 区块里至少有三种地表群系（群系交界）。窗口里
// 除了两个故意挖掉的洞以外的区块都用官方 `NoiseBasedChunkGenerator.createBiomes` 生成到
// BIOMES，当作「已加载」。`ServerLevel` 用 Unsafe 造空壳，只填 `Level.biomeManager`
// （`new BiomeManager(level, BiomeManager.obfuscateSeed(seed))`，和 `Level` 构造器一样）、
// `ServerLevel.uncachedBiomeResolver`（`createUncachedResolver(randomState)`，和
// `ServerLevel` 构造器一样）和 `chunkSource`。区块源是 `ServerChunkCache` 的替身，只覆盖
// `getChunk(x, z, status, require)`：已加载的区块原样返回，别的返回 null —— 等于官方
// `require=false` 时「没有 holder 或票等级不够」的那一支。其余全部走官方代码：
// `LevelReader.getBiome` → `BiomeManager.getBiome` → `LevelReader.getNoiseBiome` →
// `Level.getChunk` → `ChunkAccess.getNoiseBiome` / `ServerLevel.getUncachedNoiseBiome`。
//
// 查询覆盖窗口里 5×5 区块再往外 3 格（插值选到的 quart 会落进没加载的外圈），高度含世界
// 上下界两边和海平面附近逐格。没加载那条路查参数表 R 树时，平局选哪条取决于本线程之前的
// 查询（`lastResult`），所以查询开始前把它清空。每个窗口一行 JSON：群系名表加上按
// y → x → z 顺序排的一串下标（每格一个字符）。
//
// Per-cell oracle for vanilla `ServerLevel.getBiome(pos)`: no server, no save, no EULA.
// Each seed gets a few windows whose 5x5 chunk area holds at least three surface biomes
// (biome borders). All chunks of the area except two deliberate holes are generated to
// BIOMES with the official `createBiomes` and count as loaded. The `ServerLevel` is an
// Unsafe shell with only `Level.biomeManager`, `ServerLevel.uncachedBiomeResolver` and
// `chunkSource` filled in, exactly as the constructors would. The chunk source stands in
// for `ServerChunkCache` and overrides only `getChunk`: loaded chunks come back as they
// are, everything else is null (vanilla's `require=false` answer for a missing holder or
// too high a ticket level). Everything else is official code. Queries cover the 5x5 area
// plus 3 blocks beyond (interpolation reaches the unloaded outer ring), with heights
// straddling both world limits and every level around sea level. One JSON line per window.

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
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
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Random;
import java.util.Set;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.QuartPos;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.level.ServerChunkCache;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeManager;
import net.minecraft.world.level.biome.BiomeResolver;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterLists;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.LevelChunkSection;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.UpgradeData;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.blending.Blender;
import net.minecraft.world.level.levelgen.synth.NormalNoise;
import sun.misc.Unsafe;

public final class BiomeLookupOracle {
    private static final int OUTPUT_BUFFER = 4 << 20;
    private static final long[] FIXED_SEEDS = {0L, -1L, 20261130L, 12345L, 1234567890123456789L,
            -8765432109876543210L};
    /** 每格一个字符：群系名表的下标。 / One character per cell: the palette index. */
    private static final String ALPHABET =
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    /** 已加载的区块：中心周围这个切比雪夫半径。 / Loaded chunks: this Chebyshev radius. */
    private static final int RADIUS = 2;
    /** 查询再往已加载范围外走几格。 / How far queries reach beyond the loaded area. */
    private static final int MARGIN = 3;
    private static final Unsafe UNSAFE = loadUnsafe();

    /** 当前种子的已加载区块，替身区块源从这里答。 / The current seed's loaded chunks. */
    private static final Map<Long, ChunkAccess> LOADED = new HashMap<>();

    private static RegistryAccess.Frozen registries;
    private static HolderLookup.RegistryLookup<NormalNoise> noiseLookup;
    private static NoiseBasedChunkGenerator generator;
    private static NoiseGeneratorSettings settings;
    private static String activeSettingsId;

    private BiomeLookupOracle() {
    }

    /**
     * `ServerChunkCache` 的替身，只覆盖 `getChunk`。构造器从不运行（Unsafe 分配）。
     *
     * A stand-in for `ServerChunkCache` overriding only `getChunk`; never constructed.
     */
    static final class LoadedChunks extends ServerChunkCache {
        private LoadedChunks() {
            super(null, null, null, null, null, null, 0, 0, false, null);
        }

        @Override
        public ChunkAccess getChunk(int x, int z, ChunkStatus status, boolean require) {
            if (require || status != ChunkStatus.BIOMES) {
                throw new IllegalStateException("getBiome only asks for BIOMES without require");
            }
            return LOADED.get(ChunkPos.pack(x, z));
        }
    }

    public static void main(String[] args) {
        PrintStream log = System.err;
        try {
            run(args, log);
        } catch (Exception error) {
            error.printStackTrace(log);
            System.exit(1);
        }
        System.exit(0);
    }

    private static void run(String[] args, PrintStream log) throws Exception {
        System.setOut(log);
        FileOutputStream stdout = new FileOutputStream(FileDescriptor.out);
        int seeds = FIXED_SEEDS.length;
        int windows = 3;
        long salt = 1;
        String settingsId = "overworld";
        for (int i = 0; i < args.length; i++) {
            switch (args[i]) {
                case "--seeds" -> seeds = Integer.parseInt(args[++i]);
                case "--windows" -> windows = Integer.parseInt(args[++i]);
                case "--salt" -> salt = Long.parseLong(args[++i]);
                case "--settings" -> settingsId = args[++i];
                default -> throw new IllegalArgumentException("unknown option " + args[i]);
            }
        }

        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
        repository.reload();
        repository.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                     new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected());
             Writer out = new BufferedWriter(new OutputStreamWriter(stdout, StandardCharsets.UTF_8),
                     OUTPUT_BUFFER)) {
            registries = loadRegistries(resources).compositeAccess();
            setup(settingsId);
            for (long seed : seedList(seeds, salt)) {
                for (JsonObject line : seedWindows(seed, windows, salt)) {
                    out.write(line.toString());
                    out.write('\n');
                }
                out.flush();
            }
        }
    }

    /** 和 SpawnOracle 一样：按官方 WorldLoader 的前半段读数据包注册表。 */
    private static LayeredRegistryAccess<RegistryLayer> loadRegistries(
            CloseableResourceManager resources) {
        var initial = RegistryLayer.createRegistryAccess();
        List<Registry.PendingTags<?>> staticTags =
                TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
        RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
        List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
        RegistryAccess.Frozen world = RegistryDataLoader
                .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES,
                        java.util.concurrent.ForkJoinPool.commonPool()).join();
        staticTags.forEach(Registry.PendingTags::apply);
        return initial.replaceFrom(RegistryLayer.WORLD, world);
    }

    private static void setup(String settingsId) {
        activeSettingsId = settingsId;
        Registry<NoiseGeneratorSettings> settingsReg = registries.lookupOrThrow(Registries.NOISE_SETTINGS);
        noiseLookup = registries.lookupOrThrow(Registries.NOISE);
        settings = settingsReg.getValue(Identifier.withDefaultNamespace(settingsId));
        if (settings == null) {
            throw new IllegalStateException("missing minecraft:" + settingsId + " noise settings");
        }
        // 三个噪声主世界预设共用 OVERWORLD 参数表，差别在噪声设置。
        // The three noise overworld presets share the OVERWORLD list; noise settings differ.
        generator = new NoiseBasedChunkGenerator(
                MultiNoiseBiomeSource.createFromPreset(
                        registries.lookupOrThrow(Registries.MULTI_NOISE_BIOME_SOURCE_PARAMETER_LIST)
                                .getOrThrow(MultiNoiseBiomeSourceParameterLists.OVERWORLD)),
                settingsReg.wrapAsHolder(settings));
    }

    /** 一个种子的全部窗口。 / All windows of one seed. */
    private static List<JsonObject> seedWindows(long seed, int windows, long salt) throws Exception {
        RandomState randomState = RandomState.create(noiseLookup, seed, settings);
        BiomeResolver uncached = generator.getBiomeSource().createUncachedResolver(randomState);
        ServerLevel level = (ServerLevel) UNSAFE.allocateInstance(ServerLevel.class);
        set(Level.class, level, "biomeManager",
                new BiomeManager(level, BiomeManager.obfuscateSeed(seed)));
        set(ServerLevel.class, level, "uncachedBiomeResolver", uncached);
        set(ServerLevel.class, level, "chunkSource", UNSAFE.allocateInstance(LoadedChunks.class));

        Random random = new Random(seed * 31L + salt);
        List<JsonObject> lines = new ArrayList<>();
        for (int window = 0; window < windows; window++) {
            ChunkPos center = pickCenter(window, random, uncached);
            lines.add(window(level, seed, center, randomState));
        }
        return lines;
    }

    /**
     * 第 0 个窗口从原点开始找，第 1 个在近处随机找，第 2 个起在世界边界附近找（坐标大，
     * 插值里的乘法会溢出）。5×5 区块里地表要有至少三种群系，找不到就取最多的那个。
     *
     * Window 0 starts at the origin, window 1 searches nearby, later ones near the world
     * border (large coordinates overflow the interpolation's multiplications). The 5x5
     * area must hold at least three surface biomes; otherwise take the richest candidate.
     */
    private static ChunkPos pickCenter(int window, Random random, BiomeResolver uncached) {
        ChunkPos best = null;
        int bestCount = -1;
        for (int attempt = 0; attempt < 64; attempt++) {
            ChunkPos candidate;
            if (window == 0 && attempt == 0) {
                candidate = new ChunkPos(0, 0);
            } else if (window <= 1) {
                candidate = new ChunkPos(random.nextInt(4000) - 2000, random.nextInt(4000) - 2000);
            } else {
                int sign = random.nextBoolean() ? 1 : -1;
                candidate = new ChunkPos(sign * (1_874_000 + random.nextInt(900)),
                        random.nextInt(3_749_000) - 1_874_500);
            }
            Set<Holder<Biome>> seen = new HashSet<>();
            for (int qx = (candidate.x() - RADIUS) * 4; qx < (candidate.x() + RADIUS + 1) * 4; qx += 2) {
                for (int qz = (candidate.z() - RADIUS) * 4; qz < (candidate.z() + RADIUS + 1) * 4; qz += 2) {
                    seen.add(uncached.getNoiseBiome(qx, QuartPos.fromBlock(64), qz));
                }
            }
            if (seen.size() > bestCount) {
                best = candidate;
                bestCount = seen.size();
            }
            if (bestCount >= 3) {
                break;
            }
        }
        return best;
    }

    /** 已加载的区块：5×5 减去两个洞。 / Loaded chunks: the 5x5 area minus two holes. */
    static List<ChunkPos> loadedChunks(ChunkPos center) {
        List<ChunkPos> loaded = new ArrayList<>();
        for (int dx = -RADIUS; dx <= RADIUS; dx++) {
            for (int dz = -RADIUS; dz <= RADIUS; dz++) {
                boolean hole = (dx == 1 && dz == 0) || (dx == -2 && dz == 2);
                if (!hole) {
                    loaded.add(new ChunkPos(center.x() + dx, center.z() + dz));
                }
            }
        }
        return loaded;
    }

    /** 查询的高度：世界上下界两边、海平面附近逐格、中间零散几层。 */
    static int[] heights() {
        List<Integer> ys = new ArrayList<>(List.of(-80, -70));
        for (int y = -66; y <= -55; y++) {
            ys.add(y);
        }
        ys.addAll(List.of(-20, 0, 1, 2, 3, 30));
        for (int y = 56; y <= 72; y++) {
            ys.add(y);
        }
        ys.addAll(List.of(100, 150, 200, 250));
        for (int y = 312; y <= 327; y++) {
            ys.add(y);
        }
        ys.addAll(List.of(340, 400));
        return ys.stream().mapToInt(Integer::intValue).toArray();
    }

    private static JsonObject window(ServerLevel level, long seed, ChunkPos center,
            RandomState randomState) {
        LOADED.clear();
        LevelHeightAccessor height = LevelHeightAccessor.create(
                settings.noiseSettings().minY(), settings.noiseSettings().height());
        PalettedContainerFactory factory = PalettedContainerFactory.create(registries);
        List<ChunkPos> loaded = loadedChunks(center);
        for (ChunkPos pos : loaded) {
            ProtoChunk chunk = new ProtoChunk(pos, UpgradeData.EMPTY, height, factory, null);
            generator.createBiomes(randomState, Blender.empty(), null, chunk).join();
            chunk.setPersistedStatus(ChunkStatus.BIOMES);
            LOADED.put(pos.pack(), chunk);
        }
        int minX = (center.x() - RADIUS) * 16 - MARGIN;
        int maxX = (center.x() + RADIUS + 1) * 16 - 1 + MARGIN;
        int minZ = (center.z() - RADIUS) * 16 - MARGIN;
        int maxZ = (center.z() + RADIUS + 1) * 16 - 1 + MARGIN;
        int[] ys = heights();
        clearLastResult();
        Map<Holder<Biome>, Integer> palette = new LinkedHashMap<>();
        StringBuilder cells = new StringBuilder(ys.length * (maxX - minX + 1) * (maxZ - minZ + 1));
        BlockPos.MutableBlockPos pos = new BlockPos.MutableBlockPos();
        for (int y : ys) {
            for (int x = minX; x <= maxX; x++) {
                for (int z = minZ; z <= maxZ; z++) {
                    Holder<Biome> biome = level.getBiome(pos.set(x, y, z));
                    int index = palette.computeIfAbsent(biome, ignored -> palette.size());
                    cells.append(ALPHABET.charAt(index));
                }
            }
        }
        JsonObject line = new JsonObject();
        line.addProperty("type", "window");
        line.addProperty("seed", seed);
        line.addProperty("settings", activeSettingsId);
        JsonArray centerJson = new JsonArray();
        centerJson.add(center.x());
        centerJson.add(center.z());
        line.add("center", centerJson);
        JsonArray loadedJson = new JsonArray();
        for (ChunkPos chunk : loaded) {
            JsonArray pair = new JsonArray();
            pair.add(chunk.x());
            pair.add(chunk.z());
            loadedJson.add(pair);
        }
        line.add("loaded", loadedJson);
        JsonArray bounds = new JsonArray();
        for (int value : new int[] {minX, maxX, minZ, maxZ}) {
            bounds.add(value);
        }
        line.add("bounds", bounds);
        JsonArray ysJson = new JsonArray();
        for (int y : ys) {
            ysJson.add(y);
        }
        line.add("ys", ysJson);
        JsonArray names = new JsonArray();
        for (Holder<Biome> biome : palette.keySet()) {
            names.add(biome.unwrapKey().orElseThrow().identifier().toString());
        }
        line.add("palette", names);
        line.addProperty("cells", cells.toString());
        line.add("regionSamples", regionSamples(level, center, ys));
        return line;
    }

    /**
     * 在中心区块西北角两侧记录官方真正读到的段内格子，再按同一顺序单点查群系。
     * 两侧从空的 R 树历史开始，这样坐标和群系都可严格比较。
     * Record the section cells actually read on either side of the center chunk's northwest
     * corner. Resolve those points in order with the same empty initial R-tree history.
     */
    private static JsonArray regionSamples(ServerLevel level, ChunkPos center, int[] ys) {
        BlockPos.MutableBlockPos sampled = new BlockPos.MutableBlockPos();
        for (ChunkAccess chunk : LOADED.values()) {
            var sections = chunk.getSections();
            int baseX = QuartPos.fromBlock(chunk.getPos().getMinBlockX());
            int baseZ = QuartPos.fromBlock(chunk.getPos().getMinBlockZ());
            for (int i = 0; i < sections.length; i++) {
                int baseY = QuartPos.fromSection(chunk.getSectionYFromSectionIndex(i));
                var section = sections[i];
                sections[i] = new LevelChunkSection(section.getStates(), section.getBiomes()) {
                    @Override
                    public Holder<Biome> getNoiseBiome(int x, int y, int z) {
                        sampled.set(baseX + x, baseY + y, baseZ + z);
                        return super.getNoiseBiome(x, y, z);
                    }
                };
            }
        }
        clearLastResult();
        var registry = registries.lookupOrThrow(Registries.BIOME);
        JsonArray samples = new JsonArray();
        for (int y : ys) {
            for (int dx = -2; dx <= 3; dx++) {
                for (int dz = -2; dz <= 3; dz++) {
                    int x = center.getMinBlockX() + dx;
                    int z = center.getMinBlockZ() + dz;
                    sampled.set(0, Integer.MIN_VALUE, 0);
                    level.getBiome(new BlockPos(x, y, z));
                    if (sampled.getY() == Integer.MIN_VALUE) {
                        throw new IllegalStateException("region sample missed loaded chunks");
                    }
                    var biome = level.getUncachedNoiseBiome(sampled.getX(), sampled.getY(), sampled.getZ());
                    JsonArray row = new JsonArray();
                    for (int v : new int[] {x, y, z, sampled.getX(), sampled.getY(), sampled.getZ(),
                            registry.getId(biome.value())}) {
                        row.add(v);
                    }
                    samples.add(row);
                }
            }
        }
        return samples;
    }

    /**
     * 清掉群系参数表 R 树在本线程上的 `lastResult`（`ThreadLocal`）。平局时选哪条取决于
     * 这条线程之前的查询；挑窗口时的采样也走了它，查询开始前清空，Bamboo 那边同样从空状态
     * 开始。
     *
     * Clear the parameter list R-tree's `lastResult` (`ThreadLocal`) on this thread. Ties
     * depend on the thread's earlier queries, and picking windows sampled through it, so
     * clear it before the queries; Bamboo starts from the empty state too.
     */
    private static void clearLastResult() {
        try {
            Method parameters = MultiNoiseBiomeSource.class.getDeclaredMethod("parameters");
            parameters.setAccessible(true);
            Object list = parameters.invoke(generator.getBiomeSource());
            Field index = list.getClass().getDeclaredField("index");
            index.setAccessible(true);
            Object tree = index.get(list);
            Field lastResult = tree.getClass().getDeclaredField("lastResult");
            lastResult.setAccessible(true);
            ((ThreadLocal<?>) lastResult.get(tree)).remove();
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static long[] seedList(int count, long salt) {
        long[] seeds = new long[count];
        Random random = new Random(salt);
        for (int i = 0; i < count; i++) {
            seeds[i] = i < FIXED_SEEDS.length ? FIXED_SEEDS[i] : random.nextLong();
        }
        return seeds;
    }

    private static void set(Class<?> owner, Object target, String name, Object value) throws Exception {
        Field field = owner.getDeclaredField(name);
        field.setAccessible(true);
        field.set(target, value);
    }

    private static Unsafe loadUnsafe() {
        try {
            Field field = Unsafe.class.getDeclaredField("theUnsafe");
            field.setAccessible(true);
            return (Unsafe) field.get(null);
        } catch (Exception error) {
            throw new ExceptionInInitializerError(error);
        }
    }
}
