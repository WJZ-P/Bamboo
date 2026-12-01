// 用官方 26.3 的注册表对拍 Bamboo 的维度事实表（`mc-bamboo-data` 的 `dimension` 模块）。
// 加载原版数据包的世界注册表，取 `minecraft:normal` 预设里的三个 `LevelStem`，输出每个维度的
// `DimensionType` 字段、维度层的游戏性环境属性、生成器的 `getSeaLevel()`，再加上两项要调官方
// 方法才知道的事实：`Level.canHaveWeather()`（在一个只设了维度字段的 `ServerLevel` 上调）和
// `DimensionType.getStorageFolder`。只加载官方类，不启动服务端、不接受 EULA、不抄反编译代码。
//
// Compare Bamboo's dimension fact tables with the official 26.3 registries. Load the
// vanilla world registries, take the three `LevelStem`s of the `minecraft:normal`
// preset, and print each dimension's `DimensionType` fields, the dimension layer of
// the gameplay environment attributes, the generator's `getSeaLevel()`, plus
// `Level.canHaveWeather()` (called on a `ServerLevel` with only the dimension fields
// set) and `DimensionType.getStorageFolder`. Official classes only.

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import java.io.BufferedWriter;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.SharedConstants;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.Registries;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.contents.TranslatableContents;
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
import net.minecraft.util.valueproviders.ConstantInt;
import net.minecraft.util.valueproviders.IntProvider;
import net.minecraft.util.valueproviders.UniformInt;
import net.minecraft.world.attribute.BedRule;
import net.minecraft.world.attribute.EnvironmentAttribute;
import net.minecraft.world.attribute.EnvironmentAttributeMap;
import net.minecraft.world.attribute.EnvironmentAttributes;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.dimension.LevelStem;
import net.minecraft.world.level.levelgen.WorldDimensions;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import sun.misc.Unsafe;

public final class DimensionTypesOracle {
    private static final Unsafe UNSAFE = unsafe();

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
            JsonObject result = new JsonObject();
            result.add("dimensions", dimensions(world(resources)));
            out.write(result.toString());
            out.write('\n');
        }
    }

    /** 原版数据包的世界注册表（维度类型、世界预设、噪声设置、时间线、时钟）。 */
    private static RegistryAccess.Frozen world(CloseableResourceManager resources) {
        LayeredRegistryAccess<RegistryLayer> initial = RegistryLayer.createRegistryAccess();
        List<Registry.PendingTags<?>> staticTags =
                TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
        RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
        List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
        return RegistryDataLoader
                .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                .join();
    }

    private static JsonArray dimensions(RegistryAccess.Frozen world) throws Exception {
        Registry<DimensionType> types = world.lookupOrThrow(Registries.DIMENSION_TYPE);
        WorldDimensions normal = world.lookupOrThrow(Registries.WORLD_PRESET)
                .getValueOrThrow(WorldPresets.NORMAL)
                .createWorldDimensions();
        JsonArray result = new JsonArray();
        for (ResourceKey<LevelStem> key : List.of(LevelStem.OVERWORLD, LevelStem.NETHER, LevelStem.END)) {
            LevelStem stem = normal.get(key).orElseThrow();
            DimensionType type = stem.type().value();
            // `LevelStem` 的键和 `Level` 的键是同一个名字（`MinecraftServer.createLevels`）。
            ResourceKey<Level> level = ResourceKey.create(Registries.DIMENSION, key.identifier());
            JsonObject entry = new JsonObject();
            entry.addProperty("key", level.identifier().toString());
            entry.addProperty("type", stem.type().unwrapKey().orElseThrow().identifier().toString());
            entry.addProperty("typeId", types.getId(type));
            entry.addProperty("hasFixedTime", type.hasFixedTime());
            entry.addProperty("hasSkylight", type.hasSkyLight());
            entry.addProperty("hasCeiling", type.hasCeiling());
            entry.addProperty("hasEnderDragonFight", type.hasEnderDragonFight());
            entry.addProperty("coordinateScale", Double.doubleToRawLongBits(type.coordinateScale()));
            entry.addProperty("minY", type.minY());
            entry.addProperty("height", type.height());
            entry.addProperty("logicalHeight", type.logicalHeight());
            entry.addProperty("infiniburn", type.infiniburn().unwrapKey().orElseThrow().location().toString());
            entry.addProperty("ambientLight", Integer.toUnsignedLong(Float.floatToRawIntBits(type.ambientLight())));
            entry.add("monsterSpawnLight", lightTest(type.monsterSpawnLightTest()));
            entry.addProperty("monsterSpawnBlockLightLimit", type.monsterSpawnBlockLightLimit());
            entry.addProperty("skybox", type.skybox().getSerializedName());
            entry.addProperty("cardinalLight", type.cardinalLightType().getSerializedName());
            entry.addProperty("timelines", type.timelines().unwrapKey().orElseThrow().location().toString());
            type.defaultClock().ifPresent(clock ->
                    entry.addProperty("defaultClock", clock.unwrapKey().orElseThrow().identifier().toString()));
            entry.addProperty("seaLevel", stem.generator().getSeaLevel());
            entry.add("attributes", attributes(type.attributes()));
            entry.addProperty("canHaveWeather", canHaveWeather(level, stem));
            Path root = Path.of("world");
            entry.addProperty("storageFolder",
                    root.relativize(DimensionType.getStorageFolder(level, root)).toString().replace('\\', '/'));
            result.add(entry);
        }
        return result;
    }

    /** 官方 `Level.canHaveWeather()`：在只设了维度类型和维度键的 `ServerLevel` 上调。 */
    private static boolean canHaveWeather(ResourceKey<Level> level, LevelStem stem) throws Exception {
        ServerLevel server = (ServerLevel) UNSAFE.allocateInstance(ServerLevel.class);
        set(Level.class, server, "dimensionTypeRegistration", stem.type());
        set(Level.class, server, "dimension", level);
        return server.canHaveWeather();
    }

    private static JsonObject lightTest(IntProvider provider) {
        JsonObject test = new JsonObject();
        if (provider instanceof ConstantInt constant) {
            test.addProperty("constant", constant.value());
        } else if (provider instanceof UniformInt uniform) {
            test.addProperty("min", uniform.minInclusive());
            test.addProperty("max", uniform.maxInclusive());
        } else {
            test.addProperty("unsupported", provider.toString());
        }
        return test;
    }

    /** 维度层：每个属性的缺省值叠上维度类型的属性表（`EnvironmentAttributeMap.applyModifier`）。 */
    private static JsonObject attributes(EnvironmentAttributeMap map) {
        JsonObject attributes = new JsonObject();
        attributes.add("bedRule", bedRule(layer(map, EnvironmentAttributes.BED_RULE)));
        attributes.add("strawBedRule", bedRule(layer(map, EnvironmentAttributes.STRAW_BED_RULE)));
        Map<String, EnvironmentAttribute<Boolean>> flags = new LinkedHashMap<>();
        flags.put("respawnAnchorWorks", EnvironmentAttributes.RESPAWN_ANCHOR_WORKS);
        flags.put("waterEvaporates", EnvironmentAttributes.WATER_EVAPORATES);
        flags.put("fastLava", EnvironmentAttributes.FAST_LAVA);
        flags.put("piglinsZombify", EnvironmentAttributes.PIGLINS_ZOMBIFY);
        flags.put("canStartRaid", EnvironmentAttributes.CAN_START_RAID);
        flags.put("snowGolemMelts", EnvironmentAttributes.SNOW_GOLEM_MELTS);
        flags.put("netherPortalSpawnsPiglin", EnvironmentAttributes.NETHER_PORTAL_SPAWNS_PIGLINS);
        flags.put("increasedFireBurnout", EnvironmentAttributes.INCREASED_FIRE_BURNOUT);
        flags.forEach((name, attribute) -> attributes.addProperty(name, layer(map, attribute)));
        attributes.addProperty("skyLightLevel", Integer.toUnsignedLong(
                Float.floatToRawIntBits(layer(map, EnvironmentAttributes.SKY_LIGHT_LEVEL))));
        return attributes;
    }

    private static <T> T layer(EnvironmentAttributeMap map, EnvironmentAttribute<T> attribute) {
        return map.applyModifier(attribute, attribute.defaultValue());
    }

    private static JsonObject bedRule(BedRule rule) {
        JsonObject object = new JsonObject();
        object.addProperty("canSleep", rule.canSleep().getSerializedName());
        object.addProperty("canSetSpawn", rule.canSetSpawn().getSerializedName());
        object.addProperty("destroyOnUse", rule.destroyOnUse());
        object.addProperty("destroyOnLeave", rule.destroyOnLeave());
        rule.errorMessage().ifPresent(message -> object.addProperty("errorMessage", messageKey(message)));
        return object;
    }

    /** 不带参数的翻译键原样给出；别的写法给整段文本，Bamboo 那边一定对不上。 */
    private static String messageKey(Component message) {
        if (message.getContents() instanceof TranslatableContents translatable
                && translatable.getArgs().length == 0
                && translatable.getFallback() == null
                && message.getSiblings().isEmpty()
                && message.getStyle().isEmpty()) {
            return translatable.getKey();
        }
        return "unsupported: " + message;
    }

    private static void set(Class<?> owner, Object target, String name, Object value) throws Exception {
        Field field = owner.getDeclaredField(name);
        field.setAccessible(true);
        field.set(target, value);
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
}
