import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.mojang.authlib.GameProfile;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.PrintStream;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Optional;
import java.util.Random;
import java.util.UUID;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.ResourceKey;
import net.minecraft.resources.RegistryOps;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.ServerScoreboard;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ReloadableServerRegistries;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.dedicated.DedicatedServer;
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
import net.minecraft.world.Container;
import net.minecraft.world.Difficulty;
import net.minecraft.world.RandomSequences;
import net.minecraft.world.SimpleContainer;
import net.minecraft.world.level.block.entity.ShulkerBoxBlockEntity;
import net.minecraft.core.component.DataComponentPatch;
import net.minecraft.world.item.component.ItemContainerContents;
import com.mojang.serialization.JsonOps;
import net.minecraft.network.chat.Component;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.world.attribute.EnvironmentAttributes;
import net.minecraft.world.attribute.EnvironmentAttributeSystem;
import net.minecraft.world.damagesource.DamageSource;
import net.minecraft.world.damagesource.DamageSources;
import net.minecraft.world.entity.AgeableMob;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntitySpawnRequest;
import net.minecraft.world.entity.EntityType;
import net.minecraft.stats.Stats;
import net.minecraft.stats.ServerStatsCounter;
import net.minecraft.stats.StatsCounter;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.animal.chicken.Chicken;
import net.minecraft.world.entity.animal.cow.MushroomCow;
import net.minecraft.world.entity.animal.frog.Frog;
import net.minecraft.world.entity.animal.sheep.Sheep;
import net.minecraft.world.entity.monster.cubemob.AbstractCubeMob;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.entity.projectile.FishingHook;
import net.minecraft.world.entity.raid.Raider;
import net.minecraft.world.flag.FeatureFlagSet;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.item.crafting.RecipeManager;
import net.minecraft.world.item.equipment.trim.ArmorTrim;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.alchemy.PotionContents;
import net.minecraft.world.item.component.BlockItemStateProperties;
import net.minecraft.world.item.component.InstrumentComponent;
import net.minecraft.world.item.component.OminousBottleAmplifier;
import net.minecraft.world.item.component.SuspiciousStewEffects;
import net.minecraft.world.item.enchantment.Enchantment;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.item.enchantment.ItemEnchantments;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.storage.CommandStorage;
import net.minecraft.world.scores.ScoreHolder;
import net.minecraft.world.scores.criteria.ObjectiveCriteria;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.Biomes;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.saveddata.maps.MapId;
import net.minecraft.world.level.saveddata.maps.MapItemSavedData;
import net.minecraft.world.level.storage.loot.BuiltInLootTables;
import net.minecraft.world.level.storage.loot.LootContext;
import net.minecraft.world.level.storage.loot.LootParams;
import net.minecraft.world.level.storage.loot.functions.LootItemFunctions;
import net.minecraft.world.level.storage.loot.LootTable;
import net.minecraft.world.level.storage.loot.parameters.LootContextParamSets;
import net.minecraft.world.level.storage.loot.parameters.LootContextParams;
import net.minecraft.world.phys.Vec3;
import sun.misc.Unsafe;

/**
 * 用官方战利品表给 Bamboo 出题。
 *
 * 方块题走 {@code LootTable.getRandomItems}，参数和 {@code Block.getDrops} 一样。
 * 箱子题走 {@code LootTable.fill} 的同一步骤（私有方法用反射调用），随机源留在手里，
 * 跑完再取一次 {@code nextLong}。实体题走 {@code LivingEntity.dropFromLootTable} 的参数，
 * 但不放 {@code LAST_DAMAGE_PLAYER}（假世界造不出玩家）。探索地图会去找结构，假世界没有区块，
 * 这种题单独标成排除。造不出的实体也标成排除。
 *
 * Asks the official loot tables. Block cases call {@code getRandomItems} the way
 * {@code Block.getDrops} does. Chest cases follow {@code fill} and then take one more
 * {@code nextLong}. Entity cases use the {@code LivingEntity.dropFromLootTable} parameters
 * without {@code LAST_DAMAGE_PLAYER}, because this fake level cannot construct a player.
 * Exploration maps and entities that cannot be constructed are reported as exclusions.
 */
public final class LootOracle {
    private static final PrintStream OUT =
            new PrintStream(new FileOutputStream(FileDescriptor.out), true, StandardCharsets.UTF_8);
    private static final Unsafe UNSAFE = loadUnsafe();
    private static final String[] TOOLS = {
        "",
        "minecraft:wooden_pickaxe",
        "minecraft:stone_pickaxe",
        "minecraft:iron_pickaxe",
        "minecraft:golden_pickaxe",
        "minecraft:diamond_pickaxe",
        "minecraft:netherite_pickaxe",
        "minecraft:wooden_axe",
        "minecraft:stone_axe",
        "minecraft:iron_axe",
        "minecraft:golden_axe",
        "minecraft:diamond_axe",
        "minecraft:netherite_axe",
        "minecraft:wooden_shovel",
        "minecraft:stone_shovel",
        "minecraft:iron_shovel",
        "minecraft:golden_shovel",
        "minecraft:diamond_shovel",
        "minecraft:netherite_shovel",
        "minecraft:wooden_hoe",
        "minecraft:stone_hoe",
        "minecraft:iron_hoe",
        "minecraft:golden_hoe",
        "minecraft:diamond_hoe",
        "minecraft:netherite_hoe",
        "minecraft:shears"
    };
    private static final float[] RADII = {0.5F, 1.0F, 1.5F, 2.0F, 3.0F, 4.0F, 8.0F};
    private static final int[] CHEST_SIZES = {9, 27, 54};

    public static void main(String[] args) {
        PrintStream log = System.err;
        try {
            run(args, log);
        } catch (Throwable error) {
            error.printStackTrace(log);
            System.exit(1);
        }
        System.exit(0);
    }

    private static void run(String[] args, PrintStream log) throws Exception {
        System.setOut(log);
        int cases = 4000;
        long seed = 20261108L;
        String entityTable = null;
        boolean explorer = false;
        Path functions = null;
        Path packs = null;
        boolean weather = false;
        String selectedPack = null;
        for (int i = 0; i < args.length; i++) {
            switch (args[i]) {
                case "--cases" -> cases = Integer.parseInt(args[++i]);
                case "--seed" -> seed = Long.parseLong(args[++i]);
                case "--explorer" -> explorer = true;
                case "--packs" -> packs = Path.of(args[++i]);
                case "--selected" -> selectedPack = args[++i];
                case "--functions" -> functions = Path.of(args[++i]);
                case "--weather" -> weather = true;
                case "--entity-table" -> entityTable = args[++i];
                default -> throw new IllegalArgumentException(
                        "usage: LootOracle [--explorer | --entity-table ID] [--cases N] [--seed S]");
            }
        }

        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repository = packs == null ? ServerPacksSource.createVanillaTrustedRepository()
                : ServerPacksSource.createPackRepository(packs, new net.minecraft.world.level.validation.DirectoryValidator(path -> false));
        repository.reload();
        var selection = selectedPack == null ? List.of("vanilla") : List.of("vanilla", selectedPack);
        repository.setSelected(selection);
        if (!List.copyOf(repository.getSelectedIds()).equals(selection)) throw new AssertionError(selection);
        try (CloseableResourceManager resources =
                new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected())) {
            World world = World.load(resources);
            // 攻击和掉落拆堆都先查物品特性。默认特性下结果恒真时，游戏热路径可省略这一步。
            // Attacks and loot splitting both check item features. The default set enables every stack.
            if (BuiltInRegistries.ITEM.size() != 1658 || !ItemStack.EMPTY.isItemEnabled(FeatureFlags.DEFAULT_FLAGS)) {
                throw new AssertionError("Unexpected default item registry or empty stack");
            }
            for (Item item : BuiltInRegistries.ITEM) {
                if (!item.getDefaultInstance().isItemEnabled(FeatureFlags.DEFAULT_FLAGS)) {
                    throw new AssertionError("Disabled item in attacks and drops: " + BuiltInRegistries.ITEM.getKey(item));
                }
            }
            if (functions != null) {
                functionCases(world, functions, seed, cases, packs != null, weather);
                return;
            }
            if (explorer) {
                explorerCases(world, seed);
                return;
            }
            Random random = new Random(seed);
            int blockCases = entityTable == null ? Math.max(cases, 0) : 0;
            int chestCases = entityTable == null ? Math.max(cases / 5, 1) : 0;
            int entityCount = Math.max(entityTable == null ? cases / 5 : cases, 1);
            List<ResourceKey<LootTable>> tables = world.entityTables();
            if (entityTable != null && entityTable.equals("minecraft:gameplay/piglin_bartering")) {
                // 猪灵以物易物：`PiglinAi.getBarterResponseItems` 只放 `THIS_ENTITY`（猪灵）；表里
                // 没有条件读别的参数，按实体那一套参数跑，取数和官方一样。只有显式点名时才跑。
                // Piglin bartering: `PiglinAi.getBarterResponseItems` only passes `THIS_ENTITY`
                // (the piglin). Nothing in the table reads other parameters, so the entity
                // parameter set draws the same. It only runs when named explicitly.
                tables = List.of(ResourceKey.create(Registries.LOOT_TABLE,
                        Identifier.withDefaultNamespace("gameplay/piglin_bartering")));
            } else if (entityTable != null) {
                String selected = entityTable;
                tables = tables.stream().filter(key -> key.identifier().toString().equals(selected)).toList();
                if (tables.isEmpty()) throw new IllegalArgumentException("unknown entity table: " + selected);
            }
            int excluded = 0;
            excluded += blockCases(world, random, blockCases);
            excluded += chestCases(world, random, chestCases);
            excluded += entityCases(world, random, entityCount, tables);
            if (entityTable == null) excluded += blockEntityCases(world, random);
            JsonObject summary = new JsonObject();
            summary.addProperty("kind", "summary");
            summary.addProperty("cases", blockCases + chestCases + entityCount
                    + (entityTable == null ? BLOCK_ENTITY_FIXTURES : 0));
            summary.addProperty("excluded", excluded);
            OUT.println(summary);
        }
    }

    private static void functionCases(World world, Path fixture, long seed, int cases, boolean packs,
            boolean weather) throws Exception {
        if (cases < 1) throw new IllegalArgumentException("--functions needs at least one seed");
        JsonArray scenarios = JsonParser.parseString(Files.readString(fixture)).getAsJsonArray();
        setField(Level.class, world.level, "random", RandomSource.create(1L));
        Entity entity = world.entityType("pig").create(world.level, new EntitySpawnRequest(EntitySpawnReason.TRIGGERED, true));
        if (entity == null) throw new IllegalStateException("cannot create fixture pig");
        entity.setCustomName(Component.literal("Oracle Pig"));
        ((LivingEntity) entity).setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.DIAMOND, 3));
        prepareFunctionServices(world, packs, weather);
        ServerPlayer player = allocate(SightPlayer.class);
        setField(Entity.class, player, "eyeHeight", 1.62F);
        Entity cow = world.entityType("cow").create(world.level, new EntitySpawnRequest(EntitySpawnReason.TRIGGERED, true));
        var mount = world.entityType("pig").create(world.level, new EntitySpawnRequest(EntitySpawnReason.TRIGGERED, true));
        cow.setPos(0, 1, 3);
        cow.setUUID(new UUID(0, 100));
        mount.setPos(0, 0, 3);
        setField(Entity.class, cow, "vehicle", mount);
        setField(Entity.class, mount, "passengers", com.google.common.collect.ImmutableList.of(cow));
        setField(net.minecraft.world.entity.Mob.class, cow, "target", mount);
        world.level.nearby = java.util.List.of(cow, mount);
        setField(Player.class, player, "gameProfile", new GameProfile(new UUID(0, 42), "LootOracle"));
        setField(Player.class, player, "foodData", new net.minecraft.world.food.FoodData());
        var mode = allocate(net.minecraft.server.level.ServerPlayerGameMode.class);
        setField(mode.getClass(), mode, "gameModeForPlayer", net.minecraft.world.level.GameType.SURVIVAL);
        setField(ServerPlayer.class, player, "gameMode", mode);
        var stats = allocate(ServerStatsCounter.class);
        var values = new it.unimi.dsi.fastutil.objects.Object2IntOpenHashMap<net.minecraft.stats.Stat<?>>();
        values.put(Stats.BLOCK_MINED.get(Blocks.STONE), 7);
        values.put(Stats.ENTITY_KILLED.get(world.entityType("pig")), 3);
        setField(StatsCounter.class, stats, "stats", values);
        setField(ServerPlayer.class, player, "stats", stats);
        setField(Entity.class, player, "level", world.level);
        setField(Entity.class, player, "position", Vec3.ZERO);
        setField(Entity.class, player, "type", world.entityType("player"));
        var ops = RegistryOps.create(JsonOps.INSTANCE, world.registries);
        int count = 0;
        for (JsonElement element : scenarios) {
            JsonObject scenario = element.getAsJsonObject();
            String name = scenario.get("name").getAsString();
            if (scenario.has("int_provider") || scenario.has("float_provider")) {
                // 熔炉 / 酿造台读燃料数值的那条路：`ResolvableInt` / `ResolvableFloat` 按名字查
                // 可重载注册表，再带着方块的掉落上下文求值。
                // The path furnaces and brewing stands read fuel numbers through:
                // `ResolvableInt` / `ResolvableFloat` look the name up in the reloadable
                // registries and evaluate it in the block's loot context.
                var block = BuiltInRegistries.BLOCK.getValue(Identifier.parse(scenario.get("block").getAsString()));
                var keys = new net.minecraft.util.context.ContextKeySet.Builder()
                        .required(LootContextParams.BLOCK_STATE)
                        .required(LootContextParams.ORIGIN)
                        .build();
                LootParams blockParams = new LootParams.Builder(world.level)
                        .withParameter(LootContextParams.BLOCK_STATE, block.defaultBlockState())
                        .withParameter(LootContextParams.ORIGIN, new Vec3(0.5, 0.5, 0.5))
                        .create(keys);
                LootContext context = new LootContext.Builder(blockParams).withOptionalRandomSeed(seed).create(Optional.empty());
                JsonObject line = new JsonObject();
                line.addProperty("kind", "number");
                line.addProperty("scenario", name);
                String value;
                try {
                    if (scenario.has("int_provider")) {
                        value = Integer.toString(net.minecraft.world.level.storage.loot.providers.number.ints.ContextIntProviders.CODEC
                                .parse(ops, scenario.get("int_provider")).getOrThrow().value().getInt(context));
                    } else {
                        value = Float.toString(net.minecraft.world.level.storage.loot.providers.number.floats.ContextFloatProviders.CODEC
                                .parse(ops, scenario.get("float_provider")).getOrThrow().value().getFloat(context));
                    }
                } catch (IllegalStateException missing) {
                    // 名字不在注册表里：`ResolvableInt.get` 用调用方的缺省值。
                    // The name is not in the registry: `ResolvableInt.get` uses the caller's default.
                    value = "missing";
                }
                line.addProperty("value", value);
                OUT.println(line);
                count++;
                continue;
            }
            var builder = new LootParams.Builder(world.level)
                    .withParameter(LootContextParams.ORIGIN, Vec3.ZERO)
                    .withParameter(LootContextParams.THIS_ENTITY, scenario.has("player") ? player : entity);
            boolean slots = scenario.has("container");
            if (slots) {
                var container = new net.minecraft.world.SimpleContainer(
                        new ItemStack(Items.STONE, 2), ItemStack.EMPTY, new ItemStack(Items.DIAMOND, 3));
                builder.withParameter(LootContextParams.CONTAINER, container);
            }
            if (scenario.has("lectern")) {
                var state = Blocks.LECTERN.defaultBlockState();
                var lectern = new net.minecraft.world.level.block.entity.LecternBlockEntity(BlockPos.ZERO, state);
                lectern.setBook(new ItemStack(Items.WRITABLE_BOOK));
                lectern.setLevel(world.level);
                builder.withParameter(LootContextParams.BLOCK_ENTITY, lectern)
                        .withParameter(LootContextParams.BLOCK_STATE, state)
                        .withParameter(LootContextParams.TOOL, ItemStack.EMPTY);
            }
            LootParams params = builder.create(scenario.has("lectern") ? LootContextParamSets.BLOCK
                    : slots ? LootContextParamSets.COMMAND_SLOT_SOURCE : LootContextParamSets.CHEST);
            Item item = BuiltInRegistries.ITEM.getValue(Identifier.parse(scenario.get("item").getAsString()));
            var modifier = LootItemFunctions.DIRECT_CODEC.parse(ops, scenario.get("modifier"))
                    .getOrThrow(message -> new IllegalArgumentException(name + ": " + message));
            for (int i = 0; i < cases; i++) {
                long caseSeed = seed + i;
                setField(Level.class, world.level, "random", RandomSource.create(caseSeed));
                LootContext context = new LootContext.Builder(params).withOptionalRandomSeed(caseSeed).create(Optional.empty());
                ItemStack output = modifier.apply(new ItemStack(item), context);
                JsonObject line = new JsonObject();
                line.addProperty("kind", "function");
                if (slots) {
                    var source = scenario.getAsJsonObject("modifier").getAsJsonArray("entries")
                            .get(0).getAsJsonObject().get("slot_source");
                    var collection = net.minecraft.world.item.slot.SlotSources.DIRECT_CODEC
                            .parse(ops, source).getOrThrow().provide(context);
                    JsonArray counts = new JsonArray();
                    collection.itemCopies().forEach(stack -> counts.add(stack.getCount()));
                    line.add("slot_counts", counts);
                }
                line.addProperty("scenario", name);
                line.addProperty("seed", Long.toString(caseSeed));
                line.addProperty("nextLong", Long.toString(context.getRandom().nextLong()));
                line.addProperty("toolItem", BuiltInRegistries.ITEM.getId(output.getItem()));
                line.addProperty("toolCount", output.getCount());
                var custom = output.get(DataComponents.CUSTOM_DATA);
                if (custom != null) {
                    line.addProperty("custom_snbt", custom.copyTag().toString());
                }
                var patch = DataComponentPatch.CODEC.encodeStart(ops, output.getComponentsPatch()).getOrThrow().getAsJsonObject();
                // 将原始单精度值无损提升，避免输出时按单精度截短十进制。
                // Widen each float exactly before writing JSON to preserve the full binary value.
                if (patch.has("minecraft:custom_model_data")) {
                    var model = patch.getAsJsonObject("minecraft:custom_model_data");
                    if (model.has("floats")) {
                        var floats = model.getAsJsonArray("floats");
                        for (int j = 0; j < floats.size(); j++) {
                            floats.set(j, new com.google.gson.JsonPrimitive((double) floats.get(j).getAsFloat()));
                        }
                    }
                }
                line.add("patch", patch);
                OUT.println(line);
                count++;
            }
        }
        JsonObject summary = new JsonObject();
        summary.addProperty("kind", "summary");
        summary.addProperty("cases", count);
        OUT.println(summary);
    }

    private static void prepareFunctionServices(World world, boolean packs, boolean weather) {
        ServerScoreboard board = new ServerScoreboard(world.server);
        var objective = board.addObjective("oracle", ObjectiveCriteria.DUMMY, Component.literal("Oracle"),
                ObjectiveCriteria.RenderType.INTEGER, false, null);
        board.getOrCreatePlayerScore(ScoreHolder.forNameOnly("LootOracle"), objective).set(6);
        setField(MinecraftServer.class, world.server, "scoreboard", board);
        setField(MinecraftServer.class, world.server, "commandStorage", new CommandStorage(null) {
            @Override
            public CompoundTag get(Identifier id) {
                CompoundTag tag = new CompoundTag();
                if (id.equals(Identifier.withDefaultNamespace("oracle"))) tag.putLong("Counter", 4294967301L);
                return tag;
            }
        });
        if (packs) {
            var layers = EnvironmentAttributeSystem.builder()
                    .addConstantLayer(world.level.dimensionType().attributes())
                    .addConstantLayer(world.plains.value().getAttributes());
            var clock = new net.minecraft.world.clock.ClockInstance() {
                public long totalTicks() { return 0L; }
                public float partialTick() { return 0F; }
                public float rate() { return 1F; }
                public boolean isPaused() { return false; }
            };
            world.level.dimensionType().timelines().forEach(holder -> layers.addTimelineLayer(holder, key -> clock));
            if (weather) {
                // 下满的雨加一半的雷，两层都参与混合。
                // Full rain with half thunder, so both layers take part in the blend.
                net.minecraft.world.attribute.WeatherAttributes.addBuiltinLayers(layers,
                        new net.minecraft.world.attribute.WeatherAttributes.WeatherAccess() {
                            public float rainLevel() { return 1F; }
                            public float thunderLevel() { return 0.5F; }
                        });
            }
            world.level.setEnvironmentAttributes(layers.build());
            return;
        }
        world.level.setEnvironmentAttributes(EnvironmentAttributeSystem.builder()
                .addConstantLayer(world.level.dimensionType().attributes())
                .addConstantLayer(EnvironmentAttributes.CLOUD_HEIGHT, previous -> 2.5F)
                .addConstantLayer(EnvironmentAttributes.WATER_EVAPORATES, previous -> true)
                .build());
    }

    private static int blockCases(World world, Random random, int cases) {
        List<Block> blocks = new ArrayList<>();
        for (Block block : BuiltInRegistries.BLOCK) {
            if (block.getLootTable().isPresent()) {
                blocks.add(block);
            }
        }
        int excluded = 0;
        for (int i = 0; i < cases; i++) {
            Block block = blocks.get(random.nextInt(blocks.size()));
            List<BlockState> states = block.getStateDefinition().getPossibleStates();
            BlockState state = states.get(random.nextInt(states.size()));
            String toolName = TOOLS[random.nextInt(TOOLS.length)];
            int silk = toolName.isEmpty() ? 0 : random.nextInt(2);
            int fortune = toolName.isEmpty() ? 0 : random.nextInt(4);
            boolean explode = random.nextBoolean();
            Float radius = explode ? RADII[random.nextInt(RADII.length)] : null;
            long worldSeed = random.nextLong();
            int x = random.nextInt(32) - 16;
            int y = random.nextInt(64) + 1;
            int z = random.nextInt(32) - 16;
            try {
                CaseResult result = world.blockDrops(state, x, y, z, toolName, silk, fortune, radius, worldSeed);
                JsonObject line = new JsonObject();
                line.addProperty("kind", "block");
                line.addProperty("block", BuiltInRegistries.BLOCK.getKey(state.getBlock()).toString());
                line.addProperty("state", Block.getId(state));
                line.addProperty("x", x);
                line.addProperty("y", y);
                line.addProperty("z", z);
                line.addProperty("toolItem", result.toolItem);
                line.addProperty("toolCount", result.toolCount);
                line.add("enchants", result.enchants);
                if (radius != null) {
                    line.addProperty("explosion", radius);
                }
                line.addProperty("worldSeed", Long.toString(worldSeed));
                line.add("items", result.items);
                line.addProperty("nextLong", Long.toString(result.nextLong));
                OUT.println(line);
            } catch (Throwable error) {
                excluded++;
                printExcluded("block", block.getLootTable().get().identifier().toString(), error);
            }
        }
        return excluded;
    }

    /** {@link World#blockEntityDrop} 的题数。 */
    private static final int BLOCK_ENTITY_FIXTURES = 7;

    /**
     * 带 `BLOCK_ENTITY` 的方块掉落题：装了钻石、改过名的潜影盒，几种饰纹陶罐（裂开的带四面
     * 装饰、只有一面、没有装饰，和没裂开的），以及两面旗帜（都改过名字，一面带一层图案、一面空图案）。
     * 都走 `BlockState.getDrops`，方块类的覆写先加动态掉落（陶罐的 `minecraft:sherds`、
     * 潜影盒的 `minecraft:contents`）。旗帜那两题看的是 `PatchedDataComponentMap.applyPatch`：
     * 空图案和旗帜的默认组件相等，复制过去不进补丁。
     *
     * Block drops with a `BLOCK_ENTITY`: a named shulker box with diamonds, decorated pots
     * (cracked with four decorations, with one, with none, and one not cracked), and two
     * banners (both named, one with a patterned layer and one with empty layers). All go through
     * `BlockState.getDrops`, so block overrides add their dynamic drops first (the pot's
     * `minecraft:sherds`, the shulker box's `minecraft:contents`). The banners cover
     * `PatchedDataComponentMap.applyPatch`: empty layers equal the banner's own prototype,
     * so copying them does not enter the patch.
     */
    private static int blockEntityCases(World world, Random random) {
        int excluded = 0;
        for (int fixture = 0; fixture < BLOCK_ENTITY_FIXTURES; fixture++) {
            try {
                OUT.println(world.blockEntityDrop(fixture, random.nextLong()));
            } catch (Throwable error) {
                printExcluded("blockEntity", "fixture " + fixture, error);
                excluded++;
            }
        }
        return excluded;
    }

    private static void explorerCases(World world, long seed) throws Exception {
        int cases = 0;
        for (ResourceKey<LootTable> table : List.of(
                BuiltInLootTables.SHIPWRECK_MAP,
                BuiltInLootTables.UNDERWATER_RUIN_SMALL,
                BuiltInLootTables.UNDERWATER_RUIN_BIG,
                BuiltInLootTables.ABANDONED_CAMP_COMMON_CHEST,
                BuiltInLootTables.ABANDONED_CAMP_SECRET_CHEST)) {
            long caseSeed = seed == 0 ? 1 : seed;
            world.level.explorer = true;
            world.level.skipKnown = table == BuiltInLootTables.ABANDONED_CAMP_COMMON_CHEST
                    || table == BuiltInLootTables.ABANDONED_CAMP_SECRET_CHEST;
            world.level.target = new BlockPos(1234, 0, -567);
            world.level.map = null;
            CaseResult hit = null;
            // 废墟地图有权重。先找会抽到地图的种子，再用同一随机序列比对未找到目标。
            // Ruin maps are weighted. Use the same map-producing loot seed for the miss.
            for (int attempt = 0; attempt < 512; attempt++, caseSeed++) {
                if (caseSeed == 0) caseSeed++;
                hit = world.chestFill(table, caseSeed, 27, 1, 64, 2, 0);
                if (world.level.map != null) break;
            }
            if (world.level.map == null) throw new IllegalStateException("no map rolled for " + table);
            for (boolean found : new boolean[]{true, false}) {
                world.level.target = found ? new BlockPos(1234, 0, -567) : null;
                CaseResult result = hit;
                if (!found) {
                    world.level.map = null;
                    result = world.chestFill(table, caseSeed, 27, 1, 64, 2, 0);
                    if (world.level.map != null) throw new IllegalStateException("unexpected map creation");
                }
                JsonObject line = new JsonObject();
                line.addProperty("kind", found ? "explorer_chest" : "chest");
                line.addProperty("table", table.identifier().toString());
                line.addProperty("seed", Long.toString(caseSeed));
                line.addProperty("slots", 27);
                line.addProperty("x", 1);
                line.addProperty("y", 64);
                line.addProperty("z", 2);
                line.add("items", result.items);
                line.addProperty("nextLong", Long.toString(result.nextLong));
                OUT.println(line);
                cases++;
            }
        }
        JsonObject summary = new JsonObject();
        summary.addProperty("kind", "summary");
        summary.addProperty("cases", cases);
        summary.addProperty("excluded", 0);
        OUT.println(summary);
    }

    private static int chestCases(World world, Random random, int cases) {
        List<ResourceKey<LootTable>> tables = world.containerTables();
        if (tables.isEmpty()) {
            return 0;
        }
        int excluded = 0;
        for (int i = 0; i < cases; i++) {
            ResourceKey<LootTable> key = tables.get(random.nextInt(tables.size()));
            long lootSeed = random.nextLong();
            if (lootSeed == 0L) {
                lootSeed = 1L;
            }
            int slots = CHEST_SIZES[random.nextInt(CHEST_SIZES.length)];
            int x = random.nextInt(32) - 16;
            int y = random.nextInt(64) + 1;
            int z = random.nextInt(32) - 16;
            float luck = random.nextBoolean() ? 0.0F : random.nextInt(5);
            try {
                CaseResult result = world.chestFill(key, lootSeed, slots, x, y, z, luck);
                JsonObject line = new JsonObject();
                line.addProperty("kind", "chest");
                line.addProperty("table", key.identifier().toString());
                line.addProperty("seed", Long.toString(lootSeed));
                line.addProperty("slots", slots);
                line.addProperty("x", x);
                line.addProperty("y", y);
                line.addProperty("z", z);
                line.addProperty("luck", luck);
                line.add("items", result.items);
                line.addProperty("nextLong", Long.toString(result.nextLong));
                OUT.println(line);
            } catch (Throwable error) {
                excluded++;
                printExcluded("chest", key.identifier().toString(), error);
            }
        }
        return excluded;
    }

    /**
     * 实体死亡掉落。参数照 {@code LivingEntity.dropFromLootTable}，种子照 {@code getLootTableSeed}，
     * 非零时盖过随机序列。不放 {@code LAST_DAMAGE_PLAYER}。
     *
     * Entity death drops, matching {@code LivingEntity.dropFromLootTable}. A non-zero loot seed
     * replaces the random sequence. {@code LAST_DAMAGE_PLAYER} is left unset.
     */
    private static int entityCases(World world, Random random, int cases, List<ResourceKey<LootTable>> tables) {
        if (tables.isEmpty()) {
            return 0;
        }
        int excluded = 0;
        for (int i = 0; i < cases; i++) {
            ResourceKey<LootTable> key = tables.get(random.nextInt(tables.size()));
            long worldSeed = random.nextLong();
            // 四分之一用实体默认的种子 0（走随机序列），其余用非零种子盖过序列。
            // One quarter uses the default seed 0 (the random sequence). The rest use a non-zero seed.
            long lootSeed;
            if (random.nextInt(4) == 0) {
                lootSeed = 0L;
            } else {
                lootSeed = random.nextLong();
                if (lootSeed == 0L) {
                    lootSeed = 1L;
                }
            }
            int x = random.nextInt(32) - 16;
            int y = random.nextInt(64) + 1;
            int z = random.nextInt(32) - 16;
            boolean onGround = random.nextBoolean();
            boolean onFire = random.nextBoolean();
            boolean baby = random.nextBoolean();
            boolean sheared = random.nextBoolean();
            int tick = random.nextInt(40);
            // 一半的实体给上队长身份，让袭击者的 `is_captain` 两个分支都跑到。
            // Half the entities become captains so both branches of a raider's
            // `is_captain` run.
            boolean captain = (i & 1) == 0;
            boolean withAttacker = random.nextBoolean();
            int harm = random.nextInt(8);
            try {
                CaseResult result = world.entityDrops(
                        key, worldSeed, lootSeed, x, y, z, onGround, onFire, baby, sheared, tick, captain, withAttacker, harm);
                JsonObject line = new JsonObject();
                line.addProperty("kind", "entity");
                line.addProperty("table", key.identifier().toString());
                line.addProperty("worldSeed", Long.toString(worldSeed));
                line.addProperty("seed", Long.toString(lootSeed));
                line.add("victim", result.victim);
                if (result.attacker != null) {
                    line.add("attacker", result.attacker);
                }
                if (result.directAttacker != null) {
                    line.add("directAttacker", result.directAttacker);
                }
                line.addProperty("damageType", result.damageType);
                line.addProperty("direct", result.direct);
                line.add("items", result.items);
                line.addProperty("nextLong", Long.toString(result.nextLong));
                OUT.println(line);
            } catch (Throwable error) {
                excluded++;
                printExcluded("entity", key.identifier().toString(), error);
            }
        }
        return excluded;
    }

    private static void printExcluded(String kind, String table, Throwable error) {
        JsonObject line = new JsonObject();
        line.addProperty("kind", "excluded");
        line.addProperty("where", kind);
        line.addProperty("table", table);
        line.addProperty("reason", trace(error));
        OUT.println(line);
    }

    private static String trace(Throwable error) {
        StringBuilder text = new StringBuilder();
        Throwable current = error;
        for (int depth = 0; current != null && depth < 4; depth++) {
            if (depth > 0) {
                text.append(" | caused by ");
            }
            text.append(current.getClass().getSimpleName());
            if (current.getMessage() != null) {
                text.append(": ").append(current.getMessage());
            }
            StackTraceElement[] stack = current.getStackTrace();
            int shown = Math.min(stack.length, 6);
            for (int i = 0; i < shown; i++) {
                text.append(" @ ").append(stack[i].getClassName()).append('.').append(stack[i].getMethodName());
            }
            current = current.getCause();
        }
        String value = text.toString();
        return value.length() > 1500 ? value.substring(0, 1500) : value;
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

    @SuppressWarnings("unchecked")
    private static <T> T allocate(Class<T> type) {
        try {
            return (T) UNSAFE.allocateInstance(type);
        } catch (InstantiationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static void setField(Class<?> owner, Object target, String name, Object value) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            field.set(target, value);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static final class CaseResult {
        JsonArray items = new JsonArray();
        JsonArray enchants = new JsonArray();
        int toolItem;
        int toolCount;
        long nextLong;
        JsonObject victim;
        JsonObject attacker;
        JsonObject directAttacker;
        int damageType;
        boolean direct;
    }

    private static final class World {
        final Holder<DimensionType> overworld;
        final Holder<Biome> plains;
        final DamageSources damageSources;
        final RegistryAccess registries;
        final ReloadableServerRegistries.Holder lootRegistries;
        final Holder<Enchantment> silkTouch;
        final Holder<Enchantment> fortune;
        final FakeServer server;
        final FakeLevel level;
        final Method shuffleAndSplit;
        final Method availableSlots;
        final Field randomSequence;

        private World(
                Holder<DimensionType> overworld,
                Holder<Biome> plains,
                DamageSources damageSources,
                RegistryAccess registries,
                ReloadableServerRegistries.Holder lootRegistries,
                Holder<Enchantment> silkTouch,
                Holder<Enchantment> fortune,
                FakeServer server,
                FakeLevel level
        ) throws ReflectiveOperationException {
            this.overworld = overworld;
            this.plains = plains;
            this.damageSources = damageSources;
            this.registries = registries;
            this.lootRegistries = lootRegistries;
            this.silkTouch = silkTouch;
            this.fortune = fortune;
            this.server = server;
            this.level = level;
            this.shuffleAndSplit = LootTable.class.getDeclaredMethod(
                    "shuffleAndSplitItems", it.unimi.dsi.fastutil.objects.ObjectArrayList.class, int.class, RandomSource.class);
            this.shuffleAndSplit.setAccessible(true);
            this.availableSlots = LootTable.class.getDeclaredMethod("getAvailableSlots", Container.class, RandomSource.class);
            this.availableSlots.setAccessible(true);
            this.randomSequence = LootTable.class.getDeclaredField("randomSequence");
            this.randomSequence.setAccessible(true);
        }

        static World load(CloseableResourceManager resources) throws Exception {
            LayeredRegistryAccess<RegistryLayer> initial = RegistryLayer.createRegistryAccess();
            List<Registry.PendingTags<?>> staticTags =
                    TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
            RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
            List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
            RegistryAccess.Frozen worldGen = RegistryDataLoader
                    .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                    .join();
            LayeredRegistryAccess<RegistryLayer> layers = initial.replaceFrom(RegistryLayer.WORLD, worldGen);
            ReloadableServerResources managers = ReloadableServerResources
                    .loadResources(
                            resources,
                            layers,
                            staticTags,
                            FeatureFlags.DEFAULT_FLAGS,
                            Commands.CommandSelection.DEDICATED,
                            LevelBasedPermissionSet.GAMEMASTER,
                            ForkJoinPool.commonPool(),
                            Runnable::run)
                    .get();
            managers.updateComponentsAndStaticRegistryTags();
            RegistryAccess registries = (RegistryAccess) managers.fullRegistries().lookup();
            Holder<DimensionType> overworld =
                    registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.OVERWORLD);
            Holder<Biome> plains = registries.lookupOrThrow(Registries.BIOME).getOrThrow(Biomes.PLAINS);
            Registry<Enchantment> enchantments = registries.lookupOrThrow(Registries.ENCHANTMENT);
            FakeServer server = allocate(FakeServer.class);
            server.registries = managers.fullRegistries();
            server.recipes = managers.getRecipeManager();
            FakeLevel level = allocate(FakeLevel.class);
            level.server = server;
            level.plains = plains;
            setField(Level.class, level, "dimensionTypeRegistration", overworld);
            setField(Level.class, level, "dimension", Level.OVERWORLD);
            setField(Level.class, level, "registryAccess", registries);
            setField(Level.class, level, "damageSources", new DamageSources(registries));
            setField(ServerLevel.class, level, "server", server);
            return new World(
                    overworld,
                    plains,
                    new DamageSources(registries),
                    registries,
                    managers.fullRegistries(),
                    enchantments.getOrThrow(Enchantments.SILK_TOUCH),
                    enchantments.getOrThrow(Enchantments.FORTUNE),
                    server,
                    level);
        }

        /**
         * 第 {@code fixture} 道方块实体题，和 `Block.dropResources` 一样的 BLOCK 参数，再走
         * `BlockState.getDrops`。
         *
         * Block-entity case {@code fixture} with the `Block.dropResources` BLOCK parameters,
         * rolled through `BlockState.getDrops`.
         */
        JsonObject blockEntityDrop(int fixture, long worldSeed) throws Exception {
            server.sequences = new RandomSequences();
            server.worldSeed = worldSeed;
            RandomSource levelRandom = RandomSource.create(worldSeed);
            setField(Level.class, level, "random", levelRandom);
            var ops = registries.createSerializationContext(JsonOps.INSTANCE);
            JsonObject componentJson = new JsonObject();
            BlockState state;
            net.minecraft.world.level.block.entity.BlockEntity entity;
            if (fixture == 0) {
                state = Blocks.SHULKER_BOX.defaultBlockState();
                ShulkerBoxBlockEntity chest = new ShulkerBoxBlockEntity(BlockPos.ZERO, state);
                chest.setItem(0, new ItemStack(Items.DIAMOND, 7));
                // `collectImplicitComponents` 读的是方块实体的 `name` 字段，不是组件表。
                // `collectImplicitComponents` reads the block entity's `name` field.
                setField(net.minecraft.world.level.block.entity.BaseContainerBlockEntity.class,
                        chest, "name", Component.literal("oracle box"));
                // 方块实体组件的 codec JSON，Bamboo 侧要转成同样的组件再求值。
                ItemContainerContents contents = ItemContainerContents.fromItems(
                        java.util.stream.IntStream.range(0, chest.getContainerSize())
                                .mapToObj(chest::getItem)
                                .toList());
                componentJson.add("minecraft:container",
                        ItemContainerContents.CODEC.encodeStart(JsonOps.INSTANCE, contents)
                                .result().orElseThrow());
                componentJson.addProperty("minecraft:custom_name", "oracle box");
                entity = chest;
            } else if (fixture >= 5) {
                // 旗帜：5 一层图案，6 空图案，都改过名字。`BannerBlockEntity.collectImplicitComponents`
                // 两种都写 `banner_patterns`，空的那份和物品默认组件相等。
                // Banners: 5 one layer, 6 empty layers; both named.
                // `BannerBlockEntity.collectImplicitComponents` writes `banner_patterns` for
                // both, and the empty one equals the item's prototype.
                state = Blocks.BANNER.white().defaultBlockState();
                var patternRegistry = registries.lookupOrThrow(
                        net.minecraft.core.registries.Registries.BANNER_PATTERN);
                var layers = fixture == 5
                        ? new net.minecraft.world.level.block.entity.BannerPatternLayers(List.of(
                                new net.minecraft.world.level.block.entity.BannerPatternLayers.Layer(
                                        patternRegistry.listElements().findFirst().orElseThrow(),
                                        net.minecraft.world.item.DyeColor.RED)))
                        : net.minecraft.world.level.block.entity.BannerPatternLayers.EMPTY;
                var banner = new net.minecraft.world.level.block.entity.BannerBlockEntity(
                        BlockPos.ZERO, state);
                setField(net.minecraft.world.level.block.entity.BannerBlockEntity.class,
                        banner, "patterns", layers);
                setField(net.minecraft.world.level.block.entity.BannerBlockEntity.class,
                        banner, "name", Component.literal("oracle banner"));
                componentJson.addProperty("minecraft:custom_name", "oracle banner");
                // 空图案和旗帜的默认组件相等，`ItemStack.set` 不会把它写进补丁，所以这里也
                // 不写进方块实体视图（和陶罐的 `PotDecorations.EMPTY` 一样）。
                // Empty layers equal the banner's prototype, so `ItemStack.set` keeps them
                // out of the patch and they stay out of the block-entity view too (like the
                // pot's `PotDecorations.EMPTY`).
                if (fixture == 5) {
                    componentJson.add("minecraft:banner_patterns",
                            net.minecraft.world.level.block.entity.BannerPatternLayers.CODEC
                                    .encodeStart(ops, layers).getOrThrow());
                }
                entity = banner;
            } else {
                // 陶罐：1 裂开、四面都有（前面那片带名字）；2 裂开、只有左面；3 裂开、没有装饰；
                // 4 没裂开、四面都有。
                // Pots: 1 cracked with four sides (the front sherd named); 2 cracked with only
                // the left side; 3 cracked without decorations; 4 not cracked, four sides.
                var named = DataComponentPatch.builder()
                        .set(DataComponents.CUSTOM_NAME, Component.literal("prize"))
                        .build();
                var four = new net.minecraft.world.level.block.entity.PotDecorations(
                        Optional.of(new net.minecraft.world.item.ItemStackTemplate(Items.BRICK)),
                        Optional.of(new net.minecraft.world.item.ItemStackTemplate(Items.ANGLER_POTTERY_SHERD)),
                        Optional.of(new net.minecraft.world.item.ItemStackTemplate(Items.SKULL_POTTERY_SHERD)),
                        Optional.of(new net.minecraft.world.item.ItemStackTemplate(Items.PRIZE_POTTERY_SHERD, named)));
                var one = new net.minecraft.world.level.block.entity.PotDecorations(
                        Optional.empty(),
                        Optional.of(new net.minecraft.world.item.ItemStackTemplate(Items.ANGLER_POTTERY_SHERD)),
                        Optional.empty(),
                        Optional.empty());
                var decorations = switch (fixture) {
                    case 2 -> one;
                    case 3 -> net.minecraft.world.level.block.entity.PotDecorations.EMPTY;
                    default -> four;
                };
                state = Blocks.DECORATED_POT.defaultBlockState()
                        .setValue(net.minecraft.world.level.block.DecoratedPotBlock.CRACKED, fixture != 4);
                var pot = new net.minecraft.world.level.block.entity.DecoratedPotBlockEntity(BlockPos.ZERO, state);
                setField(net.minecraft.world.level.block.entity.DecoratedPotBlockEntity.class,
                        pot, "decorations", decorations);
                if (!decorations.equals(net.minecraft.world.level.block.entity.PotDecorations.EMPTY)) {
                    componentJson.add("minecraft:pot_decorations",
                            net.minecraft.world.level.block.entity.PotDecorations.CODEC
                                    .encodeStart(ops, decorations).getOrThrow());
                }
                // 罐子里那一格是空的，`collectImplicitComponents` 照样写一个空的 `container`。
                // The pot's slot is empty; `collectImplicitComponents` still writes an empty
                // `container`.
                componentJson.add("minecraft:container",
                        ItemContainerContents.CODEC.encodeStart(ops, ItemContainerContents.EMPTY)
                                .getOrThrow());
                entity = pot;
            }
            int x = 3;
            int y = 4;
            int z = 5;
            LootParams.Builder builder = new LootParams.Builder(level)
                    .withParameter(LootContextParams.ORIGIN, new Vec3(x + 0.5, y + 0.5, z + 0.5))
                    .withOptionalParameter(LootContextParams.BLOCK_ENTITY, entity)
                    .withParameter(LootContextParams.TOOL, ItemStack.EMPTY);
            List<ItemStack> drops = state.getDrops(builder);
            LootTable table = lootRegistries.getLootTable(state.getBlock().getLootTable().orElseThrow());
            Optional<Identifier> sequence = sequenceOf(table);
            long nextLong = sequence.isPresent()
                    ? server.getRandomSequence(sequence.get()).nextLong()
                    : levelRandom.nextLong();
            JsonObject line = new JsonObject();
            line.addProperty("kind", "blockEntity");
            line.addProperty("block", BuiltInRegistries.BLOCK.getKey(state.getBlock()).toString());
            line.addProperty("state", Block.getId(state));
            line.addProperty("x", x);
            line.addProperty("y", y);
            line.addProperty("z", z);
            line.addProperty("toolItem", 0);
            line.addProperty("toolCount", 0);
            line.add("enchants", new JsonArray());
            line.addProperty("worldSeed", Long.toString(worldSeed));
            JsonArray items = new JsonArray();
            for (ItemStack drop : drops) {
                items.add(stackJson(drop));
            }
            line.add("items", items);
            line.addProperty("nextLong", Long.toString(nextLong));
            line.add("blockEntity", componentJson);
            return line;
        }

        List<ResourceKey<LootTable>> containerTables() {
            Registry<LootTable> registry = registries.lookupOrThrow(Registries.LOOT_TABLE);
            List<ResourceKey<LootTable>> keys = new ArrayList<>();
            for (ResourceKey<LootTable> key : registry.registryKeySet()) {
                String path = key.identifier().getPath();
                if (path.startsWith("blocks/") || path.startsWith("entities/")) {
                    continue;
                }
                keys.add(key);
            }
            keys.sort(Comparator.comparing(key -> key.identifier().toString()));
            return keys;
        }

        List<ResourceKey<LootTable>> entityTables() {
            Registry<LootTable> registry = registries.lookupOrThrow(Registries.LOOT_TABLE);
            List<ResourceKey<LootTable>> keys = new ArrayList<>();
            for (ResourceKey<LootTable> key : registry.registryKeySet()) {
                if (key.identifier().getPath().startsWith("entities/")) {
                    keys.add(key);
                }
            }
            keys.sort(Comparator.comparing(key -> key.identifier().toString()));
            return keys;
        }

        EntityType<?> typeFor(ResourceKey<LootTable> key) {
            for (EntityType<?> type : BuiltInRegistries.ENTITY_TYPE) {
                Optional<ResourceKey<LootTable>> loot = type.getDefaultLootTable();
                if (loot.isPresent() && loot.get().equals(key)) {
                    return type;
                }
            }
            if (key.identifier().getPath().equals("gameplay/piglin_bartering")) {
                return entityType("piglin");
            }
            String[] parts = key.identifier().getPath().split("/");
            if (parts.length < 2) {
                return null;
            }
            return entityType(parts[1]);
        }

        EntityType<?> entityType(String path) {
            for (EntityType<?> type : BuiltInRegistries.ENTITY_TYPE) {
                Identifier id = BuiltInRegistries.ENTITY_TYPE.getKey(type);
                if (id != null && id.getPath().equals(path)) {
                    return type;
                }
            }
            return null;
        }

        /**
         * 先用一次性随机源把实体造出来，再换成这题的世界随机源，避免构造函数把战利品的取数吃掉。
         *
         * Entities are constructed against a throwaway random source, then the case's world
         * random is installed, so constructors cannot consume the loot stream.
         */
        CaseResult entityDrops(
                ResourceKey<LootTable> key,
                long worldSeed,
                long lootSeed,
                int x,
                int y,
                int z,
                boolean onGround,
                boolean onFire,
                boolean baby,
                boolean sheared,
                int tick,
                boolean captain,
                boolean withAttacker,
                int harm
        ) throws Exception {
            EntityType<?> type = typeFor(key);
            if (type == null) {
                throw new IllegalStateException("entity setup: no entity type for " + key.identifier());
            }
            setField(Level.class, level, "random", RandomSource.create(1L));
            Entity victim;
            try {
                victim = type.create(level, new EntitySpawnRequest(EntitySpawnReason.TRIGGERED, true));
            } catch (Throwable error) {
                throw new IllegalStateException("entity setup: " + error, error);
            }
            if (victim == null) {
                throw new IllegalStateException("entity setup: create returned null for " + key.identifier());
            }
            double px = x + 0.5;
            double py = y;
            double pz = z + 0.5;
            try {
                victim.setPos(px, py, pz);
                victim.setOnGround(onGround);
                victim.tickCount = tick;
                if (onFire) {
                    victim.setRemainingFireTicks(40);
                }
                if (baby && victim instanceof AgeableMob ageable) {
                    ageable.setBaby(true);
                }
                if (sheared && victim instanceof Sheep sheep) {
                    sheep.setSheared(true);
                }
                if (captain && victim instanceof net.minecraft.world.entity.raid.Raider raider) {
                    // 队长判定是「巡逻队长 + 头上戴着灾厄旗帜」，构造器不会自己给。
                    // Captaincy needs the patrol-leader flag plus the ominous banner,
                    // which the constructor does not set.
                    raider.setPatrolLeader(true);
                    raider.setItemSlot(
                            EquipmentSlot.HEAD,
                            net.minecraft.world.entity.raid.Raid.getOminousBannerInstance(
                                    level.registryAccess().lookupOrThrow(Registries.BANNER_PATTERN)));
                }
            } catch (Throwable error) {
                throw new IllegalStateException("entity setup: " + error, error);
            }
            LivingEntity attacker = null;
            if (withAttacker) {
                try {
                    EntityType<?> zombie = entityType("zombie");
                    Entity created = zombie == null
                            ? null
                            : zombie.create(level, new EntitySpawnRequest(EntitySpawnReason.TRIGGERED, true));
                    if (created instanceof LivingEntity living) {
                        living.setPos(px + 1.0, py, pz);
                        attacker = living;
                    }
                } catch (Throwable error) {
                    throw new IllegalStateException("entity setup: " + error, error);
                }
            }
            server.sequences = new RandomSequences();
            server.worldSeed = worldSeed;
            setField(Level.class, level, "random", RandomSource.create(worldSeed));
            DamageSource source = harmSource(attacker, harm);
            JsonObject victimJson = entityJson(victim);
            JsonObject attackerJson = source.getEntity() == null ? null : entityJson(source.getEntity());
            JsonObject directJson = source.getDirectEntity() == null ? null : entityJson(source.getDirectEntity());
            LootParams params = new LootParams.Builder(level)
                    .withParameter(LootContextParams.THIS_ENTITY, victim)
                    .withParameter(LootContextParams.ORIGIN, victim.position())
                    .withParameter(LootContextParams.DAMAGE_SOURCE, source)
                    .withOptionalParameter(LootContextParams.ATTACKING_ENTITY, source.getEntity())
                    .withOptionalParameter(LootContextParams.DIRECT_ATTACKING_ENTITY, source.getDirectEntity())
                    .create(LootContextParamSets.ENTITY);
            LootTable table = lootRegistries.getLootTable(key);
            net.minecraft.world.level.storage.loot.LootContext context = new net.minecraft.world.level.storage.loot.LootContext.Builder(params)
                    .withOptionalRandomSeed(lootSeed)
                    .create(sequenceOf(table));
            List<ItemStack> drops = new ArrayList<>();
            table.getRandomItems(context, drops::add);
            CaseResult result = new CaseResult();
            result.victim = victimJson;
            result.attacker = attackerJson;
            result.directAttacker = directJson;
            result.damageType = registries.lookupOrThrow(Registries.DAMAGE_TYPE).getId(source.type());
            result.direct = source.isDirect();
            for (ItemStack drop : drops) {
                result.items.add(stackJson(drop));
            }
            result.nextLong = context.getRandom().nextLong();
            return result;
        }

        private DamageSource harmSource(LivingEntity attacker, int harm) {
            DamageSources sources = level.damageSources();
            return switch (harm) {
                case 0 -> sources.generic();
                case 1 -> sources.cactus();
                case 2 -> sources.magic();
                case 3 -> sources.genericKill();
                case 4 -> sources.fall();
                case 5 -> sources.freeze();
                case 6 -> sources.lava();
                default -> attacker == null ? sources.generic() : sources.mobAttack(attacker);
            };
        }

        private JsonObject entityJson(Entity entity) {
            boolean living = entity instanceof LivingEntity;
            boolean fallFlying = living && ((LivingEntity) entity).isFallFlying();
            JsonObject json = new JsonObject();
            json.addProperty("type", BuiltInRegistries.ENTITY_TYPE.getId(entity.getType()));
            json.addProperty("living", living);
            json.addProperty("onGround", entity.onGround());
            json.addProperty("onFire", entity.isOnFire());
            json.addProperty("crouching", entity.isCrouching());
            json.addProperty("sprinting", entity.isSprinting());
            json.addProperty("swimming", entity.isSwimming());
            json.addProperty("flying", fallFlying);
            json.addProperty("fallFlying", fallFlying);
            json.addProperty("baby", living && ((LivingEntity) entity).isBaby());
            json.addProperty("inWater", entity.isInWater());
            json.addProperty("x", entity.getX());
            json.addProperty("y", entity.getY());
            json.addProperty("z", entity.getZ());
            Vec3 movement = entity.getKnownMovement();
            json.addProperty("mx", movement.x);
            json.addProperty("my", movement.y);
            json.addProperty("mz", movement.z);
            json.addProperty("fall", entity.fallDistance);
            json.addProperty("tick", entity.tickCount);
            BlockPos on = entity.getOnPos();
            json.addProperty("onX", on.getX());
            json.addProperty("onY", on.getY());
            json.addProperty("onZ", on.getZ());
            BlockPos below = entity.getBlockPosBelowThatAffectsMyMovement();
            json.addProperty("belowX", below.getX());
            json.addProperty("belowY", below.getY());
            json.addProperty("belowZ", below.getZ());
            json.addProperty("sheep", entity instanceof Sheep);
            json.addProperty("sheared", entity instanceof Sheep sheep && sheep.isSheared());
            // 掉落条件按组件原值比较。`create` 不跑 `finalizeSpawn`，所以这里是构造后的默认值。
            // Drop conditions compare component values. `create` does not run `finalizeSpawn`,
            // so these are the defaults left by the constructor.
            JsonObject components = new JsonObject();
            if (entity instanceof Sheep sheep) {
                components.addProperty("minecraft:sheep/color", sheep.getColor().getSerializedName());
            }
            if (entity instanceof Chicken chicken) {
                components.addProperty("minecraft:chicken/variant", holderId(chicken.getVariant()));
            }
            if (entity instanceof Frog frog) {
                components.addProperty("minecraft:frog/variant", holderId(frog.getVariant()));
            }
            if (entity instanceof MushroomCow mooshroom) {
                components.addProperty("minecraft:mooshroom/variant", mooshroom.getVariant().getSerializedName());
            }
            json.add("components", components);
            json.addProperty("raider", entity instanceof Raider);
            json.addProperty("captain", entity instanceof Raider raider && raider.isCaptain());
            boolean hasRaid = false;
            if (entity instanceof Raider raider) {
                try {
                    hasRaid = raider.hasRaid();
                } catch (Throwable ignored) {
                    hasRaid = false;
                }
            }
            json.addProperty("hasRaid", hasRaid);
            json.addProperty("fishingHook", entity instanceof FishingHook);
            json.addProperty("openWater", entity instanceof FishingHook hook && hook.isOpenWaterFishing());
            if (entity instanceof AbstractCubeMob cube) {
                json.addProperty("cubeSize", cube.getSize());
            }
            if (living) {
                JsonObject equipment = new JsonObject();
                LivingEntity mob = (LivingEntity) entity;
                for (EquipmentSlot slot : EquipmentSlot.VALUES) {
                    ItemStack stack = mob.getItemBySlot(slot);
                    if (!stack.isEmpty()) {
                        equipment.add(slot.getSerializedName(), stackJson(stack));
                    }
                }
                if (equipment.size() > 0) {
                    json.add("equipment", equipment);
                }
            }
            return json;
        }

        CaseResult blockDrops(
                BlockState state, int x, int y, int z, String toolName, int silk, int fortuneLevel, Float radius, long worldSeed
        ) throws Exception {
            ItemStack tool = tool(toolName, silk, fortuneLevel);
            server.sequences = new RandomSequences();
            server.worldSeed = worldSeed;
            RandomSource levelRandom = RandomSource.create(worldSeed);
            setField(Level.class, level, "random", levelRandom);
            LootParams.Builder builder = new LootParams.Builder(level)
                    .withParameter(LootContextParams.BLOCK_STATE, state)
                    .withParameter(LootContextParams.ORIGIN, new Vec3(x + 0.5, y + 0.5, z + 0.5))
                    .withParameter(LootContextParams.TOOL, tool);
            if (radius != null) {
                builder.withParameter(LootContextParams.EXPLOSION_RADIUS, radius);
            }
            LootParams params = builder.create(LootContextParamSets.BLOCK);
            LootTable table = lootRegistries.getLootTable(state.getBlock().getLootTable().orElseThrow());
            List<ItemStack> drops = table.getRandomItems(params);
            CaseResult result = new CaseResult();
            result.toolItem = BuiltInRegistries.ITEM.getId(tool.getItem());
            result.toolCount = tool.getCount();
            result.enchants = enchantList(tool);
            for (ItemStack drop : drops) {
                result.items.add(stackJson(drop));
            }
            Optional<Identifier> sequence = sequenceOf(table);
            result.nextLong = sequence.isPresent() ? server.getRandomSequence(sequence.get()).nextLong() : levelRandom.nextLong();
            return result;
        }

        @SuppressWarnings("unchecked")
        CaseResult chestFill(ResourceKey<LootTable> key, long lootSeed, int slots, int x, int y, int z, float luck)
                throws Exception {
            LootTable table = lootRegistries.getLootTable(key);
            LootParams params = new LootParams.Builder(level)
                    .withParameter(LootContextParams.ORIGIN, new Vec3(x + 0.5, y + 0.5, z + 0.5))
                    .withLuck(luck)
                    .create(LootContextParamSets.CHEST);
            // 非零种子时官方 `withOptionalRandomSource` 盖过 `random_sequence`，和 `fill` 一样。
            RandomSource random = RandomSource.create(lootSeed);
            it.unimi.dsi.fastutil.objects.ObjectArrayList<ItemStack> stacks = table.getRandomItems(params, random);
            SimpleContainer container = new SimpleContainer(slots);
            List<Integer> available = (List<Integer>) availableSlots.invoke(table, container, random);
            shuffleAndSplit.invoke(table, stacks, available.size(), random);
            for (ItemStack stack : stacks) {
                if (available.isEmpty()) {
                    break;
                }
                int slot = available.remove(available.size() - 1);
                container.setItem(slot, stack.isEmpty() ? ItemStack.EMPTY : stack);
            }
            CaseResult result = new CaseResult();
            for (int slot = 0; slot < slots; slot++) {
                result.items.add(stackJson(container.getItem(slot)));
            }
            result.nextLong = random.nextLong();
            return result;
        }

        ItemStack tool(String name, int silk, int fortuneLevel) {
            if (name.isEmpty()) {
                return ItemStack.EMPTY;
            }
            Item item = BuiltInRegistries.ITEM.getValue(Identifier.parse(name));
            ItemStack stack = new ItemStack(item);
            if (silk > 0) {
                stack.enchant(silkTouch, silk);
            }
            if (fortuneLevel > 0) {
                stack.enchant(fortune, fortuneLevel);
            }
            return stack;
        }

        @SuppressWarnings("unchecked")
        Optional<Identifier> sequenceOf(LootTable table) throws IllegalAccessException {
            return (Optional<Identifier>) randomSequence.get(table);
        }
    }

    private static JsonArray enchantList(ItemStack tool) {
        JsonArray list = new JsonArray();
        ItemEnchantments enchantments = tool.get(DataComponents.ENCHANTMENTS);
        if (enchantments == null) {
            return list;
        }
        List<Holder<Enchantment>> keys = new ArrayList<>(enchantments.keySet());
        keys.sort(Comparator.comparing(holder -> holderId(holder)));
        for (Holder<Enchantment> holder : keys) {
            int level = enchantments.getLevel(holder);
            if (level <= 0) {
                continue;
            }
            JsonObject entry = new JsonObject();
            entry.addProperty("name", holderId(holder));
            entry.addProperty("level", level);
            list.add(entry);
        }
        return list;
    }

    private static JsonObject stackJson(ItemStack stack) {
        JsonObject json = new JsonObject();
        json.addProperty("item", BuiltInRegistries.ITEM.getId(stack.getItem()));
        json.addProperty("count", stack.getCount());
        json.add("components", changedComponents(stack));
        if (stack.has(DataComponents.MAP_ID)) {
            json.addProperty("mapNameOverride", !java.util.Objects.equals(
                    stack.get(DataComponents.ITEM_NAME), new ItemStack(stack.getItem()).get(DataComponents.ITEM_NAME)));
        }
        // 物品原型上的组件。Bamboo 记下的是函数写出的绝对值，比对前要扣掉和原型相同的部分。
        // Components on a fresh stack. Bamboo stores the absolute value a function wrote,
        // so the comparison drops anything that already matches this baseline.
        json.add("baseline", stack.isEmpty() ? new JsonObject() : componentsOf(new ItemStack(stack.getItem())));
        return json;
    }

    /** 物品原型上本来就有的组件（比如默认物品名）不算战利品函数写进去的。 */
    private static JsonObject changedComponents(ItemStack stack) {
        if (stack.isEmpty()) {
            return new JsonObject();
        }
        JsonObject current = componentsOf(stack);
        JsonObject baseline = componentsOf(new ItemStack(stack.getItem()));
        JsonObject extra = new JsonObject();
        for (String key : current.keySet()) {
            if (!baseline.has(key) || !baseline.get(key).equals(current.get(key))) {
                extra.add(key, current.get(key));
            }
        }
        return extra;
    }

    /** 只写出战利品函数会改的那几个组件，形状和 Bamboo 记下的 JSON 对齐。 */
    private static JsonObject componentsOf(ItemStack stack) {
        JsonObject components = new JsonObject();
        Integer damage = stack.get(DataComponents.DAMAGE);
        if (damage != null && damage != 0) {
            components.addProperty("minecraft:damage", damage);
        }
        addEnchantments(components, "minecraft:enchantments", stack.get(DataComponents.ENCHANTMENTS));
        addEnchantments(components, "minecraft:stored_enchantments", stack.get(DataComponents.STORED_ENCHANTMENTS));
        BlockItemStateProperties blockState = stack.get(DataComponents.BLOCK_STATE);
        if (blockState != null && !blockState.properties().isEmpty()) {
            JsonObject properties = new JsonObject();
            blockState.properties().entrySet().stream()
                    .sorted(java.util.Map.Entry.comparingByKey())
                    .forEach(entry -> properties.addProperty(entry.getKey(), entry.getValue()));
            components.add("minecraft:block_state", properties);
        }
        PotionContents potion = stack.get(DataComponents.POTION_CONTENTS);
        if (potion != null && potion.potion().isPresent()) {
            JsonObject contents = new JsonObject();
            contents.addProperty("potion", holderId(potion.potion().get()));
            components.add("minecraft:potion_contents", contents);
        }
        SuspiciousStewEffects stew = stack.get(DataComponents.SUSPICIOUS_STEW_EFFECTS);
        if (stew != null && !stew.effects().isEmpty()) {
            JsonArray effects = new JsonArray();
            for (SuspiciousStewEffects.Entry entry : stew.effects()) {
                JsonObject effect = new JsonObject();
                effect.addProperty("id", holderId(entry.effect()));
                effect.addProperty("duration", entry.duration());
                effects.add(effect);
            }
            components.add("minecraft:suspicious_stew_effects", effects);
        }
        OminousBottleAmplifier amplifier = stack.get(DataComponents.OMINOUS_BOTTLE_AMPLIFIER);
        if (amplifier != null && amplifier.value() != 0) {
            components.addProperty("minecraft:ominous_bottle_amplifier", amplifier.value());
        }
        InstrumentComponent instrument = stack.get(DataComponents.INSTRUMENT);
        if (instrument != null) {
            components.addProperty("minecraft:instrument", holderId(instrument.instrument()));
        }
        ItemContainerContents container = stack.get(DataComponents.CONTAINER);
        if (container != null && container.nonEmptyItems().iterator().hasNext()) {
            components.add("minecraft:container",
                    ItemContainerContents.CODEC.encodeStart(JsonOps.INSTANCE, container)
                            .result().orElseThrow());
        }
        var pot = stack.get(DataComponents.POT_DECORATIONS);
        if (pot != null && !pot.equals(net.minecraft.world.level.block.entity.PotDecorations.EMPTY)) {
            components.add("minecraft:pot_decorations",
                    net.minecraft.world.level.block.entity.PotDecorations.CODEC
                            .encodeStart(JsonOps.INSTANCE, pot).getOrThrow());
        }
        var banner = stack.get(DataComponents.BANNER_PATTERNS);
        if (banner != null && !banner.layers().isEmpty()) {
            JsonArray layers = new JsonArray();
            for (var layer : banner.layers()) {
                JsonObject one = new JsonObject();
                one.addProperty("pattern", holderId(layer.pattern()));
                one.addProperty("color", layer.color().getSerializedName());
                layers.add(one);
            }
            components.add("minecraft:banner_patterns", layers);
        }
        Integer trade = stack.get(DataComponents.ADDITIONAL_TRADE_COST);
        if (trade != null) {
            components.addProperty("minecraft:additional_trade_cost", trade);
        }
        net.minecraft.network.chat.Component customName = stack.get(DataComponents.CUSTOM_NAME);
        if (customName != null) {
            components.addProperty("minecraft:custom_name", customName.getString());
        }
        net.minecraft.network.chat.Component itemName = stack.get(DataComponents.ITEM_NAME);
        if (itemName != null) {
            components.addProperty("minecraft:item_name", itemName.getString());
        }
        MapId mapId = stack.get(DataComponents.MAP_ID);
        if (mapId != null) {
            components.addProperty("minecraft:map_id", mapId.id());
            if (itemName != null &&
                    itemName.getContents() instanceof net.minecraft.network.chat.contents.TranslatableContents translation) {
                components.addProperty("minecraft:item_name", translation.getKey());
            }
        }
        var decorations = stack.get(DataComponents.MAP_DECORATIONS);
        if (decorations != null && !decorations.decorations().isEmpty()) {
            JsonObject markers = new JsonObject();
            decorations.decorations().forEach((key, entry) -> {
                JsonObject marker = new JsonObject();
                marker.addProperty("type", holderId(entry.type()));
                marker.addProperty("x", entry.x());
                marker.addProperty("z", entry.z());
                marker.addProperty("rotation", (double) entry.rotation());
                markers.add(key, marker);
            });
            components.add("minecraft:map_decorations", markers);
        }
        ArmorTrim trim = stack.get(DataComponents.TRIM);
        if (trim != null) {
            JsonObject value = new JsonObject();
            value.addProperty("material", holderId(trim.material()));
            value.addProperty("pattern", holderId(trim.pattern()));
            components.add("minecraft:trim", value);
        }
        return components;
    }

    private static void addEnchantments(JsonObject components, String name, ItemEnchantments enchantments) {
        if (enchantments == null || enchantments.isEmpty()) {
            return;
        }
        JsonObject map = new JsonObject();
        List<Holder<Enchantment>> keys = new ArrayList<>(enchantments.keySet());
        keys.sort(Comparator.comparing(LootOracle::holderId));
        for (Holder<Enchantment> holder : keys) {
            int level = enchantments.getLevel(holder);
            if (level > 0) {
                map.addProperty(holderId(holder), level);
            }
        }
        if (map.size() > 0) {
            components.add(name, map);
        }
    }

    private static String holderId(Holder<?> holder) {
        return holder.unwrapKey().map(key -> key.identifier().toString()).orElse("unknown");
    }

    private static final class FakeServer extends DedicatedServer {
        ReloadableServerRegistries.Holder registries;
        RecipeManager recipes;
        RandomSequences sequences = new RandomSequences();
        long worldSeed;

        private FakeServer() {
            super(null, null, null, null, null, null, null, null, null, null);
        }

        @Override
        public RandomSource getRandomSequence(Identifier key) {
            return sequences.get(key, worldSeed);
        }

        @Override
        public ReloadableServerRegistries.Holder reloadableRegistries() {
            return registries;
        }

        @Override
        public RecipeManager getRecipeManager() {
            return recipes;
        }
    }

    private static final class SightPlayer extends ServerPlayer {
        private SightPlayer() { super(null, null, null, null); }
        @Override public boolean hasLineOfSight(Entity other) { return true; }
    }

    /**
     * 构造函数不跑。战利品求值碰到的世界查询在这里给出和空超平坦一样的答案：
     * 空气、平原、不下雨、亮度 15、看得到天。
     */
    private static final class FakeLevel extends ServerLevel {
        java.util.List<Entity> nearby;
        @Override public <T extends Entity> void getEntities(
                net.minecraft.world.level.entity.EntityTypeTest<Entity, T> type,
                net.minecraft.world.phys.AABB box, java.util.function.Predicate<? super T> filter,
                java.util.List<? super T> output, int limit) {
            for (Entity entity : nearby) {
                T match = type.tryCast(entity);
                if (match != null && box.intersects(match.getBoundingBox()) && filter.test(match)) output.add(match);
                if (output.size() >= limit) return;
            }
        }
        @Override public java.util.List<Entity> getEntities(Entity except, net.minecraft.world.phys.AABB box,
                java.util.function.Predicate<? super Entity> predicate) {
            if (nearby == null) return super.getEntities(except, box, predicate);
            return nearby.stream().filter(e -> e != except && e.getBoundingBox().intersects(box))
                    .filter(predicate).toList();
        }
        FakeServer server;
        Holder<Biome> plains;
        int nextEntityId = 1;

        boolean explorer;
        boolean skipKnown;
        BlockPos target;
        MapItemSavedData map;

        @Override
        public BlockPos findNearestMapStructure(
                net.minecraft.core.HolderSet<net.minecraft.world.level.levelgen.structure.Structure> destination,
                BlockPos origin, int radius, boolean skipKnown) {
            if (!explorer) return super.findNearestMapStructure(destination, origin, radius, skipKnown);
            if (!origin.equals(new BlockPos(1, 64, 2)) || radius != 50 || skipKnown != this.skipKnown) {
                throw new IllegalStateException("unexpected chest map search arguments");
            }
            return target;
        }

        @Override
        public net.minecraft.world.level.StructureManager structureManager() {
            if (!explorer) return super.structureManager();
            return new net.minecraft.world.level.StructureManager(
                    this, new net.minecraft.world.level.levelgen.WorldOptions(0L, true, false), null) {
                @Override public net.minecraft.world.level.levelgen.structure.StructureStart getStructureAt(
                        BlockPos pos, net.minecraft.core.HolderSet<net.minecraft.world.level.levelgen.structure.Structure> structures) {
                    return net.minecraft.world.level.levelgen.structure.StructureStart.INVALID_START;
                }
            };
        }

        @Override public MapId getFreeMapId() { return new MapId(0); }
        @Override public MapItemSavedData getMapData(MapId id) { return map; }
        @Override public void setMapData(MapId id, MapItemSavedData data) { map = data; }

        private FakeLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        @Override
        public net.minecraft.server.MinecraftServer getServer() {
            return server;
        }

        @Override
        public FeatureFlagSet enabledFeatures() {
            return FeatureFlags.DEFAULT_FLAGS;
        }

        @Override
        public BlockState getBlockState(BlockPos pos) {
            return Blocks.AIR.defaultBlockState();
        }

        @Override
        public Optional<BlockPos> findSupportingBlock(Entity entity, net.minecraft.world.phys.AABB box) {
            // 假世界只有空气，没有区块源可供支撑方块查询。
            // The fake level is all air and has no chunk source to query for support.
            return Optional.empty();
        }

        @Override
        public boolean isLoaded(BlockPos pos) {
            // 没有区块源。空世界里每个位置都算已加载，和 Rust 的 FlatLevel 一样。
            // There is no chunk source. Every position counts as loaded, matching Rust's FlatLevel.
            return true;
        }

        @Override
        public Holder<Biome> getBiome(BlockPos pos) {
            return plains;
        }

        @Override
        public boolean canSeeSky(BlockPos pos) {
            return true;
        }

        @Override
        public int getMaxLocalRawBrightness(BlockPos pos) {
            return 15;
        }

        @Override
        public int getMaxLocalRawBrightness(BlockPos pos, int skyDarkening) {
            return 15;
        }

        @Override
        public boolean isRaining() {
            return false;
        }

        @Override
        public boolean isThundering() {
            return false;
        }

        @Override
        public int getSeaLevel() {
            // 溺尸注册上浮目标时会读取海平面；夹具没有区块生成器。
            // Drowned reads sea level when registering its swim-up goal; this fixture has no generator.
            return 63;
        }

        @Override
        public Difficulty getDifficulty() {
            return Difficulty.NORMAL;
        }

        @Override
        public net.minecraft.world.entity.raid.Raid getRaidAt(BlockPos pos) {
            // 夹具没有袭击管理器；`Raider.hasRaid()` 调用它，返回空表示不在袭击里。
            // The fixture has no raid manager; `Raider.hasRaid()` calls this, and null
            // means "not in a raid".
            return null;
        }

        @Override
        public int getNextEntityId() {
            // `allocateInstance` 不跑字段初始化，0 不是合法的实体 id。
            // allocateInstance skips field initializers, and 0 is not a valid entity id.
            if (nextEntityId <= 0) {
                nextEntityId = 1;
            }
            int id = nextEntityId;
            nextEntityId++;
            return id;
        }
    }
}
