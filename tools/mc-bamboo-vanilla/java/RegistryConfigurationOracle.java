import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import java.io.ByteArrayOutputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.Registries;
import net.minecraft.network.VarInt;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.common.ClientboundUpdateTagsPacket;
import net.minecraft.network.protocol.configuration.ClientboundRegistryDataPacket;
import net.minecraft.network.protocol.configuration.ConfigurationProtocols;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.RegistryDataLoader.NetworkedRegistryData;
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
        if (args.length < 4 || !(args[0].equals("record") || args[0].equals("check"))) {
            throw new IllegalArgumentException("expected record|check DATAPACKS FRAME_DIR PACK_ID...");
        }
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var repository = ServerPacksSource.createPackRepository(
                Path.of(args[1]), new DirectoryValidator(path -> false));
        var selection = Arrays.asList(args).subList(3, args.length);
        repository.reload();
        var disabled = repository.getAvailableIds().stream().filter(id -> !selection.contains(id)).toList();
        var settings = new WorldDataConfiguration(new DataPackConfig(selection, disabled), FeatureFlags.DEFAULT_FLAGS);
        var packs = new WorldLoader.PackConfig(repository, settings, false, false);
        var config = new WorldLoader.InitConfig(packs, Commands.CommandSelection.DEDICATED,
                LevelBasedPermissionSet.GAMEMASTER);
        var directory = Path.of(args[2]);
        boolean record = args[0].equals("record");
        if (record) {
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
            var known = loaded.resources().listPacks().flatMap(p -> p.location().knownPackInfo().stream()).toList();
            var task = new SynchronizeRegistriesTask(known, loaded.layers());
            for (boolean exact : List.of(true, false)) {
                var file = directory.resolve(exact ? "confirmed.frames" : "unconfirmed.frames");
                var expected = new ByteArrayOutputStream();
                task.handleResponse(exact ? known : List.of(), packet -> write(expected, packet));
                byte[] bytes = expected.toByteArray();
                if (record) {
                    Files.write(file, bytes);
                } else {
                    byte[] actual = Files.readAllBytes(file);
                    int offset = Arrays.mismatch(bytes, actual);
                    if (offset >= 0) {
                        throw new IllegalStateException(file + ": first differing byte at " + offset
                                + ", lengths " + bytes.length + "/" + actual.length);
                    }
                    bytes = actual;
                }
                read(file, bytes, core, loaded.layers().getLayer(RegistryLayer.STATIC));
            }
        }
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
