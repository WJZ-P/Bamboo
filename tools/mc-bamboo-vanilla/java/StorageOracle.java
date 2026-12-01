import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.mojang.serialization.DataResult;
import java.io.BufferedWriter;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Base64;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.Registries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtAccounter;
import net.minecraft.nbt.NbtIo;
import net.minecraft.nbt.NbtOps;
import net.minecraft.nbt.Tag;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.clock.PackedClockStates;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.TicketStorage;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.border.WorldBorder;
import net.minecraft.world.level.gamerules.GameRuleMap;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.LevelChunkSection;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.storage.RegionFile;
import net.minecraft.world.level.chunk.storage.RegionFileVersion;
import net.minecraft.world.level.chunk.storage.RegionStorageInfo;
import net.minecraft.world.level.chunk.storage.SerializableChunkData;
import net.minecraft.world.level.levelgen.Heightmap;

/**
 * 用官方的区块 NBT 和 Anvil 类检查 Bamboo 的存档编解码层。
 *
 * <p>不启动服务端，不接受 EULA。题目从 stdin 读一行一个 JSON，输出一行一个 JSON。
 * 命令：
 * <ul>
 *   <li>{@code chunk-read}：给一段 Bamboo 写出的未压缩 NBT（base64），用
 *       {@code SerializableChunkData.parse} 读，再 {@code write()} 写回；两边都序列化成
 *       按键排序的规范 JSON，交给 Rust 侧比较。</li>
 *   <li>{@code chunk-write}：从官方的 {@link SerializableChunkData} 造一段区块 NBT，
 *       返回未压缩字节（base64）和它的规范 JSON。</li>
 *   <li>{@code region}：给一个目录和命令列表，用官方 {@code RegionFile} 读写区块，
 *       返回读到的字节（base64）。</li>
 * </ul>
 */
public final class StorageOracle {
    private static final int MIN_Y = -64;
    private static final int HEIGHT = 384;
    private static final int OUTPUT_BUFFER = 4 << 20;

    private StorageOracle() {
    }

    public static void main(String[] args) {
        PrintStream log = System.err;
        try {
            run(log);
        } catch (Exception error) {
            error.printStackTrace(log);
            System.exit(1);
        }
        System.exit(0);
    }

    private static void run(PrintStream log) throws Exception {
        // 官方日志默认写 stdout，要抢在日志框架初始化之前换掉，否则日志会混进 JSON。
        System.setOut(log);
        FileOutputStream stdout = new FileOutputStream(FileDescriptor.out);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
        repository.reload();
        repository.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                        new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected());
                Writer out = new BufferedWriter(new OutputStreamWriter(stdout, StandardCharsets.UTF_8), OUTPUT_BUFFER)) {
            RegistryAccess.Frozen registries = loadRegistries(resources).compositeAccess();
            PalettedContainerFactory containers = PalettedContainerFactory.create(registries);
            LevelHeightAccessor height = LevelHeightAccessor.create(MIN_Y, HEIGHT);
            new Oracle(containers, height, registries, out).run();
        }
    }

    /** 和 LightOracle 一样，只加载世界层注册表，不构造 ServerLevel。 */
    private static LayeredRegistryAccess<RegistryLayer> loadRegistries(CloseableResourceManager resources) {
        LayeredRegistryAccess<RegistryLayer> initial = RegistryLayer.createRegistryAccess();
        List<Registry.PendingTags<?>> staticTags =
                TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
        RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
        List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
        RegistryAccess.Frozen world = RegistryDataLoader
                .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, java.util.concurrent.ForkJoinPool.commonPool())
                .join();
        staticTags.forEach(Registry.PendingTags::apply);
        return initial.replaceFrom(RegistryLayer.WORLD, world);
    }

    private static final class Oracle {
        private final PalettedContainerFactory containers;
        private final LevelHeightAccessor height;
        private final RegistryAccess registries;
        private final Writer out;
        private final java.io.BufferedReader in;

        Oracle(PalettedContainerFactory containers, LevelHeightAccessor height, RegistryAccess registries, Writer out) {
            this.containers = containers;
            this.height = height;
            this.registries = registries;
            this.out = out;
            this.in = new java.io.BufferedReader(new java.io.InputStreamReader(System.in, StandardCharsets.UTF_8));
        }

        void run() throws Exception {
            String line;
            while ((line = in.readLine()) != null) {
                if (line.isBlank()) {
                    continue;
                }
                JsonObject request = com.google.gson.JsonParser.parseString(line).getAsJsonObject();
                JsonObject response = handle(request);
                out.write(response.toString());
                out.write('\n');
                out.flush();
            }
        }

        private JsonObject handle(JsonObject request) throws Exception {
            String command = request.get("command").getAsString();
            JsonObject response = new JsonObject();
            response.addProperty("command", command);
            switch (command) {
                case "chunk-read" -> {
                    byte[] bytes = Base64.getDecoder().decode(request.get("nbt").getAsString());
                    CompoundTag root = NbtIo.read(new DataInputStream(new ByteArrayInputStream(bytes)));
                    // 先按官方 codec 严格解每一段：`SerializableChunkData.parse` 用
                    // `promotePartial` 只记日志，调色板项解析失败时不一定抛异常。
                    // Strict per-section decode first: `parse` only logs partial results.
                    response.add("paletteErrors", strictPaletteErrors(root));
                    SerializableChunkData parsed = SerializableChunkData.parse(height, containers, root);
                    if (parsed == null) {
                        response.addProperty("error", "official parse returned null");
                        break;
                    }
                    if (request.has("states") && request.get("states").getAsBoolean()) {
                        response.add("states", stateDump(parsed));
                    }
                    CompoundTag written = parsed.write();
                    boolean includeCanonical = !request.has("includeCanonical")
                            || request.get("includeCanonical").getAsBoolean();
                    if (includeCanonical) {
                        response.add("original", canonical(root));
                        response.add("written", canonical(written));
                    }
                    response.addProperty("writtenNbt", encode(written));
                    response.addProperty("status", parsed.chunkStatus().getName());
                    response.addProperty("sections", parsed.sectionData().size());
                }
                case "chunk-write" -> {
                    CompoundTag generated = makeChunk(request);
                    response.addProperty("nbt", encode(generated));
                    response.add("canonical", canonical(generated));
                }
                case "chunk-from-states" -> {
                    // 官方从状态 ID 造区块再 `write()`，交给 Bamboo 读：方向和 chunk-read 相反。
                    // Vanilla builds a chunk from state ids and writes it for Bamboo to read.
                    CompoundTag generated = makeStateChunk(request);
                    response.addProperty("nbt", encode(generated));
                    response.add("canonical", canonical(generated));
                    response.add("paletteErrors", strictPaletteErrors(generated));
                }
                case "region-write" -> {
                    Path dir = Path.of(request.get("dir").getAsString());
                    Files.createDirectories(dir);
                    int x = request.get("x").getAsInt();
                    int z = request.get("z").getAsInt();
                    int id = request.get("compression").getAsInt();
                    RegionFileVersion version = RegionFileVersion.fromId(id);
                    Path path = dir.resolve("r." + (x >> 5) + "." + (z >> 5) + ".mca");
                    RegionStorageInfo info = new RegionStorageInfo("oracle", Level.OVERWORLD, "region");
                    try (RegionFile region = new RegionFile(info, path, dir, version, false)) {
                        for (var entry : request.getAsJsonArray("chunks")) {
                            JsonObject chunk = entry.getAsJsonObject();
                            ChunkPos pos = new ChunkPos(chunk.get("x").getAsInt(), chunk.get("z").getAsInt());
                            byte[] data = Base64.getDecoder().decode(chunk.get("data").getAsString());
                            try (DataOutputStream stream = region.getChunkDataOutputStream(pos)) {
                                stream.write(data);
                            }
                        }
                        region.flush();
                    }
                    response.addProperty("path", path.toString());
                }
                case "region-read" -> {
                    Path dir = Path.of(request.get("dir").getAsString());
                    int x = request.get("x").getAsInt();
                    int z = request.get("z").getAsInt();
                    Path path = dir.resolve("r." + (x >> 5) + "." + (z >> 5) + ".mca");
                    RegionStorageInfo info = new RegionStorageInfo("oracle", Level.OVERWORLD, "region");
                    JsonArray chunks = new JsonArray();
                    try (RegionFile region = new RegionFile(info, path, dir, false)) {
                        for (var entry : request.getAsJsonArray("positions")) {
                            JsonObject wanted = entry.getAsJsonObject();
                            ChunkPos pos = new ChunkPos(wanted.get("x").getAsInt(), wanted.get("z").getAsInt());
                            JsonObject found = new JsonObject();
                            found.addProperty("x", pos.x());
                            found.addProperty("z", pos.z());
                            found.addProperty("exists", region.hasChunk(pos));
                            try (DataInputStream stream = region.getChunkDataInputStream(pos)) {
                                if (stream != null) {
                                    found.addProperty("data", Base64.getEncoder().encodeToString(stream.readAllBytes()));
                                }
                            }
                            chunks.add(found);
                        }
                    }
                    response.add("chunks", chunks);
                }
                case "command-storage" -> {
                    // 官方 `CommandStorage.Container.CODEC` 解析 Bamboo 写出的 `data`
                    // 复合标签，并用 `NbtIo.writeCompressed` 写一份等价文件。
                    String encoded = request.get("nbt").getAsString();
                    CompoundTag data = NbtIo.read(new DataInputStream(
                            new ByteArrayInputStream(Base64.getDecoder().decode(encoded))));
                    // Container.CODEC 是私有的；用 CommandStorage + SavedDataStorage 往返：
                    // 先写盘再读回，官方能解出同样的 contents 即证明格式一致。
                    Path root = Files.createTempDirectory("cs-oracle-");
                    var fixer = (com.mojang.datafixers.DataFixer) java.lang.reflect.Proxy.newProxyInstance(
                            StorageOracle.class.getClassLoader(),
                            new Class<?>[] {com.mojang.datafixers.DataFixer.class},
                            (proxy, method, params) -> {
                                if (method.getName().equals("update")) {
                                    return params[1];
                                }
                                return null;
                            });
                    CompoundTag envelope = new CompoundTag();
                    envelope.put("data", data);
                    envelope.putInt("DataVersion", SharedConstants.getCurrentVersion().dataVersion().version());
                    Path file = root.resolve("minecraft/command_storage.dat");
                    Files.createDirectories(file.getParent());
                    NbtIo.writeCompressed(envelope, file);
                    try (var storage = new net.minecraft.world.level.storage.SavedDataStorage(
                            root, fixer, registries)) {
                        var cs = new net.minecraft.world.level.storage.CommandStorage(storage);
                        CompoundTag contents = data.getCompoundOrEmpty("contents");
                        for (String key : contents.keySet()) {
                            var tag = cs.get(net.minecraft.resources.Identifier.parse("minecraft:" + key));
                            if (!tag.equals(contents.getCompoundOrEmpty(key))) {
                                response.addProperty("error", "round trip changed " + key);
                            }
                        }
                    }
                    response.add("canonical", canonical(data));
                    // 官方再写出的 gzip 字节，Bamboo 侧要能按 `contents` 读回。
                    response.addProperty("gzip", Base64.getEncoder().encodeToString(
                            Files.readAllBytes(file)));
                }
                case "nbt-io" -> {
                    // NbtIo.writeCompressed 写出的 gzip 文件，Bamboo 要能读。
                    CompoundTag tag = new CompoundTag();
                    tag.putInt("DataVersion", SharedConstants.getCurrentVersion().dataVersion().version());
                    tag.putString("LevelName", "竹 bamboo");
                    tag.putLongArray("words", new long[] {-1, 0, Long.MAX_VALUE});
                    ByteArrayOutputStream buffer = new ByteArrayOutputStream();
                    NbtIo.writeCompressed(tag, buffer);
                    response.addProperty("gzip", Base64.getEncoder().encodeToString(buffer.toByteArray()));
                    response.add("canonical", canonical(tag));
                }
                case "world-dir" -> {
                    response = worldDir(Path.of(request.get("dir").getAsString()));
                    response.addProperty("command", command);
                }
                case "chunk-dump" -> {
                    response = chunkDump(request);
                    response.addProperty("command", command);
                }
                case "world-block" -> {
                    // 从真实 .mca 里用官方 RegionFile + SerializableChunkData.parse
                    // 读出一格方块，报告它的注册名。崩溃测试用它确认改动没丢。
                    response = worldBlock(request);
                    response.addProperty("command", command);
                }
                default -> response.addProperty("error", "unknown command " + command);
            }
            return response;
        }

        /** 用官方 RegionFile / SerializableChunkData / NbtIo 逐项检查一个真实世界目录。 */
        private JsonObject worldDir(Path root) throws IOException {
            JsonObject response = new JsonObject();
            JsonArray errors = new JsonArray();
            int chunks = 0;
            int entityChunks = 0;
            int players = 0;
            int savedData = 0;

            // region/ 与 entities/ 的 .mca：官方 RegionFile 打开，区块 NBT 交给
            // SerializableChunkData.parse 解析（实体文件只验证 NbtIo 能读）。
            // 三个维度一直存在（多维度设计稿第 14 节）：主世界的目录必须有；下界、末地的目录有就
            // 同样逐项查（官方 `DimensionType.getStorageFolder`）。区块按主世界的高度解析，
            // 和 Bamboo 现在写的一样；下界、末地换成自己的高度时这里跟着改。
            // All three dimensions always exist (dimension design section 14): the
            // overworld's folders are required, the nether's and end's are checked the
            // same way when present (vanilla `DimensionType.getStorageFolder`). Chunks are
            // parsed with the overworld height, as Bamboo writes them today.
            Path dimension = root.resolve("dimensions/minecraft/overworld");
            List<Path> dimensions = new java.util.ArrayList<>();
            List<net.minecraft.resources.ResourceKey<Level>> levels = new java.util.ArrayList<>();
            dimensions.add(dimension);
            levels.add(Level.OVERWORLD);
            for (var other : List.of(Level.NETHER, Level.END)) {
                Path folder = root.resolve("dimensions/minecraft/" + other.identifier().getPath());
                if (Files.isDirectory(folder)) {
                    dimensions.add(folder);
                    levels.add(other);
                }
            }
            for (int d = 0; d < dimensions.size(); d++) {
            Path dimensionDir = dimensions.get(d);
            var levelKey = levels.get(d);
            boolean required = d == 0;
            for (String kind : new String[] {"region", "entities"}) {
                Path dir = dimensionDir.resolve(kind);
                if (!Files.isDirectory(dir)) {
                    if (required) {
                        errors.add("missing directory " + dir);
                    }
                    continue;
                }
                List<Path> files;
                try (var stream = Files.list(dir)) {
                    files = stream.filter(p -> p.getFileName().toString().endsWith(".mca")).toList();
                }
                for (Path path : files) {
                    String stem = path.getFileName().toString();
                    String inner = stem.substring(2, stem.length() - 4); // strip r. and .mca
                    String[] parts = inner.split("\\.");
                    int rx = Integer.parseInt(parts[0]);
                    int rz = Integer.parseInt(parts[1]);
                    RegionStorageInfo info = new RegionStorageInfo("oracle", levelKey, kind);
                    try (RegionFile region = new RegionFile(info, path, dir, false)) {
                        for (int i = 0; i < 1024; i++) {
                            ChunkPos pos = new ChunkPos(rx * 32 + i % 32, rz * 32 + i / 32);
                            if (!region.hasChunk(pos)) {
                                continue;
                            }
                            try (DataInputStream stream = region.getChunkDataInputStream(pos)) {
                                if (stream == null) {
                                    errors.add(kind + " " + pos + ": null stream");
                                    continue;
                                }
                                CompoundTag tag = NbtIo.read(stream);
                                if (kind.equals("region")) {
                                    for (var message : strictPaletteErrors(tag)) {
                                        errors.add("region " + pos + ": " + message.getAsString());
                                    }
                                    SerializableChunkData parsed = SerializableChunkData.parse(height, containers, tag);
                                    if (parsed == null) {
                                        errors.add("SerializableChunkData.parse returned null for " + pos);
                                    } else {
                                        chunks++;
                                    }
                                } else {
                                    entityChunks++;
                                }
                            } catch (Exception error) {
                                errors.add(kind + " " + pos + ": " + error);
                            }
                        }
                    } catch (Exception error) {
                        errors.add(kind + " " + path + ": " + error);
                    }
                }
            }
            }

            // level.dat：全新世界或崩溃后还没到保存点的世界没有这个文件，
            // 官方 LevelStorageSource 也当全新世界处理，不算错误。
            // level.dat: a fresh world, or one killed before its first save,
            // has no level.dat; official treats it as a fresh world, not an error.
            Path levelDat = root.resolve("level.dat");
            if (Files.exists(levelDat)) {
                try {
                    NbtIo.readCompressed(levelDat, NbtAccounter.unlimitedHeap());
                    response.addProperty("level", 1);
                } catch (Exception error) {
                    errors.add("level.dat: " + error);
                }
            } else {
                response.addProperty("level", 0);
            }

            // players/data/*.dat
            Path playersDir = root.resolve("players/data");
            if (Files.isDirectory(playersDir)) {
                try (var stream = Files.list(playersDir)) {
                    for (Path path : stream.filter(p -> p.toString().endsWith(".dat")).toList()) {
                        try {
                            NbtIo.readCompressed(path, NbtAccounter.unlimitedHeap());
                            players++;
                        } catch (Exception error) {
                            errors.add(path + ": " + error);
                        }
                    }
                }
            }

            // 补 10：对**实际写出的每个** data/ 文件用官方 codec 解码，而不是只
            // 检查 NbtIo 能读 / 有 data 键。Bamboo 只写四份建模过的 saved data；
            // 未建模的（旧世界/官方服务端留下的）只做 NBT 可读性检查，原样保留。
            // Item 10: decode EVERY written data/ file with its official codec,
            // not just "NbtIo can read it". Bamboo writes only four modelled
            // saved-data files; unmodelled ones (from older/official worlds) are
            // only checked for readable NBT and left untouched.
            JsonArray codecs = new JsonArray();
            List<Path> bases = new java.util.ArrayList<>();
            bases.add(root.resolve("data"));
            for (Path folder : dimensions) {
                bases.add(folder.resolve("data"));
            }
            for (Path base : bases) {
                if (!Files.isDirectory(base)) {
                    continue;
                }
                try (var stream = Files.walk(base)) {
                    for (Path path : stream.filter(p -> p.toString().endsWith(".dat")).toList()) {
                        try {
                            CompoundTag tag = NbtIo.readCompressed(path, NbtAccounter.unlimitedHeap());
                            Tag data = tag.get("data");
                            if (data == null) {
                                errors.add(path + ": no data tag");
                            } else {
                                String codec = decodeWrittenSavedData(path, data);
                                codecs.add(path.getFileName() + "=" + codec);
                                savedData++;
                            }
                        } catch (Exception error) {
                            errors.add(path + ": " + error);
                        }
                    }
                }
            }
            response.add("savedDataCodecs", codecs);

            response.addProperty("chunks", chunks);
            response.addProperty("entityChunks", entityChunks);
            response.addProperty("players", players);
            response.addProperty("savedData", savedData);
            response.add("errors", errors);
            return response;
        }

        /** 列出一个区块里所有非空气的方块，给崩溃测试核对到底存下了什么。 */
        private JsonObject chunkDump(JsonObject request) {
            JsonObject response = new JsonObject();
            JsonArray blocks = new JsonArray();
            try {
                Path path = Path.of(request.get("dir").getAsString());
                int rx = request.get("rx").getAsInt();
                int rz = request.get("rz").getAsInt();
                int x = request.get("x").getAsInt();
                int z = request.get("z").getAsInt();
                ChunkPos pos = new ChunkPos(x, z);
                RegionStorageInfo info = new RegionStorageInfo("oracle", Level.OVERWORLD, "region");
                try (RegionFile region = new RegionFile(info, path, path.getParent(), false)) {
                    if (!region.hasChunk(pos)) { return response; }
                    try (DataInputStream stream = region.getChunkDataInputStream(pos)) {
                        CompoundTag tag = NbtIo.read(stream);
                        SerializableChunkData parsed = SerializableChunkData.parse(height, containers, tag);
                        for (SerializableChunkData.SectionData section : parsed.sectionData()) {
                            if (section.chunkSection() == null) { continue; }
                            int baseY = section.y() * 16;
                            for (int ly = 0; ly < 16; ly++) {
                                for (int lz = 0; lz < 16; lz++) {
                                    for (int lx = 0; lx < 16; lx++) {
                                        BlockState state = section.chunkSection().getBlockState(lx, ly, lz);
                                        String name = BuiltInRegistriesHolder.id(state);
                                        if (name.equals("minecraft:air") || name.equals("minecraft:bedrock")
                                                || name.equals("minecraft:dirt") || name.equals("minecraft:grass_block")) {
                                            continue;
                                        }
                                        JsonObject entry = new JsonObject();
                                        entry.addProperty("x", x * 16 + lx);
                                        entry.addProperty("y", baseY + ly);
                                        entry.addProperty("z", z * 16 + lz);
                                        entry.addProperty("block", name);
                                        blocks.add(entry);
                                    }
                                }
                            }
                        }
                    }
                }
                response.add("blocks", blocks);
            } catch (Exception error) {
                response.addProperty("error", error.toString());
            }
            return response;
        }

        private static final class BuiltInRegistriesHolder {
            static String id(BlockState state) {
                return net.minecraft.core.registries.BuiltInRegistries.BLOCK
                        .getKey(state.getBlock()).toString();
            }
        }

        /** 用官方 RegionFile / SerializableChunkData.parse 读出一格方块的注册名。 */
        private JsonObject worldBlock(JsonObject request) {
            JsonObject response = new JsonObject();
            try {
                Path path = Path.of(request.get("dir").getAsString());
                int rx = request.get("rx").getAsInt();
                int rz = request.get("rz").getAsInt();
                int x = request.get("x").getAsInt();
                int y = request.get("y").getAsInt();
                int z = request.get("z").getAsInt();
                ChunkPos pos = new ChunkPos(x >> 4, z >> 4);
                RegionStorageInfo info = new RegionStorageInfo("oracle", Level.OVERWORLD, "region");
                try (RegionFile region = new RegionFile(info, path, path.getParent(), false)) {
                    if (!region.hasChunk(pos)) {
                        return response;
                    }
                    try (DataInputStream stream = region.getChunkDataInputStream(pos)) {
                        if (stream == null) {
                            response.addProperty("error", "null chunk stream");
                            return response;
                        }
                        CompoundTag tag = NbtIo.read(stream);
                        SerializableChunkData parsed = SerializableChunkData.parse(height, containers, tag);
                        if (parsed == null) {
                            response.addProperty("error", "SerializableChunkData.parse returned null");
                            return response;
                        }
                        // sectionData 是官方解出来的段；只找带方块段的那个 Y。
                        int sectionY = Math.floorDiv(y, 16);
                        int localY = Math.floorMod(y, 16);
                        for (SerializableChunkData.SectionData section : parsed.sectionData()) {
                            if (section.y() != sectionY || section.chunkSection() == null) {
                                continue;
                            }
                            BlockState state = section.chunkSection().getBlockState(
                                    Math.floorMod(x, 16), localY, Math.floorMod(z, 16));
                            net.minecraft.resources.Identifier id =
                                    net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(state.getBlock());
                            response.addProperty("block", id.toString());
                            return response;
                        }
                        response.addProperty("error", "no block section at y=" + y);
                    }
                }
            } catch (Exception error) {
                response.addProperty("error", error.toString());
            }
            return response;
        }

        /** 用官方 codec 解码 Bamboo 写出的一份 saved data，返回 codec 名。 */
        private String decodeWrittenSavedData(Path path, Tag data) {
            String name = path.getFileName().toString();
            switch (name) {
                case "game_rules.dat":
                    DataResult<GameRuleMap> rules = GameRuleMap.CODEC.parse(NbtOps.INSTANCE, data);
                    rules.getOrThrow();
                    return "GameRuleMap.CODEC";
                case "world_border.dat":
                    DataResult<WorldBorder.Settings> border =
                            WorldBorder.Settings.CODEC.parse(NbtOps.INSTANCE, data);
                    border.getOrThrow();
                    return "WorldBorder.Settings.CODEC";
                case "world_clocks.dat":
                    DataResult<PackedClockStates> clocks = PackedClockStates.CODEC
                            .parse(net.minecraft.resources.RegistryOps.create(
                                    NbtOps.INSTANCE, registries), data);
                    clocks.getOrThrow();
                    return "PackedClockStates.CODEC";
                case "world_gen_settings.dat":
                    DataResult<net.minecraft.world.level.levelgen.WorldGenSettings> settings =
                            net.minecraft.world.level.levelgen.WorldGenSettings.CODEC
                                    .parse(net.minecraft.resources.RegistryOps.create(
                                            NbtOps.INSTANCE, registries), data);
                    settings.getOrThrow();
                    return "WorldGenSettings.CODEC";
                case "chunk_tickets.dat":
                    DataResult<TicketStorage> tickets = TicketStorage.CODEC.parse(NbtOps.INSTANCE, data);
                    tickets.getOrThrow();
                    return "TicketStorage.CODEC";
                case "command_storage.dat": {
                    // 官方 `CommandStorage.Container.CODEC` 是包私有的；
                    // 用 `SavedDataStorage.get(Container.type(ns))` 走同一份 codec
                    // 读回来，逐键比较 `contents`。
                    String ns = path.getParent().getFileName().toString();
                    var fixer = (com.mojang.datafixers.DataFixer) java.lang.reflect.Proxy.newProxyInstance(
                            StorageOracle.class.getClassLoader(),
                            new Class<?>[] {com.mojang.datafixers.DataFixer.class},
                            (proxy, method, params) -> method.getName().equals("update") ? params[1] : null);
                    try (var store = new net.minecraft.world.level.storage.SavedDataStorage(
                            path.getParent().getParent(), fixer, registries)) {
                        var cs = new net.minecraft.world.level.storage.CommandStorage(store);
                        var expected = ((CompoundTag) data).getCompoundOrEmpty("contents");
                        for (String key : expected.keySet()) {
                            var id = net.minecraft.resources.Identifier.fromNamespaceAndPath(ns, key);
                            if (!cs.get(id).equals(expected.getCompoundOrEmpty(key))) {
                                throw new IllegalStateException("command storage key changed: " + key);
                            }
                        }
                    }
                    return "CommandStorage.Container.CODEC";
                }
                default:
                    // 未建模的 saved data：只确认是合法 NBT 复合标签，不用 codec 强解。
                    if (!(data instanceof CompoundTag)) {
                        throw new IllegalStateException("unmodelled saved data is not a compound tag");
                    }
                    return "NbtIo";
            }
        }

        /** 从 JSON 描述造一个官方的 SerializableChunkData，再 write()。 */
        private CompoundTag makeChunk(JsonObject request) throws IOException {
            int x = request.get("x").getAsInt();
            int z = request.get("z").getAsInt();
            ChunkPos pos = new ChunkPos(x, z);
            Registry<Biome> biomes = registries.lookupOrThrow(Registries.BIOME);
            var plains = biomes.getOrThrow(net.minecraft.world.level.biome.Biomes.PLAINS);

            List<SerializableChunkData.SectionData> sections = new ArrayList<>();
            int minLightSection = height.getMinSectionY() - 1;
            int maxLightSection = height.getMaxSectionY() + 1;
            for (int y = minLightSection; y <= maxLightSection; y++) {
                int sectionIndex = height.getSectionIndexFromSectionY(y);
                LevelChunkSection section = null;
                if (sectionIndex >= 0 && sectionIndex < height.getSectionsCount()) {
                    section = new LevelChunkSection(containers);
                    JsonObject spec = sectionSpec(request, y);
                    for (var entry : spec.getAsJsonArray("blocks")) {
                        JsonObject block = entry.getAsJsonObject();
                        // 题目里的状态用注册名 + 属性描述，交给官方的 BlockState.CODEC 解析。
                        var parsed = BlockState.CODEC.parse(net.minecraft.nbt.NbtOps.INSTANCE,
                                tagFrom(block.getAsJsonObject("state")));
                        BlockState state = parsed.getOrThrow(msg -> new IOException("bad state: " + msg));
                        int bx = block.get("x").getAsInt();
                        int by = block.get("y").getAsInt();
                        int bz = block.get("z").getAsInt();
                        for (int cx = 0; cx < 16; cx++) {
                            section.setBlockState(cx, by, bz, state);
                        }
                        if (bx >= 0) {
                            section.setBlockState(bx, by, bz, state);
                        }
                    }
                    // 让方块调色板不只是单值。
                    section.setBlockState(0, 0, 0, net.minecraft.world.level.block.Blocks.GRASS_BLOCK.defaultBlockState());
                }
                byte[] sky = null;
                byte[] blockLight = null;
                JsonObject spec = sectionSpec(request, y);
                if (spec.has("sky")) {
                    sky = decodeBytes(spec.get("sky").getAsString());
                }
                if (spec.has("block")) {
                    blockLight = decodeBytes(spec.get("block").getAsString());
                }
                sections.add(new SerializableChunkData.SectionData(
                        y,
                        section,
                        blockLight == null ? null : new net.minecraft.world.level.chunk.DataLayer(blockLight),
                        sky == null ? null : new net.minecraft.world.level.chunk.DataLayer(sky)));
            }

            CompoundTag blank = new CompoundTag();
            blank.putString("id", "minecraft:chest");
            blank.putInt("x", x * 16 + 3);
            blank.putInt("y", -60);
            blank.putInt("z", z * 16 + 5);
            blank.put("Items", new net.minecraft.nbt.ListTag());
            return assemble(pos, sections, request.get("lightOn").getAsBoolean(),
                    request.get("blockEntities").getAsBoolean() ? List.of(blank) : List.of());
        }

        /** 用官方 `SerializableChunkData` 把各段拼成完工区块再 `write()`。 */
        private CompoundTag assemble(ChunkPos pos, List<SerializableChunkData.SectionData> sections,
                boolean lightOn, List<CompoundTag> blockEntities) {
            Map<Heightmap.Types, long[]> heightmaps = new LinkedHashMap<>();
            for (Heightmap.Types type : Heightmap.Types.values()) {
                if (type.sendToClient()) {
                    long[] words = new long[37];
                    for (int i = 0; i < words.length; i++) {
                        words[i] = i % 4;
                    }
                    heightmaps.put(type, words);
                }
            }
            CompoundTag structures = new CompoundTag();
            structures.put("starts", new CompoundTag());
            structures.put("References", new CompoundTag());

            SerializableChunkData data = new SerializableChunkData(
                    containers,
                    pos,
                    height.getMinSectionY(),
                    1234L,
                    99L,
                    net.minecraft.world.level.chunk.status.ChunkStatus.FULL,
                    null,
                    null,
                    net.minecraft.world.level.chunk.UpgradeData.EMPTY,
                    heightmaps,
                    new net.minecraft.world.level.chunk.ChunkAccess.PackedTicks(List.of(), List.of()),
                    new it.unimi.dsi.fastutil.shorts.ShortList[height.getSectionsCount()],
                    lightOn,
                    sections,
                    List.of(),
                    blockEntities,
                    structures);
            return data.write();
        }

        /**
         * 用官方 `blockStatesContainerCodec` / `biomeContainerCodec` 逐段严格解码，
         * 返回所有错误信息（含只解出部分结果的）。`SerializableChunkData.parse` 用
         * `promotePartial` 把这类错误只写进日志，这里要把它们当成失败。
         *
         * Strictly decode every section with the official container codecs and return
         * every error, partial results included; `parse` would only log them.
         */
        private JsonArray strictPaletteErrors(CompoundTag root) {
            JsonArray errors = new JsonArray();
            for (Tag entry : root.getListOrEmpty("sections")) {
                if (!(entry instanceof CompoundTag section)) {
                    continue;
                }
                int y = section.getByteOr("Y", (byte) 0);
                section.getCompound("block_states").ifPresent(tag -> containers.blockStatesContainerCodec()
                        .parse(NbtOps.INSTANCE, tag)
                        .error()
                        .ifPresent(error -> errors.add("section " + y + " block_states: " + error.message())));
                section.getCompound("biomes").ifPresent(tag -> containers.biomeContainerCodec()
                        .parse(NbtOps.INSTANCE, tag)
                        .error()
                        .ifPresent(error -> errors.add("section " + y + " biomes: " + error.message())));
            }
            return errors;
        }

        /**
         * 官方解出来的每个方块段：`{y, ids}`，`ids` 是 4096 个
         * `Block.BLOCK_STATE_REGISTRY` 状态 ID，下标 `(y << 8) | (z << 4) | x`。
         *
         * Every block section vanilla parsed as `{y, ids}`; 4096 registry state ids indexed
         * `(y << 8) | (z << 4) | x`.
         */
        private JsonArray stateDump(SerializableChunkData parsed) {
            JsonArray sections = new JsonArray();
            for (SerializableChunkData.SectionData section : parsed.sectionData()) {
                if (section.chunkSection() == null) {
                    continue;
                }
                JsonArray ids = new JsonArray();
                for (int index = 0; index < 4096; index++) {
                    BlockState state = section.chunkSection().getBlockState(index & 15, index >> 8, (index >> 4) & 15);
                    ids.add(net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY.getId(state));
                }
                JsonObject out = new JsonObject();
                out.addProperty("y", section.y());
                out.add("ids", ids);
                sections.add(out);
            }
            return sections;
        }

        /**
         * 按题目给的状态 ID 造一个完工区块：`sections` 是 `{y, ids}`，`ids` 是 4096 个
         * 状态 ID，下标同 {@link #stateDump}；没给的段全是空气。不带光照和方块实体。
         *
         * Build a full chunk from `{y, ids}` sections (same index order as `stateDump`);
         * missing sections are air. No light, no block entities.
         */
        private CompoundTag makeStateChunk(JsonObject request) {
            ChunkPos pos = new ChunkPos(request.get("x").getAsInt(), request.get("z").getAsInt());
            Map<Integer, JsonArray> wanted = new LinkedHashMap<>();
            for (var entry : request.getAsJsonArray("sections")) {
                JsonObject spec = entry.getAsJsonObject();
                wanted.put(spec.get("y").getAsInt(), spec.getAsJsonArray("ids"));
            }
            List<SerializableChunkData.SectionData> sections = new ArrayList<>();
            for (int y = height.getMinSectionY(); y <= height.getMaxSectionY(); y++) {
                LevelChunkSection section = new LevelChunkSection(containers);
                JsonArray ids = wanted.get(y);
                if (ids != null) {
                    for (int index = 0; index < 4096; index++) {
                        BlockState state = net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY
                                .byId(ids.get(index).getAsInt());
                        section.setBlockState(index & 15, index >> 8, (index >> 4) & 15, state, false);
                    }
                }
                sections.add(new SerializableChunkData.SectionData(y, section, null, null));
            }
            return assemble(pos, sections, false, List.of());
        }

        private JsonObject sectionSpec(JsonObject request, int y) {
            for (var entry : request.getAsJsonArray("sections")) {
                JsonObject spec = entry.getAsJsonObject();
                if (spec.get("y").getAsInt() == y) {
                    return spec;
                }
            }
            JsonObject empty = new JsonObject();
            empty.addProperty("y", y);
            empty.add("blocks", new JsonArray());
            return empty;
        }

        private static byte[] decodeBytes(String base64) {
            return Base64.getDecoder().decode(base64);
        }

        private static CompoundTag tagFrom(JsonObject object) {
            CompoundTag tag = new CompoundTag();
            for (var entry : object.entrySet()) {
                tag.putString(entry.getKey(), entry.getValue().getAsString());
            }
            return tag;
        }

        private static String encode(CompoundTag tag) throws IOException {
            ByteArrayOutputStream buffer = new ByteArrayOutputStream();
            NbtIo.write(tag, new DataOutputStream(buffer));
            return Base64.getEncoder().encodeToString(buffer.toByteArray());
        }

        /** CompoundTag 用 HashMap，键序不确定：转成按键排序的规范 JSON 再比。 */
        private static JsonObject canonical(Tag tag) {
            JsonObject out = new JsonObject();
            out.addProperty("type", tag.getId());
            switch (tag.getId()) {
                case 1, 2, 3, 4, 5, 6 -> out.addProperty("value", String.valueOf(((net.minecraft.nbt.NumericTag) tag).box()));
                case 8 -> out.addProperty("value", ((net.minecraft.nbt.StringTag) tag).value());
                case 7 -> {
                    JsonArray values = new JsonArray();
                    for (byte value : ((net.minecraft.nbt.ByteArrayTag) tag).getAsByteArray()) {
                        values.add((int) value);
                    }
                    out.add("values", values);
                }
                case 11 -> {
                    JsonArray values = new JsonArray();
                    for (int value : ((net.minecraft.nbt.IntArrayTag) tag).getAsIntArray()) {
                        values.add(value);
                    }
                    out.add("values", values);
                }
                case 12 -> {
                    JsonArray values = new JsonArray();
                    for (long value : ((net.minecraft.nbt.LongArrayTag) tag).getAsLongArray()) {
                        values.add(value);
                    }
                    out.add("values", values);
                }
                case 9 -> {
                    JsonArray values = new JsonArray();
                    for (Tag value : (net.minecraft.nbt.ListTag) tag) {
                        values.add(canonical(value));
                    }
                    out.add("values", values);
                }
                case 10 -> {
                    JsonObject values = new JsonObject();
                    List<String> keys = new ArrayList<>(((CompoundTag) tag).keySet());
                    keys.sort(String::compareTo);
                    for (String key : keys) {
                        values.add(key, canonical(((CompoundTag) tag).get(key)));
                    }
                    out.add("values", values);
                }
                default -> throw new IllegalArgumentException("tag type " + tag.getId());
            }
            return out;
        }
    }
}
