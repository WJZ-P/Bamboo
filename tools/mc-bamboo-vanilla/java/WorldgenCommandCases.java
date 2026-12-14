import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap;
import java.io.Writer;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Comparator;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import net.minecraft.commands.CommandSource;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.network.chat.ClickEvent;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.HoverEvent;
import net.minecraft.network.chat.contents.PlainTextContents;
import net.minecraft.network.chat.contents.TranslatableContents;
import net.minecraft.server.level.ChunkMap;
import net.minecraft.server.level.PlayerMap;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.util.RandomSource;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.ai.village.poi.PoiManager;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.StructureManager;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.EntityBlock;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.chunk.ChunkGeneratorStructureState;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.UpgradeData;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.chunk.storage.ChunkIOErrorReporter;
import net.minecraft.world.level.chunk.storage.RegionStorageInfo;
import net.minecraft.world.level.levelgen.FlatLevelSource;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.WorldOptions;
import net.minecraft.world.level.levelgen.flat.FlatLevelGeneratorSettings;
import net.minecraft.world.level.levelgen.presets.WorldPresets;
import net.minecraft.world.level.levelgen.structure.StructureCheck;
import net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplateManager;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.ticks.LevelTicks;
import net.minecraft.world.ticks.ScheduledTick;

/** Run the registered world-generation commands against in-process level fixtures. */
final class WorldgenCommandCases {
    private static final long RANDOM_SEED = 48152L;
    private static final Vec3[] ORIGINS = {
        new Vec3(8.75, 66.25, -17.75),
        new Vec3(-623.25, -91.5, 1417.5),
        new Vec3(2036.5, 197.5, -1590.5),
    };
    private static final long[] SEEDS = {0L, 12345L, -7331L};

    static void run(Writer out, ExecuteOracle.Official official, CloseableResourceManager resources)
            throws Exception {
        Path temp = Files.createTempDirectory(Path.of(".."), "worldgen-commands-");
        try (var save = LevelStorageSource.createDefault(temp).createAccess("fixtures")) {
            var templates = new StructureTemplateManager(
                    resources, save, DataFixers.getDataFixer(), BuiltInRegistries.BLOCK);
            var biomes = official.registries.lookupOrThrow(Registries.BIOME);
            var structures = official.registries.lookupOrThrow(Registries.STRUCTURE);
            for (int i = 0; i < SEEDS.length; ++i) {
                var fixture = new Fixture(official, templates, SEEDS[i], false);
                for (var structure : structures.keySet().stream().sorted().toList()) {
                    fixture.emit(out, ORIGINS[i], "locate structure " + structure);
                }
                for (String tag : List.of("village", "dolphin_located", "missing")) {
                    fixture.emit(out, ORIGINS[i], "locate structure #" + tag);
                }
                for (var biome : biomes.keySet().stream().sorted().toList()) {
                    fixture.emit(out, ORIGINS[i], "locate biome " + biome);
                }
                fixture.emit(out, ORIGINS[i], "locate biome #is_forest");
            }

            poiCases(out, official, templates, temp);

            String[] flatCases = {
                "locate biome plains",
                "locate biome desert",
                "fillbiome -1 -58 -1 19 -49 18 desert replace #is_overworld",
                "fillbiome 7 -60 11 -5 -54 -3 forest replace desert",
                "fillbiome 0 -64 0 100 256 100 forest",
                "place feature pile_hay 7 -60 10",
                "place feature forest_rock -1 -60 -1",
                "place feature {type:'minecraft:simple_block',to_place:{id:'minecraft:stone'}} 0 -60 0",
                "place feature {type:'minecraft:simple_block',to_place:'minecraft:soil_beneath_tree'} 1 -60 1",
                "place feature {type:'minecraft:simple_block',to_place:{type:'minecraft:weighted',entries:[{weight:1,data:'minecraft:stone'},{weight:3,data:'minecraft:dirt'}]}} 2 -60 2",
                "place feature {type:'minecraft:simple_block',to_place:{type:'minecraft:random_block',blocks:['minecraft:stone','minecraft:dirt']}} 3 -60 3",
                "place feature {type:'minecraft:end_island'} 0 -46 0",
                "place feature {type:'minecraft:end_platform'} 7 -52 8",
                "place feature {type:'minecraft:chorus_plant'} 7 -60 8",
                "place feature {type:'minecraft:freeze_top_layer'} 2 -60 8",
                "place feature {type:'minecraft:blue_ice'} 4 -60 4",
                "place feature {type:'minecraft:monster_room'} 3 -60 3",
                "place feature {type:'minecraft:vines'} 2 -60 2",
                "place feature {type:'minecraft:void_start_platform'} 7 -60 8",
                "place feature {type:'minecraft:no_op'} 0 -60 0",
                "place feature {type:'minecraft:bamboo',probability:0.25f} 4 -60 4",
                "place feature {type:'minecraft:block_pile',state_provider:{type:'minecraft:rotated',state:{id:'minecraft:hay_block'}}} 7 -60 10",
                "place feature {type:'minecraft:block_blob',state:'minecraft:andesite',can_place_on:{type:'minecraft:matching_blocks',blocks:['minecraft:grass_block']}} 5 -60 1",
                "place feature {type:'minecraft:ore',size:12,discard_chance_on_air_exposure:0.0f,targets:[{state:'minecraft:diamond_ore',target:{predicate_type:'minecraft:block_match',block:'minecraft:dirt'}}]} 2 -61 2",
                "place feature {type:'minecraft:scattered_ore',size:21,discard_chance_on_air_exposure:0.0f,targets:[{state:'minecraft:iron_ore',target:{predicate_type:'minecraft:block_match',block:'minecraft:dirt'}}]} 6 -61 6",
                "place feature {type:'minecraft:underwater_magma',floor_search_range:8,placement_radius_around_floor:2,placement_probability_per_valid_position:0.8f} 1 -60 2",
                "place feature {type:'minecraft:huge_brown_mushroom',cap_provider:{id:'minecraft:brown_mushroom_block'},stem_provider:{id:'minecraft:mushroom_stem'},can_place_on:{type:'minecraft:true'},foliage_radius:2} 4 -60 2",
                "place feature {type:'minecraft:huge_red_mushroom',cap_provider:{id:'minecraft:red_mushroom_block'},stem_provider:{id:'minecraft:mushroom_stem'},can_place_on:{type:'minecraft:true'}} 5 -60 3",
                "place feature {type:'minecraft:iceberg',state:'minecraft:packed_ice'} 8 -60 8",
                "place feature {type:'minecraft:spike',state:'minecraft:packed_ice',can_place_on:{type:'minecraft:matching_blocks',blocks:['minecraft:grass_block']},can_replace:{type:'minecraft:true'}} 5 -60 5",
                "place feature {type:'minecraft:end_gateway',exact:true,exit:[100,50,0]} 6 -55 6",
                "place feature {type:'minecraft:disk',radius:{type:'minecraft:uniform',min_inclusive:1,max_inclusive:3},half_height:1,target:{type:'minecraft:matching_blocks',blocks:['minecraft:dirt']},state_provider:{id:'minecraft:sandstone'}} 4 -62 4",
                "place feature {type:'minecraft:delta_feature',contents:'minecraft:stone',rim:'minecraft:andesite',size:3,rim_size:1} 5 -61 6",
                "place feature {type:'minecraft:netherrack_replace_blobs',target:'minecraft:dirt',state:'minecraft:granite',radius:2} 3 -61 4",
                "place feature {type:'minecraft:lake',barrier:{id:'minecraft:stone'},fluid:{id:'minecraft:water'},can_place_feature:{type:'minecraft:true'},can_replace_with_air_or_fluid:{type:'minecraft:true'},can_replace_with_barrier:{type:'minecraft:true'}} 2 -60 2",
                "place feature {type:'minecraft:spring_feature',state:{id:'minecraft:water'},requires_block_below:true,rock_count:5,hole_count:0,valid_blocks:['minecraft:dirt','minecraft:grass_block']} 2 -62 2",
                "place feature {type:'minecraft:sequence',features:[{feature:{type:'minecraft:simple_block',to_place:{id:'minecraft:clay'}},placement:[]},{feature:{type:'minecraft:no_op'},placement:[]}]} 3 -60 4",
                "place feature {type:'minecraft:overlay',features:[{feature:{type:'minecraft:no_op'},placement:[]},{feature:{type:'minecraft:simple_block',to_place:{id:'minecraft:obsidian'}},placement:[]}]} 3 -60 4",
                "place feature {type:'minecraft:random_boolean_selector',feature_true:{feature:{type:'minecraft:no_op'},placement:[]},feature_false:{feature:{type:'minecraft:end_island'},placement:[]}} 8 -39 8",
                "place feature {type:'minecraft:random_selector',features:[{chance:0.5f,feature:{feature:{type:'minecraft:no_op'},placement:[]}}],default:{feature:{type:'minecraft:end_island'},placement:[]}} 0 -45 0",
                "place feature {type:'minecraft:weighted_random_selector',features:[{weight:1,data:{feature:{type:'minecraft:no_op'},placement:[]}},{weight:3,data:{feature:{type:'minecraft:end_island'},placement:[]}}]} 8 -44 8",
                "place feature {type:'minecraft:simple_random_selector',features:[{feature:{type:'minecraft:no_op'},placement:[]},{feature:{type:'minecraft:end_island'},placement:[]}]} 8 -45 8",
                "place template village/plains/houses/plains_small_house_1 2 -60 3 none none 1 417 strict",
                "place template village/plains/houses/plains_small_house_1 -1 -59 4 clockwise_90 front_back 0.72 1234 strict",
                "place template village/plains/houses/plains_small_house_1 1 -60 3 180 left_right 0.83 -222",
                "place jigsaw village/plains/town_centers minecraft:bottom 1 3 -60 4",
                "place jigsaw village/plains/town_centers minecraft:bottom 2 -7 -60 -11",
                "place jigsaw village/plains/town_centers minecraft:missing 1 3 -60 4",
                "place structure shipwreck_beached -3 -60 -5",
                "place structure igloo 0 -60 0",
            };
            for (String command : flatCases) {
                new Fixture(official, templates, 12345L, true)
                        .emit(out, new Vec3(8.5, -66, 8.5), command);
            }
        } finally {
            try (var files = Files.walk(temp)) {
                for (Path path : files.sorted(Comparator.reverseOrder()).toList()) {
                    Files.delete(path);
                }
            }
        }
    }

    static void structureSave(Writer out, ExecuteOracle.Official official, CloseableResourceManager resources,
            Path root, String entityData) throws Exception {
        try (var save = LevelStorageSource.createDefault(root).createAccess("world")) {
            var manager = new StructureTemplateManager(resources, save, DataFixers.getDataFixer(), BuiltInRegistries.BLOCK);
            var origin = new BlockPos(14, 64, 3);
            var size = new net.minecraft.core.Vec3i(4, 2, 2);
            var source = new Fixture(official, manager, 17, true).level;
            source.tracked.clear();
            source.setBlock(origin, Blocks.STONE.defaultBlockState(), 2);
            source.setBlock(origin.offset(1, 0, 1), Blocks.STRUCTURE_VOID.defaultBlockState(), 2);
            source.setBlock(origin.offset(3, 0, 0), Blocks.OAK_LOG.defaultBlockState()
                    .setValue(net.minecraft.world.level.block.RotatedPillarBlock.AXIS, net.minecraft.core.Direction.Axis.X), 2);
            var connector = origin.offset(2, 1, 0);
            source.setBlock(connector, Blocks.JIGSAW.defaultBlockState(), 2);
            var joint = net.minecraft.nbt.TagParser.parseCompoundFully(
                    "{name:'sample:start',pool:'sample:pool',target:'sample:end',joint:'aligned',placement_priority:3,selection_priority:9,final_state:'minecraft:stone'}");
            source.getBlockEntity(connector).loadWithComponents(net.minecraft.world.level.storage.TagValueInput.create(
                    net.minecraft.util.ProblemReporter.DISCARDING, official.registries, joint));
            var item = net.minecraft.world.entity.EntityType.loadEntityRecursive(
                    net.minecraft.nbt.TagParser.parseCompoundFully(entityData), source,
                    new net.minecraft.world.entity.EntitySpawnRequest(net.minecraft.world.entity.EntitySpawnReason.LOAD, true),
                    net.minecraft.world.entity.EntityProcessor.NOP);
            if (item == null) throw new AssertionError("sample item did not load");
            source.tracked.add(item);
            for (boolean entities : new boolean[]{true, false}) {
                String path = entities ? "rooms/entities" : "rooms/blocks";
                var expected = capture(source, origin, size, entities);
                var file = net.minecraft.nbt.NbtIo.readCompressed(root.resolve("world/generated/sample/structure/" + path + ".nbt"),
                        net.minecraft.nbt.NbtAccounter.unlimitedHeap());
                if (!expected.equals(file)) throw new AssertionError(path + " expected " + expected + " got " + file);
                var loaded = manager.get(net.minecraft.resources.Identifier.parse("sample:" + path)).orElseThrow();
                var destination = new Fixture(official, manager, 17, true).level;
                destination.tracked.clear();
                var settings = new net.minecraft.world.level.levelgen.structure.templatesystem.StructurePlaceSettings()
                        .setKnownShape(true).setIgnoreEntities(!entities);
                if (!loaded.placeInWorld(destination, origin, origin, settings, RandomSource.create(17), 2)) {
                    throw new AssertionError("placement failed: " + path);
                }
                for (var p : BlockPos.betweenClosed(origin, origin.offset(3, 1, 1))) {
                    var original = source.getBlockState(p);
                    var state = original.is(Blocks.STRUCTURE_VOID) ? Blocks.AIR.defaultBlockState() : original;
                    if (state != destination.getBlockState(p)) throw new AssertionError("wrong restored state at " + p);
                }
                var placed = destination.getBlockEntity(connector).saveWithFullMetadata(official.registries);
                if (!placed.equals(source.getBlockEntity(connector).saveWithFullMetadata(official.registries))) {
                    throw new AssertionError("restored jigsaw: " + placed);
                }
                if (entities) {
                    var restored = destination.tracked.stream().filter(e -> e instanceof net.minecraft.world.entity.item.ItemEntity)
                            .map(e -> (net.minecraft.world.entity.item.ItemEntity)e).toList();
                    if (restored.size() != 1 || !restored.getFirst().position().equals(item.position())
                            || !net.minecraft.world.item.ItemStack.matches(restored.getFirst().getItem(),
                            ((net.minecraft.world.entity.item.ItemEntity)item).getItem())) throw new AssertionError("restored item");
                } else if (destination.tracked.stream().anyMatch(e -> e instanceof net.minecraft.world.entity.item.ItemEntity)) {
                    throw new AssertionError("unexpected restored item");
                }
            }
            out.write("structure-save: 2 templates, 2 manager readbacks, 32 block states, 2 block entities, 1 entity, 0 differences\n");
        }
    }

    private static net.minecraft.nbt.CompoundTag capture(WorldgenLevel level, BlockPos origin, net.minecraft.core.Vec3i size,
            boolean entities) {
        // 方块扫描器读区块段；假世界的普通查询读方块表。
        // The matcher scans chunk sections while individual fixture reads use the block map.
        for (var p : BlockPos.betweenClosed(origin, origin.offset(size.getX()-1, size.getY()-1, size.getZ()-1))) {
            var chunk = level.getChunkAt(p);
            chunk.getSection(chunk.getSectionIndex(p.getY())).setBlockState(p.getX() & 15, p.getY() & 15, p.getZ() & 15, level.getBlockState(p));
        }
        var template = new net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplate();
        template.fillFromWorld(level, origin, size, entities, List.of(Blocks.STRUCTURE_VOID));
        return template.save(new net.minecraft.nbt.CompoundTag());
    }

    private static void poiCases(Writer out, ExecuteOracle.Official official,
            StructureTemplateManager templates, Path temp) throws Exception {
        var poiFixture = new Fixture(official, templates, 0, true);
        var poiType = official.registries.lookupOrThrow(Registries.POINT_OF_INTEREST_TYPE);
        var info = new RegionStorageInfo("fixtures", Level.OVERWORLD, "poi");
        try (var poi = new PoiManager(info, temp.resolve("poi"), DataFixers.getDataFixer(),
                false, official.registries, new ChunkIOErrorReporter() {
                    public void reportChunkLoadFailure(Throwable error, RegionStorageInfo ignored, ChunkPos pos) {
                        throw new IllegalStateException(error);
                    }
                    public void reportChunkSaveFailure(Throwable error, RegionStorageInfo ignored, ChunkPos pos) {
                        throw new IllegalStateException(error);
                    }
                }, poiFixture.level)) {
            poiFixture.level.poi = poi;
            for (var entry : poiType.listElements().toList()) {
                int i = poiType.getId(entry.value());
                poi.add(new BlockPos(6 + i * 4, -58 + i % 4 * 8, 13 + i % 3 * 8), entry);
                poi.add(new BlockPos(-17 - i * 4, 44, -24), entry);
            }
            for (var entry : poiType.keySet().stream().sorted().toList()) {
                poiFixture.emit(out, new Vec3(3, -60, 3), "locate poi " + entry);
                poiFixture.emit(out, new Vec3(-10, 70, -22), "locate poi " + entry);
            }
            poiFixture.emit(out, new Vec3(3, -60, 3), "locate poi #village");
            poiFixture.emit(out, new Vec3(292, -60, -290), "locate poi #bee_home");
        }
    }

    private static final class Fixture {
        final ExecuteOracle.Official official;
        final ExecuteOracle.Scene scene;
        final WorldgenLevel level;
        final long seed;
        final boolean flat;

        @SuppressWarnings("deprecation")
        Fixture(ExecuteOracle.Official official, StructureTemplateManager templates, long seed,
                boolean flat) throws Exception {
            this.official = official;
            this.seed = seed;
            this.flat = flat;
            level = ExecuteOracle.allocate(WorldgenLevel.class);
            var cache = ExecuteOracle.allocate(GenerationCache.class);
            scene = new ExecuteOracle.Scene(official, false, level, cache);
            var access = official.registries;
            var options = new WorldOptions(seed, true, false);
            var settings = new WorldGenSettings(options, WorldPresets.createNormalWorldDimensions(access));
            official.server.commandWorldgen = settings;
            cache.generator = flat
                    ? new FlatLevelSource(FlatLevelGeneratorSettings.getDefault(
                            access.lookupOrThrow(Registries.BIOME),
                            access.lookupOrThrow(Registries.STRUCTURE_SET),
                            access.lookupOrThrow(Registries.PLACED_FEATURE)))
                    : settings.dimensions().overworld();
            var noises = access.lookupOrThrow(Registries.NOISE);
            var noiseSettings = access.lookupOrThrow(Registries.NOISE_SETTINGS)
                    .getOrThrow(NoiseGeneratorSettings.OVERWORLD).value();
            cache.randomState = RandomState.create(noises, seed, noiseSettings);
            cache.state = cache.generator.createState(
                    access.lookupOrThrow(Registries.STRUCTURE_SET), cache.randomState, seed);
            level.setEnvironmentAttributes(
                    net.minecraft.world.attribute.EnvironmentAttributeSystem.builder().addStaticLayers(level).build());
            level.assets = templates;
            level.random = RandomSource.create(RANDOM_SEED);
            level.blockEntities = new Long2ObjectOpenHashMap<>();
            level.blockTicks = new FixtureTicks<>();
            level.fluidTicks = new FixtureTicks<>();
            var check = new StructureCheck((pos, visitor) -> CompletableFuture.completedFuture(null),
                    access, templates, Level.OVERWORLD, cache.generator, cache.randomState,
                    level, cache.generator.getBiomeSource(), seed, DataFixers.getDataFixer());
            level.structureCheck = check;
            level.manager = new StructureManager(level, options, check);
            ExecuteOracle.set(ChunkMap.class, cache.chunkMap, "playerMap", new PlayerMap());
        }

        void emit(Writer out, Vec3 origin, String line) throws Exception {
            var feedback = new Feedback();
            int[] result = {0};
            boolean[] success = {false};
            var source = scene.source.withPosition(origin).withSource(feedback).withCallback((ok, value) -> {
                result[0] = value;
                success[0] = ok;
            });
            // 矿脉经 BulkSectionAccess 直接读写区块段，不走假世界的方块表。
            // Ore veins read and write chunk sections through BulkSectionAccess, bypassing the fixture block map.
            boolean sections = flat && line.contains("type:'minecraft:ore'");
            if (sections) level.sections(false);
            official.commands.performCommand(official.commands.getDispatcher().parse(line, source), line);
            if (sections) level.sections(true);
            JsonObject row = new JsonObject();
            row.addProperty("seed", seed);
            row.addProperty("flat", flat);
            row.add("origin", array(origin.x, origin.y, origin.z));
            row.addProperty("line", line);
            row.addProperty("value", result[0]);
            row.addProperty("success", success[0]);
            row.add("feedback", feedback.messages);
            row.add("coordinates_style", feedback.positionStyle);
            if (line.startsWith("fillbiome ")) {
                row.add("biomes", level.biomes());
            }
            if (line.startsWith("place ")) {
                row.add("blocks", level.blocks());
                row.add("block_entities", level.blockEntities());
            }
            out.write(row.toString());
            out.write('\n');
        }
    }

    private static JsonArray array(Number... values) {
        JsonArray out = new JsonArray();
        for (Number value : values) {
            out.add(value);
        }
        return out;
    }

    private static String decompose(Component component) {
        var out = new StringBuilder();
        switch (component.getContents()) {
            case TranslatableContents contents -> {
                out.append("T[").append(contents.getKey()).append(']');
                for (Object arg : contents.getArgs()) {
                    out.append('{');
                    switch (arg) {
                        case Component child -> out.append(decompose(child));
                        case PlainTextContents text -> out.append("L[").append(text.text()).append(']');
                        case String text -> out.append("L[").append(text).append(']');
                        default -> out.append("S[").append(String.valueOf(arg)).append(']');
                    }
                    out.append('}');
                }
            }
            case PlainTextContents text -> out.append("L[").append(text.text()).append(']');
            default -> out.append("C[").append(component.getContents().getClass().getSimpleName()).append(']');
        }
        for (Component child : component.getSiblings()) {
            out.append('+').append(decompose(child));
        }
        return out.toString();
    }

    private static final class Feedback implements CommandSource {
        final JsonArray messages = new JsonArray();
        final JsonArray positionStyle = new JsonArray();

        public void sendSystemMessage(Component message) {
            messages.add(decompose(message));
            captureStyle(message);
        }

        private void captureStyle(Component message) {
            if (message.getStyle().getClickEvent() instanceof ClickEvent.SuggestCommand click
                    && click.command().startsWith("/tp @s ")) {
                positionStyle.add(message.getStyle().getColor().serialize());
                positionStyle.add("suggest_command");
                positionStyle.add(click.command());
                var hover = (HoverEvent.ShowText) message.getStyle().getHoverEvent();
                positionStyle.add("show_text");
                positionStyle.add(decompose(hover.value()));
            }
            if (message.getContents() instanceof TranslatableContents tr) {
                for (Object arg : tr.getArgs()) {
                    if (arg instanceof Component component) captureStyle(component);
                }
            }
            for (Component child : message.getSiblings()) captureStyle(child);
        }

        public boolean acceptsSuccess() { return true; }
        public boolean acceptsFailure() { return true; }
        public boolean shouldInformAdmins() { return false; }
    }

    private static final class GenerationCache extends ExecuteOracle.FakeChunkCache {
        ChunkGenerator generator;
        ChunkGeneratorStructureState state;
        RandomState randomState;

        @Override public ChunkGenerator getGenerator() { return generator; }
        @Override public ChunkGeneratorStructureState getGeneratorState() { return state; }
        @Override public RandomState randomState() { return randomState; }
    }

    private static final class FixtureTicks<T> extends LevelTicks<T> {
        private final List<ScheduledTick<T>> ticks = new java.util.ArrayList<>();

        FixtureTicks() { super(ignored -> false); }

        @Override public void schedule(ScheduledTick<T> tick) { ticks.add(tick); }
    }

    private static final class WorldgenLevel extends ExecuteOracle.FakeLevel {
        StructureTemplateManager assets;
        StructureManager manager;
        StructureCheck structureCheck;
        RandomSource random;
        PoiManager poi;
        LevelTicks<Block> blockTicks;
        LevelTicks<net.minecraft.world.level.material.Fluid> fluidTicks;
        Long2ObjectOpenHashMap<BlockEntity> blockEntities;

        @Override public StructureTemplateManager getStructureTemplateManager() { return assets; }
        @Override public StructureManager structureManager() { return manager; }
        @Override public RandomSource getRandom() { return random; }
        @Override public PoiManager getPoiManager() { return poi; }
        @Override public LevelTicks<Block> getBlockTicks() { return blockTicks; }
        @Override public LevelTicks<net.minecraft.world.level.material.Fluid> getFluidTicks() { return fluidTicks; }
        @Override public void blockEntityChanged(BlockPos pos) {}
        @Override public boolean addFreshEntity(Entity entity) { return tracked.add(entity); }

        private BlockState initial(BlockPos pos) {
            return switch (pos.getY()) {
                case -64 -> Blocks.BEDROCK.defaultBlockState();
                case -63, -62 -> Blocks.DIRT.defaultBlockState();
                case -61 -> Blocks.GRASS_BLOCK.defaultBlockState();
                default -> Blocks.AIR.defaultBlockState();
            };
        }

        @Override
        public BlockState getBlockState(BlockPos pos) {
            return blocks.getOrDefault(pos.asLong(), initial(pos));
        }

        /// 放置前把初始地形写进原点周围九个区块的区块段，放置后把区块段里的改动收回方块表。
        ///
        /// Seed the nine chunks around the origin with the initial terrain, then collect section writes into the block map.
        void sections(boolean collect) {
            var pos = new BlockPos.MutableBlockPos();
            for (int cz = -1; cz <= 1; cz++) {
                for (int cx = -1; cx <= 1; cx++) {
                    var chunk = getChunk(cx, cz);
                    for (int y = getMinY(); y <= getMaxY(); y++) {
                        var section = chunk.getSection(chunk.getSectionIndex(y));
                        for (int z = 0; z < 16; z++) {
                            for (int x = 0; x < 16; x++) {
                                pos.set(cx * 16 + x, y, cz * 16 + z);
                                var state = section.getBlockState(x, y & 15, z);
                                if (!collect) {
                                    section.setBlockState(x, y & 15, z, getBlockState(pos));
                                } else if (state != initial(pos)) {
                                    blocks.put(pos.asLong(), state);
                                }
                            }
                        }
                    }
                }
            }
        }

        @Override
        public int getHeight(Heightmap.Types type, int x, int z) {
            var pos = new BlockPos.MutableBlockPos();
            for (int y = getMaxY(); y >= getMinY(); --y) {
                if (type.isOpaque().test(getBlockState(pos.set(x, y, z)))) return y + 1;
            }
            return getMinY();
        }

        @Override
        public boolean setBlock(BlockPos pos, BlockState state, int flags, int recursion) {
            if (isOutsideBuildHeight(pos) || getBlockState(pos) == state) return false;
            var previous = getBlockState(pos);
            blocks.put(pos.asLong(), state);
            if (previous.getBlock() != state.getBlock()) {
                blockEntities.remove(pos.asLong());
                if (state.getBlock() instanceof EntityBlock entityBlock) {
                    var entity = entityBlock.newBlockEntity(pos.immutable(), state);
                    if (entity != null) {
                        entity.setLevel(this);
                        blockEntities.put(pos.asLong(), entity);
                    }
                }
            }
            return true;
        }

        @Override public BlockEntity getBlockEntity(BlockPos pos) { return blockEntities.get(pos.asLong()); }

        @Override
        public ChunkAccess getChunk(int x, int z, ChunkStatus status, boolean load) {
            if (status == ChunkStatus.STRUCTURE_STARTS) {
                var pos = new ChunkPos(x, z);
                var chunk = new ProtoChunk(pos, UpgradeData.EMPTY, this,
                        PalettedContainerFactory.create(registryAccess()), null);
                var cache = (GenerationCache) getChunkSource();
                cache.generator.createStructures(registryAccess(), cache.state, manager, chunk, assets,
                        Level.OVERWORLD);
                structureCheck.onStructureLoad(pos, chunk.getAllStarts());
                return chunk;
            }
            return super.getChunk(x, z, status, load);
        }

        JsonArray blocks() {
            JsonArray out = new JsonArray();
            for (long key : blocks.keySet().longStream().sorted().toArray()) {
                BlockState state = blocks.get(key);
                if (state != initial(BlockPos.of(key))) {
                    out.add(array(key, Block.getId(state)));
                }
            }
            return out;
        }

        JsonArray blockEntities() {
            JsonArray out = new JsonArray();
            for (long key : blockEntities.keySet().longStream().sorted().toArray()) {
                JsonArray row = new JsonArray();
                row.add(key);
                row.add(blockEntities.get(key).saveWithFullMetadata(registryAccess()).toString());
                out.add(row);
            }
            return out;
        }

        JsonArray biomes() {
            JsonArray out = new JsonArray();
            var registry = registryAccess().lookupOrThrow(Registries.BIOME);
            for (int z = -1; z <= 1; z++) {
                for (int x = -1; x <= 1; x++) {
                    var chunk = getChunk(x, z);
                    for (int y = getMinY() >> 2; y <= getMaxY() >> 2; y++) {
                        for (int qz = 0; qz < 4; qz++) {
                            for (int qx = 0; qx < 4; qx++) {
                                out.add(registry.getId(chunk.getNoiseBiome(qx, y, qz).value()));
                            }
                        }
                    }
                }
            }
            return out;
        }
    }
}
