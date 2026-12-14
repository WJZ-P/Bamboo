import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import io.netty.buffer.ByteBuf;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.ByteArrayOutputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.TreeSet;
import java.util.function.Consumer;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.RegistrySynchronization.PackedRegistryEntry;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.ListTag;
import net.minecraft.nbt.Tag;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.VarInt;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.common.ClientboundUpdateTagsPacket;
import net.minecraft.network.protocol.configuration.ClientboundRegistryDataPacket;
import net.minecraft.network.protocol.configuration.ConfigurationProtocols;
import net.minecraft.network.protocol.game.GameProtocols;
import net.minecraft.resources.FileToIdConverter;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.RegistryDataLoader.NetworkedRegistryData;
import net.minecraft.resources.RegistryValidator;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.WorldLoader;
import net.minecraft.server.network.config.SynchronizeRegistriesTask;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.tags.TagLoader;
import net.minecraft.tags.TagNetworkSerialization;
import net.minecraft.tags.TagNetworkSerialization.NetworkPayload;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.DataPackConfig;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import net.minecraft.world.level.validation.DirectoryValidator;

/**
 * 记录一条配置回复的原始帧，再用客户端的注册表加载入口回读。
 * Capture the configuration reply and rebuild the registries from its wire frames.
 */
class RegistryConfigurationOracle {
    private record Loaded(CloseableResourceManager resources, ReloadableServerResources managers,
                          LayeredRegistryAccess<RegistryLayer> layers) implements AutoCloseable {
        @Override
        public void close() {
            resources.close();
        }
    }

    public static void main(String[] args) throws Exception {
        boolean export = args.length == 2 && args[0].equals("export-core");
        if (!export && (args.length < 4 || !(args[0].equals("record") || args[0].equals("check")))) {
            throw new IllegalArgumentException("expected export-core OUTPUT_DIR or record|check DATAPACKS FRAME_DIR PACK_ID...");
        }
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var repository = export ? ServerPacksSource.createVanillaTrustedRepository()
                : ServerPacksSource.createPackRepository(
                Path.of(args[1]), new DirectoryValidator(path -> false));
        var selection = export ? List.of("vanilla") : Arrays.asList(args).subList(3, args.length);
        repository.reload();
        var disabled = repository.getAvailableIds().stream().filter(id -> !selection.contains(id)).toList();
        var settings = new WorldDataConfiguration(new DataPackConfig(selection, disabled), FeatureFlags.DEFAULT_FLAGS);
        var packs = new WorldLoader.PackConfig(repository, settings, false, false);
        var config = new WorldLoader.InitConfig(packs, Commands.CommandSelection.DEDICATED,
                LevelBasedPermissionSet.GAMEMASTER);
        var directory = Path.of(args[export ? 1 : 2]);
        boolean record = args[0].equals("record");
        if (record || export) {
            Files.createDirectories(directory);
        }
        try (Loaded loaded = WorldLoader.load(config, context -> {
                    var preset = WorldPresets.createNormalWorldDimensions(context.datapackWorldRegistries());
                    var stems = preset.bake(context.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM));
                    return new WorldLoader.DataLoadOutput<>(context.dataConfiguration(), stems.dimensionsRegistryAccess());
                }, (resources, managers, layers, ignored) -> new Loaded(resources, managers, layers),
                Runnable::run, Runnable::run).join();
             var core = new MultiPackResourceManager(PackType.SERVER_DATA,
                     List.of(ServerPacksSource.createVanillaPackSource().fullResources()))) {
            if (!List.copyOf(repository.getSelectedIds()).equals(selection)) {
                throw new IllegalStateException("effective selection " + repository.getSelectedIds());
            }
            var managers = loaded.managers();
            managers.getRecipeManager().finalizeRecipeLoading(FeatureFlags.DEFAULT_FLAGS);
            System.out.printf("%s: %d recipes, %d advancements%n", selection,
                    managers.getRecipeManager().getRecipes().size(),
                    managers.getAdvancements().getAllAdvancements().size());
            if (export) {
                writeWorldCatalog(loaded, Path.of("world_registry_report.json"));
            }
            var known = loaded.resources().listPacks().flatMap(p -> p.location().knownPackInfo().stream()).toList();
            var task = new SynchronizeRegistriesTask(known, loaded.layers());
            for (boolean exact : List.of(true, false)) {
                var file = directory.resolve(exact ? "confirmed.frames" : "unconfirmed.frames");
                var expected = new ByteArrayOutputStream();
                task.handleResponse(exact ? known : List.of(), packet -> {
                    if (!export) {
                        write(expected, packet);
                    } else if (packet instanceof ClientboundRegistryDataPacket registry) {
                        write(expected, stableAttributeMaps(registry));
                    }
                });
                if (export) {
                    var name = exact ? "registry_confirmed.bin" : "registry_full.bin";
                    Files.write(directory.resolve(name), expected.toByteArray());
                    continue;
                }
                byte[] bytes = expected.toByteArray();
                if (record) {
                    Files.write(file, bytes);
                } else {
                    byte[] actual = Files.readAllBytes(file);
                    compare(file, bytes, actual);
                    bytes = actual;
                }
                read(file, bytes, core, loaded.layers().getLayer(RegistryLayer.STATIC));
            }
            if (!export) {
                playTags(directory.resolve("play_tags.frame"), loaded.layers(), record);
            }
        }
    }

    /**
     * Play 阶段的 update_tags：PlayerList.reloadResources 用 serializeTagsToNetwork 建包，
     * 走 GameProtocols 的客户端编码器。和配置阶段一样只把两层标签映射按键排序后比较。
     *
     * The play-phase update_tags: PlayerList.reloadResources builds it with
     * serializeTagsToNetwork and the GameProtocols clientbound encoder writes it. As in the
     * configuration phase only the two tag maps are sorted by key before comparing.
     */
    private static void playTags(Path file, LayeredRegistryAccess<RegistryLayer> layers, boolean record)
            throws Exception {
        var codec = GameProtocols.CLIENTBOUND_TEMPLATE
                .bind(RegistryFriendlyByteBuf.decorator(layers.compositeAccess())).codec();
        var packet = new ClientboundUpdateTagsPacket(TagNetworkSerialization.serializeTagsToNetwork(layers));
        var body = Unpooled.buffer();
        var stream = new ByteArrayOutputStream();
        try {
            codec.encode(body, packet);
            var length = Unpooled.buffer(5);
            try {
                VarInt.write(length, body.readableBytes());
                stream.write(ByteBufUtil.getBytes(length));
            } finally {
                length.release();
            }
            stream.write(ByteBufUtil.getBytes(body));
        } finally {
            body.release();
        }
        byte[] expected = stream.toByteArray();
        if (record) {
            Files.write(file, expected);
            return;
        }
        byte[] actual = Files.readAllBytes(file);
        byte[] left = playTagsCanonical(codec, expected);
        byte[] right = playTagsCanonical(codec, actual);
        int offset = Arrays.mismatch(left, right);
        if (offset >= 0) {
            throw new IllegalStateException(file + ": play update_tags differs at byte " + offset
                    + " (" + expected.length + "/" + actual.length + " bytes)");
        }
        System.out.printf("%s: %d bytes, raw %s%n", file, actual.length,
                Arrays.equals(expected, actual) ? "identical" : "identical after sorting the tag maps");
    }

    private static byte[] playTagsCanonical(
            net.minecraft.network.codec.StreamCodec<ByteBuf, ? extends Packet<?>> codec, byte[] frame) {
        var stream = Unpooled.wrappedBuffer(frame);
        try {
            var body = stream.readSlice(VarInt.read(stream));
            if (stream.isReadable()) {
                throw new IllegalStateException("trailing bytes after the play update_tags frame");
            }
            var packet = codec.decode(body);
            if (!(packet instanceof ClientboundUpdateTagsPacket) || body.isReadable()) {
                throw new IllegalStateException("expected one play update_tags, got " + packet.type());
            }
        } finally {
            stream.release();
        }
        var canonical = frame.clone();
        var copy = Unpooled.wrappedBuffer(canonical);
        try {
            VarInt.read(copy);
            VarInt.read(copy);
            tagMap(copy, group -> tagMap(group, members -> {
                for (int ids = VarInt.read(members); ids > 0; ids--) {
                    VarInt.read(members);
                }
            }));
            if (copy.isReadable()) {
                throw new IllegalStateException("trailing bytes in play update_tags");
            }
        } finally {
            copy.release();
        }
        return canonical;
    }

    /**
     * 生物群系、维度类型的 {@code attributes} 和时间线的 {@code tracks} 是以环境属性为键的映射。
     * 网络 codec 先用 {@code Map.copyOf} 复制它，遍历顺序随每个 JVM 的 SALT 和属性对象的身份哈希变化；
     * {@code DispatchedMapCodec} 按这个顺序 put 进新的 {@code CompoundTag}，同一个桶里的键每次运行先后不同。
     * 导出时把键全是环境属性的复合标签按键排序，再依次 put 进新的 {@code CompoundTag}：写出仍按 HashMap 桶序，
     * 只是同桶的键固定按键的顺序。其余复合标签按官方编码器原样保留。
     *
     * Biome and dimension type {@code attributes} and timeline {@code tracks} are maps keyed by environment
     * attributes. The network codecs copy them with {@code Map.copyOf}, whose iteration order follows the per-JVM
     * SALT and the attributes' identity hash codes; {@code DispatchedMapCodec} puts the entries into a fresh
     * {@code CompoundTag} in that order, so keys sharing a bucket swap between runs. The export puts the keys of a
     * compound keyed only by environment attributes into a fresh {@code CompoundTag} in key order: it is still
     * written in HashMap bucket order, with keys in one bucket in key order. Every other compound stays as the
     * official encoder built it.
     */
    private static ClientboundRegistryDataPacket stableAttributeMaps(ClientboundRegistryDataPacket packet) {
        var entries = packet.entries().stream()
                .map(entry -> new PackedRegistryEntry(entry.id(),
                        entry.data().map(RegistryConfigurationOracle::stableAttributeMaps)))
                .toList();
        return new ClientboundRegistryDataPacket(packet.registry(), entries);
    }

    private static Tag stableAttributeMaps(Tag tag) {
        if (tag instanceof CompoundTag compound) {
            // 已有的键 put 新值只换值，桶里的位置不动。
            // Putting an existing key only replaces the value; its place in the bucket stays.
            for (var key : List.copyOf(compound.keySet())) {
                var value = compound.get(key);
                var stable = stableAttributeMaps(value);
                if (stable != value) {
                    compound.put(key, stable);
                }
            }
            if (compound.size() > 1 && compound.keySet().stream().allMatch(RegistryConfigurationOracle::isAttribute)) {
                var sorted = new CompoundTag();
                for (var key : new TreeSet<>(compound.keySet())) {
                    sorted.put(key, compound.get(key));
                }
                return sorted;
            }
        } else if (tag instanceof ListTag list) {
            for (int i = 0; i < list.size(); ++i) {
                var value = list.get(i);
                var stable = stableAttributeMaps(value);
                if (stable != value) {
                    list.set(i, stable);
                }
            }
        }
        return tag;
    }

    private static boolean isAttribute(String key) {
        var id = Identifier.tryParse(key);
        return id != null && BuiltInRegistries.ENVIRONMENT_ATTRIBUTE.containsKey(id);
    }

    private static void writeWorldCatalog(Loaded loaded, Path output) throws Exception {
        var catalog = new JsonArray();
        var definitions = new ArrayList<>(RegistryDataLoader.WORLD_REGISTRIES);
        definitions.addAll(RegistryDataLoader.DIMENSION_REGISTRIES);
        for (var definition : definitions) {
            var registry = loaded.layers().compositeAccess().lookupOrThrow(definition.key());
            var table = new JsonObject();
            table.addProperty("name", definition.key().identifier().toString());
            String validator;
            if (definition.validator() == RegistryValidator.NONE) {
                validator = "None";
            } else if (definition.validator() == RegistryValidator.NON_EMPTY) {
                validator = "NonEmpty";
            } else if (definition.key().equals(Registries.TIMELINE)) {
                validator = "Timeline";
            } else {
                throw new IllegalStateException("unrecognised validator for " + definition.key());
            }
            table.addProperty("validator", validator);
            var keys = new JsonArray();
            registry.listElements().forEach(holder -> keys.add(holder.key().identifier().toString()));
            table.add("keys", keys);
            var files = new JsonObject();
            var converter = FileToIdConverter.registry(definition.key());
            for (var item : converter.listMatchingResources(loaded.resources()).entrySet()) {
                try (var reader = item.getValue().openAsReader()) {
                    files.addProperty(item.getKey().toString(), JsonParser.parseReader(reader).toString());
                }
            }
            table.add("files", files);
            catalog.add(table);
        }
        Files.writeString(output, catalog.toString());
    }

    private static void write(ByteArrayOutputStream stream, Packet<?> packet) {
        var buffer = Unpooled.buffer();
        try {
            var codec = ConfigurationProtocols.CLIENTBOUND.codec();
            if (packet instanceof ClientboundRegistryDataPacket registry) {
                codec.encode(buffer, registry);
            } else if (packet instanceof ClientboundUpdateTagsPacket tags) {
                codec.encode(buffer, tags);
            } else {
                throw new IllegalStateException("unexpected configuration packet " + packet.type());
            }
            var count = buffer.readableBytes();
            var length = Unpooled.buffer(5);
            try {
                VarInt.write(length, count);
                stream.write(length.array(), length.arrayOffset() + length.readerIndex(), length.readableBytes());
            } finally {
                length.release();
            }
            stream.write(buffer.array(), buffer.arrayOffset() + buffer.readerIndex(), count);
        } finally {
            buffer.release();
        }
    }

    /**
     * 三组独立进程对照中，精确回执各有 1/33 帧、空回执各有 4/33 帧的原始字节不同。
     * CompoundTag.write 遍历字段 map；update_tags 的组和标签名也是 map。
     * Three independent process pairs differed in 1/33 confirmed and 4/33 full frames.
     * Sort only compound fields and the two tag maps in private copies of the wire bytes.
     */
    private static void compare(Path file, byte[] expected, byte[] actual) {
        var left = Unpooled.wrappedBuffer(expected);
        var right = Unpooled.wrappedBuffer(actual);
        var raw = new ArrayList<String>();
        var differences = new ArrayList<String>();
        int count = 0;
        try {
            while (left.isReadable() && right.isReadable()) {
                var a = nextFrame(left);
                var b = nextFrame(right);
                ++count;
                if (!Arrays.equals(a.bytes(), b.bytes())) {
                    raw.add(a.name());
                    int offset = Arrays.mismatch(a.canonical(), b.canonical());
                    if (offset >= 0) {
                        differences.add(a.name() + " / " + b.name() + " at byte " + offset);
                    }
                }
            }
            System.out.printf("%s: %d frames, %d raw differences %s%n", file, count, raw.size(), raw);
            if (left.isReadable() || right.isReadable() || !differences.isEmpty()) {
                throw new IllegalStateException(file + ": " + differences + ", remaining bytes "
                        + left.readableBytes() + "/" + right.readableBytes());
            }
        } finally {
            left.release();
            right.release();
        }
    }

    private record Frame(String name, byte[] bytes, byte[] canonical) {}

    private static Frame nextFrame(ByteBuf stream) {
        int start = stream.readerIndex();
        int length = VarInt.read(stream);
        var body = stream.readSlice(length);
        var packet = ConfigurationProtocols.CLIENTBOUND.codec().decode(body.duplicate());
        byte[] raw = ByteBufUtil.getBytes(stream, start, stream.readerIndex() - start);
        var canonical = raw.clone();
        var copy = Unpooled.wrappedBuffer(canonical);
        try {
            VarInt.read(copy);
            VarInt.read(copy);
            String name;
            if (packet instanceof ClientboundRegistryDataPacket registry) {
                name = registry.registry().identifier().toString();
                skipString(copy);
                for (int entries = VarInt.read(copy); entries > 0; entries--) {
                    skipString(copy);
                    if (copy.readBoolean()) {
                        nbt(copy, copy.readUnsignedByte());
                    }
                }
            } else if (packet instanceof ClientboundUpdateTagsPacket) {
                name = "update_tags";
                tagMap(copy, group -> tagMap(group, members -> {
                    for (int ids = VarInt.read(members); ids > 0; ids--) {
                        VarInt.read(members);
                    }
                }));
            } else {
                throw new IllegalArgumentException("unexpected " + packet.type());
            }
            if (copy.isReadable()) {
                throw new IllegalArgumentException("trailing bytes in " + name);
            }
            return new Frame(name, raw, canonical);
        } finally {
            copy.release();
        }
    }

    private static void skipString(ByteBuf buf) {
        buf.skipBytes(VarInt.read(buf));
    }

    private static void tagMap(ByteBuf buf, Consumer<ByteBuf> value) {
        int count = VarInt.read(buf);
        int start = buf.readerIndex();
        var entries = new TreeMap<byte[], byte[]>(Arrays::compareUnsigned);
        for (int i = 0; i < count; ++i) {
            int entry = buf.readerIndex();
            int size = VarInt.read(buf);
            byte[] key = new byte[size];
            buf.readBytes(key);
            value.accept(buf);
            collect(entries, key, buf, entry);
        }
        putSorted(buf, start, entries);
    }

    private static void nbt(ByteBuf buf, int type) {
        switch (type) {
            case 1 -> buf.skipBytes(1);
            case 2 -> buf.skipBytes(2);
            case 3, 5 -> buf.skipBytes(4);
            case 4, 6 -> buf.skipBytes(8);
            case 7 -> buf.skipBytes(buf.readInt());
            case 8 -> buf.skipBytes(buf.readUnsignedShort());
            case 9 -> {
                int element = buf.readUnsignedByte();
                for (int count = buf.readInt(); count > 0; count--) {
                    nbt(buf, element);
                }
            }
            case 10 -> {
                int start = buf.readerIndex();
                var entries = new TreeMap<byte[], byte[]>(Arrays::compareUnsigned);
                while (true) {
                    int entry = buf.readerIndex();
                    int field = buf.readUnsignedByte();
                    if (field == 0) break;
                    byte[] key = new byte[buf.readUnsignedShort()];
                    buf.readBytes(key);
                    nbt(buf, field);
                    collect(entries, key, buf, entry);
                }
                putSorted(buf, start, entries);
            }
            case 11 -> buf.skipBytes(Math.multiplyExact(buf.readInt(), 4));
            case 12 -> buf.skipBytes(Math.multiplyExact(buf.readInt(), 8));
            default -> throw new IllegalArgumentException("unknown NBT type " + type);
        }
    }

    private static void collect(Map<byte[], byte[]> entries, byte[] key, ByteBuf buf, int start) {
        if (entries.put(key, ByteBufUtil.getBytes(buf, start, buf.readerIndex() - start)) != null) {
            throw new IllegalArgumentException("duplicate map key at byte " + start);
        }
    }

    private static void putSorted(ByteBuf buf, int offset, Map<byte[], byte[]> entries) {
        for (var entry : entries.values()) {
            buf.setBytes(offset, entry);
            offset += entry.length;
        }
    }

    private static void read(Path file, byte[] bytes, MultiPackResourceManager core, RegistryAccess.Frozen base) {
        var frames = Unpooled.wrappedBuffer(bytes);
        try {
            Map<ResourceKey<? extends Registry<?>>, NetworkedRegistryData> rows = new LinkedHashMap<>();
            ClientboundUpdateTagsPacket tags = null;
            int entries = 0;
            int payloads = 0;
            while (frames.isReadable()) {
                ByteBuf body = frames.readSlice(VarInt.read(frames));
                var packet = ConfigurationProtocols.CLIENTBOUND.codec().decode(body);
                if (tags != null || body.isReadable()) {
                    throw new IllegalStateException("trailing configuration data");
                }
                if (packet instanceof ClientboundRegistryDataPacket registry) {
                    if (rows.put(registry.registry(), new NetworkedRegistryData(registry.entries(),
                            NetworkPayload.EMPTY)) != null) {
                        throw new IllegalStateException("duplicate registry " + registry.registry());
                    }
                    entries += registry.entries().size();
                    payloads += Math.toIntExact(registry.entries().stream().filter(e -> e.data().isPresent()).count());
                } else if (packet instanceof ClientboundUpdateTagsPacket received) {
                    tags = received;
                } else {
                    throw new IllegalStateException("unexpected configuration packet " + packet.type());
                }
            }
            if (tags == null) {
                throw new IllegalStateException("missing configuration tags");
            }
            var groups = tags.tags();
            rows.replaceAll((key, row) -> new NetworkedRegistryData(row.elements(),
                    groups.getOrDefault(key, NetworkPayload.EMPTY)));
            List<Registry.PendingTags<?>> pending = new ArrayList<>();
            base.registries().forEach(entry -> {
                var network = groups.get(entry.key());
                if (network != null) {
                    pending.add(prepareTags(entry.value(), network));
                }
            });
            var client = RegistryDataLoader.load(rows, core, TagLoader.buildUpdatedLookups(base, pending),
                    RegistryDataLoader.SYNCHRONIZED_REGISTRIES, Runnable::run).join();
            for (var entry : rows.entrySet()) {
                var keys = client.lookupOrThrow(entry.getKey()).listElements()
                        .map(holder -> holder.key().identifier()).toList();
                var wireKeys = entry.getValue().elements().stream().map(e -> e.id()).toList();
                if (!keys.equals(wireKeys)) {
                    throw new IllegalStateException("client registry order " + entry.getKey());
                }
            }
            System.out.printf("%s: %d registries, %d entries, %d with NBT, %d tag groups%n",
                    file.getFileName(), rows.size(), entries, payloads, groups.size());
        } finally {
            frames.release();
        }
    }

    private static <T> Registry.PendingTags<T> prepareTags(Registry<T> registry, NetworkPayload payload) {
        return registry.prepareTagReload(payload.resolve(registry));
    }
}
