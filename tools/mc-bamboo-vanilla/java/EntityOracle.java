import it.unimi.dsi.fastutil.ints.Int2ObjectOpenHashMap;
import it.unimi.dsi.fastutil.longs.Long2ObjectMap;
import it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap;
import java.io.BufferedWriter;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collection;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ForkJoinPool;
import java.util.function.Consumer;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.core.Direction;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.component.DataComponents;
import net.minecraft.world.item.ItemStackTemplate;
import net.minecraft.world.item.component.BundleContents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.ResourceKey;
import net.minecraft.network.chat.Component;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ReloadableServerRegistries;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.level.ChunkMap;
import net.minecraft.server.level.ServerChunkCache;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.stats.Stat;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.tags.FluidTags;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.AbortableIterationConsumer;
import net.minecraft.util.RandomSource;
import net.minecraft.world.Difficulty;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.attribute.EnvironmentAttributeSystem;
import net.minecraft.world.damagesource.DamageSource;
import net.minecraft.world.damagesource.DamageSources;
import net.minecraft.server.ServerScoreboard;
import net.minecraft.world.effect.MobEffectInstance;
import net.minecraft.world.effect.MobEffects;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.ExperienceOrb;
import net.minecraft.world.entity.vehicle.minecart.AbstractMinecart;
import net.minecraft.world.entity.vehicle.minecart.Minecart;
import net.minecraft.world.entity.vehicle.minecart.MinecartChest;
import net.minecraft.world.entity.vehicle.minecart.MinecartFurnace;
import net.minecraft.world.entity.vehicle.minecart.MinecartHopper;
import net.minecraft.world.entity.vehicle.minecart.MinecartTNT;
import net.minecraft.world.entity.vehicle.boat.AbstractBoat;
import net.minecraft.world.entity.vehicle.boat.AbstractChestBoat;
import net.minecraft.world.entity.vehicle.boat.Boat;
import net.minecraft.world.entity.vehicle.boat.ChestBoat;
import net.minecraft.world.entity.boss.enderdragon.EnderDragonPart;
import net.minecraft.world.entity.item.FallingBlockEntity;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.item.PrimedTnt;
import net.minecraft.world.entity.player.Abilities;
import net.minecraft.world.entity.player.Inventory;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.entity.player.PlayerEquipment;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.SwingAnimationType;
import net.minecraft.world.item.component.SwingAnimation;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.item.enchantment.ItemEnchantments;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.shapes.VoxelShape;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.entity.HopperBlockEntity;
import net.minecraft.world.level.block.entity.ShulkerBoxBlockEntity;
import net.minecraft.world.level.block.ShulkerBoxBlock;
import net.minecraft.world.level.block.piston.MovingPistonBlock;
import net.minecraft.world.level.block.piston.PistonMovingBlockEntity;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.BlockGetter;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.Biomes;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.SpeleothemBlock;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.block.state.properties.RailShape;
import net.minecraft.world.level.block.state.properties.SpeleothemThickness;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.entity.ChunkEntities;
import net.minecraft.world.level.entity.EntityPersistentStorage;
import net.minecraft.world.level.entity.LevelCallback;
import net.minecraft.world.level.entity.PersistentEntitySectionManager;
import net.minecraft.world.level.entity.EntityTypeTest;
import net.minecraft.world.level.entity.EntitySectionStorage;
import net.minecraft.world.level.entity.Visibility;
import net.minecraft.world.level.entity.LevelEntityGetter;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.util.debug.ServerDebugSubscribers;
import net.minecraft.world.level.StructureManager;
import net.minecraft.world.level.border.WorldBorder;
import net.minecraft.server.ServerScoreboard;
import net.minecraft.world.level.material.Fluid;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.level.redstone.CollectingNeighborUpdater;
import net.minecraft.world.level.storage.LevelData;
import net.minecraft.world.level.storage.loot.LootTable;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.ticks.LevelTicks;
import sun.misc.Unsafe;

/**
 * 官方下落方块和点燃 TNT 的物理。每个场景在假世界里跑，每 tick 打一行 JSON。
 *
 * Official falling-block and primed-TNT physics. Each scene runs in a fake world and prints one JSON line per tick.
 */
public final class EntityOracle {
    private static final int MIN_Y = -64;
    private static final int HEIGHT = 384;
    private static final Unsafe UNSAFE = loadUnsafe();

    public static void main(String[] args) {
        PrintStream log = System.err;
        try {
            run(log, Arrays.asList(args));
        } catch (Exception error) {
            error.printStackTrace(log);
            System.exit(1);
        }
        System.exit(0);
    }

    private static void run(PrintStream log, List<String> options) throws Exception {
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
            Official official = Official.load(resources);
            out.write("{\"type\":\"header\",\"version\":\"");
            out.write(SharedConstants.getCurrentVersion().id());
            out.write("\",\"protocol\":");
            out.write(Integer.toString(SharedConstants.getCurrentVersion().protocolVersion()));
            out.write("}\n");
            int cases = 0;
            cases += swingTiming(official, out);
            cases += passengerTicks(official, out);
            cases += itemTickOrder(official, out, false);
            if (options.contains("--include-tick-reentry")) {
                cases += itemTickOrder(official, out, true);
            }
            cases += removals(official, out);
            cases += contactScenes(official, out);
            cases += sandOnStone(official, out);
            cases += sandOnTorch(official, out);
            cases += concreteIntoWater(official, out);
            cases += dripstoneTip(official, out);
            cases += anvilCrack(official, out);
            cases += fallingDrops(official, out);
            cases += fallingDropHitByBlast(official, out);
            cases += tntPushesPrimedTnt(official, out);
            cases += fallingPushedByBlast(official, out);
            cases += fallingOnMobs(official, out);
            cases += fallingBlockData(official, out);
            cases += tntInAir(official, out);
            cases += tntOnEgg(official, out);
            cases += tntBreaksStone(official, out);
            cases += tntChain(official, out);
            cases += crystalExplodes(official, out);
            cases += itemFall(official, out);
            cases += itemWater(official, out);
            cases += itemLava(official, out);
            cases += itemCauldronFire(official, out);
            cases += itemMerge(official, out);
            cases += itemMergeIntoLater(official, out);
            cases += mergeTracking(official, out, false);
            cases += mergeTracking(official, out, true);
            if (options.contains("--include-tick-boundaries")) {
                for (String name : List.of("range", "sand", "pickup", "delay")) {
                    cases += tickBoundaries(official, out, name);
                }
            }
            if (options.contains("--include-falling-portal")) {
                cases += fallingPortal(official, out);
            }
            cases += netherSand(official, out);
            cases += fallingBlockTracking(official, out);
            cases += passengerRange(official, out, true);
            cases += passengerRange(official, out, false);
            cases += riddenTransfer(official, out, true);
            cases += riddenTransfer(official, out, false);
            for (String name : List.of("attributes_stand", "attributes_leash", "attributes_ridden", "attributes_effect")) {
                cases += attributeStream(official, out, name);
            }
            for (String name : List.of("sand", "item", "tnt", "boat")) {
                cases += trackingStream(official, out, name);
            }
            cases += itemHopper(official, out);
            cases += itemAboveHopper(official, out);
            cases += bundleDestroyed(official, out);
            cases += itemPickup(official, out);
            cases += itemPickupPartial(official, out);
            cases += itemPickupCreativeFull(official, out);
            cases += itemPickupSpectator(official, out);
            cases += itemPickupDelay(official, out);
            cases += itemPickupInfinite(official, out);
            cases += orbPickup(official, out);
            cases += movingPistonCollision(official, out);
            cases += blockEntityPushes(official, out);
            cases += pistonTracking(official, out, false);
            cases += pushTargetOrder(official, out);
            if (options.contains("--include-piston-reentry")) {
                cases += pushTargetReentry(official, out);
                cases += pistonTracking(official, out, true);
            }
            cases += dynamicShapeCollision(official, out);
            cases += minecartStraight(official, out);
            cases += minecartPowered(official, out);
            cases += minecartBrake(official, out);
            cases += minecartSlope(official, out);
            cases += minecartTurn(official, out);
            cases += minecartSave(official, out);
            cases += minecartDetector(official, out);
            cases += minecartTnt(official, out);
            cases += minecartFurnace(official, out);
            cases += minecartHopperSuck(official, out);
            cases += minecartHopperLocked(official, out);
            cases += minecartChestSave(official, out);
            cases += minecartAnimal(official, out, false);
            cases += minecartAnimal(official, out, true);
            cases += hopperEjectsIntoMinecart(official, out);
            cases += commandMinecartFacts(official, out);
            cases += spawnerMinecartFacts(official, out);
            cases += namedVehicle(official, out, true);
            cases += namedVehicle(official, out, false);
            cases += boatStillWater(official, out);
            cases += boatIceSlide(official, out);
            cases += boatWaterCurrent(official, out);
            cases += boatBreakDrop(official, out);
            cases += boatChestSave(official, out);
            cases += boatAnimalBoard(official, out);
            cases += boatFacts(official, out);
            cases += dispenserBoat(official, out);
            cases += saveRoundTrips(official, out);
            cases += decorEntities(official, out);
            cases += cushionScenes(official, out);
            out.write("{\"type\":\"end\",\"cases\":" + cases + "}\n");
            out.flush();
        }
    }

    /** 只推进挥手状态。首次挥手后撤掉效果，随后每刻换手尝试重启。
     * Advance just the swing state. Remove effects after the first swing and retry on the other hand. */
    private static int swingTiming(Official official, Writer out) throws Exception {
        var field = LivingEntity.class.getDeclaredField("swingState");
        field.setAccessible(true);
        var kinds = List.of(MobEffects.HASTE, MobEffects.CONDUIT_POWER, MobEffects.MINING_FATIGUE);
        int[][] inputs = {
            {6, -1, -1, -1}, {5, -1, -1, -1}, {1, -1, -1, -1},
            {6, 0, -1, -1}, {6, 0, 2, 3}, {6, -1, -1, 1},
            {2, 4, -1, -1}, {Integer.MAX_VALUE, -1, -1, 0}
        };
        FakeLevel level = FakeLevel.create(official, 1L);
        for (int[] input : inputs) {
            var cow = EntityTypes.COW.create(level, EntitySpawnReason.COMMAND);
            var state = (LivingEntity.SwingState) field.get(cow);
            var effects = cow.getActiveEffectsMap();
            for (int i = 0; i < kinds.size(); i++) {
                if (input[i + 1] >= 0) {
                    var effect = kinds.get(i);
                    effects.put(effect, new MobEffectInstance(effect, 100, input[i + 1]));
                }
            }
            boolean[] started = new boolean[11];
            started[0] = cow.swing(InteractionHand.MAIN_HAND, SwingAnimation.DEFAULT, true);
            started[1] = cow.swing(InteractionHand.OFF_HAND, new SwingAnimation(SwingAnimationType.STAB, input[0]), true);
            effects.clear();
            for (int i = 2; i < started.length; i++) {
                state.tick();
                started[i] = cow.swing(InteractionHand.MAIN_HAND, SwingAnimation.DEFAULT, true);
            }
            out.write("{\"type\":\"swingTiming\",\"input\":" + Arrays.toString(input)
                    + ",\"started\":" + Arrays.toString(started) + "}\n");
        }
        return inputs.length;
    }

    /** 中间乘客在模拟距离之外，只有在名单里时才带着自己的乘客一起动。
     * A rider outside simulation distance only carries its subtree along while listed. */
    private static int passengerTicks(Official official, Writer out) throws Exception {
        for (int missing : new int[] {-1, 1, 2}) {
            FakeLevel level = FakeLevel.create(official, 1L);
            var list = new net.minecraft.world.level.entity.EntityTickList();
            put(level, ServerLevel.class, "entityTickList", list);
            ItemEntity[] tree = new ItemEntity[3];
            for (int i = 0; i < tree.length; i++) {
                ItemEntity item = new ItemEntity(level, 0.5, 64.0, 0.5, new ItemStack(Items.STONE));
                item.setId(FIRST_ITEM_ID + i);
                if (i > 0 && !item.startRiding(tree[i - 1], true, false)) {
                    throw new IllegalStateException("cannot mount passenger " + i);
                }
                item.setPos(i * 16 + 0.5, 64.0, 0.5);
                item.setDeltaMovement(Vec3.ZERO);
                if (i != missing) list.add(item);
                tree[i] = item;
            }
            level.tickNonPassenger(tree[0]);
            int[] ticks = Arrays.stream(tree).mapToInt(e -> e.tickCount).toArray();
            int[] chunks = Arrays.stream(tree).mapToInt(e -> e.chunkPosition().x()).toArray();
            out.write("{\"type\":\"passengerTicks\",\"missing\":" + missing
                    + ",\"ticks\":" + Arrays.toString(ticks)
                    + ",\"chunks\":" + Arrays.toString(chunks) + "}\n");
        }
        return 3;
    }

    /** 两堆等量物品相隔一条区块边界。第一堆暂停一刻，再同时到达合并刻。
     * Two equal stacks straddle a chunk border. The first pauses for a tick before both merge. */
    private static int itemTickOrder(Official official, Writer out, boolean reentered) throws Exception {
        FakeLevel level = FakeLevel.create(official, 1L);
        var list = new net.minecraft.world.level.entity.EntityTickList();
        put(level, ServerLevel.class, "entityTickList", list);
        ItemEntity[] items = new ItemEntity[2];
        for (int i = 0; i < items.length; i++) {
            var item = new ItemEntity(level, 15.75 + 0.5 * i, 64.9, 0.5, new ItemStack(Items.STONE));
            item.setId(FIRST_ITEM_ID + i);
            item.setDeltaMovement(Vec3.ZERO);
            item.tickCount = 39 - i;
            items[i] = item;
            level.tracked.add(item);
            list.add(item);
        }
        if (reentered) list.remove(items[0]);
        list.forEach(e -> {
            if (e.chunkPosition().x() == 1) level.tickNonPassenger(e);
        });
        int[] before = Arrays.stream(items).mapToInt(e -> e.tickCount).toArray();
        if (reentered) list.add(items[0]);
        List<Integer> order = new ArrayList<>();
        list.forEach(e -> {
            order.add(e.getId() - FIRST_ITEM_ID);
            if (!e.isRemoved()) level.tickNonPassenger(e);
        });
        int[] stacks = Arrays.stream(items).mapToInt(e -> e.isRemoved() ? 0 : e.getItem().getCount()).toArray();
        out.write("{\"type\":\"itemTickOrder\",\"reentered\":" + reentered
                + ",\"before\":" + Arrays.toString(before) + ",\"order\":" + order
                + ",\"stacks\":" + Arrays.toString(stacks) + "}\n");
        return 1;
    }

    private static int contactScenes(Official official, Writer out) throws Exception {
        int cases = 0;
        writeContactScene(official, out, "oak_boat", Blocks.LAVA, true, 0.0F);
        writeContactScene(official, out, "oak_boat", Blocks.LAVA, true, 10.0F);
        for (String kind : List.of("oak_boat", "minecart", "experience_orb", "arrow", "egg", "splash_potion", "falling_block", "tnt",
                "firework_rocket", "shulker_bullet", "wind_charge", "dragon_fireball", "wither_skull", "small_fireball", "fireball")) {
            for (Block block : List.of(Blocks.FIRE, Blocks.LAVA)) {
                writeContactScene(official, out, kind, block, false, 0.0F);
                cases++;
            }
        }
        for (String kind : List.of("item", "minecart", "oak_boat")) {
            writeContactScene(official, out, kind, Blocks.POWDER_SNOW, false, 0.0F);
            cases++;
        }
        writeContactScene(official, out, "item", Blocks.FIRE, null, 0.0F, "_crossing", -1.25, 3.0, "");
        writeContactScene(official, out, "item", Blocks.FIRE, Blocks.LAVA, 0.0F, "_before_lava", 0.95, 0, ",Health:1s");
        cases += 2;
        for (String kind : List.of("item", "experience_orb")) {
            for (Block block : List.of(Blocks.FIRE, Blocks.LAVA, Blocks.CACTUS)) {
                for (boolean invulnerable : List.of(false, true)) {
                    writeContactScene(official, out, kind, block, null, 0.0F,
                            invulnerable ? "_invulnerable" : "_vulnerable", 0.5, 0.125,
                            invulnerable ? ",Invulnerable:1b" : "");
                    cases++;
                }
            }
        }
        for (String kind : List.of("end_crystal", "area_effect_cloud", "eye_of_ender", "evoker_fangs", "ominous_item_spawner", "llama_spit", "shulker_bullet", "tnt")) {
            writeContactScene(official, out, kind, Blocks.FIRE, null, 0.0F, "_prelit", 0.5, 0.125,
                    ",Fire:20s" + (kind.equals("ominous_item_spawner") ? ",spawn_item_after_ticks:50L" : ""));
            cases++;
        }
        for (String kind : List.of("minecart", "oak_boat", "falling_block", "arrow", "experience_orb", "tnt")) {
            writeContactScene(official, out, kind, Blocks.POWDER_SNOW, null, 0.0F, "_prelit", 0.5, 0.125, ",Fire:41s");
            cases++;
        }
        for (String kind : List.of("experience_orb", "shulker_bullet")) {
            writeContactScene(official, out, kind, Blocks.LAVA, null, 0.0F, "_silent", 0.5, 0.125, ",Silent:1b");
            cases++;
        }
        return cases + 2;
    }

    private static void writeContactScene(Official official, Writer out, String kind, Block block,
            boolean snow, float initialDamage) throws Exception {
        writeContactScene(official, out, kind, block, snow ? Blocks.POWDER_SNOW : null, initialDamage,
                snow ? "_snow_damage_" + (int) initialDamage : "", 0.5, 0.125, "");
    }

    private static void writeContactScene(Official official, Writer out, String kind, Block block,
            Block east, float initialDamage, String suffix, double startX, double velocityX, String extraTag) throws Exception {
        FakeLevel level = FakeLevel.create(official, 17);
        level.fullBlockChunks = true;
        level.nextId = FIRST_ITEM_ID;
        level.firstId = FIRST_ITEM_ID;
        BlockPos pos = new BlockPos(0, 64, 0);
        level.blocks.put(pos.asLong(), block.defaultBlockState());
        BlockPos powder = pos.east();
        if (east != null) level.blocks.put(powder.asLong(), east.defaultBlockState());
        boolean watchFlakes = block == Blocks.POWDER_SNOW;
        if (watchFlakes) {
            level.snowflakes = new DecorPackets(official.registries);
            level.blocks.put(pos.below().asLong(), Blocks.STONE.defaultBlockState());
        }
        String extra = kind.equals("falling_block") ? ",BlockState:'minecraft:sand'" : "";
        if (kind.equals("item")) extra += ",Item:{id:'minecraft:stone',count:1}";
        if (kind.equals("firework_rocket")) extra += ",LifeTime:50";
        var tag = net.minecraft.nbt.TagParser.parseCompoundFully("{id:'minecraft:" + kind
                + "',Pos:[" + startX + "d,64.1d,0.5d],Motion:[" + velocityX + "d,0.0d,0.0d]" + extra + extraTag + "}");
        Entity entity = EntityType.loadEntityRecursive(tag, level,
                new net.minecraft.world.entity.EntitySpawnRequest(EntitySpawnReason.COMMAND, false), e -> e);
        if (entity == null) throw new IllegalStateException(kind);
        if (entity instanceof net.minecraft.world.entity.vehicle.VehicleEntity vehicle) {
            vehicle.setDamage(initialDamage);
        }
        level.tracked.add(entity);
        setRandom(entity, 11);
        List<String> frames = new ArrayList<>();
        List<String> snowFrames = new ArrayList<>();
        List<String> soundFrames = new ArrayList<>();
        if (block == Blocks.LAVA && (kind.equals("experience_orb") || kind.equals("shulker_bullet"))) {
            level.contactSounds = new ArrayList<>();
        }
        if (watchFlakes) level.getRandom().setSeed(17L);
        for (int tick = 1; tick <= (watchFlakes ? 12 : 4) && !entity.isRemoved(); tick++) {
            if (!watchFlakes && tick == 2) level.blocks.remove(pos.asLong());
            level.gameTime = tick;
            entity.commonTick();
            entity.tick();
            var metadata = entity.getEntityData().getNonDefaultValues();
            boolean flag = metadata != null && metadata.stream()
                    .anyMatch(v -> v.id() == 0 && (((Byte)v.value()) & 1) != 0);
            var nbt = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                    net.minecraft.util.ProblemReporter.DISCARDING, official.registries);
            entity.saveWithoutId(nbt);
            frames.add("[" + entity.getRemainingFireTicks() + "," + (flag ? 1 : 0) + ","
                    + (entity.syncVelocity ? 1 : 0) + "," + (entity.isRemoved() ? 1 : 0) + ","
                    + nbt.buildResult().getShortOr("Health", (short)-1) + ","
                    + (entity instanceof net.minecraft.world.entity.vehicle.VehicleEntity v
                            ? Float.floatToIntBits(v.getDamage()) : 0) + ","
                    + (level.getBlockState(powder).is(Blocks.POWDER_SNOW) ? 1 : 0) + ","
                    + (level.getBlockState(pos).is(Blocks.POWDER_SNOW) ? 1 : 0) + "]");
            if (watchFlakes) snowFrames.add("[" + levelSeed(level) + "," + jsonStrings(level.snowflakes.take()) + "]");
            if (level.contactSounds != null) {
                soundFrames.add(level.contactSounds.toString());
                level.contactSounds.clear();
            }
            entity.syncVelocity = false;
        }
        String name = kind + "_" + BuiltInRegistries.BLOCK.getKey(block).getPath();
        name += suffix;
        out.write("{\"type\":\"contact\",\"name\":" + jsonString(name)
                + ",\"id\":" + entity.getId() + ",\"tag\":" + jsonString(tag.toString())
                + ",\"east\":" + (east == null ? 0 : Block.getId(east.defaultBlockState())) + ",\"damage\":" + initialDamage
                + ",\"block\":" + Block.getId(block.defaultBlockState())
                + ",\"soundframes\":[" + String.join(",", soundFrames) + "]"
                + ",\"snowframes\":[" + String.join(",", snowFrames) + "]"
                + ",\"frames\":[" + String.join(",", frames) + "]}\n");
    }

    /**
     * 区域效果云和小火球的存档往返：照字段把官方实体填满，`save`（带 `id`）→ `load` 到新实体 →
     * 再 `save`，两份都写出来；Bamboo 读第一份、再写，逐键比较。
     *
     * Save round trips for the area effect cloud and the small fireball: fill the vanilla
     * entity, `save` (with `id`), `load` into a fresh one and `save` again; Bamboo reads the
     * first save and writes it back, compared key by key.
     */
    private static int saveRoundTrips(Official official, Writer out) throws Exception {
        FakeLevel level = FakeLevel.create(official, 1L);
        int cases = 0;
        for (String name : List.of("area_effect_cloud_full", "area_effect_cloud_plain", "small_fireball", "wither_skull", "dragon_fireball",
                "blaze", "ghast", "fireball", "magma_cube_small", "magma_cube_big", "wither_skeleton", "zombified_piglin_angry", "zombified_piglin_baby",
                "hoglin", "hoglin_baby", "zoglin", "zoglin_baby", "piglin_full", "piglin_baby", "piglin_brute",
                "strider_saddled", "strider_baby", "shulker", "shulker_plain", "shulker_bullet",
                "end_crystal_full", "end_crystal_plain", "ender_dragon_holding", "ender_dragon_plain")) {
            net.minecraft.world.entity.Entity entity;
            if (name.startsWith("piglin_")) {
                entity = piglinForSave(level, name);
            } else if (name.startsWith("hoglin")) {
                // 疣猪兽：`IsImmuneToZombification`、`TimeInOverworld`、`CannotBeHunted` 三个键，
                // 加 `Animal` / `AgeableMob` 的年龄和求爱，和空的大脑记忆。
                // A hoglin: its three keys plus the `Animal` / `AgeableMob` age and love, and
                // the empty brain memories.
                var hoglin = EntityTypes.HOGLIN.create(level, EntitySpawnReason.COMMAND);
                hoglin.snapTo(1.5, 70.25, -3.5, 37.0F, 12.5F);
                hoglin.setHealth(23.5F);
                hoglin.setImmuneToZombification(true);
                hoglin.setTimeInOverworld(120);
                if (name.equals("hoglin_baby")) {
                    hoglin.setBaby(true);
                } else {
                    var tag = new net.minecraft.nbt.CompoundTag();
                    tag.putBoolean("CannotBeHunted", true);
                    tag.putInt("InLove", 37);
                    hoglin.load(net.minecraft.world.level.storage.TagValueInput.create(
                            net.minecraft.util.ProblemReporter.DISCARDING, official.registries,
                            mergeSave(official, hoglin, tag)));
                }
                entity = hoglin;
            } else if (name.startsWith("zoglin")) {
                // 僵尸疣猪兽只存 `IsBaby`；幼年的攻击力基础值是 0.5（属性里看得到）。
                // A zoglin saves only `IsBaby`; a baby's attack damage base is 0.5 (seen in
                // the attributes).
                var zoglin = EntityTypes.ZOGLIN.create(level, EntitySpawnReason.COMMAND);
                zoglin.snapTo(1.5, 70.25, -3.5, 37.0F, 12.5F);
                zoglin.setHealth(31.0F);
                zoglin.setBaby(name.equals("zoglin_baby"));
                zoglin.setPersistenceRequired();
                entity = zoglin;
            } else if (name.startsWith("strider_")) {
                // 炽足兽没有自己的存档字段：鞍走 `Mob` 的 `equipment` 和 `drop_chances`，
                // 幼年走 `AgeableMob` 的 `Age` / `ForcedAge` / `AgeLocked`，发抖和加速时长都不存。
                // Striders save nothing of their own: the saddle goes through `Mob`'s
                // `equipment` and `drop_chances`, the baby through `AgeableMob`'s `Age` /
                // `ForcedAge` / `AgeLocked`; shivering and the boost time are not saved.
                var strider = EntityTypes.STRIDER.create(level, EntitySpawnReason.COMMAND);
                strider.snapTo(1.5, 63.5, -3.5, 37.0F, 12.5F);
                strider.setHealth(13.5F);
                strider.setDeltaMovement(0.1, -0.2, 0.05);
                strider.setSuffocating(true);
                if (name.equals("strider_saddled")) {
                    strider.setItemSlot(net.minecraft.world.entity.EquipmentSlot.SADDLE, new ItemStack(Items.SADDLE));
                    strider.setGuaranteedDrop(net.minecraft.world.entity.EquipmentSlot.SADDLE);
                    strider.setPersistenceRequired();
                    strider.boost();
                } else {
                    strider.setAge(-1200);
                }
                entity = strider;
            } else if (name.equals("shulker") || name.equals("shulker_plain")) {
                // 潜影贝存 `AttachFace`（字节）、`Peek`、`Color`；关过一次壳的还带着「盖着」
                // 护甲修饰。位置在 `snapTo` 里钉到方块中心。
                // A shulker saves `AttachFace` (a byte), `Peek` and `Color`; one that has shut
                // once carries the covered armour modifier. `snapTo` pins it to the block centre.
                var shulker = EntityTypes.SHULKER.create(level, EntitySpawnReason.COMMAND);
                shulker.snapTo(1.3, 70.4, -3.6, 37.0F, 12.5F);
                shulker.setHealth(13.5F);
                shulker.setPersistenceRequired();
                if (name.equals("shulker")) {
                    var close = net.minecraft.world.entity.monster.Shulker.class.getDeclaredMethod(
                            "setRawPeekAmount", int.class);
                    close.setAccessible(true);
                    close.invoke(shulker, 0);
                    var tag = new net.minecraft.nbt.CompoundTag();
                    tag.putByte("AttachFace", (byte) 5);
                    tag.putByte("Peek", (byte) 30);
                    tag.putByte("Color", (byte) 4);
                    shulker.load(net.minecraft.world.level.storage.TagValueInput.create(
                            net.minecraft.util.ProblemReporter.DISCARDING, official.registries,
                            mergeSave(official, shulker, tag)));
                }
                entity = shulker;
            } else if (name.equals("shulker_bullet")) {
                // 潜影弹：`Projectile` 的键再加 `Target`、`Dir`、`Steps`、`TXD` / `TYD` / `TZD`。
                // The shulker bullet: the `Projectile` keys plus `Target`, `Dir`, `Steps` and
                // `TXD` / `TYD` / `TZD`.
                var bullet = new net.minecraft.world.entity.projectile.ShulkerBullet(
                        EntityTypes.SHULKER_BULLET, level);
                bullet.snapTo(1.5, 70.25, -3.5, 0.0F, 0.0F);
                bullet.setDeltaMovement(0.1, -0.05, 0.12);
                var tag = new net.minecraft.nbt.CompoundTag();
                tag.putInt("Steps", 30);
                tag.putDouble("TXD", 0.1);
                tag.putDouble("TYD", -0.05);
                tag.putDouble("TZD", 0.125);
                tag.putByte("Dir", (byte) 3);
                tag.putIntArray("Target", new int[] {0, 7, 0, 9});
                bullet.load(net.minecraft.world.level.storage.TagValueInput.create(
                        net.minecraft.util.ProblemReporter.DISCARDING, official.registries,
                        mergeSave(official, bullet, tag)));
                entity = bullet;
            } else if (name.equals("ghast")) {
                // 恶魂自己只存 `ExplosionPower`（字节）。
                // A ghast saves only its own `ExplosionPower` (a byte).
                var ghast = EntityTypes.GHAST.create(level, EntitySpawnReason.COMMAND);
                ghast.snapTo(1.5, 70.25, -3.5, 37.0F, 12.5F);
                ghast.setHealth(7.5F);
                var tag = new net.minecraft.nbt.CompoundTag();
                tag.putByte("ExplosionPower", (byte) 3);
                ghast.load(net.minecraft.world.level.storage.TagValueInput.create(
                        net.minecraft.util.ProblemReporter.DISCARDING, official.registries,
                        mergeSave(official, ghast, tag)));
                entity = ghast;
            } else if (name.equals("fireball")) {
                // 大火球：小火球的键再加 `ExplosionPower`；没有主人。
                // The large fireball: the small fireball's keys plus `ExplosionPower`, no owner.
                var fireball = new net.minecraft.world.entity.projectile.hurtingprojectile.LargeFireball(
                        EntityTypes.FIREBALL, level);
                fireball.snapTo(1.5, 70.25, -3.5, 0.0F, 0.0F);
                fireball.setDeltaMovement(0.3, -0.1, 0.2);
                fireball.accelerationPower = 0.05;
                var tag = new net.minecraft.nbt.CompoundTag();
                tag.putByte("ExplosionPower", (byte) 2);
                fireball.load(net.minecraft.world.level.storage.TagValueInput.create(
                        net.minecraft.util.ProblemReporter.DISCARDING, official.registries,
                        mergeSave(official, fireball, tag)));
                entity = fireball;
            } else if (name.equals("blaze")) {
                // 烈焰人没有自己的存档字段：只比 `Mob` / `LivingEntity` 的通用键。
                // Blazes save nothing of their own: only the `Mob` / `LivingEntity` keys.
                var blaze = EntityTypes.BLAZE.create(level, EntitySpawnReason.COMMAND);
                blaze.snapTo(1.5, 70.25, -3.5, 37.0F, 12.5F);
                blaze.setHealth(13.5F);
                blaze.setDeltaMovement(0.1, -0.2, 0.05);
                blaze.setPersistenceRequired();
                entity = blaze;
            } else if (name.startsWith("zombified_piglin_")) {
                // 僵尸猪灵：金剑、僵尸那一层的键，以及 `NeutralMob` 的 `anger_end_time` /
                // `angry_at`；幼年那只不生气，存档里没有这两个键。
                // Zombified piglins: the golden sword, the zombie-layer keys and the
                // `NeutralMob` `anger_end_time` / `angry_at`; the calm baby saves neither.
                var piglin = new net.minecraft.world.entity.monster.zombie.ZombifiedPiglin(
                        EntityTypes.ZOMBIFIED_PIGLIN, level);
                piglin.setItemSlot(net.minecraft.world.entity.EquipmentSlot.MAINHAND,
                        new ItemStack(Items.GOLDEN_SWORD));
                piglin.setPos(1.5, 70.25, -3.5);
                if (name.endsWith("_baby")) {
                    piglin.setBaby(true);
                } else {
                    piglin.setPersistentAngerEndTime(12345L);
                    piglin.setPersistentAngerTarget(
                            net.minecraft.world.entity.EntityReference.of(new UUID(21L, 22L)));
                    piglin.setHealth(9.5F);
                }
                entity = piglin;
            } else if (name.equals("wither_skeleton")) {
                // 凋灵骷髅：`finalizeSpawn` 给的石剑和攻击力 4，带凋零效果（它免疫，挂不上）和
                // 着火刻数（防火，存的是原值）。
                // A wither skeleton with the stone sword and attack 4 of `finalizeSpawn`.
                var skeleton = new net.minecraft.world.entity.monster.skeleton.WitherSkeleton(
                        EntityTypes.WITHER_SKELETON, level);
                skeleton.setItemSlot(net.minecraft.world.entity.EquipmentSlot.MAINHAND,
                        new ItemStack(Items.STONE_SWORD));
                skeleton.getAttribute(net.minecraft.world.entity.ai.attributes.Attributes.ATTACK_DAMAGE)
                        .setBaseValue(4.0);
                skeleton.setPos(1.5, 70.25, -3.5);
                skeleton.setHealth(13.5F);
                entity = skeleton;
            } else if (name.startsWith("magma_cube_")) {
                // 岩浆怪：`Size`、`wasOnGround`、护甲属性和 `AgeableMob` 的三个键。
                // Magma cubes: `Size`, `wasOnGround`, the armour attribute and the three
                // `AgeableMob` keys.
                var cube = new net.minecraft.world.entity.monster.cubemob.MagmaCube(EntityTypes.MAGMA_CUBE, level);
                cube.setSize(name.endsWith("_big") ? 4 : 1, true);
                cube.setPos(1.5, 70.25, -3.5);
                if (name.endsWith("_big")) {
                    cube.setHealth(7.5F);
                    java.lang.reflect.Field ground = net.minecraft.world.entity.monster.cubemob.AbstractCubeMob.class
                            .getDeclaredField("wasOnGround");
                    ground.setAccessible(true);
                    ground.setBoolean(cube, true);
                }
                entity = cube;
            } else if (name.startsWith("ender_dragon")) {
                // 末影龙：`DragonPhase`、`DragonDeathTime`、`sitting_damage_received` 加 `Mob` 的公共键。
                // 构造时的阶段是 `HOVERING`；龙战生成的是 `HOLDING_PATTERN`。
                // An ender dragon: its three keys plus the common `Mob` ones. A new
                // dragon hovers; the fight's dragon holds.
                var dragon = EntityTypes.ENDER_DRAGON.create(level, EntitySpawnReason.COMMAND);
                dragon.snapTo(1.5, 70.25, -3.5, 37.0F, 0.0F);
                if (name.equals("ender_dragon_holding")) {
                    dragon.getPhaseManager().setPhase(
                            net.minecraft.world.entity.boss.enderdragon.phases.EnderDragonPhase.HOLDING_PATTERN);
                    dragon.setHealth(150.5F);
                    var tag = new net.minecraft.nbt.CompoundTag();
                    tag.putInt("DragonDeathTime", 12);
                    tag.putFloat("sitting_damage_received", 3.5F);
                    dragon.load(net.minecraft.world.level.storage.TagValueInput.create(
                            net.minecraft.util.ProblemReporter.DISCARDING, official.registries,
                            mergeSave(official, dragon, tag)));
                }
                entity = dragon;
            } else if (name.startsWith("end_crystal")) {
                // 末影水晶：`beam_target`（有才写）、`ShowBottom`，`Invulnerable` 是公共键。
                // An end crystal: `beam_target` (when set), `ShowBottom`, and the common
                // `Invulnerable` key.
                var crystal = new net.minecraft.world.entity.boss.enderdragon.EndCrystal(level, 1.5, 70.0, -3.5);
                if (name.equals("end_crystal_full")) {
                    crystal.setBeamTarget(new BlockPos(3, -4, 5));
                    crystal.setShowBottom(false);
                    crystal.setPermanentlyInvulnerable(true);
                }
                entity = crystal;
            } else if (name.equals("wither_skull") || name.equals("dragon_fireball")) {
                entity = (name.equals("wither_skull") ? EntityTypes.WITHER_SKULL : EntityTypes.DRAGON_FIREBALL).create(level, EntitySpawnReason.COMMAND);
                var tag = new net.minecraft.nbt.CompoundTag();
                tag.putDouble("acceleration_power", 0.45);
                tag.putBoolean("dangerous", true);
                tag.putBoolean("LeftOwner", true);
                tag.putBoolean("HasBeenShot", true);
                entity.load(net.minecraft.world.level.storage.TagValueInput.create(
                        net.minecraft.util.ProblemReporter.DISCARDING, official.registries, tag));
            } else if (name.equals("small_fireball")) {
                var fireball = new net.minecraft.world.entity.projectile.hurtingprojectile.SmallFireball(
                        level, 1.5, 70.25, -3.5, new Vec3(0.3, -0.1, 0.2));
                fireball.setItem(new ItemStack(Items.FIRE_CHARGE));
                fireball.setOwner(null);
                entity = fireball;
            } else {
                var cloud = new net.minecraft.world.entity.AreaEffectCloud(level, 1.5, 70.25, -3.5);
                if (name.equals("area_effect_cloud_full")) {
                    cloud.setRadius(2.75F);
                    cloud.setRadiusOnUse(-0.5F);
                    cloud.setRadiusPerTick(-0.0125F);
                    cloud.setDuration(300);
                    cloud.setWaitTime(10);
                    cloud.setDurationOnUse(-7);
                    cloud.setPotionDurationScale(0.25F);
                    cloud.setPotionContents(new net.minecraft.world.item.alchemy.PotionContents(
                            java.util.Optional.of(net.minecraft.world.item.alchemy.Potions.POISON),
                            java.util.Optional.of(0x123456), List.of(new net.minecraft.world.effect.MobEffectInstance(
                                    net.minecraft.world.effect.MobEffects.SPEED, 200, 1)),
                            java.util.Optional.empty()));
                    cloud.setCustomParticle(net.minecraft.core.particles.ParticleTypes.FLAME);
                    var owner = EntityTypes.COW.create(level, EntitySpawnReason.COMMAND);
                    owner.setUUID(new UUID(5L, 6L));
                    cloud.setOwner(owner);
                    cloud.tickCount = 42;
                }
                entity = cloud;
            }
            entity.setUUID(new UUID(11L, 12L));
            entity.setYRot(37.0F);
            var output = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                    net.minecraft.util.ProblemReporter.DISCARDING, official.registries);
            entity.save(output);
            String nbt = output.buildResult().toString();
            var copy = entity.getType().create(level, EntitySpawnReason.LOAD);
            copy.load(net.minecraft.world.level.storage.TagValueInput.create(
                    net.minecraft.util.ProblemReporter.DISCARDING, official.registries, output.buildResult()));
            var again = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                    net.minecraft.util.ProblemReporter.DISCARDING, official.registries);
            copy.save(again);
            out.write("{\"type\":\"saveRoundTrip\",\"name\":" + jsonString(name)
                    + ",\"nbt\":" + jsonString(nbt)
                    + ",\"reloaded\":" + jsonString(again.buildResult().toString()) + "}\n");
            cases++;
        }
        return cases;
    }

    /**
     * 展示实体、交互实体、标记和坐垫：`/summon` 一样用同一份 NBT 读出实体（`loadEntityRecursive`
     * 再 `snapTo`），记下 `ServerEntity.sendPairingData` 和第一次 `sendChanges` 的包、`save` 的
     * NBT 和读回再存的 NBT；带 `merge` 的再照 `/data merge entity` 合并、`load`，记下下一次
     * `sendChanges` 的包。标记从不发给客户端，只比存档。
     *
     * <p>Displays, interactions, markers and cushions loaded from one NBT the way `/summon`
     * does: the pairing and first `sendChanges` packets, the save and the reloaded save, and
     * with `merge` the packets after a `/data merge entity`. Markers are never sent, so only
     * their saves are compared.
     */
    private static final String[][] DECOR_CASES = {
        {"text_display_plain", "minecraft:text_display", "{UUID:[I;1,2,3,4],text:\"Hello\"}", ""},
        {"text_display_full", "minecraft:text_display",
            "{UUID:[I;1,2,3,5],Rotation:[45.0f,30.0f],Glowing:1b,CustomName:\"Holo\",CustomNameVisible:1b,"
                + "Tags:[\"a\",\"b\"],data:{k:1},text:{text:\"Hi\",color:\"red\",bold:1b,extra:[\" there\"]},"
                + "line_width:120,background:123456,text_opacity:-2b,shadow:1b,see_through:1b,"
                + "default_background:1b,alignment:\"left\",billboard:\"center\",brightness:{block:12,sky:3},"
                + "view_range:2.5f,shadow_radius:1.5f,shadow_strength:0.5f,width:2.0f,height:1.0f,"
                + "glow_color_override:16711680,interpolation_duration:20,teleport_duration:70,start_interpolation:5,"
                + "transformation:{translation:[1.0f,2.0f,3.0f],left_rotation:{angle:1.5707964f,axis:[0.0f,1.0f,0.0f]},"
                + "scale:[2.0f,2.0f,2.0f],right_rotation:[0.0f,0.0f,0.6f,0.8f]}}",
            "{text:\"Bye\",line_width:50,alignment:\"right\"}"},
        {"text_display_bad_text", "minecraft:text_display", "{UUID:[I;1,2,3,6],text:{bogus:1b},alignment:\"middle\"}", ""},
        {"text_display_merge_unchanged_text", "minecraft:text_display",
            "{UUID:[I;1,2,3,7],text:\"Same\",interpolation_duration:4}", "{start_interpolation:0}"},
        {"block_display_interpolation_restart", "minecraft:block_display",
            "{UUID:[I;1,2,4,4],block_state:{id:\"minecraft:stone\"},start_interpolation:5,interpolation_duration:7,teleport_duration:4}",
            "{start_interpolation:5,interpolation_duration:12,teleport_duration:61,"
                + "transformation:{translation:[1.5f,-2.0f,0.25f],left_rotation:[0.0f,0.0f,0.0f,1.0f],"
                + "scale:[2.0f,1.0f,1.0f],right_rotation:[0.0f,0.0f,0.0f,1.0f]}}"},
        {"item_display_interpolation_reset", "minecraft:item_display",
            "{UUID:[I;1,2,5,4],item:{id:\"minecraft:apple\"},start_interpolation:-1,interpolation_duration:10,teleport_duration:60,"
                + "transformation:{translation:[1.0f,0.0f,0.0f],left_rotation:[0.0f,0.0f,0.0f,1.0f],"
                + "scale:[2.0f,1.0f,1.0f],right_rotation:[0.0f,0.0f,0.0f,1.0f]}}",
            "{start_interpolation:0,interpolation_duration:0,teleport_duration:-1,"
                + "transformation:{translation:[0.0f,0.0f,0.0f],scale:[1.0f,1.0f,1.0f]}}"},
        {"block_display", "minecraft:block_display",
            "{UUID:[I;1,2,4,1],block_state:{id:\"minecraft:oak_stairs\",properties:{facing:\"east\",half:\"top\"}},"
                + "transformation:{translation:[-0.5f,0.0f,-0.5f],left_rotation:[0.0f,0.0f,0.0f,1.0f],"
                + "scale:[1.0f,1.0f,1.0f],right_rotation:[0.0f,0.0f,0.0f,1.0f]},shadow_radius:0.25f}",
            "{block_state:{Name:\"minecraft:air\"},billboard:\"vertical\"}"},
        {"block_display_matrix", "minecraft:block_display",
            "{UUID:[I;1,2,4,3],block_state:{id:\"minecraft:stone\"},"
                + "transformation:[0.8f,-0.6f,0.3f,1.5f,0.6f,0.8f,-0.2f,2.0f,0.1f,0.4f,1.7f,-3.0f,0.0f,0.0f,0.0f,2.0f]}",
            "{transformation:[1.0f,2.0f,3.0f,0.5f,-2.0f,0.5f,1.0f,0.25f,0.0f,1.0f,-1.0f,4.0f,0.0f,0.0f,0.0f,1.0f]}"},
        {"item_display_flat_matrix", "minecraft:item_display",
            "{UUID:[I;1,2,5,3],item:{id:\"minecraft:apple\",count:1},"
                + "transformation:[0.0f,0.0f,0.0f,0.0f,0.0f,0.0f,1.0f,0.0f,0.0f,2.0f,0.0f,0.0f,0.0f,0.0f,0.0f,1.0f]}",
            "{transformation:[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}"},
        {"block_display_legacy_state", "minecraft:block_display",
            "{UUID:[I;1,2,4,2],block_state:{Name:\"minecraft:stone\"},brightness:{block:16,sky:3}}", ""},
        {"item_display", "minecraft:item_display",
            "{UUID:[I;1,2,5,1],item:{id:\"minecraft:diamond_sword\",count:1},item_display:\"head\",Silent:1b,NoGravity:1b,"
                + "Air:20s,TicksFrozen:7,HasVisualFire:1b,Invulnerable:1b,Fire:30s}",
            "{item:{id:\"minecraft:air\",count:1},item_display:\"none\",TicksFrozen:0}"},
        {"item_display_empty", "minecraft:item_display", "{UUID:[I;1,2,5,2]}", ""},
        {"interaction_full", "minecraft:interaction",
            "{UUID:[I;1,2,6,1],width:2.5f,height:0.5f,response:1b,attack:{player:[I;9,9,9,9],timestamp:12L},"
                + "interaction:{player:[I;8,8,8,8],timestamp:13L},CustomName:{text:\"Click\"}}",
            "{response:0b,width:1.0f}"},
        {"interaction_default", "minecraft:interaction", "{UUID:[I;1,2,6,2]}", ""},
        {"marker", "minecraft:marker", "{UUID:[I;1,2,7,1],data:{foo:\"bar\",n:[1,2]},Tags:[\"m\"]}", ""},
        {"mannequin_default", "minecraft:mannequin", "{UUID:[I;1,2,10,1]}", ""},
        {"mannequin_hidden", "minecraft:mannequin",
            "{UUID:[I;1,2,10,3],profile:{id:[I;4,3,2,1],name:'Test',properties:[{name:'textures',value:'abc'}]},hidden_layers:['cape','jacket','left_sleeve','right_sleeve','left_pants_leg','right_pants_leg','hat'],pose:'swimming',hide_description:true}", ""},
        {"mannequin_profile", "minecraft:mannequin",
            "{UUID:[I;1,2,10,2],profile:{name:'SkinOwner'},hidden_layers:['hat','cape'],main_hand:'left',pose:'crouching',description:{text:'Figurine',bold:true},immovable:true}",
            "{profile:{},hidden_layers:[],main_hand:'right',pose:'standing',hide_description:true,immovable:false}"},
        {"giant", "minecraft:giant", "{UUID:[I;1,2,9,1],Health:75f,Rotation:[90f,0f]}", ""},
        // 读档时的 `setSize` / `setPhantomSize` / `setVariant` 走 `getAttribute(...).setBaseValue`：
        // 懒创建的实例写进存档，可同步的那几条随配对和第一次 `sendChanges` 发出。岩浆怪的护甲用
        // 夹取前的大小乘 3，负数、超大和 `Size + 1` 溢出的大小各一例。
        // `setSize` / `setPhantomSize` / `setVariant` on load go through
        // `getAttribute(...).setBaseValue`: the lazily created instances are saved and the
        // syncable ones go out with the pairing and the first `sendChanges`. A magma cube's armour
        // is three times the unclamped size, so one negative, one oversized and one case
        // where `Size + 1` overflows.
        // 大小 1 的血量上限是 1：给 0.5 血，避开「血量正好 1 时配对多发一条 Health」那条已知差异。
        // Size 1 has 1 max health: 0.5 health sidesteps the known extra pairing `Health` at
        // exactly 1.
        {"slime_size", "minecraft:slime", "{UUID:[I;1,2,11,1],Size:2}", ""},
        {"slime_size_default", "minecraft:slime", "{UUID:[I;1,2,11,2],Health:0.5f}", ""},
        {"magma_cube_size", "minecraft:magma_cube", "{UUID:[I;1,2,11,3],Size:3}", ""},
        {"magma_cube_negative_size", "minecraft:magma_cube", "{UUID:[I;1,2,11,4],Size:-4,Health:0.5f}", ""},
        {"magma_cube_oversized", "minecraft:magma_cube", "{UUID:[I;1,2,11,5],Size:200}", ""},
        {"magma_cube_wrapped_size", "minecraft:magma_cube",
            "{UUID:[I;1,2,11,10],Size:2147483647,Health:0.5f}", ""},
        {"phantom_size", "minecraft:phantom", "{UUID:[I;1,2,11,6],size:5}", ""},
        {"phantom_size_default", "minecraft:phantom", "{UUID:[I;1,2,11,7]}", ""},
        {"rabbit_killer", "minecraft:rabbit", "{UUID:[I;1,2,11,8],RabbitType:99}", ""},
        {"sulfur_cube_size", "minecraft:sulfur_cube", "{UUID:[I;1,2,11,9],Size:1}", ""},
        {"cushion_summoned", "minecraft:cushion",
            "{UUID:[I;1,2,8,1],color:\"red\",CustomName:\"Seat\",Rotation:[90.0f,0.0f]}", "{color:\"lime\"}"},
    };

    private static int decorEntities(Official official, Writer out) throws Exception {
        int cases = 0;
        var reporter = net.minecraft.util.ProblemReporter.DISCARDING;
        for (String[] spec : DECOR_CASES) {
            String name = spec[0];
            FakeLevel level = FakeLevel.create(official, 1L);
            level.nextId = FIRST_ITEM_ID;
            level.firstId = FIRST_ITEM_ID;
            level.blocks.put(BlockPos.asLong(0, 63, 0), Blocks.STONE.defaultBlockState());
            net.minecraft.nbt.CompoundTag tag = net.minecraft.nbt.TagParser.parseCompoundFully(spec[2]);
            tag.putString("id", spec[1]);
            Entity entity = EntityType.loadEntityRecursive(
                    tag,
                    level,
                    new net.minecraft.world.entity.EntitySpawnRequest(EntitySpawnReason.COMMAND, false),
                    loaded -> {
                        loaded.snapTo(0.5, 64.0, 0.5, loaded.getYRot(), loaded.getXRot());
                        return loaded;
                    });
            if (entity == null) {
                throw new IllegalStateException(name + ": did not load");
            }
            entity.setId(FIRST_ITEM_ID);
            DecorPackets packets = new DecorPackets(official.registries);
            List<String> pairing = List.of();
            List<String> first = List.of();
            List<String> merged = List.of();
            net.minecraft.server.level.ServerEntity tracker = null;
            if (!(entity instanceof net.minecraft.world.entity.Marker)) {
                tracker = new net.minecraft.server.level.ServerEntity(level, entity,
                        entity.getType().hasUpdateInterval()
                                ? net.minecraft.world.entity.UpdateInterval.periodic(entity.getType().updateInterval())
                                : net.minecraft.world.entity.UpdateInterval.NEVER,
                        entity.getType().trackDeltas(), packets);
                tracker.sendPairingData(null, packets::add);
                pairing = packets.take();
                tracker.sendChanges();
                first = packets.take();
            }
            var output = net.minecraft.world.level.storage.TagValueOutput.createWithContext(reporter, official.registries);
            entity.save(output);
            String nbt = output.buildResult().toString();
            Entity copy = entity.getType().create(level, EntitySpawnReason.LOAD);
            copy.load(net.minecraft.world.level.storage.TagValueInput.create(reporter, official.registries, output.buildResult()));
            var again = net.minecraft.world.level.storage.TagValueOutput.createWithContext(reporter, official.registries);
            copy.save(again);
            String mergedNbt = "";
            if (!spec[3].isEmpty()) {
                // `DataCommands` 的 `merge`：`EntityDataAccessor.getData` 的 `saveWithoutId`，合并补丁，
                // `setData` 里 `load` 再把 UUID 设回去。
                // `/data merge`: `saveWithoutId`, merge the patch, then `setData` loads it and
                // restores the UUID.
                var current = net.minecraft.world.level.storage.TagValueOutput.createWithContext(reporter, official.registries);
                entity.saveWithoutId(current);
                net.minecraft.nbt.CompoundTag data = current.buildResult();
                net.minecraft.nbt.CompoundTag patched = data.copy().merge(net.minecraft.nbt.TagParser.parseCompoundFully(spec[3]));
                UUID uuid = entity.getUUID();
                entity.load(net.minecraft.world.level.storage.TagValueInput.create(reporter, official.registries, patched));
                entity.setUUID(uuid);
                if (tracker != null) {
                    tracker.sendChanges();
                    merged = packets.take();
                }
                var after = net.minecraft.world.level.storage.TagValueOutput.createWithContext(reporter, official.registries);
                entity.save(after);
                mergedNbt = after.buildResult().toString();
            }
            out.write("{\"type\":\"decor\",\"name\":" + jsonString(name)
                    + ",\"entityType\":" + jsonString(spec[1])
                    + ",\"summon\":" + jsonString(spec[2])
                    + ",\"merge\":" + jsonString(spec[3])
                    + ",\"id\":" + FIRST_ITEM_ID
                    + ",\"pairing\":" + jsonStrings(pairing)
                    + ",\"first\":" + jsonStrings(first)
                    + ",\"merged\":" + jsonStrings(merged)
                    + ",\"nbt\":" + jsonString(nbt)
                    + ",\"reloaded\":" + jsonString(again.buildResult().toString())
                    + ",\"mergedNbt\":" + jsonString(mergedNbt) + "}\n");
            cases++;
        }
        return cases;
    }

    /**
     * 坐垫的四个场景：放置（再放、侧面、被埋、堆肥桶里）、支撑方块被挖后第 101 刻掉落、
     * 生存 / 创造玩家打掉、坐上去（占着、站起来、潜行、再坐）。每步记下交互结果、场上的坐垫、
     * 新掉出的物品、音效、乘客数、玩家没在骑时的位置和手里的数量。
     *
     * <p>The four cushion scenes: placing (again, on a side, buried, in a composter), the
     * support mined and the drop on tick 101, punched by survival / creative players, and
     * sitting (occupied, standing up, sneaking, sitting again). Every step records the result,
     * the cushions, new drops, sounds, passengers, the player when not riding and the held count.
     */
    private static int cushionScenes(Official official, Writer out) throws Exception {
        int cases = 0;
        for (String name : List.of("cushion_place", "cushion_support_mined", "cushion_punched", "cushion_sit")) {
            FakeLevel level = FakeLevel.create(official, 1L);
            level.nextId = FIRST_ITEM_ID;
            level.firstId = FIRST_ITEM_ID;
            level.sounds = new ArrayList<>();
            level.blocks.put(BlockPos.asLong(0, 63, 0), Blocks.STONE.defaultBlockState());
            level.blocks.put(BlockPos.asLong(2, 63, 0), Blocks.STONE.defaultBlockState());
            level.blocks.put(BlockPos.asLong(2, 64, 0), Blocks.STONE.defaultBlockState());
            level.blocks.put(BlockPos.asLong(4, 63, 0), Blocks.COMPOSTER.defaultBlockState());
            CushionPlayer player = new CushionPlayer(level,
                    new com.mojang.authlib.GameProfile(new UUID(1L, 9L), "CushionOracle"));
            player.setPos(0.5, 64.0, 3.5);
            player.setYRot(170.0F);
            ItemStack stack = new ItemStack(Items.CUSHION.pick(net.minecraft.world.item.DyeColor.RED), 3);
            stack.set(net.minecraft.core.component.DataComponents.CUSTOM_NAME, Component.literal("Seat"));
            player.setItemInHand(InteractionHand.MAIN_HAND, stack);
            List<String> steps = new ArrayList<>();
            Vec3 top = new Vec3(0.3, 64.0, 0.7);
            switch (name) {
                case "cushion_place" -> {
                    steps.add(cushionStep(level, player, "place", place(player, new BlockPos(0, 63, 0), Direction.UP, top)));
                    steps.add(cushionStep(level, player, "place_again", place(player, new BlockPos(0, 63, 0), Direction.UP, top)));
                    steps.add(cushionStep(level, player, "place_side",
                            place(player, new BlockPos(2, 63, 0), Direction.NORTH, new Vec3(2.5, 63.5, 0.0))));
                    steps.add(cushionStep(level, player, "place_buried",
                            place(player, new BlockPos(2, 63, 0), Direction.UP, new Vec3(2.5, 64.0, 0.5))));
                    // 站到堆肥桶正上方往下点：视线穿过桶口落到桶底。
                    // Stand right above the composter and click down through its mouth.
                    player.setPos(4.5, 65.0, 0.5);
                    steps.add(cushionStep(level, player, "place_composter",
                            place(player, new BlockPos(4, 63, 0), Direction.UP, new Vec3(4.5, 63.125, 0.5))));
                }
                case "cushion_support_mined" -> {
                    steps.add(cushionStep(level, player, "place", place(player, new BlockPos(0, 63, 0), Direction.UP, top)));
                    level.blocks.put(BlockPos.asLong(0, 63, 0), Blocks.AIR.defaultBlockState());
                    for (int tick = 1; tick <= 105; tick++) {
                        for (Entity entity : List.copyOf(level.tracked)) {
                            if (!entity.isRemoved()) {
                                entity.tickCount++;
                                entity.tick();
                            }
                        }
                        steps.add(cushionStep(level, player, "tick " + tick, null));
                    }
                }
                case "cushion_punched" -> {
                    steps.add(cushionStep(level, player, "place", place(player, new BlockPos(0, 63, 0), Direction.UP, top)));
                    firstCushion(level).skipAttackInteraction(player);
                    steps.add(cushionStep(level, player, "punch", null));
                    steps.add(cushionStep(level, player, "place_creative",
                            place(player, new BlockPos(0, 63, 0), Direction.UP, top)));
                    player.mode = net.minecraft.world.level.GameType.CREATIVE;
                    player.getAbilities().instabuild = true;
                    firstCushion(level).skipAttackInteraction(player);
                    steps.add(cushionStep(level, player, "punch_creative", null));
                }
                case "cushion_sit" -> {
                    steps.add(cushionStep(level, player, "place", place(player, new BlockPos(0, 63, 0), Direction.UP, top)));
                    var cushion = firstCushion(level);
                    steps.add(cushionStep(level, player, "sit", cushion.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO)));
                    steps.add(cushionStep(level, player, "sit_occupied",
                            cushion.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO)));
                    player.stopRiding();
                    steps.add(cushionStep(level, player, "stand", null));
                    player.setShiftKeyDown(true);
                    steps.add(cushionStep(level, player, "sit_sneaking",
                            cushion.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO)));
                    player.setShiftKeyDown(false);
                    steps.add(cushionStep(level, player, "sit_again",
                            cushion.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO)));
                }
                default -> throw new IllegalStateException(name);
            }
            out.write("{\"type\":\"cushionScene\",\"name\":" + jsonString(name) + ",\"steps\":[" + String.join(",", steps) + "]}\n");
            cases++;
        }
        return cases;
    }

    private static net.minecraft.world.InteractionResult place(CushionPlayer player, BlockPos pos, Direction face, Vec3 at) {
        var hit = new net.minecraft.world.phys.BlockHitResult(at, face, pos, false);
        var context = new net.minecraft.world.item.context.UseOnContext(player, InteractionHand.MAIN_HAND, hit);
        return player.getItemInHand(InteractionHand.MAIN_HAND).useOn(context);
    }

    private static net.minecraft.world.entity.decoration.Cushion firstCushion(FakeLevel level) {
        for (Entity entity : level.tracked) {
            if (entity instanceof net.minecraft.world.entity.decoration.Cushion cushion && !cushion.isRemoved()) {
                return cushion;
            }
        }
        throw new IllegalStateException("no cushion");
    }

    private static String cushionStep(FakeLevel level, CushionPlayer player, String label,
            net.minecraft.world.InteractionResult result) {
        List<Entity> fresh = new ArrayList<>(level.fresh);
        level.fresh.clear();
        for (Entity entity : fresh) {
            if (entity instanceof net.minecraft.world.entity.decoration.Cushion) {
                level.tracked.add(entity);
            }
        }
        String resultName;
        if (result == null) {
            resultName = "";
        } else if (result instanceof net.minecraft.world.InteractionResult.Success success) {
            resultName = switch (success.swingSource()) {
                case PREDICTED -> "success";
                case SERVER_ONLY -> "success_server";
                case NONE -> "consume";
            };
        } else if (result instanceof net.minecraft.world.InteractionResult.Fail) {
            resultName = "fail";
        } else {
            resultName = "pass";
        }
        StringBuilder line = new StringBuilder("{\"label\":").append(jsonString(label))
                .append(",\"result\":\"").append(resultName).append("\",\"cushions\":[");
        int passengers = -1;
        boolean first = true;
        for (Entity entity : level.tracked) {
            if (!(entity instanceof net.minecraft.world.entity.decoration.Cushion cushion) || cushion.isRemoved()) {
                continue;
            }
            if (passengers < 0) {
                passengers = cushion.getPassengers().size();
            }
            if (!first) {
                line.append(',');
            }
            first = false;
            line.append('[').append(Double.doubleToRawLongBits(cushion.getX()))
                    .append(',').append(Double.doubleToRawLongBits(cushion.getY()))
                    .append(',').append(Double.doubleToRawLongBits(cushion.getZ()))
                    .append(',').append(Float.floatToRawIntBits(cushion.getYRot()))
                    .append(',').append(cushion.getColor().getId())
                    .append(',').append(cushion.getPos().getX())
                    .append(',').append(cushion.getPos().getY())
                    .append(',').append(cushion.getPos().getZ()).append(']');
        }
        line.append("],\"items\":[");
        first = true;
        var componentCodec = net.minecraft.network.chat.ComponentSerialization.CODEC;
        for (Entity entity : fresh) {
            if (!(entity instanceof ItemEntity item)) {
                continue;
            }
            if (!first) {
                line.append(',');
            }
            first = false;
            var stack = item.getItem();
            var customName = stack.get(net.minecraft.core.component.DataComponents.CUSTOM_NAME);
            String name = customName == null ? ""
                    : componentCodec.encodeStart(net.minecraft.nbt.NbtOps.INSTANCE, customName).getOrThrow().toString();
            line.append('[').append(BuiltInRegistries.ITEM.getId(stack.getItem()))
                    .append(',').append(stack.getCount())
                    .append(',').append(jsonString(name))
                    .append(",[").append(Double.doubleToRawLongBits(item.getX()))
                    .append(',').append(Double.doubleToRawLongBits(item.getY()))
                    .append(',').append(Double.doubleToRawLongBits(item.getZ())).append("]]");
        }
        line.append("],\"sounds\":").append(jsonStrings(level.sounds));
        level.sounds.clear();
        line.append(",\"passengers\":").append(Math.max(passengers, 0));
        line.append(",\"player\":[");
        if (!player.isPassenger()) {
            line.append(Double.doubleToRawLongBits(player.getX())).append(',')
                    .append(Double.doubleToRawLongBits(player.getY())).append(',')
                    .append(Double.doubleToRawLongBits(player.getZ()));
        }
        line.append("],\"held\":").append(player.getItemInHand(InteractionHand.MAIN_HAND).getCount()).append('}');
        // 移除了的实体在真实世界里不再被 `getEntitiesOfClass` 看到。
        // Removed entities are no longer seen by `getEntitiesOfClass` in a real level.
        level.tracked.removeIf(Entity::isRemoved);
        return line.toString();
    }

    /** 坐垫场景里的玩家：只是一个 `Player`，不接网络。 */
    private static final class CushionPlayer extends Player {
        net.minecraft.world.level.GameType mode = net.minecraft.world.level.GameType.SURVIVAL;
        private final com.mojang.authlib.GameProfile profile;

        CushionPlayer(Level level, com.mojang.authlib.GameProfile profile) {
            super(level, profile);
            this.profile = profile;
        }

        @Override
        public net.minecraft.world.level.GameType gameMode() {
            return mode;
        }

        @Override
        public net.minecraft.world.item.component.ResolvableProfile getProfile() {
            return net.minecraft.world.item.component.ResolvableProfile.createResolved(profile);
        }

        @Override
        public net.minecraft.world.entity.HumanoidArm getMainArm() {
            return net.minecraft.world.entity.HumanoidArm.RIGHT;
        }
    }

    private static String jsonStrings(List<String> values) {
        StringBuilder out = new StringBuilder("[");
        for (int i = 0; i < values.size(); i++) {
            if (i > 0) {
                out.append(',');
            }
            out.append(jsonString(values.get(i)));
        }
        return out.append(']').toString();
    }

    /** 把 `ServerEntity` 发出的包按 `StreamCodec` 写成「包 ID 的 VarInt + 包体」的 base64。 */
    private static final class DecorPackets implements net.minecraft.server.level.ServerEntity.Synchronizer {
        private final net.minecraft.network.ProtocolInfo<net.minecraft.network.protocol.game.ClientGamePacketListener> protocol;
        private final RegistryAccess registries;
        private final List<String> collected = new ArrayList<>();
        private boolean attributesAndLinks;

        DecorPackets(RegistryAccess registries) {
            this.registries = registries;
            this.protocol = net.minecraft.network.protocol.game.GameProtocols.CLIENTBOUND_TEMPLATE.bind(
                    net.minecraft.network.RegistryFriendlyByteBuf.decorator(registries));
        }

        void add(net.minecraft.network.protocol.Packet<? super net.minecraft.network.protocol.game.ClientGamePacketListener> packet) {
            if (packet instanceof net.minecraft.network.protocol.game.ClientboundBundlePacket bundle) {
                protocol.bundlerInfo().unbundlePacket(bundle, this::encode);
            } else {
                encode(packet);
            }
        }

        @SuppressWarnings("unchecked")
        private void encode(net.minecraft.network.protocol.Packet<?> packet) {
            if (attributesAndLinks
                    && !(packet instanceof net.minecraft.network.protocol.game.ClientboundUpdateAttributesPacket)
                    && !(packet instanceof net.minecraft.network.protocol.game.ClientboundSetEntityLinkPacket)
                    && !(packet instanceof net.minecraft.network.protocol.game.ClientboundSetPassengersPacket)) return;
            var buffer = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.buffer(), registries);
            protocol.codec().encode(buffer, (net.minecraft.network.protocol.Packet<? super
                    net.minecraft.network.protocol.game.ClientGamePacketListener>) packet);
            byte[] body = new byte[buffer.readableBytes()];
            buffer.readBytes(body);
            collected.add(java.util.Base64.getEncoder().encodeToString(body));
        }

        List<String> take() {
            List<String> out = new ArrayList<>(collected);
            collected.clear();
            return out;
        }

        @Override
        public void sendToTrackingPlayers(net.minecraft.network.protocol.Packet<? super net.minecraft.network.protocol.game.ClientGamePacketListener> packet) {
            add(packet);
        }

        @Override
        public void sendToTrackingPlayersAndSelf(net.minecraft.network.protocol.Packet<? super net.minecraft.network.protocol.game.ClientGamePacketListener> packet) {
            add(packet);
        }

        @Override
        public void sendToTrackingPlayersFiltered(
                net.minecraft.network.protocol.Packet<? super net.minecraft.network.protocol.game.ClientGamePacketListener> packet,
                java.util.function.Predicate<net.minecraft.server.level.ServerPlayer> filter) {
            add(packet);
        }
    }

    /**
     * 猪灵 / 蛮兵的存档用例：`IsImmuneToZombification`、`TimeInOverworld`，猪灵的 `IsBaby`、
     * `CannotHunt`、背包，以及进存档的大脑记忆（`admiring_item`、`angry_at`、`hunted_recently`、
     * `universal_anger`、`admiring_disabled`，蛮兵的 `home`），带过期时间。
     *
     * <p>Piglin / brute save cases: `IsImmuneToZombification`, `TimeInOverworld`, the piglin's
     * `IsBaby`, `CannotHunt` and inventory, and the saved brain memories with their expiry.
     */
    private static net.minecraft.world.entity.Entity piglinForSave(FakeLevel level, String name)
            throws Exception {
        if (name.equals("piglin_brute")) {
            var brute = new net.minecraft.world.entity.monster.piglin.PiglinBrute(EntityTypes.PIGLIN_BRUTE, level);
            brute.setItemSlot(net.minecraft.world.entity.EquipmentSlot.MAINHAND, new ItemStack(Items.GOLDEN_AXE));
            brute.setPos(1.5, 70.25, -3.5);
            brute.setHealth(31.5F);
            brute.setTimeInOverworld(17);
            brute.getBrain().setMemory(net.minecraft.world.entity.ai.memory.MemoryModuleType.HOME,
                    net.minecraft.core.GlobalPos.of(net.minecraft.world.level.Level.NETHER, new BlockPos(3, 70, -4)));
            brute.getBrain().setMemoryWithExpiry(net.minecraft.world.entity.ai.memory.MemoryModuleType.ANGRY_AT,
                    new UUID(21L, 22L), 480L);
            return brute;
        }
        var piglin = new net.minecraft.world.entity.monster.piglin.Piglin(EntityTypes.PIGLIN, level);
        piglin.setPos(1.5, 70.25, -3.5);
        if (name.equals("piglin_baby")) {
            piglin.setBaby(true);
            return piglin;
        }
        piglin.setItemSlot(net.minecraft.world.entity.EquipmentSlot.MAINHAND, new ItemStack(Items.CROSSBOW));
        piglin.setItemSlot(net.minecraft.world.entity.EquipmentSlot.OFFHAND, new ItemStack(Items.GOLD_INGOT));
        piglin.setItemSlot(net.minecraft.world.entity.EquipmentSlot.HEAD, new ItemStack(Items.GOLDEN_HELMET));
        piglin.setImmuneToZombification(true);
        piglin.setTimeInOverworld(42);
        java.lang.reflect.Method cannotHunt = net.minecraft.world.entity.monster.piglin.Piglin.class
                .getDeclaredMethod("setCannotHunt", boolean.class);
        cannotHunt.setAccessible(true);
        cannotHunt.invoke(piglin, true);
        piglin.getInventory().addItem(new ItemStack(Items.GOLD_NUGGET, 9));
        piglin.getInventory().addItem(new ItemStack(Items.IRON_SWORD));
        piglin.setHealth(11.0F);
        var brain = piglin.getBrain();
        brain.setMemoryWithExpiry(net.minecraft.world.entity.ai.memory.MemoryModuleType.ADMIRING_ITEM, true, 77L);
        brain.setMemoryWithExpiry(net.minecraft.world.entity.ai.memory.MemoryModuleType.ANGRY_AT,
                new UUID(21L, 22L), 512L);
        brain.setMemoryWithExpiry(net.minecraft.world.entity.ai.memory.MemoryModuleType.HUNTED_RECENTLY, true, 1500L);
        brain.setMemoryWithExpiry(net.minecraft.world.entity.ai.memory.MemoryModuleType.UNIVERSAL_ANGER, true, 300L);
        brain.setMemoryWithExpiry(net.minecraft.world.entity.ai.memory.MemoryModuleType.ADMIRING_DISABLED, true, 90L);
        // 不进存档的记忆：存档里不该出现。
        // A memory without a codec: it must not appear in the save.
        brain.setMemoryWithExpiry(net.minecraft.world.entity.ai.memory.MemoryModuleType.ATE_RECENTLY, true, 200L);
        return piglin;
    }

    /** 实体当前的存档再盖上几个键，给 `load` 用（只为设私有字段）。 */
    private static net.minecraft.nbt.CompoundTag mergeSave(Official official,
            net.minecraft.world.entity.Entity entity, net.minecraft.nbt.CompoundTag extra) {
        var output = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                net.minecraft.util.ProblemReporter.DISCARDING, official.registries);
        entity.saveWithoutId(output);
        var tag = output.buildResult();
        tag.merge(extra);
        return tag;
    }

    private static int sandOnStone(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        blocks.put(BlockPos.asLong(0, 70, 0), Blocks.SAND.defaultBlockState());
        play(official, out, "sand_on_stone", "falling", Blocks.SAND.defaultBlockState(), 0, 70, 0, blocks, 1L, 1L, null, null, 40);
        return 1;
    }

    private static int sandOnTorch(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        blocks.put(BlockPos.asLong(0, 65, 0), Blocks.TORCH.defaultBlockState());
        blocks.put(BlockPos.asLong(0, 69, 0), Blocks.SAND.defaultBlockState());
        play(official, out, "sand_on_torch", "falling", Blocks.SAND.defaultBlockState(), 0, 69, 0, blocks, 1L, 1L, null, null, 40);
        return 1;
    }

    private static int concreteIntoWater(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.WATER.defaultBlockState());
        blocks.put(BlockPos.asLong(0, 68, 0), Blocks.CONCRETE_POWDER.white().defaultBlockState());
        play(
                official,
                out,
                "concrete_into_water",
                "falling",
                Blocks.CONCRETE_POWDER.white().defaultBlockState(),
                0,
                68,
                0,
                blocks,
                1L,
                1L,
                null,
                null,
                40);
        return 1;
    }

    private static int dripstoneTip(Official official, Writer out) throws Exception {
        BlockState tip = Blocks.POINTED_DRIPSTONE
                .defaultBlockState()
                .setValue(SpeleothemBlock.TIP_DIRECTION, Direction.DOWN)
                .setValue(SpeleothemBlock.THICKNESS, SpeleothemThickness.TIP);
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        blocks.put(BlockPos.asLong(0, 70, 0), tip);
        play(official, out, "dripstone_tip", "falling", tip, 0, 70, 0, blocks, 1L, 1L, null, null, 40);
        return 1;
    }

    private static int anvilCrack(Official official, Writer out) throws Exception {
        long seed = crackingSeed(official);
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        blocks.put(BlockPos.asLong(0, 80, 0), Blocks.ANVIL.defaultBlockState());
        play(
                official,
                out,
                "anvil_crack",
                "falling",
                Blocks.ANVIL.defaultBlockState(),
                0,
                80,
                0,
                blocks,
                1L,
                seed,
                new float[] {2.0F, 40.0F},
                null,
                80);
        return 1;
    }

    /** 找一颗会把铁砧摔裂的实体随机种子。找不到就用 1，两边仍然要一致。 */
    private static long crackingSeed(Official official) {
        for (long seed = 1; seed <= 64; seed++) {
            Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
            blocks.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
            blocks.put(BlockPos.asLong(0, 80, 0), Blocks.ANVIL.defaultBlockState());
            try {
                Scene scene = Scene.start(
                        official, "falling", Blocks.ANVIL.defaultBlockState(), 0, 80, 0, blocks, 1L, seed, new float[] {2.0F, 40.0F}, null, 1);
                for (int tick = 0; tick < 80 && !scene.active.isEmpty(); tick++) {
                    scene.tick();
                }
                BlockState landed = scene.level.getBlockState(new BlockPos(0, 65, 0));
                if (landed.is(Blocks.CHIPPED_ANVIL)) {
                    return seed;
                }
            } catch (RuntimeException ignored) {
                return 1L;
            }
        }
        return 1L;
    }

    /** 下落方块在放不回去、掉出世界和超过 600 刻时生成的物品，以及 `entity_drops` 关掉之后的样子。 */
    private static int fallingDrops(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> torch = new Long2ObjectOpenHashMap<>();
        torch.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        torch.put(BlockPos.asLong(0, 65, 0), Blocks.TORCH.defaultBlockState());
        torch.put(BlockPos.asLong(0, 69, 0), Blocks.SAND.defaultBlockState());
        torch.put(BlockPos.asLong(0, 70, 0), Blocks.GLASS.defaultBlockState());
        playDrop(official, out, "falling_on_torch", Blocks.SAND.defaultBlockState(), 0, 69, 0, torch, true, 12);
        playDrop(official, out, "falling_on_torch_no_drops", Blocks.SAND.defaultBlockState(), 0, 69, 0, torch, false, 12);

        Long2ObjectOpenHashMap<BlockState> anvil = new Long2ObjectOpenHashMap<>();
        anvil.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        anvil.put(BlockPos.asLong(0, 65, 0), Blocks.TORCH.defaultBlockState());
        anvil.put(BlockPos.asLong(0, 69, 0), Blocks.ANVIL.defaultBlockState());
        anvil.put(BlockPos.asLong(0, 70, 0), Blocks.GLASS.defaultBlockState());
        playDrop(official, out, "falling_anvil_on_torch", Blocks.ANVIL.defaultBlockState(), 0, 69, 0, anvil, true, 12);

        Long2ObjectOpenHashMap<BlockState> voidFall = new Long2ObjectOpenHashMap<>();
        voidFall.put(BlockPos.asLong(0, -60, 0), Blocks.SAND.defaultBlockState());
        playDrop(official, out, "falling_out_of_world", Blocks.SAND.defaultBlockState(), 0, -60, 0, voidFall, true, 20);
        playDrop(official, out, "falling_out_of_world_no_drops", Blocks.SAND.defaultBlockState(), 0, -60, 0, voidFall, false, 20);

        Long2ObjectOpenHashMap<BlockState> high = new Long2ObjectOpenHashMap<>();
        high.put(BlockPos.asLong(0, 300, 0), Blocks.SAND.defaultBlockState());
        playDrop(official, out, "falling_timeout", Blocks.SAND.defaultBlockState(), 0, 300, 0, high, true, 20);
        return 6;
    }

    private static void playDrop(
            Official official,
            Writer out,
            String name,
            BlockState state,
            int x,
            int y,
            int z,
            Long2ObjectOpenHashMap<BlockState> blocks,
            boolean entityDrops,
            int ticks)
            throws Exception {
        official.gameRules.set(GameRules.ENTITY_DROPS, entityDrops, null);
        try {
            // 下落方块和它掉出来的物品都从同一个 ID 起，Bamboo 那边也用这个起点。
            // The falling block and its item start at the same id on both sides.
            Scene scene = Scene.start(official, "falling", state, x, y, z, blocks, 1L, 1L, null, null, FIRST_ITEM_ID);
            scene.fallingDrops = true;
            // 超时题直接把 `time` 挪到边界前，省掉几百行一样的下落快照。
            if (name.startsWith("falling_out_of_world") || name.equals("falling_timeout")) {
                // 从 590 开始，几拍之后就能看到超时那一支；两边都写进题目。
                // Starting at 590 exposes the timeout branch after a few ticks on both sides.
                ((FallingBlockEntity) scene.active.get(0)).time = 590;
            }
            StringBuilder steps = new StringBuilder();
            steps.append('[');
            scene.writeStep(steps);
            for (int tick = 0; tick < ticks; tick++) {
                steps.append(',');
                scene.tick();
                scene.writeStep(steps);
            }
            steps.append(']');
            out.write("{\"type\":\"case\",\"name\":\"");
            out.write(name);
            out.write("\",\"kind\":\"falling\",\"state\":");
            out.write(Integer.toString(Block.getId(state)));
            out.write(",\"x\":");
            out.write(Integer.toString(x));
            out.write(",\"y\":");
            out.write(Integer.toString(y));
            out.write(",\"z\":");
            out.write(Integer.toString(z));
            out.write(",\"levelSeed\":1,\"entitySeed\":1,\"entityDrops\":");
            out.write(Boolean.toString(entityDrops));
            out.write(",\"firstEntityId\":");
            out.write(Integer.toString(1 << 24));
            out.write(",\"startTime\":");
            out.write(name.startsWith("falling_out_of_world") || name.equals("falling_timeout") ? "590" : "0");
            out.write(",\"compareDrops\":true,\"hurts\":null,\"fuse\":null,\"blocks\":");
            writeBlocks(out, blocks);
            out.write(",\"steps\":");
            out.write(steps.toString());
            out.write("}\n");
        } finally {
            official.gameRules.set(GameRules.ENTITY_DROPS, true, null);
        }
    }

    /**
     * 下落方块砸到一头不动的牛：铁砧从不同高度、带头盔、砸死，尖端滴水石。逐刻比较牛的
     * 血量、受伤计时、死亡计时、位置和速度（击退），以及铁砧的状态、裂开或摔碎。
     *
     * <p>A falling block lands on a still cow: anvils from several heights, a helmet, a kill,
     * and a pointed dripstone tip. Every tick compares the cow's health, hurt and death
     * timers, position and velocity (knockback), plus the anvil's state, crack or break.
     */
    private static int fallingOnMobs(Official official, Writer out) throws Exception {
        BlockState anvil = Blocks.ANVIL.defaultBlockState();
        BlockState tip = Blocks.POINTED_DRIPSTONE
                .defaultBlockState()
                .setValue(SpeleothemBlock.TIP_DIRECTION, Direction.DOWN)
                .setValue(SpeleothemBlock.THICKNESS, SpeleothemThickness.TIP);
        int cases = 0;
        cases += fallingOnMob(official, out, "anvil_on_cow_low", anvil, 67, new float[] {2.0F, 40.0F}, 1L, null, 30);
        cases += fallingOnMob(official, out, "anvil_on_cow", anvil, 68, new float[] {2.0F, 40.0F}, 1L, null, 30);
        cases += fallingOnMob(official, out, "anvil_on_cow_helmet", anvil, 68, new float[] {2.0F, 40.0F}, 1L,
                new ItemStack(Items.IRON_HELMET), 30);
        cases += fallingOnMob(official, out, "anvil_kills_cow", anvil, 80, new float[] {2.0F, 40.0F}, 1L, null, 60);
        cases += fallingOnMob(official, out, "anvil_cracks_on_cow", anvil, 80, new float[] {2.0F, 40.0F},
                crackingSeed(official), null, 60);
        cases += fallingOnMob(official, out, "dripstone_on_cow", tip, 67, new float[] {6.0F, 40.0F}, 1L, null, 30);
        cases += fallingOnMob(official, out, "dripstone_on_cow_helmet", tip, 67, new float[] {6.0F, 40.0F}, 1L,
                new ItemStack(Items.LEATHER_HELMET), 30);
        cases += fallingOnMob(official, out, "sand_on_cow", Blocks.SAND.defaultBlockState(), 68, new float[] {2.0F, 40.0F},
                1L, null, 30);
        return cases;
    }

    /**
     * 带 `TileEntityData` 的下落方块照 `/summon` 的路子读出来，落地后比较放下的方块和新方块
     * 实体 `saveWithFullMetadata` 的整棵树。
     *
     * <p>A falling block with `TileEntityData`, loaded the way `/summon` does; after landing
     * the placed block and the whole `saveWithFullMetadata` tree of the new block entity are
     * compared.
     */
    private static int fallingBlockData(Official official, Writer out) throws Exception {
        int cases = 0;
        cases += blockDataCase(official, out, "chest_items",
                "{BlockState:{id:\"minecraft:chest\",properties:{facing:\"east\"}},"
                        + "TileEntityData:{Items:[{Slot:0b,id:\"minecraft:diamond\",count:3},"
                        + "{Slot:13b,id:\"minecraft:stick\",count:1}],CustomName:\"Treasure\"}}");
        cases += blockDataCase(official, out, "chest_name_only",
                "{BlockState:\"minecraft:chest\","
                        + "TileEntityData:{CustomName:{text:\"Box\",color:\"red\"}}}");
        cases += blockDataCase(official, out, "barrel_loot_table",
                "{BlockState:{id:\"minecraft:barrel\",properties:{facing:\"up\"}},"
                        + "TileEntityData:{LootTable:\"minecraft:chests/simple_dungeon\",LootTableSeed:42L}}");
        cases += blockDataCase(official, out, "furnace_progress",
                "{BlockState:{id:\"minecraft:furnace\",properties:{facing:\"south\"}},"
                        + "TileEntityData:{cooking_time_spent:5s,cooking_total_time:200s,"
                        + "Items:[{Slot:0b,id:\"minecraft:iron_ore\",count:2}]}}");
        cases += blockDataCase(official, out, "sign_text",
                "{BlockState:{id:\"minecraft:oak_sign\",properties:{rotation:\"4\"}},"
                        + "TileEntityData:{front_text:{messages:[\"Hi\",\"\",\"\",\"there\"],"
                        + "color:\"blue\",has_glowing_text:1b},is_waxed:1b}}");
        // 顶层覆盖：`front_text` 整个换成只有颜色的那份，不和默认文字深合并。
        // Top-level overwrite: `front_text` is replaced by the colour-only one, not deep-merged.
        cases += blockDataCase(official, out, "sign_partial_text",
                "{BlockState:\"minecraft:oak_sign\",TileEntityData:{front_text:{color:\"red\"}}}");
        // 放下的方块没有方块实体：`blockData` 不起作用。
        // The placed block has no block entity: `blockData` does nothing.
        cases += blockDataCase(official, out, "sand_ignores_data",
                "{BlockState:\"minecraft:sand\",TileEntityData:{Items:[]}}");
        return cases;
    }

    private static int blockDataCase(Official official, Writer out, String name, String snbt) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        for (int x = -1; x <= 1; x++) {
            for (int z = -1; z <= 1; z++) {
                blocks.put(BlockPos.asLong(x, 64, z), Blocks.STONE.defaultBlockState());
            }
        }
        FakeLevel level = FakeLevel.create(official, 1L);
        level.nextId = FIRST_ITEM_ID;
        level.firstId = FIRST_ITEM_ID;
        level.blocks.putAll(blocks);
        level.createBlockEntities = true;
        // `SummonCommand.createEntity`：拷一份 nbt、补上 `id`，`loadEntityRecursive` 读出来后
        // `snapTo` 到命令里的坐标，再 `tryAddFreshEntityWithPassengers`。
        // `SummonCommand.createEntity`: copy the nbt, add `id`, load it with
        // `loadEntityRecursive`, `snapTo` the command position, then add it.
        net.minecraft.nbt.CompoundTag tag = net.minecraft.nbt.TagParser.parseCompoundFully(snbt);
        tag.putString("id", "minecraft:falling_block");
        Entity entity = EntityType.loadEntityRecursive(
                tag,
                level,
                new net.minecraft.world.entity.EntitySpawnRequest(EntitySpawnReason.COMMAND, false),
                loaded -> {
                    loaded.snapTo(0.5, 70.0, 0.5, loaded.getYRot(), loaded.getXRot());
                    return loaded;
                });
        if (entity == null || !level.tryAddFreshEntityWithPassengers(entity)) {
            throw new IllegalStateException(name + ": the falling block did not load");
        }
        Scene scene = new Scene(level);
        scene.active.addAll(level.fresh);
        level.fresh.clear();
        level.tracked = scene.active;
        for (int tick = 0; tick < 40 && !entity.isRemoved(); tick++) {
            scene.tick();
        }
        BlockPos land = new BlockPos(0, 65, 0);
        BlockEntity placed = level.getBlockEntity(land);
        String nbt = placed == null ? "null" : jsonString(placed.saveWithFullMetadata(official.registries).toString());
        out.write("{\"type\":\"fallingBlockData\",\"name\":\"" + name + "\",\"summon\":" + jsonString(snbt));
        out.write(",\"land\":[0,65,0],\"state\":" + Block.getId(level.getBlockState(land)));
        out.write(",\"removed\":" + entity.isRemoved() + ",\"nbt\":" + nbt + ",\"blocks\":");
        writeBlocks(out, blocks);
        out.write("}\n");
        return 1;
    }

    private static int fallingOnMob(
            Official official,
            Writer out,
            String name,
            BlockState state,
            int y,
            float[] hurts,
            long entitySeed,
            ItemStack head,
            int ticks)
            throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        for (int x = -1; x <= 1; x++) {
            for (int z = -1; z <= 1; z++) {
                blocks.put(BlockPos.asLong(x, 64, z), Blocks.STONE.defaultBlockState());
            }
        }
        blocks.put(BlockPos.asLong(0, y, 0), state);
        Scene scene = Scene.start(official, "falling", state, 0, y, 0, blocks, 1L, entitySeed, hurts, null, FIRST_ITEM_ID);
        double mobX = 0.7;
        double mobZ = 0.6;
        var cow = EntityTypes.COW.create(scene.level, EntitySpawnReason.COMMAND);
        scene.level.addFreshEntity(cow);
        cow.setNoAi(true);
        cow.setPos(mobX, 65.0, mobZ);
        setRandom(cow, scene.level.entitySeed(cow.getId()));
        if (head != null) {
            cow.setItemSlot(net.minecraft.world.entity.EquipmentSlot.HEAD, head);
        }
        scene.active.add(cow);
        scene.level.fresh.clear();
        scene.level.tracked = scene.active;
        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        for (int tick = 0; tick < ticks; tick++) {
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"" + name + "\",\"kind\":\"falling\",\"state\":" + Block.getId(state));
        out.write(",\"x\":0,\"y\":" + y + ",\"z\":0");
        out.write(",\"levelSeed\":1,\"entitySeed\":" + entitySeed);
        out.write(",\"firstEntityId\":" + FIRST_ITEM_ID);
        out.write(",\"hurts\":[" + hurts[0] + "," + hurts[1] + "],\"fuse\":null");
        out.write(",\"mob\":{\"type\":" + BuiltInRegistries.ENTITY_TYPE.getId(EntityTypes.COW)
                + ",\"x\":" + mobX + ",\"y\":65.0,\"z\":" + mobZ
                + ",\"head\":" + (head == null ? -1 : BuiltInRegistries.ITEM.getId(head.getItem())) + "}");
        out.write(",\"blocks\":");
        writeBlocks(out, blocks);
        out.write(",\"steps\":");
        out.write(steps.toString());
        out.write("}\n");
        return 1;
    }

    private static int tntInAir(Official official, Writer out) throws Exception {
        play(official, out, "tnt_in_air", "tnt", Blocks.TNT.defaultBlockState(), 0, 80, 0, new Long2ObjectOpenHashMap<>(), 1L, 1L, null, null, 30);
        return 1;
    }

    private static int tntOnEgg(Official official, Writer out) throws Exception {
        long levelSeed = 3L;
        BlockPos pos = new BlockPos(0, 64, 0);
        var blocks = new Long2ObjectOpenHashMap<BlockState>();
        blocks.put(pos.below().asLong(), Blocks.STONE.defaultBlockState());
        BlockState eggs = Blocks.TURTLE_EGG.defaultBlockState()
                .setValue(net.minecraft.world.level.block.TurtleEggBlock.EGGS, 2);
        blocks.put(pos.asLong(), eggs);
        long entitySeed = FakeLevel.create(official, levelSeed).entitySeed(1);
        Scene scene = play(official, out, "tnt_on_egg", "tnt", Blocks.TNT.defaultBlockState(),
                0, 71, 0, blocks, levelSeed, entitySeed, null, 80, 36);
        if (scene.level.getBlockState(pos) != eggs || !scene.active.getFirst().onGround()
                || scene.active.getFirst().getY() != 64.4375) {
            throw new IllegalStateException("TNT must land on the clutch without trampling it");
        }
        return 1;
    }

    private static int tntBreaksStone(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        for (int x = -2; x <= 2; x++) {
            for (int z = -2; z <= 2; z++) {
                blocks.put(BlockPos.asLong(x, 64, z), Blocks.STONE.defaultBlockState());
            }
        }
        play(official, out, "tnt_breaks_stone", "tnt", Blocks.TNT.defaultBlockState(), 0, 65, 0, blocks, 3L, 1L, null, 4, 8);
        return 1;
    }

    private static int tntChain(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(1, 65, 0), Blocks.TNT.defaultBlockState());
        blocks.put(BlockPos.asLong(-1, 65, 0), Blocks.TNT.defaultBlockState());
        play(official, out, "tnt_chain", "tnt", Blocks.TNT.defaultBlockState(), 0, 65, 0, blocks, 5L, 1L, null, 4, 8);
        return 1;
    }

    /**
     * 沙子落到火把上放不下，碎成物品；同一刻后 tick 的点燃 TNT 接着炸。官方 `addFreshEntity`
     * 当场入表，这一炸就伤到、推开刚掉出来的物品；沙子已经 `discard`，炸不到它。名单用实时模式。
     *
     * Sand lands on a torch, cannot be placed and drops as an item; a primed TNT ticking
     * later in the same tick goes off. Vanilla `addFreshEntity` lists the item at once, so
     * the blast hurts and pushes it, and no longer finds the discarded sand. The list runs
     * in live mode.
     */
    private static int fallingDropHitByBlast(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        blocks.put(BlockPos.asLong(0, 65, 0), Blocks.TORCH.defaultBlockState());
        blocks.put(BlockPos.asLong(0, 67, 0), Blocks.SAND.defaultBlockState());
        blocks.put(BlockPos.asLong(BLAST_TNT_X, BLAST_TNT_Y - 1, BLAST_TNT_Z), Blocks.GLASS.defaultBlockState());
        Scene scene = Scene.start(
                official, "falling", Blocks.SAND.defaultBlockState(), 0, 67, 0, blocks, BLAST_LEVEL_SEED, 1L, null, null, FIRST_ITEM_ID);
        PrimedTnt tnt = new PrimedTnt(scene.level, BLAST_TNT_X + 0.5, BLAST_TNT_Y, BLAST_TNT_Z + 0.5, null);
        scene.level.addFreshEntity(tnt);
        setRandom(tnt, 1L);
        tnt.setFuse(BLAST_TNT_FUSE);
        scene.active.add(tnt);
        scene.level.fresh.clear();
        scene.level.live = true;
        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        for (int tick = 0; tick < 16; tick++) {
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"falling_drop_hit_by_blast\",\"kind\":\"falling\",\"state\":");
        out.write(Integer.toString(Block.getId(Blocks.SAND.defaultBlockState())));
        out.write(",\"x\":0,\"y\":67,\"z\":0,\"levelSeed\":");
        out.write(Long.toString(BLAST_LEVEL_SEED));
        out.write(",\"entitySeed\":1,\"entityDrops\":true,\"firstEntityId\":");
        out.write(Integer.toString(FIRST_ITEM_ID));
        out.write(",\"startTime\":0,\"compareDrops\":true,\"hurts\":null,\"fuse\":null");
        out.write(",\"second\":[" + BLAST_TNT_X + "," + BLAST_TNT_Y + "," + BLAST_TNT_Z + "," + BLAST_TNT_FUSE + "]");
        out.write(",\"blocks\":");
        writeBlocks(out, blocks);
        out.write(",\"steps\":");
        out.write(steps.toString());
        out.write("}\n");
        return 1;
    }

    /**
     * TNT 加农炮的推进：引信 4 的点燃 TNT 炸响，1 格外引信 30 的点燃 TNT 被推开。官方
     * `hurtEntities` 对点燃的 TNT 从脚底 `position()` 算方向，`PrimedTnt.hurtServer` 不掉血，
     * 推力全落在速度上。两颗都在空中下落，比较每一刻的位置和速度。
     *
     * TNT cannon propulsion: a primed TNT with fuse 4 goes off and pushes a primed TNT one
     * block away with fuse 30. Vanilla `hurtEntities` aims a primed TNT from `position()`,
     * `PrimedTnt.hurtServer` does nothing, and the whole push goes into the velocity. Both
     * fall through the air; positions and velocities are compared every tick.
     */
    private static int tntPushesPrimedTnt(Official official, Writer out) throws Exception {
        return playWithSecondTnt(official, out, "tnt_pushes_primed_tnt", "tnt", Blocks.TNT.defaultBlockState(),
                0, 80, 0, CANNON_FUSE, new int[] {1, 80, 0, CANNON_SECOND_FUSE}, 20);
    }

    /**
     * 爆炸推下落方块：沙子从 y = 80 落下，6 格外引信 3 的点燃 TNT 炸响，把它往 +x 斜上方推开
     * （下落方块从眼睛 `getEyePosition()` 算方向，`FallingBlockEntity.hurtServer` 只 `markHurt`）。
     * 下面的石头地板接住它，比较落点和放下的方块。
     *
     * A blast pushes a falling block: sand drops from y = 80 and a primed TNT six blocks away
     * with fuse 3 goes off, pushing it towards +x and up (a falling block aims from
     * `getEyePosition()`, `FallingBlockEntity.hurtServer` only marks hurt). A stone floor
     * catches it; the landing spot and the placed block are compared.
     */
    private static int fallingPushedByBlast(Official official, Writer out) throws Exception {
        return playWithSecondTnt(official, out, "falling_pushed_by_blast", "falling", Blocks.SAND.defaultBlockState(),
                6, 80, 0, null, new int[] {0, 80, 0, 3}, 50);
    }

    /**
     * 主实体（下落方块或点燃的 TNT）加一颗 `second` 点燃的 TNT，实时名单里一起跑 `ticks` 刻；
     * 两颗 TNT 用同一个实体种子，石头地板铺在 y = 64（-2 到 22、-4 到 4）。
     *
     * A main entity (falling block or primed TNT) plus a `second` primed TNT, run together
     * on the live list for `ticks` ticks; both share the entity seed, over a stone floor at
     * y = 64 (x -2 to 22, z -4 to 4).
     */
    private static int playWithSecondTnt(Official official, Writer out, String name, String kind, BlockState state,
            int x, int y, int z, Integer fuse, int[] second, int ticks) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        for (int fx = -2; fx <= 22; fx++) {
            for (int fz = -4; fz <= 4; fz++) {
                blocks.put(BlockPos.asLong(fx, 64, fz), Blocks.STONE.defaultBlockState());
            }
        }
        if ("falling".equals(kind)) {
            blocks.put(BlockPos.asLong(x, y, z), state);
        }
        Scene scene = Scene.start(official, kind, state, x, y, z, blocks, CANNON_LEVEL_SEED, 1L, null, fuse, 1);
        PrimedTnt tnt = new PrimedTnt(scene.level, second[0] + 0.5, second[1], second[2] + 0.5, null);
        scene.level.addFreshEntity(tnt);
        setRandom(tnt, 1L);
        tnt.setFuse(second[3]);
        scene.active.add(tnt);
        scene.level.fresh.clear();
        scene.level.live = true;
        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        for (int tick = 0; tick < ticks; tick++) {
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"" + name + "\",\"kind\":\"" + kind + "\",\"state\":");
        out.write(Integer.toString(Block.getId(state)));
        out.write(",\"x\":" + x + ",\"y\":" + y + ",\"z\":" + z + ",\"levelSeed\":");
        out.write(Long.toString(CANNON_LEVEL_SEED));
        out.write(",\"entitySeed\":1,\"hurts\":null,\"fuse\":");
        out.write(fuse == null ? "null" : Integer.toString(fuse));
        out.write(",\"second\":[" + second[0] + "," + second[1] + "," + second[2] + "," + second[3] + "]");
        out.write(",\"blocks\":");
        writeBlocks(out, blocks);
        out.write(",\"steps\":");
        out.write(steps.toString());
        out.write("}\n");
        return 1;
    }

    private static final int CANNON_FUSE = 4;
    private static final int CANNON_SECOND_FUSE = 30;
    private static final long CANNON_LEVEL_SEED = 1L;

    /**
     * 沙子从 y = 67 落下，第 10 刻落到火把上碎掉；TNT 引信 10，同一刻炸。TNT 和物品相距约 7.3 格
     * （爆炸直径 8），物品挨的伤害不到 4，整数血量剩 1，活下来被推开。
     *
     * The sand drops from y = 67 and breaks on the torch at tick 10; the TNT's fuse of 10
     * fires in the same tick. About 7.3 blocks apart (blast diameter 8), the item takes
     * under 4 damage, keeps 1 of its integer health and is pushed away.
     */
    private static final int BLAST_TNT_X = 7;
    private static final int BLAST_TNT_Y = 65;
    private static final int BLAST_TNT_Z = 2;
    private static final int BLAST_TNT_FUSE = 10;
    private static final long BLAST_LEVEL_SEED = 1L;

    /**
     * 末影水晶挨了一下（没有来源实体的伤害）：原地炸，强度 6、`BLOCK` 交互、不带火。
     * 石头平台和一块黑曜石，比较炸掉的方块和实体。
     *
     * <p>An end crystal hurt by a source without an entity: power 6, `BLOCK`
     * interaction, no fire. Stone and one obsidian block; blocks and entities are
     * compared.
     */
    private static int crystalExplodes(Official official, Writer out) throws Exception {
        // 水晶站在黑曜石上：正下方的黑曜石挡住所有往下的射线（柱顶不会被炸）。水平方向放几块彼此
        // 不遮挡、远近不同（2.8 到 6 格）的末地石：远的那几块只有强的射线炸得到，强度差一点就看得出来。
        // The crystal stands on obsidian, which shields every downward ray (spike
        // tops survive). Level end stone blocks that do not shield each other sit
        // 2.8 to 6 blocks away; only strong rays reach the far ones, so a slightly
        // different power shows.
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        for (int x = -6; x <= 6; x++) {
            for (int z = -6; z <= 6; z++) {
                blocks.put(BlockPos.asLong(x, 64, z), Blocks.STONE.defaultBlockState());
            }
        }
        int[][] pillars = {{3, 0}, {0, 4}, {-5, 0}, {0, -6}, {4, 4}, {-3, -3}, {6, 1}, {-2, 5}, {5, -4}};
        for (int[] pillar : pillars) {
            blocks.put(BlockPos.asLong(pillar[0], 65, pillar[1]), Blocks.END_STONE.defaultBlockState());
        }
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.OBSIDIAN.defaultBlockState());
        play(official, out, "crystal_explodes", "crystal", Blocks.AIR.defaultBlockState(), 0, 65, 0, blocks, 9L, 1L, null, null, 3);
        return 1;
    }

    private static final int FIRST_ITEM_ID = 1 << 24;
    /** Bamboo 的 `ENTITY_RANDOM_SEED`：岛的实体种子源的初始种子。 */
    private static final long ENTITY_RANDOM_SEED = 0x0DDB1A5E5BAD5EEDL;

    private static int pushTargetOrder(Official official, Writer out) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        var sections = new EntitySectionStorage<>(Entity.class, ignored -> Visibility.TICKING);
        double[][] feet = {
                {0.05, 64.02, 0.02}, {-0.05, 63.98, -0.03}, {0.03, 63.99, -0.02},
                {-0.04, 64.01, 0.05}, {0.02, 64.03, 0.01}, {3.0, 64, 0}
        };
        var ids = new IdentityHashMap<Entity, Integer>();
        for (int i = 0; i < feet.length; i++) {
            double[] point = feet[i];
            Entity item = new ItemEntity(level, point[0], point[1], point[2], new ItemStack(Items.STONE));
            sections.getOrCreateSection(SectionPos.asLong(item.blockPosition())).add(item);
            ids.put(item, i);
        }
        List<Integer> order = new ArrayList<>();
        var area = new AABB(-0.1, 64, -0.1, 0.1, 65, 0.1);
        sections.getEntities(area, AbortableIterationConsumer.forConsumer(e -> order.add(ids.get(e))));
        out.write("{\"type\":\"pushOrder\",\"feet\":" + Arrays.deepToString(feet) + ",\"order\":" + order + "}\n");
        return 1;
    }

    private static EntityPersistentStorage<Entity> emptyStorage() {
        return storage(null);
    }

    private static EntityPersistentStorage<Entity> storage(List<Entity> saved) {
        return new EntityPersistentStorage<>() {
            public CompletableFuture<ChunkEntities<Entity>> loadEntities(ChunkPos pos) {
                return CompletableFuture.completedFuture(new ChunkEntities<>(pos, List.of()));
            }
            public void storeEntities(ChunkEntities<Entity> rows) {
                if (saved == null) throw new AssertionError("unexpected save");
                rows.getEntities().forEach(saved::add);
            }
            public void flush(boolean wait) {}
        };
    }

    private static final class MergeListener extends net.minecraft.server.network.ServerGamePacketListenerImpl {
        private MergeListener() {
            super(null, null, null, null);
        }

        DecorPackets packets;

        @Override
        @SuppressWarnings("unchecked")
        public void send(net.minecraft.network.protocol.Packet<?> packet) {
            packets.add((net.minecraft.network.protocol.Packet<? super net.minecraft.network.protocol.game.ClientGamePacketListener>) packet);
        }
    }

    /** 把一个观察者放进真实跟踪表，移除和跟踪同步共用其收包端。
     * Use the same tracking observer for removal and regular synchronization. */
    @SuppressWarnings("unchecked")
    private static net.minecraft.server.level.ServerEntity watch(FakeLevel level, Entity entity,
            DecorPackets packets) throws Exception {
        var connection = allocate(MergeListener.class);
        connection.packets = packets;
        var viewer = allocate(ServerPlayer.class);
        viewer.connection = connection;
        var type = Class.forName("net.minecraft.server.level.ChunkMap$TrackedEntity");
        var tracked = allocate(type);
        set(type, tracked, "seenBy", java.util.Set.of(connection));
        var map = (Int2ObjectOpenHashMap<Object>) getField(ChunkMap.class,
                level.getChunkSource().chunkMap, "entityMap");
        map.put(entity.getId(), tracked);
        var tracker = new net.minecraft.server.level.ServerEntity(level, entity,
                net.minecraft.world.entity.UpdateInterval.periodic(entity.getType().updateInterval()),
                entity.getType().trackDeltas(), packets);
        tracker.sendPairingData(viewer, packets::add);
        entity.setLevelCallback(new net.minecraft.world.level.entity.EntityInLevelCallback() {
            public void onMove() {}
            public void onRemove(Entity.RemovalReason reason) {
                entity.setLevelCallback(net.minecraft.world.level.entity.EntityInLevelCallback.NULL);
                map.remove(entity.getId());
                tracker.removePairing(viewer);
            }
        });
        return tracker;
    }

    private static int removals(Official official, Writer out) throws Exception {
        var reasons = new ArrayList<String>();
        for (var reason : Entity.RemovalReason.values()) {
            reasons.add("[" + jsonString(reason.name()) + "," + reason.shouldDestroy() + "," + reason.shouldSave() + "]");
        }
        out.write("{\"type\":\"removalKinds\",\"kinds\":[" + String.join(",", reasons) + "]}\n");
        var names = List.of("transfer_cow", "transfer_boat", "kill_item", "death", "despawn_far", "peaceful", "pickup", "kill_rider", "kill_mount",
                "leash", "leash_no_drop", "logout", "chunk", "chunk_reentry");
        for (String name : names) {
            if (name.startsWith("transfer_")) leashTransfer(official, out, name);
            else removal(official, out, name);
            out.flush();
        }
        pearlLogout(official, out, "pearls_wrap", 15, 16, 17, 1, 33, 1, -17, 17, 65536);
        pearlLogout(official, out, "pearls_resize", 16, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, -3, -5, -4);
        pearlLogout(official, out, "pearls_tree", 64, 128, 192, 256, 320, 384, 448, 512, 576, 640, 704, 768,
                832, 896, 960, -256, -64, -128, 1024, -512, -640, -896);
        return names.size() + 4;
    }

    /** 正数登记，负数注销。存档和移除顺序分别从真实标签及发给观察者的包读取。
     * Positive ids register, negative ids deregister. Read save and removal order
     * independently from the stored tags and the viewer's packets. */
    private static void pearlLogout(Official official, Writer out, String name, int... offsets) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        var owner = allocate(ServerPlayer.class);
        set(ServerPlayer.class, owner, "enderPearls", new java.util.HashSet<>());
        var pearls = new java.util.HashMap<Integer, net.minecraft.world.entity.projectile.throwableitemprojectile.ThrownEnderpearl>();
        var operations = new ArrayList<Integer>();
        for (int offset : offsets) {
            int id = FIRST_ITEM_ID + Math.abs(offset);
            operations.add(offset < 0 ? -id : id);
            var pearl = pearls.computeIfAbsent(id, key -> {
                var row = EntityTypes.ENDER_PEARL.create(level, EntitySpawnReason.COMMAND);
                row.setId(key);
                row.setUUID(new UUID(0, key));
                row.setPos(2.5, -60, 0.5);
                return row;
            });
            if (offset < 0) owner.deregisterEnderPearl(pearl);
            else owner.registerEnderPearl(pearl);
        }
        var packets = new DecorPackets(official.registries);
        for (var pearl : owner.getEnderPearls()) watch(level, pearl, packets).sendChanges();
        packets.take();
        var nbt = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                net.minecraft.util.ProblemReporter.DISCARDING, official.registries);
        var save = ServerPlayer.class.getDeclaredMethod("saveEnderPearls", net.minecraft.world.level.storage.ValueOutput.class);
        save.setAccessible(true);
        save.invoke(owner, nbt);
        var list = nbt.buildResult().getList("ender_pearls").orElseThrow();
        var saved = new ArrayList<Integer>();
        for (int i = 0; i < list.size(); i++) {
            saved.add(list.getCompound(i).orElseThrow().getIntArray("UUID").orElseThrow()[3]);
        }
        for (var pearl : owner.getEnderPearls()) pearl.setRemoved(Entity.RemovalReason.UNLOADED_WITH_PLAYER);
        String immediate = jsonStrings(packets.take());
        if (!owner.getEnderPearls().stream().allMatch(Entity::isRemoved)) throw new AssertionError("pearl");
        out.write("{\"type\":\"pearlLogout\",\"name\":" + jsonString(name) + ",\"operations\":" + operations
                + ",\"saved\":" + saved + ",\"steps\":[" + immediate + "," + jsonStrings(packets.take()) + "]}\n");
    }

    /** 原身活动 200 刻，副本的牵引者在第二刻才出现。
     * An old source transfers before its holder, which arrives one tick later. */
    private static void leashTransfer(Official official, Writer out, String name) throws Exception {
        var source = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        var end = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        set(Level.class, end, "dimension", Level.END);
        var profile = new com.mojang.authlib.GameProfile(new UUID(0, 2), "Holder");
        var holder = new CushionPlayer(source, profile);
        holder.setId(2);
        holder.setPos(4.5, -60, 0.5);
        var other = new CushionPlayer(end, profile);
        other.setId(2);
        other.setPos(4.5, -60, 0.5);
        end.nextId = FIRST_ITEM_ID;
        end.tracked = new ArrayList<>();
        Entity row = name.equals("transfer_cow")
                ? EntityTypes.COW.create(source, EntitySpawnReason.COMMAND)
                : new Boat(EntityTypes.OAK_BOAT, source, () -> Items.OAK_BOAT);
        row.setId(FIRST_ITEM_ID);
        row.tickCount = 200;
        row.setUUID(new UUID(0, FIRST_ITEM_ID));
        row.snapTo(2.5, -60, 0.5, 0, 0);
        row.setDeltaMovement(Vec3.ZERO);
        var tethered = (net.minecraft.world.entity.Leashable) row;
        tethered.setLeashedTo(holder, false);
        var packets = new DecorPackets(official.registries);
        watch(source, row, packets);
        packets.take();
        Entity copy = row.teleport(new net.minecraft.world.level.portal.TeleportTransition(end,
                new Vec3(2.5, -60, 0.5), Vec3.ZERO, 0, 0, net.minecraft.world.level.portal.TeleportTransition.DO_NOTHING));
        var steps = new ArrayList<String>();
        steps.add(jsonStrings(packets.take()));
        if (copy == null || copy.getId() != FIRST_ITEM_ID || tethered.isLeashed() || !source.fresh.isEmpty()
                || row.getRemovalReason() != Entity.RemovalReason.CHANGED_DIMENSION) throw new AssertionError("source leash");
        end.tracked.add(copy);
        watch(end, copy, packets);
        steps.add(jsonStrings(packets.take()));
        if (copy.tickCount != 0) throw new AssertionError("copy age");
        for (int tick = 1; tick <= 2; tick++) {
            if (tick == 2) end.tracked.add(other);
            copy.tickCount++;
            if (copy instanceof net.minecraft.world.entity.Mob mob) {
                net.minecraft.world.entity.Leashable.tickLeash(end, mob);
            } else {
                net.minecraft.world.entity.Leashable.tickLeash(end, (Boat) copy);
            }
            steps.add(jsonStrings(packets.take()));
        }
        if (((net.minecraft.world.entity.Leashable) copy).getLeashHolder() != other) throw new AssertionError("dest leash");
        out.write("{\"type\":\"removal\",\"name\":" + jsonString(name) + ",\"reason\":" + jsonString(row.getRemovalReason().name())
                + ",\"steps\":[" + String.join(",", steps) + "]}\n");
    }

    /** 分开收集离表与后续同步。区块隐藏和存盘分两步，离线按已保存玩家的顺序执行。
     * Separate departure from the next sync. Hide the chunk before storage and start logout after saving. */
    private static void removal(Official official, Writer out, String name) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        level.blocks.put(BlockPos.asLong(2, -61, 0), Blocks.STONE.defaultBlockState());
        level.live = true;
        var packets = new DecorPackets(official.registries);
        var trackers = new java.util.LinkedHashMap<Entity, net.minecraft.server.level.ServerEntity>();
        var saved = new ArrayList<Entity>();
        var ticking = new net.minecraft.world.level.entity.EntityTickList();
        var manager = trackingSections(level, packets, trackers, ticking, saved);
        var chunk = new ChunkPos(0, 0);
        manager.updateChunkStatus(chunk, Visibility.TICKING);
        manager.processPendingLoads();
        var player = new CushionPlayer(level, new com.mojang.authlib.GameProfile(new UUID(1, 2), "Picker"));
        player.setId(2);
        player.setPos(2.5, -60, 0.5);
        var item = new ItemEntity(level, 2.5, -60, 0.5, new ItemStack(Items.GRAVEL, 3));
        var boat = new Boat(EntityTypes.OAK_BOAT, level, () -> Items.OAK_BOAT);
        var cow = EntityTypes.COW.create(level, EntitySpawnReason.COMMAND);
        cow.setNoAi(true);
        List<Entity> rows = switch (name) {
            case "death" -> List.of(cow);
            case "despawn_far", "peaceful" -> List.of(EntityTypes.CREEPER.create(level, EntitySpawnReason.COMMAND));
            case "pickup" -> List.of(item, new ExperienceOrb(level, 2.5, -60, 0.5, 1));
            case "kill_rider", "kill_mount", "chunk", "chunk_reentry" -> List.of(boat, item);
            case "logout" -> List.of(boat, item, EntityTypes.ENDER_PEARL.create(level, EntitySpawnReason.COMMAND), player);
            case "leash", "leash_no_drop" -> List.of(item, cow);
            default -> List.of(item);
        };
        level.tracked = new ArrayList<>(rows);
        for (int i = 0; i < rows.size(); ++i) {
            var row = rows.get(i);
            if (row != player) row.setId(FIRST_ITEM_ID + i);
            row.snapTo(2.5, -60, 0.5, 0, 0);
            row.setDeltaMovement(Vec3.ZERO);
            row.setOnGround(true);
        }
        if (rows.contains(boat) && !item.startRiding(boat, true, false)) throw new AssertionError("rider");
        if (name.equals("logout") && !player.startRiding(boat, true, false)) throw new AssertionError("player");
        if (name.startsWith("leash")) cow.setLeashedTo(item, false);
        if (name.equals("chunk_reentry")) boat.setLeashedTo(player, false);
        for (var row : rows) {
            if (name.startsWith("chunk")) {
                if (!manager.addNewEntity(row)) throw new AssertionError("add");
            } else {
                trackers.put(row, watch(level, row, packets));
            }
        }
        trackers.values().forEach(net.minecraft.server.level.ServerEntity::sendChanges);
        packets.take();
        var steps = new ArrayList<String>();
        switch (name) {
            case "kill_item", "kill_rider" -> item.kill(level);
            case "kill_mount" -> boat.kill(level);
            case "death" -> {
                cow.setHealth(0);
                cow.deathTime = 19;
                cow.commonTick();
                cow.tick();
            }
            case "peaceful", "despawn_far" -> {
                level.peaceful = name.equals("peaceful");
                if (!level.peaceful) player.setPos(131.5, -60, 0.5);
                level.nearest = player;
                rows.getFirst().checkDespawn();
            }
            case "pickup" -> {
                var picker = orbPlayer(level, 1, 0, 0, 0, 0);
                picker.setId(2);
                picker.containerMenu = new net.minecraft.world.inventory.InventoryMenu(picker.getInventory(), true, picker);
                for (var row : rows) row.playerTouch(picker);
            }
            case "leash", "leash_no_drop" -> {
                item.kill(level);
                steps.add(jsonStrings(packets.take()));
                boolean drops = name.equals("leash");
                boolean old = official.gameRules.get(GameRules.ENTITY_DROPS);
                try {
                    official.gameRules.set(GameRules.ENTITY_DROPS, drops, null);
                    net.minecraft.world.entity.Leashable.tickLeash(level, cow);
                    if (cow.isLeashed() || level.fresh.size() != (drops ? 1 : 0)
                            || drops && !(level.fresh.getFirst() instanceof ItemEntity lead && lead.getItem().is(Items.LEAD))) {
                        throw new AssertionError("leash");
                    }
                } finally {
                    official.gameRules.set(GameRules.ENTITY_DROPS, old, null);
                }
            }
            case "chunk", "chunk_reentry" -> {
                if (name.equals("chunk_reentry")) {
                    boat.setPos(2.5, -43, 0.5);
                    boat.setPos(2.5, -60, 0.5);
                }
                manager.updateChunkStatus(chunk, Visibility.HIDDEN);
                steps.add(jsonStrings(packets.take()));
                var nbt = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                        net.minecraft.util.ProblemReporter.DISCARDING, official.registries);
                if (!boat.save(nbt) || !nbt.buildResult().contains("Passengers")
                        || nbt.buildResult().contains("leash") != name.equals("chunk_reentry")) {
                    throw new AssertionError("vehicle tree");
                }
                manager.tick();
                if (!saved.equals(List.of(boat))) throw new AssertionError("chunk save");
            }
            case "logout" -> {
                if (boat.shouldBeSaved() || !boat.hasExactlyOnePlayerPassenger()) throw new AssertionError("root");
                player.stopRiding();
                boat.getPassengersAndSelf().forEach(row -> row.setRemoved(Entity.RemovalReason.UNLOADED_WITH_PLAYER));
                rows.get(2).setRemoved(Entity.RemovalReason.UNLOADED_WITH_PLAYER);
                player.setRemoved(Entity.RemovalReason.UNLOADED_WITH_PLAYER);
            }
        }
        steps.add(jsonStrings(packets.take()));
        for (var row : rows) if (!row.isRemoved()) trackers.get(row).sendChanges();
        steps.add(jsonStrings(packets.take()));
        var removed = rows.stream().filter(Entity::isRemoved).toList();
        var reason = removed.getFirst().getRemovalReason();
        if (removed.stream().anyMatch(e -> e.getRemovalReason() != reason || !reason.shouldSave() && e.shouldBeSaved())) {
            throw new AssertionError("mixed removal reasons or unexpected save");
        }
        out.write("{\"type\":\"removal\",\"name\":" + jsonString(name) + ",\"reason\":" + jsonString(reason.name())
                + ",\"steps\":[" + String.join(",", steps) + "]}\n");
    }

    /** 按整刻取包。前一刻的配对和首次同步都已结束。
     * Capture whole ticks after the initial pairing and synchronization. */
    private static int tickBoundaries(Official official, Writer out, String name) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        level.blocks.put(BlockPos.asLong(2, -61, 0), Blocks.STONE.defaultBlockState());
        var player = new CushionPlayer(level, new com.mojang.authlib.GameProfile(new UUID(1, 2), "Picker"));
        player.setId(2);
        player.setPos(2.5, -60, 0.5);
        Entity entity;
        if (name.equals("range")) {
            entity = EntityTypes.ARMOR_STAND.create(level, EntitySpawnReason.COMMAND);
            entity.snapTo(2.5, -28, 0.5, 0, 0);
        } else if (name.equals("sand")) {
            entity = FallingBlockEntity.fall(level, new BlockPos(2, -28, 0), Blocks.SAND.defaultBlockState());
        } else {
            var item = new ItemEntity(level, 2.5, name.equals("delay") ? -60 : -28, 0.5, new ItemStack(Items.GRAVEL));
            item.setPickUpDelay(name.equals("delay") ? 2 : 0);
            entity = item;
        }
        entity.setDeltaMovement(Vec3.ZERO);
        entity.setYRot(0);
        entity.setId(FIRST_ITEM_ID);
        level.live = true;
        level.tracked = new ArrayList<>(List.of(entity));
        var packets = new DecorPackets(official.registries);
        var tracker = watch(level, entity, packets);
        tracker.sendChanges();
        packets.take();
        out.write("{\"type\":\"tickBoundary\",\"name\":" + jsonString(name) + ",\"steps\":[");
        int ticks = switch (name) {
            case "delay" -> 4;
            case "range" -> 29;
            default -> 45;
        };
        for (int tick = 1; tick <= ticks; tick++) {
            if (tick > 1) out.write(",");
            long y = entity.isRemoved() ? 0 : Double.doubleToRawLongBits(entity.getY());
            boolean reach = name.equals("range") && !entity.isRemoved()
                    && player.isWithinAttackRange(ItemStack.EMPTY, entity.getBoundingBox(), 3.0);
            if (!entity.isRemoved()) {
                tracker.sendChanges();
                entity.commonTick();
                entity.tick();
            }
            if (entity instanceof ItemEntity && !entity.isRemoved()) player.aiStep();
            out.write("{\"y\":" + y + ",\"reach\":" + reach + ",\"packets\":" + jsonStrings(packets.take()) + "}");
        }
        out.write("]}\n");
        return 1;
    }

    /** 两种原编号次序都看旧观察者。乘客先编号时，两维度从同一起点分配，还能逐字节核对新观察者。
     * Check both source id orders. With rider-first ids both levels allocate in the same
     * order, so a new viewer's destination pairing can also be compared byte for byte. */
    private static int riddenTransfer(Official official, Writer out, boolean riderFirst) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        var end = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        set(Level.class, end, "dimension", Level.END);
        var boat = new Boat(EntityTypes.OAK_BOAT, level, () -> Items.OAK_BOAT);
        var rider = new ItemEntity(level, 2.5, -60, 0.5, new ItemStack(Items.GRAVEL));
        Entity[] rows = riderFirst ? new Entity[]{rider, boat} : new Entity[]{boat, rider};
        var packets = new DecorPackets(official.registries);
        for (int i = 0; i < rows.length; ++i) {
            rows[i].setId(FIRST_ITEM_ID + i);
            rows[i].setUUID(new UUID(0, FIRST_ITEM_ID + i));
            rows[i].snapTo(2.5, -60, 0.5, 0, 0);
            rows[i].setDeltaMovement(Vec3.ZERO);
            watch(level, rows[i], packets);
        }
        if (!rider.startRiding(boat, true, false)) throw new AssertionError("unmounted");
        packets.take();
        var copy = boat.teleport(new net.minecraft.world.level.portal.TeleportTransition(end,
                new Vec3(4.5, 50, 0.5), Vec3.ZERO, 0, 0, net.minecraft.world.level.portal.TeleportTransition.DO_NOTHING));
        if (copy == null || end.fresh.size() != 2 || copy != end.fresh.get(1)
                || end.fresh.getFirst().getVehicle() != copy) throw new AssertionError("failed to remount");
        String name = riderFirst ? "transfer_rider_first" : "transfer_vehicle_first";
        out.write("{\"type\":\"trackingStream\",\"name\":" + jsonString(name) + ",\"steps\":[" + jsonStrings(packets.take()));
        if (riderFirst) {
            for (var entity : end.fresh) watch(end, entity, packets);
            out.write("," + jsonStrings(packets.take()));
        }
        out.write("]}\n");
        return 1;
    }

    /** 同一已发送的区块，两实体分别在 32 格边界上和边界外。配对与后续广播都经真实跟踪表。
     * One sent chunk, with the two entities on opposite sides of the 32-block tracking boundary. */
    private static int passengerRange(Official official, Writer out, boolean vehicleVisible) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        var map = level.getChunkSource().chunkMap;
        set(ChunkMap.class, map, "level", level);
        set(ChunkMap.class, map, "serverViewDistance", 2);
        set(ServerLevel.class, level, "debugSynchronizers", new net.minecraft.util.debug.LevelDebugSynchronizers(level));
        var connection = allocate(MergeListener.class);
        var packets = new DecorPackets(official.registries);
        connection.packets = packets;
        set(net.minecraft.server.network.ServerGamePacketListenerImpl.class, connection, "chunkSender",
                new net.minecraft.server.network.PlayerChunkSender(false));
        var viewer = allocate(ServerPlayer.class);
        viewer.connection = connection;
        set(Entity.class, viewer, "position", new Vec3(14.5, -60, 0.5));
        set(ServerPlayer.class, viewer, "requestedViewDistance", 2);
        viewer.setChunkTrackingView(net.minecraft.server.level.ChunkTrackingView.of(new ChunkPos(0, 0), 2));
        var boat = new Boat(EntityTypes.OAK_BOAT, level, () -> Items.OAK_BOAT);
        var rider = new ItemEntity(level, 2.5, -60, 0.5, new ItemStack(Items.GRAVEL));
        Entity[] rows = {boat, rider};
        for (int i = 0; i < rows.length; ++i) {
            rows[i].setId(FIRST_ITEM_ID + i);
            rows[i].setUUID(new UUID(0, FIRST_ITEM_ID + i));
            rows[i].snapTo((i == 0) == vehicleVisible ? 46.5 : 46.75, -60, 0.5, 0, 0);
            rows[i].setDeltaMovement(Vec3.ZERO);
        }
        if (!rider.startRiding(boat, true, false)) throw new AssertionError("unmounted");
        var type = Class.forName("net.minecraft.server.level.ChunkMap$TrackedEntity");
        var constructor = type.getDeclaredConstructor(ChunkMap.class, Entity.class, int.class,
                net.minecraft.world.entity.UpdateInterval.class, boolean.class);
        constructor.setAccessible(true);
        var update = type.getDeclaredMethod("updatePlayer", ServerPlayer.class);
        update.setAccessible(true);
        var tracked = new ArrayList<Object>();
        for (Entity row : rows) {
            var kind = row.getType();
            tracked.add(constructor.newInstance(map, row, kind.clientTrackingRange() * 16,
                    net.minecraft.world.entity.UpdateInterval.periodic(kind.updateInterval()), kind.trackDeltas()));
        }
        String name = vehicleVisible ? "vehicle_only" : "passenger_only";
        out.write("{\"type\":\"trackingStream\",\"name\":" + jsonString(name) + ",\"steps\":[");
        for (int step = 1; step <= (vehicleVisible ? 4 : 41); step++) {
            if (step > 1) out.write(",");
            if (step == 2 || step == 22) rider.stopRiding();
            if (step == 21) {
                rider.setYRot(90);
                rider.setDeltaMovement(0, -0.125, 0);
                rider.setPos(46.5, -59, 0.5);
            }
            if (step == 3 && !rider.startRiding(boat, true, false)) throw new AssertionError("remount");
            for (Object entry : tracked) {
                update.invoke(entry, viewer);
                ((net.minecraft.server.level.ServerEntity) getField(type, entry, "serverEntity")).sendChanges();
            }
            out.write(jsonStrings(packets.take()));
        }
        out.write("]}\n");
        return 1;
    }

    /** 对齐属性同步点，保留完整的属性、拴绳和乘客包，包括没有更新的刻。
     * Align sync points and compare attributes, links and riders, including quiet ticks. */
    private static int attributeStream(Official official, Writer out, String name) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        level.blocks.put(BlockPos.asLong(2, -61, 0), Blocks.STONE.defaultBlockState());
        var cow = EntityTypes.COW.create(level, EntitySpawnReason.COMMAND);
        cow.setNoAi(true);
        net.minecraft.world.entity.LivingEntity target = name.equals("attributes_stand")
                ? EntityTypes.ARMOR_STAND.create(level, EntitySpawnReason.COMMAND) : cow;
        target.setId(FIRST_ITEM_ID);
        target.snapTo(2.5, -60, 0.5, 0, 0);
        var other = new ItemEntity(level, 2.5, -60, 0.5, new ItemStack(Items.GRAVEL));
        other.setId(FIRST_ITEM_ID + 1);
        other.setDeltaMovement(Vec3.ZERO);
        level.live = true;
        level.tracked = new ArrayList<>(List.of(target, other));
        var packets = new DecorPackets(official.registries);
        packets.attributesAndLinks = true;
        var tracker = watch(level, target, packets);
        tracker.sendChanges();
        packets.take();
        if (name.equals("attributes_leash")) cow.setLeashedTo(other, false);
        if (name.equals("attributes_ridden") && !other.startRiding(cow, true, false)) throw new AssertionError("ride");
        out.write("{\"type\":\"trackingStream\",\"name\":" + jsonString(name) + ",\"steps\":[");
        var speed = net.minecraft.world.effect.MobEffects.SPEED;
        boolean effects = name.equals("attributes_effect");
        for (int step = 1; step <= (effects ? 27 : 6); step++) {
            if (step > 1) out.write(",");
            if (effects) {
                switch (step) {
                    case 6, 18, 21 -> target.addEffect(new net.minecraft.world.effect.MobEffectInstance(speed, 100));
                    case 9 -> target.addEffect(new net.minecraft.world.effect.MobEffectInstance(speed, 200));
                    case 12 -> target.addEffect(new net.minecraft.world.effect.MobEffectInstance(speed, 200, 1));
                    case 15 -> target.removeEffect(speed);
                    case 24 -> target.addEffect(new net.minecraft.world.effect.MobEffectInstance(
                            net.minecraft.world.effect.MobEffects.WATER_BREATHING, 60));
                }
                if (step == 18) target.removeEffect(speed);
            }
            target.commonTick();
            target.tick();
            tracker.sendChanges();
            if (step == 5 && name.equals("attributes_leash")) {
                tracker.sendPairingData(allocate(ServerPlayer.class), packets::add);
            }
            out.write(jsonStrings(packets.take()));
        }
        out.write("]}\n");
        return 1;
    }

    /** 直接改变同步点的位置或乘客，不夹进物理更新。第 3 步从新观察者一侧逐实体收配对包。
     * Feed identical positions or passenger changes without physics. Pair a new observer on boat step three. */
    private static int trackingStream(Official official, Writer out, String name) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        var pos = new BlockPos(2, -28, 0);
        var packets = new DecorPackets(official.registries);
        Entity base = switch (name) {
            case "sand" -> FallingBlockEntity.fall(level, pos, Blocks.SAND.defaultBlockState());
            case "tnt" -> new PrimedTnt(level, 2.5, -28, 0.5, null);
            case "boat" -> new Boat(EntityTypes.OAK_BOAT, level, () -> Items.OAK_BOAT);
            default -> new ItemEntity(level, 2.5, -28, 0.5, new ItemStack(Items.GRAVEL));
        };
        List<Entity> rows = new ArrayList<>();
        rows.add(base);
        boolean boat = name.equals("boat");
        if (boat) {
            rows.add(new ItemEntity(level, 2.5, -28, 0.5, new ItemStack(Items.STONE)));
            rows.add(new ItemEntity(level, 2.5, -28, 0.5, new ItemStack(Items.GRAVEL)));
        }
        var trackers = new ArrayList<net.minecraft.server.level.ServerEntity>();
        for (var row : rows) {
            row.setId(FIRST_ITEM_ID + trackers.size());
            row.setUUID(new UUID(0, row.getId()));
            row.snapTo(2.5, -28, 0.5, 0, 0);
            row.setDeltaMovement(Vec3.ZERO);
            var tracker = watch(level, row, packets);
            tracker.sendChanges();
            trackers.add(tracker);
        }
        packets.take();
        out.write("{\"type\":\"trackingStream\",\"name\":" + jsonString(name) + ",\"steps\":[");
        for (int step = 1; step <= (boat ? 6 : 40); step++) {
            if (step > 1) out.write(",");
            if (boat) {
                if (step <= 2 && !rows.get(3 - step).startRiding(base, true, false)) {
                    throw new AssertionError("passenger " + step);
                }
                if (step == 4 || step == 5) rows.get(6 - step).stopRiding();
            } else {
                if (step == 20) base.setPos(2.5, -29, 0.5);
                if (step == 40) base.setPos(2.5, -39, 0.5);
            }
            if (boat && step == 3) {
                var viewer = allocate(ServerPlayer.class);
                for (var tracker : trackers) tracker.sendPairingData(viewer, packets::add);
            } else {
                trackers.forEach(net.minecraft.server.level.ServerEntity::sendChanges);
            }
            out.write(jsonStrings(packets.take()));
        }
        out.write("]}\n");
        return 1;
    }

    /** 只固定出口位置，入口判定、计时、传送、原身续刻与观察者通知均走真实逻辑。
     * Supply only the exit portal. The block, cooldown, transfer, source tick and packets run normally. */
    private static int netherSand(Official official, Writer out) throws Exception {
        var cases = List.of("enter", "return", "from_end", "blocked", "air", "cooldown", "cooldown_player", "blocked_air", "drop", "blocked_drop");
        var owner = net.minecraft.server.MinecraftServer.class;
        var old = getField(owner, official.server, "levels");
        var rule = GameRules.ALLOW_ENTERING_NETHER_USING_PORTALS;
        boolean previous = official.gameRules.get(rule);
        try {
            for (String name : cases) {
                var from = switch (name) {
                    case "return" -> Level.NETHER;
                    case "from_end" -> Level.END;
                    default -> Level.OVERWORLD;
                };
                var to = from == Level.NETHER ? Level.OVERWORLD : Level.NETHER;
                official.gameRules.set(rule, !name.startsWith("blocked") && !name.equals("return"), null);
                var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
                var target = FakeLevel.create(official, 2);
                set(Level.class, level, "dimension", from);
                set(Level.class, target, "dimension", to);
                var types = official.registries.lookupOrThrow(Registries.DIMENSION_TYPE);
                set(Level.class, level, "dimensionTypeRegistration", types.getOrThrow(
                        from == Level.NETHER ? BuiltinDimensionTypes.NETHER :
                        from == Level.END ? BuiltinDimensionTypes.END : BuiltinDimensionTypes.OVERWORLD));
                set(Level.class, target, "dimensionTypeRegistration", types.getOrThrow(
                        to == Level.NETHER ? BuiltinDimensionTypes.NETHER : BuiltinDimensionTypes.OVERWORLD));
                target.chunkSource = allocate(PortalChunkCache.class);
                set(ServerLevel.class, target, "chunkSource", target.chunkSource);
                set(owner, official.server, "levels", java.util.Map.of(from, level, to, target));
                var exit = new BlockPos(10, 64, 0);
                var portal = Blocks.NETHER_PORTAL.defaultBlockState();
                for (int x = 0; x < 2; ++x) {
                    for (int y = 0; y < 3; ++y) target.blocks.put(exit.offset(x, y, 0).asLong(), portal);
                }
                set(ServerLevel.class, target, "portalForcer", new net.minecraft.world.level.portal.PortalForcer(target) {
                    @Override
                    public java.util.Optional<BlockPos> findClosestPortalPosition(BlockPos pos, boolean nether, WorldBorder border) {
                        return java.util.Optional.of(exit);
                    }
                });
                var pos = new BlockPos(2, 64, 0);
                if (!name.endsWith("air") && !name.startsWith("cooldown")) {
                    level.blocks.put(pos.below().asLong(), Blocks.STONE.defaultBlockState());
                }
                if (name.endsWith("drop")) level.blocks.put(pos.asLong(), Blocks.TORCH.defaultBlockState());
                level.blocks.put(pos.above().asLong(), portal);
                var sand = FallingBlockEntity.fall(level, pos.above(3), Blocks.SAND.defaultBlockState());
                sand.setId(FIRST_ITEM_ID);
                sand.setDeltaMovement(0, -3, 0);
                if (name.startsWith("cooldown")) sand.setPortalCooldown(3);
                if (name.equals("cooldown_player")) {
                    var passenger = allocate(ServerPlayer.class);
                    passenger.setId(1);
                    set(Entity.class, sand, "passengers", com.google.common.collect.ImmutableList.of(passenger));
                }
                var packets = new DecorPackets(official.registries);
                watch(level, sand, packets);
                packets.take();
                sand.commonTick();
                sand.tick();
                if (!target.fresh.isEmpty() && sand.getRemovalReason() != Entity.RemovalReason.CHANGED_DIMENSION) {
                    throw new AssertionError("portal removal " + sand.getRemovalReason());
                }
                var live = target.fresh.isEmpty() ? (sand.isRemoved() ? null : sand) :
                        (FallingBlockEntity) target.fresh.getFirst();
                if (live != null && (!live.getBlockState().is(Blocks.SAND) || live.isRemoved())) {
                    throw new AssertionError("lost sand " + name);
                }
                long[] body = live == null ? new long[0] : new long[]{
                        live.getPortalCooldown(), live.time, Double.doubleToRawLongBits(live.getX()),
                        Double.doubleToRawLongBits(live.getY()), Double.doubleToRawLongBits(live.getZ()),
                        Double.doubleToRawLongBits(live.getDeltaMovement().y)};
                long drops = level.fresh.stream().filter(e -> e instanceof ItemEntity item && item.getItem().is(Items.SAND)).count();
                out.write("{\"type\":\"netherSand\",\"name\":" + jsonString(name)
                        + ",\"state\":" + Block.getId(level.getBlockState(pos)) + ",\"copies\":" + target.fresh.size()
                        + ",\"drops\":" + drops + ",\"body\":" + java.util.Arrays.toString(body) + ",\"packets\":" + jsonStrings(packets.take()) + "}\n");
            }
        } finally {
            set(owner, official.server, "levels", old);
            official.gameRules.set(rule, previous, null);
        }
        return cases.size();
    }

    private static final class PortalChunkCache extends ServerChunkCache {
        private PortalChunkCache() {
            super(null, null, null, null, null, null, 0, 0, false, null);
        }

        @Override
        public void addTicketWithRadius(net.minecraft.server.level.TicketType type, ChunkPos pos, int radius) {}
    }

    /** 穿过门后同刻接地，分别看原身、跨维副本和原身观察者。
     * Land after crossing a portal in one movement. Check both bodies and the source viewer. */
    private static int fallingPortal(Official official, Writer out) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        var end = FakeLevel.create(official, 2);
        set(Level.class, end, "dimension", Level.END);
        end.chunkSource = allocate(PortalChunkCache.class);
        set(ServerLevel.class, end, "chunkSource", end.chunkSource);
        var owner = net.minecraft.server.MinecraftServer.class;
        var old = getField(owner, official.server, "levels");
        set(owner, official.server, "levels", java.util.Map.of(Level.END, end, Level.OVERWORLD, level));
        try {
            var pos = new BlockPos(2, -60, 0);
            level.blocks.put(pos.below().asLong(), Blocks.STONE.defaultBlockState());
            level.blocks.put(pos.above().asLong(), Blocks.END_PORTAL.defaultBlockState());
            var sand = FallingBlockEntity.fall(level, pos.above(3), Blocks.SAND.defaultBlockState());
            sand.setId(FIRST_ITEM_ID);
            sand.setDeltaMovement(0, -3, 0);
            var packets = new DecorPackets(official.registries);
            watch(level, sand, packets);
            packets.take();
            sand.commonTick();
            sand.tick();
            var sent = packets.take();
            if (sand.getRemovalReason() != Entity.RemovalReason.CHANGED_DIMENSION
                    || !level.getBlockState(pos).is(Blocks.SAND) || end.fresh.size() != 1
                    || !(end.fresh.getFirst() instanceof FallingBlockEntity copy)
                    || !copy.getBlockState().is(Blocks.SAND) || copy.isRemoved() || sent.size() != 1) {
                throw new AssertionError("falling portal " + sand.getRemovalReason() + " " + end.fresh.size() + " " + sent);
            }
            out.write("{\"type\":\"fallingPortal\",\"state\":" + Block.getId(level.getBlockState(pos))
                    + ",\"copies\":" + end.fresh.size() + ",\"packets\":" + jsonStrings(sent) + "}\n");
            return 1;
        } finally {
            set(owner, official.server, "levels", old);
        }
    }

    /** 真实的下落方块和跟踪者走同一条连接，按发送顺序收下落地包和移除包。 */
    private static int fallingBlockTracking(Official official, Writer out) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        var pos = new BlockPos(2, -60, 0);
        level.blocks.put(pos.below().asLong(), Blocks.STONE.defaultBlockState());
        var sand = FallingBlockEntity.fall(level, pos, Blocks.SAND.defaultBlockState());
        sand.setId(FIRST_ITEM_ID);
        var packets = new DecorPackets(official.registries);
        watch(level, sand, packets);
        packets.take();
        sand.commonTick();
        sand.tick();
        var sent = packets.take();
        if (!sand.isRemoved() || !level.getBlockState(pos).is(Blocks.SAND) || sent.size() != 3) {
            throw new AssertionError("expected landing and removal " + sent);
        }
        out.write("{\"type\":\"fallingBlockTracking\",\"packets\":" + jsonStrings(sent) + "}\n");
        return 1;
    }

    private static PersistentEntitySectionManager<Entity> trackingSections(FakeLevel level,
            DecorPackets packets, java.util.Map<Entity, net.minecraft.server.level.ServerEntity> trackers,
            net.minecraft.world.level.entity.EntityTickList ticking, List<Entity> saved) {
        var listener = allocate(MergeListener.class);
        listener.packets = packets;
        var viewer = allocate(ServerPlayer.class);
        viewer.connection = listener;
        return new PersistentEntitySectionManager<>(Entity.class, new LevelCallback<Entity>() {
            public void onCreated(Entity entity) {}
            public void onDestroyed(Entity entity) {}
            public void onSectionChange(Entity entity) {}
            public void onTickingStart(Entity entity) { ticking.add(entity); }
            public void onTickingEnd(Entity entity) { ticking.remove(entity); }
            public void onTrackingStart(Entity entity) {
                var type = entity.getType();
                var tracker = new net.minecraft.server.level.ServerEntity(level, entity,
                        net.minecraft.world.entity.UpdateInterval.periodic(type.updateInterval()),
                        type.trackDeltas(), packets);
                trackers.put(entity, tracker);
                tracker.sendPairingData(viewer, packets::add);
            }
            public void onTrackingEnd(Entity entity) {
                trackers.remove(entity).removePairing(viewer);
            }
        }, storage(saved));
    }

    /** 从一次跟踪同步结束到下一次结束。分开收集 tick 内的移除包和下一次常规同步。 */
    private static int mergeTracking(Official official, Writer out, boolean orb) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        level.blocks.put(BlockPos.asLong(2, -61, 0), Blocks.STONE.defaultBlockState());
        var packets = new DecorPackets(official.registries);
        var ticking = new net.minecraft.world.level.entity.EntityTickList();
        var trackers = new java.util.LinkedHashMap<Entity, net.minecraft.server.level.ServerEntity>();
        var manager = trackingSections(level, packets, trackers, ticking, null);
        manager.updateChunkStatus(new ChunkPos(0, 0), Visibility.TICKING);
        manager.processPendingLoads();
        level.live = true;
        level.tracked = new ArrayList<>();
        for (int i = 0; i < 2; i++) {
            Entity entity = orb
                    ? new ExperienceOrb(level, 2.5, -60, 0.5, 7)
                    : new ItemEntity(level, 2.5, -60, 0.5, new ItemStack(Items.GRAVEL, i + 1));
            entity.setId(FIRST_ITEM_ID + (orb ? 40 : 1) * i);
            entity.snapTo(2.5, -60, 0.5, 0, 0);
            entity.setDeltaMovement(0, 0, 0);
            entity.setOnGround(true);
            entity.tickCount = orb ? (i == 0 ? 1 : 19) : (i == 0 ? 0 : 38);
            level.tracked.add(entity);
            if (!manager.addNewEntity(entity)) throw new AssertionError("duplicate entity");
        }
        trackers.values().forEach(net.minecraft.server.level.ServerEntity::sendChanges);
        packets.take();
        out.write("{\"type\":\"mergeTracking\",\"orb\":" + orb + ",\"steps\":[");
        for (int tick = 1; tick <= 4; tick++) {
            ticking.forEach(entity -> {
                if (!entity.isRemoved()) {
                    entity.commonTick();
                    entity.tick();
                }
            });
            var immediate = packets.take();
            int[] counts = new int[2];
            for (int i = 0; i < counts.length; i++) {
                Entity row = level.tracked.get(i);
                counts[i] = row.isRemoved() ? -1 : row instanceof ItemEntity item
                        ? item.getItem().getCount() : (int) getField(ExperienceOrb.class, row, "count");
            }
            if (tick == 2 && level.tracked.getFirst().getRemovalReason() != Entity.RemovalReason.DISCARDED) {
                throw new AssertionError("merge removal " + level.tracked.getFirst().getRemovalReason());
            }
            if (tick == 2 && (counts[0] != -1 || counts[1] != (orb ? 2 : 3) || immediate.size() != 1)) {
                throw new AssertionError("missing merge " + Arrays.toString(counts) + " " + immediate);
            }
            trackers.values().forEach(net.minecraft.server.level.ServerEntity::sendChanges);
            if (tick > 1) out.write(",");
            out.write("{\"counts\":" + Arrays.toString(counts) + ",\"immediate\":" + jsonStrings(immediate)
                    + ",\"sync\":" + jsonStrings(packets.take()) + "}");
        }
        out.write("]}\n");
        return 1;
    }

    /** 两个展示框被同一个移动面推掉，低编号那个可选先离段再返回。
     * Break two frames with one moving face, optionally reentering the first frame's section. */
    private static int pistonTracking(Official official, Writer out, boolean reentered) throws Exception {
        var scene = Scene.items(official, new Long2ObjectOpenHashMap<>(), false);
        var level = scene.level;
        var packets = new DecorPackets(official.registries);
        var pos = new BlockPos(2, -59, 0);
        var state = Blocks.MOVING_PISTON.defaultBlockState().setValue(BlockStateProperties.FACING, Direction.EAST);
        level.blocks.put(pos.asLong(), state);
        attachPiston(scene, pos, Blocks.STONE.defaultBlockState(), Direction.EAST, true, false, 0);
        var manager = trackingSections(level, packets, new java.util.LinkedHashMap<>(),
                new net.minecraft.world.level.entity.EntityTickList(), null);
        manager.updateChunkStatus(new ChunkPos(0, 0), Visibility.TICKING);
        manager.updateChunkStatus(new ChunkPos(2, 0), Visibility.TICKING);
        manager.processPendingLoads();
        level.sections = manager.getEntityGetter();
        var first = new net.minecraft.world.entity.decoration.ItemFrame(level, pos, Direction.EAST);
        var second = new net.minecraft.world.entity.decoration.ItemFrame(level, pos, Direction.EAST);
        first.setId(FIRST_ITEM_ID);
        second.setId(FIRST_ITEM_ID + 1);
        if (!manager.addNewEntity(first) || !manager.addNewEntity(second)) throw new AssertionError("frames");
        if (reentered) {
            var at = first.position();
            first.setPos(at.add(32, 0, 0));
            first.setPos(at);
        }
        packets.take();
        var piston = (PistonMovingBlockEntity) level.getBlockEntity(pos);
        level.gameTime = 1;
        PistonMovingBlockEntity.tick(level, pos, state, piston);
        var sent = packets.take();
        if (!first.isRemoved() || !second.isRemoved() || sent.size() != 2) {
            throw new AssertionError("piston removal " + first.isRemoved() + " " + second.isRemoved() + " " + sent);
        }
        out.write("{\"type\":\"pistonTracking\",\"reentered\":" + reentered
                + ",\"packets\":" + jsonStrings(sent) + "}\n");
        return 1;
    }

    private static int pushTargetReentry(Official official, Writer out) throws Exception {
        var level = Scene.items(official, new Long2ObjectOpenHashMap<>(), false).level;
        var manager = new PersistentEntitySectionManager<>(Entity.class,
                new LevelCallback<Entity>() {
                    public void onCreated(Entity row) {}
                    public void onDestroyed(Entity row) {}
                    public void onTickingStart(Entity row) {}
                    public void onTickingEnd(Entity row) {}
                    public void onTrackingStart(Entity row) {}
                    public void onTrackingEnd(Entity row) {}
                    public void onSectionChange(Entity row) {}
                }, emptyStorage());
        manager.updateChunkStatus(new ChunkPos(0, 0), Visibility.TICKING);
        manager.updateChunkStatus(new ChunkPos(2, 0), Visibility.TICKING);
        manager.processPendingLoads();
        double[][] feet = {{0.05, 64.02, 0.02}, {0.02, 64.03, 0.01}};
        var ids = new IdentityHashMap<Entity, Integer>();
        List<Entity> items = new ArrayList<>();
        for (double[] at : feet) {
            Entity item = new ItemEntity(level, at[0], at[1], at[2], new ItemStack(Items.STONE));
            ids.put(item, items.size());
            items.add(item);
            if (!manager.addNewEntity(item)) throw new AssertionError("duplicate item");
        }
        Entity first = items.getFirst();
        first.setPos(first.position().add(32.0, 0.0, 0.0));
        first.setPos(feet[0][0], feet[0][1], feet[0][2]);
        List<Integer> order = new ArrayList<>();
        var area = new AABB(-0.1, 64, -0.1, 0.1, 65, 0.1);
        manager.getEntityGetter().get(area, e -> order.add(ids.get(e)));
        out.write("{\"type\":\"pushOrder\",\"reentered\":true,\"feet\":" + Arrays.deepToString(feet)
                + ",\"order\":" + order + "}\n");
        return 1;
    }

    /**
     * 移动中的活塞：`moving_piston` 的碰撞形状来自方块实体，不推进动画（不登记 ticker），
     * 逐刻考察实体在这一份形状上的落地、滑落和空形状穿越。
     *
     * Moving pistons: the shape comes from the block entity. The animation is frozen (no ticker),
     * so each tick tests landing, sliding and no-block-entity pass-through against one shape.
     */
    private static int blockEntityPushes(Official official, Writer out) throws Exception {
        String[] kinds = {"item", "cow", "falling", "tnt", "slime", "honey", "base", "lid", "extended_base", "boat", "boat_rider", "cactus", "lid_shulker"};
        BlockPos pos = new BlockPos(16, 64, 0);
        Direction dir = Direction.EAST;
        for (String kind : kinds) {
            for (boolean contact : new boolean[]{true, false}) {
                boolean lid = kind.startsWith("lid");
                boolean source = kind.equals("base") || kind.equals("extended_base");
                boolean extending = !kind.equals("base");
                BlockState moved = switch (kind) {
                    case "honey" -> Blocks.HONEY_BLOCK.defaultBlockState();
                    case "slime" -> Blocks.SLIME_BLOCK.defaultBlockState();
                    case "base" -> Blocks.PISTON.defaultBlockState().setValue(BlockStateProperties.FACING, dir);
                    case "extended_base" -> Blocks.PISTON_HEAD.defaultBlockState().setValue(BlockStateProperties.FACING, dir);
                    default -> Blocks.STONE.defaultBlockState();
                };
                BlockState state = (lid ? Blocks.SHULKER_BOX : Blocks.MOVING_PISTON)
                        .defaultBlockState().setValue(BlockStateProperties.FACING, dir);
                Scene scene = Scene.items(official, new Long2ObjectOpenHashMap<>(), false);
                FakeLevel level = scene.level;
                level.fullBlockChunks = kind.equals("lid_shulker") || kind.equals("cactus");
                level.blocks.put(pos.asLong(), state);
                if (lid) {
                    attachShulker(scene, pos, state, 0.0F);
                    ((ShulkerBoxBlockEntity) level.getBlockEntity(pos)).triggerEvent(1, 1);
                } else {
                    attachPiston(scene, pos, moved, dir, extending, source, 0.0F);
                }
                Vec3 start = switch (kind) {
                    case "honey" -> new Vec3(15.5, 64.9375, 0.5);
                    case "base", "extended_base" -> new Vec3(16.9, 64.45, 0.5);
                    case "lid_shulker" -> new Vec3(17.5, 64, 0.5);
                    case "lid" -> new Vec3(17.15, 64.4, 0.5);
                    default -> new Vec3(15.96, 64.4, 0.5);
                };
                if (!contact && !kind.equals("honey")) start = start.add(0, 0, 2);
                Entity entity = switch (kind) {
                    case "boat", "boat_rider" -> new Boat(EntityTypes.OAK_BOAT, level, () -> Items.OAK_BOAT);
                    case "lid_shulker" -> EntityTypes.SHULKER.create(level, EntitySpawnReason.COMMAND);
                    case "cow", "cactus" -> EntityTypes.COW.create(level, EntitySpawnReason.COMMAND);
                    case "tnt" -> new PrimedTnt(level, start.x, start.y, start.z, null);
                    case "falling" -> FallingBlockEntity.fall(level, new BlockPos(10, 80, 0), Blocks.SAND.defaultBlockState());
                    default -> new ItemEntity(level, start.x, start.y, start.z, new ItemStack(Items.STONE));
                };
                level.tracked = List.of(entity);
                entity.setPos(start);
                Entity rider = null;
                if (kind.equals("boat_rider")) {
                    rider = EntityTypes.COW.create(level, EntitySpawnReason.COMMAND);
                    rider.setPos(start);
                    if (!rider.startRiding(entity, true, false)) throw new IllegalStateException("unmounted rider");
                    level.tracked = List.of(entity, rider);
                }
                if (kind.equals("cactus")) level.blocks.put(pos.east().asLong(), Blocks.CACTUS.defaultBlockState());
                if (kind.equals("lid_shulker")) {
                    setRandom(entity, 17L);
                    var candidate = RandomSource.create(17L);
                    BlockPos floor = entity.blockPosition().offset(candidate.nextInt(17) - 8, candidate.nextInt(17) - 9, candidate.nextInt(17) - 8);
                    level.blocks.put(floor.asLong(), Blocks.STONE.defaultBlockState());
                }
                entity.setOnGround(contact && kind.equals("honey"));
                entity.setDeltaMovement(0.125, -0.375, 0.25);
                out.write("{\"type\":\"blockPush\",\"kind\":\"" + kind + "\",\"contact\":" + contact
                        + ",\"state\":" + Block.getId(state) + ",\"moved\":" + Block.getId(moved)
                        + ",\"extending\":" + extending + ",\"source\":" + source
                        + ",\"start\":" + Arrays.toString(new double[]{start.x, start.y, start.z}) + ",\"frames\":[");
                for (int tick = 1; tick <= (lid ? 11 : 2); tick++) {
                    level.gameTime = tick;
                    float progress, previous;
                    if (lid) {
                        var box = (ShulkerBoxBlockEntity) level.getBlockEntity(pos);
                        if (tick == 11) box.triggerEvent(1, 0);
                        ShulkerBoxBlockEntity.tick(level, pos, state, box);
                        progress = box.getProgress(1.0F);
                        previous = box.getProgress(0.0F);
                    } else {
                        var piston = (PistonMovingBlockEntity) level.getBlockEntity(pos);
                        PistonMovingBlockEntity.tick(level, pos, state, piston);
                        progress = piston.getProgress(1.0F);
                        previous = piston.getProgress(0.0F);
                    }
                    Vec3 velocity = entity.getDeltaMovement();
                    long[] frame = {Double.doubleToRawLongBits(entity.getX()), Double.doubleToRawLongBits(entity.getY()),
                            Double.doubleToRawLongBits(entity.getZ()), Double.doubleToRawLongBits(velocity.x),
                            Double.doubleToRawLongBits(velocity.y), Double.doubleToRawLongBits(velocity.z),
                            Float.floatToRawIntBits(previous), Float.floatToRawIntBits(progress)};
                    if (kind.equals("cactus")) {
                        frame = Arrays.copyOf(frame,9);
                        frame[8] = Float.floatToRawIntBits(((net.minecraft.world.entity.LivingEntity) entity).getHealth());
                    }
                    if (rider != null) {
                        frame = Arrays.copyOf(frame, 14);
                        double[] riderMotion = {rider.getX(), rider.getY(), rider.getZ(), rider.getDeltaMovement().x,
                                rider.getDeltaMovement().y, rider.getDeltaMovement().z};
                        for (int n = 0; n < riderMotion.length; n++) frame[8 + n] = Double.doubleToRawLongBits(riderMotion[n]);
                    }
                    if (tick > 1) out.write(",");
                    out.write(Arrays.toString(frame));
                }
                if (kind.equals("lid_shulker") && entity.position().equals(start) == contact) throw new IllegalStateException("shulker teleport control");
                if (kind.equals("cactus") && (((net.minecraft.world.entity.LivingEntity) entity).getHealth() < 10.0F) != contact)
                    throw new IllegalStateException("cactus damage control");
                out.write("]}\n");
            }
        }
        return kinds.length * 2;
    }

    private static int movingPistonCollision(Official official, Writer out) throws Exception {
        BlockState moving = Blocks.MOVING_PISTON.defaultBlockState()
                .setValue(MovingPistonBlock.FACING, Direction.UP);
        // 伸出中：被推的石头按 getExtendedProgress(0.5) 往下挪半格。
        Long2ObjectOpenHashMap<BlockState> extending = new Long2ObjectOpenHashMap<>();
        extending.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        extending.put(BlockPos.asLong(0, 65, 0), moving);
        playPistonFalling(official, out, "piston_extending_falling", extending,
                Blocks.SAND.defaultBlockState(), 0, 68, 0, new BlockPos(0, 65, 0),
                Blocks.STONE.defaultBlockState(), Direction.UP, true, false, 0.5f, 20);
        playPistonItem(official, out, "piston_extending_item", extending,
                new BlockPos(0, 65, 0), Blocks.STONE.defaultBlockState(), Direction.UP,
                true, false, 0.5f, 20);

        // 缩回中的源活塞：底座的伸出形状 + 活塞头按 getExtendedProgress(0.5) 往上挪半格。
        BlockState base = Blocks.PISTON.defaultBlockState()
                .setValue(net.minecraft.world.level.block.piston.PistonBaseBlock.FACING, Direction.UP);
        Long2ObjectOpenHashMap<BlockState> retracting = new Long2ObjectOpenHashMap<>();
        retracting.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        retracting.put(BlockPos.asLong(0, 65, 0), moving);
        playPistonFalling(official, out, "piston_retracting_falling", retracting,
                Blocks.SAND.defaultBlockState(), 0, 68, 0, new BlockPos(0, 65, 0),
                base, Direction.UP, false, true, 0.5f, 20);
        playPistonItem(official, out, "piston_retracting_item", retracting,
                new BlockPos(0, 65, 0), base, Direction.UP, false, true, 0.5f, 20);
        return 4;
    }

    /**
     * 开着盖子的潜影盒，以及细雪上的下落方块：形状由方块实体和实体上下文决定。
     *
     * An open shulker box and a falling block in powder snow: the shapes come from
     * a block entity and the entity collision context respectively.
     */
    private static int dynamicShapeCollision(Official official, Writer out) throws Exception {
        BlockPos boxPos = new BlockPos(0, 65, 0);
        BlockState shulker = Blocks.SHULKER_BOX.defaultBlockState()
                .setValue(ShulkerBoxBlock.FACING, Direction.UP);
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        blocks.put(boxPos.asLong(), shulker);
        blocks.put(BlockPos.asLong(0, 68, 0), Blocks.POWDER_SNOW.defaultBlockState());
        Scene scene = Scene.start(official, "falling", Blocks.SAND.defaultBlockState(),
                0, 70, 0, blocks, 1L, 1L, null, null, 1);
        attachShulker(scene, boxPos, shulker, 1.0f);
        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        for (int tick = 0; tick < 20; tick++) {
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"dynamic_shapes_falling\"");
        out.write(",\"kind\":\"falling\",\"state\":");
        out.write(Integer.toString(Block.getId(Blocks.SAND.defaultBlockState())));
        out.write(",\"x\":0,\"y\":70,\"z\":0");
        out.write(",\"levelSeed\":1,\"entitySeed\":1,\"hurts\":null,\"fuse\":null");
        out.write(",\"shulkers\":[{\"x\":0,\"y\":65,\"z\":0,\"progress\":1.0}]");
        out.write(",\"blocks\":");
        writeBlocks(out, blocks);
        out.write(",\"steps\":");
        out.write(steps.toString());
        out.write("}\n");
        return 1;
    }

    private static void attachShulker(
            Scene scene, BlockPos pos, BlockState state, float progress) throws Exception {
        ShulkerBoxBlockEntity shulker = new ShulkerBoxBlockEntity(pos, state);
        set(ShulkerBoxBlockEntity.class, shulker, "progress", progress);
        set(ShulkerBoxBlockEntity.class, shulker, "progressOld", progress);
        shulker.setLevel(scene.level);
        // 只放进 `getBlockEntity` 用的表，不登记 ticker：官方场景不跑方块实体。
        scene.level.blockEntities.put(pos.asLong(), shulker);
    }

    private static void attachPiston(
            Scene scene,
            BlockPos pos,
            BlockState moved,
            Direction facing,
            boolean extending,
            boolean source,
            float progress) {
        PistonMovingBlockEntity piston = (PistonMovingBlockEntity) MovingPistonBlock.newMovingBlockEntity(
                pos, scene.level.getBlockState(pos), moved, facing, extending, source);
        set(PistonMovingBlockEntity.class, piston, "progress", progress);
        set(PistonMovingBlockEntity.class, piston, "progressO", progress);
        piston.setLevel(scene.level);
        // 只放进 `getBlockEntity` 用的表，不登记 ticker：官方 `Scene.tick` 不跑方块实体。
        scene.level.blockEntities.put(pos.asLong(), piston);
    }

    private static void playPistonFalling(
            Official official,
            Writer out,
            String name,
            Long2ObjectOpenHashMap<BlockState> blocks,
            BlockState state,
            int x,
            int y,
            int z,
            BlockPos pistonPos,
            BlockState moved,
            Direction facing,
            boolean extending,
            boolean source,
            float progress,
            int ticks)
            throws Exception {
        Scene scene = Scene.start(official, "falling", state, x, y, z, blocks, 1L, 1L, null, null, 1);
        attachPiston(scene, pistonPos, moved, facing, extending, source, progress);
        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        for (int tick = 0; tick < ticks; tick++) {
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"");
        out.write(name);
        out.write("\",\"kind\":\"falling\",\"state\":");
        out.write(Integer.toString(Block.getId(state)));
        out.write(",\"x\":");
        out.write(Integer.toString(x));
        out.write(",\"y\":");
        out.write(Integer.toString(y));
        out.write(",\"z\":");
        out.write(Integer.toString(z));
        out.write(",\"levelSeed\":1,\"entitySeed\":1,\"hurts\":null,\"fuse\":null");
        out.write(",\"shapes\":");
        writePistonShapes(out, pistonPos, (PistonMovingBlockEntity) scene.level.getBlockEntity(pistonPos));
        out.write(",\"pistons\":");
        writePiston(out, pistonPos, moved, facing, extending, source, progress);
        out.write(",\"blocks\":");
        writeBlocks(out, blocks);
        out.write(",\"steps\":");
        out.write(steps.toString());
        out.write("}\n");
    }

    private static void playPistonItem(
            Official official,
            Writer out,
            String name,
            Long2ObjectOpenHashMap<BlockState> blocks,
            BlockPos pistonPos,
            BlockState moved,
            Direction facing,
            boolean extending,
            boolean source,
            float progress,
            int ticks)
            throws Exception {
        Scene scene = Scene.items(official, blocks, false);
        attachPiston(scene, pistonPos, moved, facing, extending, source, progress);
        scene.spawnItem(0.5, 68.0, 0.5, new ItemStack(Items.COBBLESTONE, 1), 10);
        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        for (int tick = 0; tick < ticks; tick++) {
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"");
        out.write(name);
        out.write("\",\"kind\":\"item\",\"state\":0,\"x\":0,\"y\":0,\"z\":0");
        out.write(",\"levelSeed\":1,\"entitySeed\":1,\"hurts\":null,\"fuse\":null");
        out.write(",\"item\":");
        out.write(Integer.toString(BuiltInRegistries.ITEM.getId(Items.COBBLESTONE)));
        out.write(",\"count\":1,\"px\":0.5,\"py\":68.0,\"pz\":0.5,\"pickupDelay\":10");
        out.write(",\"hopper\":false");
        out.write(",\"shapes\":");
        writePistonShapes(out, pistonPos, (PistonMovingBlockEntity) scene.level.getBlockEntity(pistonPos));
        out.write(",\"pistons\":");
        writePiston(out, pistonPos, moved, facing, extending, source, progress);
        out.write(",\"blocks\":");
        writeBlocks(out, blocks);
        out.write(",\"steps\":");
        out.write(steps.toString());
        out.write("}\n");
    }

    private static void writePistonShapes(
            Writer out,
            BlockPos pos,
            PistonMovingBlockEntity piston)
            throws Exception {
        VoxelShape shape = piston.getCollisionShape(null, pos);
        out.write("[");
        boolean first = true;
        for (AABB box : shape.toAabbs()) {
            if (!first) {
                out.write(',');
            }
            first = false;
            out.write("[");
            out.write(Double.toString(box.minX));
            out.write(",");
            out.write(Double.toString(box.minY));
            out.write(",");
            out.write(Double.toString(box.minZ));
            out.write(",");
            out.write(Double.toString(box.maxX));
            out.write(",");
            out.write(Double.toString(box.maxY));
            out.write(",");
            out.write(Double.toString(box.maxZ));
            out.write("]");
        }
        out.write("]");
    }

    private static void writePiston(
            Writer out,
            BlockPos pos,
            BlockState moved,
            Direction facing,
            boolean extending,
            boolean source,
            float progress)
            throws Exception {
        out.write("[{\"x\":");
        out.write(Integer.toString(pos.getX()));
        out.write(",\"y\":");
        out.write(Integer.toString(pos.getY()));
        out.write(",\"z\":");
        out.write(Integer.toString(pos.getZ()));
        out.write(",\"state\":");
        out.write(Integer.toString(Block.getId(moved)));
        out.write(",\"facing\":");
        out.write(Integer.toString(facing.get3DDataValue()));
        out.write(",\"extending\":");
        out.write(Boolean.toString(extending));
        out.write(",\"source\":");
        out.write(Boolean.toString(source));
        out.write(",\"progress\":");
        out.write(Float.toString(progress));
        out.write("}]");
    }

    /** 物品从空中落到石头上。速度用实体自己的随机源，和 `spawnAtLocation` 一样。 */
    private static int itemFall(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        playItem(official, out, "item_fall", Items.COBBLESTONE, 1, 0.5, 70.0, 0.5, 10, blocks, false, 40);
        return 1;
    }

    /** 水里上浮。 */
    private static int itemWater(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 63, 0), Blocks.STONE.defaultBlockState());
        for (int y = 64; y <= 68; y++) {
            blocks.put(BlockPos.asLong(0, y, 0), Blocks.WATER.defaultBlockState());
        }
        playItem(official, out, "item_water", Items.COBBLESTONE, 1, 0.5, 66.0, 0.5, 10, blocks, false, 40);
        return 1;
    }

    /** 岩浆里上浮，并按官方扣血。 */
    private static int itemLava(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 63, 0), Blocks.STONE.defaultBlockState());
        for (int y = 64; y <= 68; y++) {
            blocks.put(BlockPos.asLong(0, y, 0), Blocks.LAVA.defaultBlockState());
        }
        playItem(official, out, "item_lava", Items.COBBLESTONE, 1, 0.5, 66.0, 0.5, 10, blocks, false, 30);
        return 1;
    }

    /**
     * 着火的物品掉进分层炼药锅：`LayeredCauldronBlock.entityInside` 在 `EXTINGUISH` 之前让锅降一层
     * （细雪锅先换成同层数的水锅），`Entity.mayInteract` 对物品恒真；然后灭火。
     *
     * A burning item drops into a layered cauldron: `LayeredCauldronBlock.entityInside` lowers
     * it one level before `EXTINGUISH` (a powder snow cauldron first becomes a water cauldron of
     * the same level), `Entity.mayInteract` being always true for items; then the fire goes out.
     */
    private static int itemCauldronFire(Official official, Writer out) throws Exception {
        BlockState[] cauldrons = {
            Blocks.WATER_CAULDRON.defaultBlockState()
                    .setValue(net.minecraft.world.level.block.LayeredCauldronBlock.LEVEL, 3),
            Blocks.POWDER_SNOW_CAULDRON.defaultBlockState()
                    .setValue(net.minecraft.world.level.block.LayeredCauldronBlock.LEVEL, 1),
        };
        String[] names = {"item_water_cauldron_fire", "item_powder_snow_cauldron_fire"};
        for (int i = 0; i < cauldrons.length; i++) {
            Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
            blocks.put(BlockPos.asLong(0, 63, 0), Blocks.STONE.defaultBlockState());
            blocks.put(BlockPos.asLong(0, 64, 0), cauldrons[i]);
            // 直接放在锅里（锅底以上）：物品生成时的水平速度会把它从高处带出锅口。
            // Spawned inside the cauldron, above its floor: the spawn's horizontal velocity would
            // carry an item dropped from higher up past the rim.
            playBurningItem(official, out, names[i], Items.COBBLESTONE, 1, 0.5, 64.3, 0.5, 10, blocks, 12, 100);
        }
        return cauldrons.length;
    }

    /** 两堆同类物品靠在一起，按官方合并。 */
    private static int itemMerge(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.STONE.defaultBlockState());
        playItem(
                official,
                out,
                "item_merge",
                Items.COBBLESTONE,
                20,
                0.5,
                65.2,
                0.5,
                10,
                blocks,
                false,
                45,
                new double[] {0.55, 65.2, 0.5, 10});
        return 1;
    }

    /**
     * 后生成（uid 大）的那一堆落地时把先生成、已经静止的那一堆并掉：官方 `discard` 当场离表，
     * 被并掉的那一堆这一拍结束时是已移除、数量 0，下一拍不再出现。
     *
     * The later (larger uid) stack lands and merges away the earlier, resting one, which
     * has already ticked this tick: vanilla `discard` takes it out at once, so it ends the
     * tick removed with count 0 and is gone the next tick.
     */
    private static int itemMergeIntoLater(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        for (int x = -3; x <= 3; x++) {
            for (int z = -3; z <= 3; z++) {
                blocks.put(BlockPos.asLong(x, 63, z), Blocks.STONE.defaultBlockState());
            }
        }
        playItem(
                official,
                out,
                "item_merge_into_later",
                Items.COBBLESTONE,
                1,
                0.5,
                64.0,
                0.5,
                10,
                blocks,
                false,
                ITEM_MERGE_INTO_LATER_TICKS,
                new double[] {ITEM_MERGE_INTO_LATER_X, ITEM_MERGE_INTO_LATER_Y, ITEM_MERGE_INTO_LATER_Z, 2, 41});
        return 1;
    }

    /**
     * 第二堆从 (-1.03, 66, 1.29) 落下，第 57 刻（它自己的第 16 刻）落地时正好跨过 x = 0，
     * 合并周期变成 2，就在静止的第一堆旁边查邻居。第一堆的合并周期在第 40、80 刻，错开。
     *
     * The second stack drops from (-1.03, 66, 1.29) and lands at tick 57 (its own tick 16)
     * crossing x = 0, so its merge interval is 2 and it checks right next to the resting
     * first stack, whose checks fall on ticks 40 and 80.
     */
    private static final int ITEM_MERGE_INTO_LATER_TICKS = 64;
    private static final double ITEM_MERGE_INTO_LATER_X = -1.03;
    private static final double ITEM_MERGE_INTO_LATER_Y = 66.0;
    private static final double ITEM_MERGE_INTO_LATER_Z = 1.29;

    /** 物品和漏斗方块重叠，走 `HopperBlock.entityInside`。 */
    private static int itemHopper(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.HOPPER.defaultBlockState());
        playItem(official, out, "item_hopper", Items.COBBLESTONE, 1, 0.5, 64.5, 0.5, 10, blocks, true, 8);
        return 1;
    }

    /** 物品只在吸取盒上半截，等漏斗 tick 的 `suckInItems`。 */
    private static int itemAboveHopper(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 64, 0), Blocks.HOPPER.defaultBlockState());
        playItem(official, out, "item_above_hopper", Items.COBBLESTONE, 1, 0.5, 65.2, 0.5, 0, blocks, true, 8);
        return 1;
    }

    /** 生存模式，延迟为 0，站在物品上就捡走。 */
    private static int itemPickup(Official official, Writer out) throws Exception {
        playPickup(official, out, "item_pickup", 5, 0, false, false, 0, 4);
        return 1;
    }

    /** 快捷栏已经有 63 个，再捡 5 个，剩下的留在地上。 */
    private static int itemPickupPartial(Official official, Writer out) throws Exception {
        playPickup(official, out, "item_pickup_partial", 5, 0, false, false, 63, 4);
        return 1;
    }

    /** 创造模式背包全满时，捡不进去的物品被清掉，地上也不留。 */
    private static int itemPickupCreativeFull(Official official, Writer out) throws Exception {
        playPickup(official, out, "item_pickup_creative_full", 1, 0, true, false, -1, 4);
        return 1;
    }

    /** 旁观模式不捡。 */
    private static int itemPickupSpectator(Official official, Writer out) throws Exception {
        playPickup(official, out, "item_pickup_spectator", 1, 0, false, true, 0, 20);
        return 1;
    }

    /** 默认延迟 10。捡起发生在延迟减到 0 的下一拍。 */
    private static int itemPickupDelay(Official official, Writer out) throws Exception {
        playPickup(official, out, "item_pickup_delay", 1, 10, false, false, 0, 16);
        return 1;
    }

    /** `INFINITE_PICKUP_DELAY` 不减，也捡不起来。 */
    private static int itemPickupInfinite(Official official, Writer out) throws Exception {
        playPickup(official, out, "item_pickup_infinite", 1, 32767, false, false, 0, 8);
        return 1;
    }

    private static void playPickup(
            Official official,
            Writer out,
            String name,
            int count,
            int pickupDelay,
            boolean creative,
            boolean spectator,
            int prefill,
            int ticks)
            throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 63, 0), Blocks.STONE.defaultBlockState());
        Scene scene = Scene.items(official, blocks, false);
        scene.player = touchPlayer(creative);
        scene.spectator = spectator;
        if (prefill < 0) {
            ItemStack stone = new ItemStack(Items.STONE, Items.STONE.getDefaultMaxStackSize());
            for (int slot = 0; slot < 36; slot++) {
                scene.player.getInventory().setItem(slot, stone.copy());
            }
        } else if (prefill > 0) {
            scene.player.getInventory().setItem(0, new ItemStack(Items.COBBLESTONE, prefill));
        }
        scene.spawnItem(0.5, 64.5, 0.5, new ItemStack(Items.COBBLESTONE, count), pickupDelay, true);
        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        for (int tick = 0; tick < ticks; tick++) {
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"");
        out.write(name);
        out.write("\",\"kind\":\"item\",\"state\":0,\"x\":0,\"y\":0,\"z\":0");
        out.write(",\"levelSeed\":1,\"entitySeed\":1,\"hurts\":null,\"fuse\":null");
        out.write(",\"item\":");
        out.write(Integer.toString(BuiltInRegistries.ITEM.getId(Items.COBBLESTONE)));
        out.write(",\"count\":");
        out.write(Integer.toString(count));
        out.write(",\"px\":0.5,\"py\":64.5,\"pz\":0.5,\"pickupDelay\":");
        out.write(Integer.toString(pickupDelay));
        out.write(",\"hopper\":false,\"player\":{\"creative\":");
        out.write(Boolean.toString(creative));
        out.write(",\"spectator\":");
        out.write(Boolean.toString(spectator));
        out.write(",\"prefill\":");
        out.write(Integer.toString(prefill));
        Item fill = prefill < 0 ? Items.STONE : Items.COBBLESTONE;
        int fillCount = prefill < 0 ? Items.STONE.getDefaultMaxStackSize() : Math.max(prefill, 0);
        out.write(",\"fillItem\":");
        out.write(Integer.toString(BuiltInRegistries.ITEM.getId(fill)));
        out.write(",\"fillCount\":");
        out.write(Integer.toString(fillCount));
        out.write("},\"blocks\":");
        writeBlocks(out, blocks);
        out.write(",\"steps\":");
        out.write(steps.toString());
        out.write("}\n");
    }

    /**
     * 官方 `ExperienceOrb.playerTouch` 的逐刻对拍：经验球放在玩家脚边，主手放一把
     * 带（或不带）经验修补的损坏剑。每刻先递减 `takeXpDelay`，再按 `Player.aiStep`
     * 从唯一的球里抽一颗碰。记录玩家经验三字段、score、冷却、球的 count / 是否消失、
     * `take` 次数和剑的 damage。
     */
    private static int orbPickup(Official official, Writer out) throws Exception {
        int cases = 0;
        Object[][] specs = {
            // value, count, delay, damage, mending, xpLevel, progress, xpTotal, seed, ticks, spectator
            {7, 1, 0, 0, false, 0, 0.0f, 0, 0x1234_5678L, 3, false},
            {17, 3, 0, 0, false, 0, 0.0f, 0, 0x1234_5678L, 6, false},
            {7, 1, 2, 0, false, 0, 0.0f, 0, 0x1234_5678L, 5, false},
            {7, 1, 0, 100, true, 0, 0.0f, 0, 0x1234_5678L, 2, false},
            {25, 1, 0, 3, true, 5, 0.5f, 37, 0x1234_5678L, 2, false},
            {1, 1, 0, 10, true, 30, 0.25f, 2000, 0x5eed_1234L, 2, false},
            {2477, 2, 0, 500, true, 0, 0.0f, 0, 0x1234_5678L, 4, false},
            {7, 1, 0, 0, false, 0, 0.0f, 0, 0x1234_5678L, 3, true},
            {25, 1, 0, 100, true, 3, 0.0f, 17, 0x5eed_1234L, 3, true},
        };
        for (int index = 0; index < specs.length; index++) {
            Object[] spec = specs[index];
            int value = (int) spec[0];
            int count = (int) spec[1];
            int delay = (int) spec[2];
            int damage = (int) spec[3];
            boolean mending = (boolean) spec[4];
            int xpLevel = (int) spec[5];
            float progress = (float) spec[6];
            int xpTotal = (int) spec[7];
            long seed = (long) spec[8];
            int ticks = (int) spec[9];
            boolean spectator = (boolean) spec[10];

            Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
            blocks.put(BlockPos.asLong(0, 63, 0), Blocks.STONE.defaultBlockState());
            Scene scene = Scene.items(official, blocks, false);
            TouchPlayer player = orbPlayer(scene.level, seed, xpLevel, progress, xpTotal, delay);
            ItemStack sword = new ItemStack(Items.DIAMOND_SWORD);
            if (damage > 0) {
                sword.set(DataComponents.DAMAGE, damage);
            }
            if (mending) {
                ItemEnchantments.Mutable enchants = new ItemEnchantments.Mutable(ItemEnchantments.EMPTY);
                enchants.set(official.registries.lookupOrThrow(Registries.ENCHANTMENT)
                        .getOrThrow(Enchantments.MENDING), 1);
                sword.set(DataComponents.ENCHANTMENTS, enchants.toImmutable());
            }
            player.getInventory().setItem(0, sword);
            ExperienceOrb orb = new ExperienceOrb(scene.level, 0.5, 64.5, 0.5, value);
            scene.level.addFreshEntity(orb);
            set(ExperienceOrb.class, orb, "count", count);

            StringBuilder steps = new StringBuilder("[");
            writeOrbStep(steps, player, orb);
            for (int tick = 0; tick < ticks; tick++) {
                // `Player.tick` 每刻先减冷却；`Player.aiStep` 再从附近球里抽一颗。
                if (player.takeXpDelay > 0) {
                    player.takeXpDelay -= 1;
                }
                // `Player.aiStep` 有 `getHealth() > 0 && !isSpectator()` 的门，
                // 旁观者连 `Util.getRandom` 都不取，也不碰球。
                // `Player.aiStep` is gated by `getHealth() > 0 && !isSpectator()`,
                // so a spectator draws nothing and touches no orb.
                if (!spectator && !orb.isRemoved()) {
                    // 只有一颗球，`Util.getRandom` 仍会取一次 `nextInt(1)`。
                    player.getRandom().nextInt(1);
                    orb.playerTouch(player);
                }
                steps.append(',');
                writeOrbStep(steps, player, orb);
            }
            steps.append(']');
            java.io.StringWriter blockText = new java.io.StringWriter();
            writeBlocks(blockText, blocks);
            StringBuilder tail = new StringBuilder();
            tail.append(",\"orbValue\":").append(value);
            tail.append(",\"orbCount\":").append(count);
            tail.append(",\"orbDelay\":").append(delay);
            tail.append(",\"orbDamage\":").append(damage);
            tail.append(",\"orbMending\":").append(mending);
            tail.append(",\"orbLevel\":").append(xpLevel);
            tail.append(",\"orbProgress\":").append(Float.floatToRawIntBits(progress));
            tail.append(",\"orbTotal\":").append(xpTotal);
            tail.append(",\"orbSeed\":").append(seed);
            tail.append(",\"orbSpectator\":").append(spectator);
            tail.append(",\"orbSteps\":").append(steps).append("}\n");
            out.write("{\"type\":\"case\",\"name\":\"orb_pickup_" + index + "\",\"kind\":\"orb_pickup\"");
            out.write(",\"state\":0,\"x\":0,\"y\":0,\"z\":0,\"levelSeed\":1,\"entitySeed\":1");
            out.write(",\"hurts\":null,\"fuse\":null,\"blocks\":");
            out.write(blockText.toString());
            out.write(tail.toString());
            cases += 1;
        }
        return cases;
    }

    private static void writeOrbStep(StringBuilder out, TouchPlayer player, ExperienceOrb orb)
            throws Exception {
        out.append('[').append(player.experienceLevel);
        out.append(',').append(Float.floatToRawIntBits(player.experienceProgress));
        out.append(',').append(player.totalExperience);
        out.append(',').append(player.xpScore);
        out.append(',').append(player.takeXpDelay);
        out.append(',').append((int) getField(ExperienceOrb.class, orb, "count"));
        out.append(',').append(orb.isRemoved() ? 1 : 0);
        out.append(',').append(player.takeCount);
        out.append(',').append(player.getInventory().getItem(0).getDamageValue());
        out.append(']');
    }

    private static Object getField(Class<?> owner, Object target, String name) throws Exception {
        Field field = owner.getDeclaredField(name);
        field.setAccessible(true);
        return field.get(target);
    }

    /** 经验球场景的假玩家：覆盖 `increaseScore` / `take`，避开没初始化的实体数据。 */
    private static TouchPlayer orbPlayer(FakeLevel level, long seed, int xpLevel, float progress,
            int xpTotal, int delay) {
        TouchPlayer player = touchPlayer(false);
        set(net.minecraft.world.entity.Entity.class, player, "level", level);
        set(net.minecraft.world.entity.Entity.class, player, "random", RandomSource.create(seed));
        set(net.minecraft.world.entity.LivingEntity.class, player, "equipment",
                new PlayerEquipment(player));
        set(Player.class, player, "experienceLevel", xpLevel);
        set(Player.class, player, "experienceProgress", progress);
        set(Player.class, player, "totalExperience", xpTotal);
        player.takeXpDelay = delay;
        return player;
    }

    /** 不跑构造函数。`take`、`awardStat`、`onItemPickup` 都是空的，避免假玩家碰到空的统计和区块。 */
    private static TouchPlayer touchPlayer(boolean creative) {
        TouchPlayer player = allocate(TouchPlayer.class);
        Abilities abilities = new Abilities();
        abilities.instabuild = creative;
        put(player, Player.class, "abilities", abilities);
        Inventory inventory = new Inventory(player, new PlayerEquipment(player));
        put(player, Player.class, "inventory", inventory);
        return player;
    }

    /** 装着两件东西的收纳袋掉进岩浆：血量归零时 `onDestroyed` 把内容物原地掉出来。 */
    private static int bundleDestroyed(Official official, Writer out) throws Exception {
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        blocks.put(BlockPos.asLong(0, 63, 0), Blocks.STONE.defaultBlockState());
        for (int y = 64; y <= 68; y++) {
            blocks.put(BlockPos.asLong(0, y, 0), Blocks.LAVA.defaultBlockState());
        }
        Scene scene = Scene.items(official, blocks, false);
        // 官方 `ItemStack.onDestroyed` → `ItemUtils.onContainerDestroyed`：
        // 内容物以位置构造函数、无拾取延迟地掉在收纳袋实体的位置。
        // 夹具按 `level.entitySeeds` 给新实体换种并重放构造取数，
        // 和 Bamboo 的生成顺序一致；题目只比这两件掉落物。
        ItemStack bundle = new ItemStack(Items.BUNDLE);
        java.util.List<ItemStackTemplate> contents = new ArrayList<>();
        contents.add(new ItemStackTemplate(Items.STONE, 7));
        contents.add(new ItemStackTemplate(Items.DIRT, 3));
        bundle.set(DataComponents.BUNDLE_CONTENTS, new BundleContents(contents));
        bundle.onDestroyed(new ItemEntity(scene.level, 0.5, 66.0, 0.5, bundle));
        java.util.List<ItemStack> pieces = new ArrayList<>();
        for (Entity fresh : new ArrayList<>(scene.level.fresh)) {
            if (fresh instanceof ItemEntity ground) {
                pieces.add(ground.getItem().copy());
            }
        }
        scene.level.fresh.clear();
        for (int i = 0; i < pieces.size(); i++) {
            scene.spawnItem(0.5, 66.0, 0.5, pieces.get(i), 0, true);
        }
        // 官方 `onDestroyed` 生成的两件物品用了构造时的未播种随机源；
        // 夹具按 Bamboo 的实体种子源逐个重放朝向和速度，但 ID 要按生成顺序对齐。
        for (int i = 0; i < scene.active.size(); i++) {
            Entity entity = scene.active.get(i);
            long seed = scene.level.entitySeed(scene.level.firstId + i);
            seedIdentity(entity, seed);
            RandomSource random = entity.getRandom();
            random.nextFloat();
            entity.setYRot(random.nextFloat() * 360.0F);
            entity.setDeltaMovement(random.nextDouble() * 0.2 - 0.1, 0.2,
                    random.nextDouble() * 0.2 - 0.1);
        }
        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        for (int tick = 0; tick < 30; tick++) {
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"bundle_destroyed\"");
        out.write(",\"kind\":\"item\",\"state\":0,\"x\":0,\"y\":0,\"z\":0");
        out.write(",\"levelSeed\":1,\"entitySeed\":1,\"hurts\":null,\"fuse\":null");
        out.write(",\"item\":");
        out.write(Integer.toString(BuiltInRegistries.ITEM.getId(Items.BUNDLE)));
        out.write(",\"count\":1,\"px\":0.5,\"py\":66.0,\"pz\":0.5,\"pickupDelay\":10");
        out.write(",\"bundleContents\":[");
        out.write(Integer.toString(BuiltInRegistries.ITEM.getId(Items.STONE)));
        out.write(",7,");
        out.write(Integer.toString(BuiltInRegistries.ITEM.getId(Items.DIRT)));
        out.write(",3]");
        out.write(",\"hopper\":false,\"blocks\":");
        writeBlocks(out, blocks);
        out.write(",\"steps\":");
        out.write(steps.toString());
        out.write("}\n");
        return 1;
    }

    private static void playItem(
            Official official,
            Writer out,
            String name,
            net.minecraft.world.item.Item item,
            int count,
            double x,
            double y,
            double z,
            int pickupDelay,
            Long2ObjectMap<BlockState> blocks,
            boolean hopper,
            int ticks,
            double... extra)
            throws Exception {
        playItem(official, out, name, item, count, x, y, z, pickupDelay, blocks, hopper, ticks, 0, extra);
    }

    /** [`playItem`]，主物品生成后点着 `fire` 刻。 / [`playItem`] with the main item set burning for `fire` ticks. */
    private static void playBurningItem(
            Official official,
            Writer out,
            String name,
            net.minecraft.world.item.Item item,
            int count,
            double x,
            double y,
            double z,
            int pickupDelay,
            Long2ObjectMap<BlockState> blocks,
            int ticks,
            int fire)
            throws Exception {
        playItem(official, out, name, item, count, x, y, z, pickupDelay, blocks, false, ticks, fire, new double[0]);
    }

    private static void playItem(
            Official official,
            Writer out,
            String name,
            net.minecraft.world.item.Item item,
            int count,
            double x,
            double y,
            double z,
            int pickupDelay,
            Long2ObjectMap<BlockState> blocks,
            boolean hopper,
            int ticks,
            int fire,
            double[] extra)
            throws Exception {
        Scene scene = Scene.items(official, blocks, hopper);
        scene.spawnItem(x, y, z, new ItemStack(item, count), pickupDelay);
        if (fire != 0) {
            scene.active.getLast().setRemainingFireTicks(fire);
        }
        // 第五个数是第二堆晚生成的刻数：在第这么多刻的 tick 之前生成。
        // A fifth number delays the second stack: it spawns before that tick runs.
        int delay = extra.length == 5 ? (int) extra[4] : -1;
        if (extra.length == 4) {
            scene.spawnItem(extra[0], extra[1], extra[2], new ItemStack(item, (int) extra[3]), pickupDelay);
        }
        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        for (int tick = 0; tick < ticks; tick++) {
            if (tick == delay) {
                scene.spawnItem(extra[0], extra[1], extra[2], new ItemStack(item, (int) extra[3]), pickupDelay);
            }
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"");
        out.write(name);
        out.write("\",\"kind\":\"item\",\"state\":0,\"x\":0,\"y\":0,\"z\":0");
        out.write(",\"levelSeed\":1,\"entitySeed\":1,\"hurts\":null,\"fuse\":null");
        out.write(",\"item\":");
        out.write(Integer.toString(BuiltInRegistries.ITEM.getId(item)));
        out.write(",\"count\":");
        out.write(Integer.toString(count));
        out.write(",\"px\":");
        out.write(Double.toString(x));
        out.write(",\"py\":");
        out.write(Double.toString(y));
        out.write(",\"pz\":");
        out.write(Double.toString(z));
        out.write(",\"pickupDelay\":");
        out.write(Integer.toString(pickupDelay));
        out.write(",\"hopper\":");
        out.write(Boolean.toString(hopper));
        if (fire != 0) {
            out.write(",\"fire\":");
            out.write(Integer.toString(fire));
        }
        if (extra.length >= 4) {
            out.write(",\"extras\":[{\"item\":");
            out.write(Integer.toString(BuiltInRegistries.ITEM.getId(item)));
            out.write(",\"count\":");
            out.write(Integer.toString((int) extra[3]));
            out.write(",\"x\":");
            out.write(Double.toString(extra[0]));
            out.write(",\"y\":");
            out.write(Double.toString(extra[1]));
            out.write(",\"z\":");
            out.write(Double.toString(extra[2]));
            if (delay >= 0) {
                out.write(",\"delay\":");
                out.write(Integer.toString(delay));
            }
            out.write("}]");
        }
        out.write(",\"blocks\":");
        writeBlocks(out, blocks);
        out.write(",\"steps\":");
        out.write(steps.toString());
        out.write("}\n");
    }

    private static Scene play(
            Official official,
            Writer out,
            String name,
            String kind,
            BlockState state,
            int x,
            int y,
            int z,
            Long2ObjectMap<BlockState> blocks,
            long levelSeed,
            long entitySeed,
            float[] hurts,
            Integer fuse,
            int ticks)
            throws Exception {
        Scene scene = Scene.start(official, kind, state, x, y, z, blocks, levelSeed, entitySeed, hurts, fuse, 1);
        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        if ("crystal".equals(kind)) {
            // 第一刻之前挨打：`hurtServer` 里移除、爆炸、通知龙战（这里没有龙战）。
            // Hurt before the first tick: removed, explodes, notifies the (absent) fight.
            var crystal = (net.minecraft.world.entity.boss.enderdragon.EndCrystal) scene.active.getFirst();
            crystal.hurtServer(scene.level, scene.level.damageSources().generic(), 1.0F);
            // 官方 `remove(KILLED)` 当场离开实体表；场景的名单本来要晚一拍才丢，这里直接拿掉。
            // Vanilla's `remove(KILLED)` leaves the entity list at once; the scene's list would
            // drop it a tick late, so take it out here.
            scene.active.remove(crystal);
        }
        for (int tick = 0; tick < ticks; tick++) {
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"");
        out.write(name);
        out.write("\",\"kind\":\"");
        out.write(kind);
        out.write("\",\"state\":");
        out.write(Integer.toString(Block.getId(state)));
        out.write(",\"x\":");
        out.write(Integer.toString(x));
        out.write(",\"y\":");
        out.write(Integer.toString(y));
        out.write(",\"z\":");
        out.write(Integer.toString(z));
        out.write(",\"levelSeed\":");
        out.write(Long.toString(levelSeed));
        out.write(",\"entitySeed\":");
        out.write(Long.toString(entitySeed));
        out.write(",\"hurts\":");
        if (hurts == null) {
            out.write("null");
        } else {
            out.write("[" + hurts[0] + "," + hurts[1] + "]");
        }
        out.write(",\"fuse\":");
        out.write(fuse == null ? "null" : Integer.toString(fuse));
        out.write(",\"blocks\":");
        writeBlocks(out, blocks);
        out.write(",\"steps\":");
        out.write(steps.toString());
        out.write("}\n");
        return scene;
    }

    private static void writeBlocks(Writer out, Long2ObjectMap<BlockState> blocks) throws Exception {
        long[] keys = blocks.keySet().toLongArray();
        Arrays.sort(keys);
        out.write("[");
        boolean first = true;
        for (long key : keys) {
            BlockState state = blocks.get(key);
            if (state.isAir()) {
                continue;
            }
            if (!first) {
                out.write(',');
            }
            first = false;
            BlockPos pos = BlockPos.of(key);
            out.write("[" + pos.getX() + "," + pos.getY() + "," + pos.getZ() + "," + Block.getId(state) + "]");
        }
        out.write("]");
    }

    /** 一题矿车场景的参数。 */
    private static final class MinecartSpec {
        String name;
        EntityType<? extends AbstractMinecart> type = EntityTypes.MINECART;
        double px = 0.5, py = 64.0625, pz = 0.5;
        double vx, vy, vz;
        int ticks = 16;
        long levelSeed = 1L;
        int saveAt = -1;
        int fuel;
        double pushX, pushZ;
        int[][] chest = new int[0][];
        /** 地上物品实体：`[x, y, z, itemId, count]`。 */
        double[][] extras = new double[0][];
        EntityType<? extends net.minecraft.world.entity.Mob> animal;
        double animalX;
        double animalZ;
        int[] hopperSlots;
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
    }

    private static void rails(MinecartSpec spec, int fromZ, int toZ, BlockState rail) {
        for (int z = fromZ; z <= toZ; z++) {
            spec.blocks.put(BlockPos.asLong(0, 64, z), rail);
            spec.blocks.put(BlockPos.asLong(0, 63, z), Blocks.STONE.defaultBlockState());
        }
    }

    /** 平直铁轨上的滑行减速。 */
    private static int minecartStraight(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_straight";
        rails(spec, -6, 6, Blocks.RAIL.defaultBlockState()
                .setValue(BlockStateProperties.RAIL_SHAPE, RailShape.NORTH_SOUTH));
        spec.pz = 0.5;
        spec.vz = 0.3;
        spec.ticks = 16;
        return playMinecart(official, out, spec);
    }

    private static BlockState rail(RailShape shape) {
        return Blocks.RAIL.defaultBlockState().setValue(BlockStateProperties.RAIL_SHAPE, shape);
    }

    /** 通电的动力铁轨把矿车沿轨道加速。 */
    private static int minecartPowered(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_powered";
        rails(spec, -6, 6, Blocks.POWERED_RAIL.defaultBlockState()
                .setValue(BlockStateProperties.RAIL_SHAPE_STRAIGHT, RailShape.NORTH_SOUTH)
                .setValue(BlockStateProperties.POWERED, true));
        spec.pz = 0.5;
        spec.vz = 0.02;
        spec.ticks = 16;
        return playMinecart(official, out, spec);
    }

    /** 没通电的动力铁轨每刻把矿车刹车。 */
    private static int minecartBrake(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_brake";
        rails(spec, -6, 6, Blocks.POWERED_RAIL.defaultBlockState()
                .setValue(BlockStateProperties.RAIL_SHAPE_STRAIGHT, RailShape.NORTH_SOUTH)
                .setValue(BlockStateProperties.POWERED, false));
        spec.pz = 0.5;
        spec.vz = 0.3;
        spec.ticks = 12;
        return playMinecart(official, out, spec);
    }

    /** 中间一格是斜坡：矿车爬坡时 `getPos` 抬高位置、斜坡加速度改变速度。 */
    private static int minecartSlope(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_slope";
        for (int z = -6; z <= 6; z++) {
            RailShape shape = z == 0 ? RailShape.ASCENDING_SOUTH : RailShape.NORTH_SOUTH;
            spec.blocks.put(BlockPos.asLong(0, 64, z), rail(shape));
            spec.blocks.put(BlockPos.asLong(0, 63, z), Blocks.STONE.defaultBlockState());
        }
        spec.pz = -3.5;
        spec.vz = 0.3;
        spec.ticks = 20;
        return playMinecart(official, out, spec);
    }

    /** 从北边进、向东出的东南弯：过弯时速度重新投影到新的一格方向。 */
    private static int minecartTurn(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_turn";
        for (int z = -6; z <= -1; z++) {
            spec.blocks.put(BlockPos.asLong(0, 64, z), rail(RailShape.NORTH_SOUTH));
            spec.blocks.put(BlockPos.asLong(0, 63, z), Blocks.STONE.defaultBlockState());
        }
        spec.blocks.put(BlockPos.asLong(0, 64, 0), rail(RailShape.SOUTH_EAST));
        spec.blocks.put(BlockPos.asLong(0, 63, 0), Blocks.STONE.defaultBlockState());
        for (int x = 1; x <= 6; x++) {
            spec.blocks.put(BlockPos.asLong(x, 64, 0), rail(RailShape.EAST_WEST));
            spec.blocks.put(BlockPos.asLong(x, 63, 0), Blocks.STONE.defaultBlockState());
        }
        spec.pz = -2.5;
        spec.vz = 0.3;
        spec.ticks = 20;
        return playMinecart(official, out, spec);
    }

    /** 存档往返：第一次 tick 之前写出再读回，之后逐刻状态保持一致。 */
    private static int minecartSave(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_save";
        rails(spec, -6, 6, rail(RailShape.NORTH_SOUTH));
        spec.pz = 0.5;
        spec.vz = 0.2;
        spec.saveAt = 0;
        spec.ticks = 12;
        return playMinecart(official, out, spec);
    }

    /** 探测铁轨：矿车压过时 `POWERED` 置真，红石输出 15。 */
    private static int minecartDetector(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_detector";
        for (int z = -6; z <= 6; z++) {
            BlockState cell = z == 0
                    ? Blocks.DETECTOR_RAIL.defaultBlockState()
                            .setValue(BlockStateProperties.RAIL_SHAPE_STRAIGHT, RailShape.NORTH_SOUTH)
                    : rail(RailShape.NORTH_SOUTH);
            spec.blocks.put(BlockPos.asLong(0, 64, z), cell);
            spec.blocks.put(BlockPos.asLong(0, 63, z), Blocks.STONE.defaultBlockState());
        }
        spec.pz = -3.5;
        spec.vz = 0.3;
        spec.ticks = 20;
        return playMinecart(official, out, spec);
    }

    /** TNT 矿车经过通电的激活铁轨后点燃，引信归零时爆炸。 */
    private static int minecartTnt(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_tnt";
        spec.type = EntityTypes.TNT_MINECART;
        for (int z = -6; z <= 6; z++) {
            BlockState cell = z == 0
                    ? Blocks.ACTIVATOR_RAIL.defaultBlockState()
                            .setValue(BlockStateProperties.RAIL_SHAPE_STRAIGHT, RailShape.NORTH_SOUTH)
                            .setValue(BlockStateProperties.POWERED, true)
                    : rail(RailShape.NORTH_SOUTH);
            spec.blocks.put(BlockPos.asLong(0, 64, z), cell);
            spec.blocks.put(BlockPos.asLong(0, 63, z), Blocks.STONE.defaultBlockState());
        }
        spec.pz = -3.5;
        spec.vz = 0.3;
        spec.ticks = 100;
        return playMinecart(official, out, spec);
    }

    /** 动力矿车：燃料和推力让它沿轨道自己跑，逐刻燃料递减。 */
    private static int minecartFurnace(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_furnace";
        spec.type = EntityTypes.FURNACE_MINECART;
        for (int z = -6; z <= 6; z++) {
            spec.blocks.put(BlockPos.asLong(0, 64, z), rail(RailShape.NORTH_SOUTH));
            spec.blocks.put(BlockPos.asLong(0, 63, z), Blocks.STONE.defaultBlockState());
        }
        spec.pz = 0.5;
        spec.vz = 0.05;
        spec.fuel = 100;
        spec.pushZ = 0.5;
        spec.ticks = 20;
        return playMinecart(official, out, spec);
    }

    /** 漏斗矿车吸上方和轨道上的物品实体（包括隔着完整方块上方一格的物品）。 */
    private static int minecartHopperSuck(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_hopper_suck";
        spec.type = EntityTypes.HOPPER_MINECART;
        rails(spec, -4, 6, rail(RailShape.NORTH_SOUTH));
        // z=2 处铁轨上方放一块石头，石头上面放一件物品，测漏斗矿车 `isGridAligned()==false` 隔方块吸物品。
        spec.blocks.put(BlockPos.asLong(0, 65, 2), Blocks.STONE.defaultBlockState());
        spec.pz = -1.5;
        spec.vz = 0.25;
        spec.extras = new double[][] {
                {0.5, 64.2, 0.5, BuiltInRegistries.ITEM.getId(Items.APPLE), 2},
                {0.5, 66.0, 2.5, BuiltInRegistries.ITEM.getId(Items.COAL), 3}
        };
        spec.ticks = 24;
        return playMinecart(official, out, spec);
    }

    /** 漏斗矿车经过通电激活铁轨被锁住，滑过物品不吸；再经过未通电激活铁轨重新解锁并吸起后面的物品。 */
    private static int minecartHopperLocked(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_hopper_locked";
        spec.type = EntityTypes.HOPPER_MINECART;
        for (int z = -4; z <= 8; z++) {
            BlockState cell;
            if (z == 0) {
                cell = Blocks.ACTIVATOR_RAIL.defaultBlockState()
                        .setValue(BlockStateProperties.RAIL_SHAPE_STRAIGHT, RailShape.NORTH_SOUTH)
                        .setValue(BlockStateProperties.POWERED, true);
            } else if (z == 4) {
                cell = Blocks.ACTIVATOR_RAIL.defaultBlockState()
                        .setValue(BlockStateProperties.RAIL_SHAPE_STRAIGHT, RailShape.NORTH_SOUTH)
                        .setValue(BlockStateProperties.POWERED, false);
            } else {
                cell = rail(RailShape.NORTH_SOUTH);
            }
            spec.blocks.put(BlockPos.asLong(0, 64, z), cell);
            spec.blocks.put(BlockPos.asLong(0, 63, z), Blocks.STONE.defaultBlockState());
        }
        spec.pz = -2.5;
        spec.vz = 0.35;
        spec.extras = new double[][] {
                {0.5, 64.2, 2.5, BuiltInRegistries.ITEM.getId(Items.STICK), 1},
                {0.5, 64.2, 6.5, BuiltInRegistries.ITEM.getId(Items.APPLE), 4}
        };
        spec.ticks = 32;
        return playMinecart(official, out, spec);
    }

    /** 运输矿车带物品滑行（填充度减速公式）并做存档往返。 */
    private static int minecartChestSave(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "minecart_chest_save";
        spec.type = EntityTypes.CHEST_MINECART;
        rails(spec, -4, 8, rail(RailShape.NORTH_SOUTH));
        spec.pz = 0.5;
        spec.vz = 0.3;
        spec.saveAt = 0;
        spec.chest = new int[][] {
                {0, BuiltInRegistries.ITEM.getId(Items.COBBLESTONE), 64},
                {5, BuiltInRegistries.ITEM.getId(Items.APPLE), 16}
        };
        spec.ticks = 16;
        return playMinecart(official, out, spec);
    }

    private static int minecartAnimal(Official official, Writer out, boolean board) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = board ? "minecart_board_pig" : "minecart_push_cow";
        rails(spec, -4, 8, rail(RailShape.NORTH_SOUTH));
        spec.animal = board ? EntityTypes.PIG : EntityTypes.COW;
        spec.animalX = 0.5;
        spec.animalZ = board ? 1.86 : 1.3;
        spec.vz = board ? 0.3 : 0.06;
        spec.ticks = 6;
        return playMinecart(official, out, spec);
    }

    private static int hopperEjectsIntoMinecart(Official official, Writer out) throws Exception {
        MinecartSpec spec = new MinecartSpec();
        spec.name = "hopper_ejects_into_chest_minecart";
        spec.type = EntityTypes.CHEST_MINECART;
        rails(spec, -1, 1, rail(RailShape.NORTH_SOUTH));
        spec.blocks.put(BlockPos.asLong(0, 65, 0), Blocks.HOPPER.defaultBlockState());
        spec.hopperSlots = new int[] {0, 65, 0, BuiltInRegistries.ITEM.getId(Items.APPLE), 3};
        spec.ticks = 20;
        return playMinecart(official, out, spec);
    }

    private static int commandMinecartFacts(Official official, Writer out) throws Exception {
        commandMinecart(official, out, "/say carts can speak", true);
        commandMinecart(official, out, "/setblock 4 64 0 air", false);
        return 2;
    }

    private static void commandMinecart(Official official, Writer out, String command, boolean track) throws Exception {
        var spec = new MinecartSpec();
        rails(spec, -1, 4, rail(RailShape.NORTH_SOUTH));
        spec.blocks.put(BlockPos.asLong(0, 64, 1), Blocks.ACTIVATOR_RAIL.defaultBlockState()
                .setValue(BlockStateProperties.RAIL_SHAPE_STRAIGHT, RailShape.NORTH_SOUTH)
                .setValue(BlockStateProperties.POWERED, true));
        var detector = new BlockPos(0, 64, 2);
        spec.blocks.put(detector.asLong(), Blocks.DETECTOR_RAIL.defaultBlockState()
                .setValue(BlockStateProperties.RAIL_SHAPE_STRAIGHT, RailShape.NORTH_SOUTH));
        var level = FakeLevel.create(official, 1L);
        level.blocks.putAll(spec.blocks);
        var cart = new net.minecraft.world.entity.vehicle.minecart.MinecartCommandBlock(
                EntityTypes.COMMAND_BLOCK_MINECART, level);
        seedIdentity(cart, RandomSource.create(ENTITY_RANDOM_SEED).nextLong());
        // 命令移除下一辆车脚下的铁轨。它应在同一刻开始下落。
        // Removing the next cart's rail makes it start falling during this same tick.
        var follower = new Minecart(EntityTypes.MINECART, level);
        follower.setPos(4.5, 64.0625, 0.5);
        level.blocks.put(BlockPos.asLong(4, 64, 0), rail(RailShape.NORTH_SOUTH));
        level.blocks.put(BlockPos.asLong(4, 63, 0), Blocks.STONE.defaultBlockState());
        if (!track) cart.getCommandBlock().setTrackOutput(false);
        cart.getCommandBlock().setCommand(command);
        if (track) cart.getCommandBlock().setLastOutput(Component.literal("previous"));
        cart.setPos(0.5, 64.0625, 0.5);
        cart.setXRot(490.0F);
        cart.setDeltaMovement(0.0, 0.0, 0.3);
        level.tracked = List.of(cart, follower);
        var listeners = allocate(ChatCapture.class);
        listeners.messages = new ArrayList<>();
        official.server.capture = listeners;
        boolean oldRule = official.gameRules.get(GameRules.COMMAND_BLOCKS_WORK);
        official.gameRules.set(GameRules.COMMAND_BLOCKS_WORK, true, null);
        try {
            out.write("{\"type\":\"commandMinecart\",\"command\":" + jsonString(command)
                    + ",\"track\":" + track + ",\"steps\":[");
            for (int t = 0; t <= 8; t++) {
                level.gameTime = t;
                listeners.messages.clear();
                if (t != 0) {
                    out.write(",");
                    cart.commonTick();
                    cart.tick();
                    follower.commonTick();
                    follower.tick();
                    if (!track && t == 4 && !(follower.getY() < 64.0625)) {
                        throw new IllegalStateException("command did not remove the following cart rail at tick 4");
                    }
                }
                var save = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                        net.minecraft.util.ProblemReporter.DISCARDING, official.registries);
                cart.save(save);
                int signal = level.getBlockState(detector).getAnalogOutputSignal(level, detector, Direction.EAST);
                out.write("{\"nbt\":" + jsonString(save.buildResult().toString()) + ",\"signal\":" + signal
                        + ",\"follower\":" + Double.doubleToRawLongBits(follower.getY())
                        + ",\"chat\":[" + String.join(",", listeners.messages) + "]}");
            }
            out.write("]}\n");
        } finally {
            official.gameRules.set(GameRules.COMMAND_BLOCKS_WORK, oldRule, null);
            official.server.capture = null;
        }
    }

    private static final class ChatCapture extends net.minecraft.server.dedicated.DedicatedPlayerList {
        List<String> messages;

        private ChatCapture() {
            super(null, null, null);
        }

        @Override
        public void broadcastChatMessage(
                net.minecraft.network.chat.PlayerChatMessage message,
                net.minecraft.commands.CommandSourceStack source,
                net.minecraft.network.chat.ChatType.Bound type) {
            var codec = net.minecraft.network.chat.ComponentSerialization.CODEC;
            var ops = net.minecraft.nbt.NbtOps.INSTANCE;
            var content = codec.encodeStart(ops, message.decoratedContent()).getOrThrow();
            var name = codec.encodeStart(ops, type.name()).getOrThrow();
            messages.add("[" + jsonString(content.toString()) + "," + jsonString(name.toString()) + "]");
        }
    }

    private static int spawnerMinecartFacts(Official official, Writer out) throws Exception {
        var spec = new MinecartSpec();
        rails(spec, -1, 3, rail(RailShape.NORTH_SOUTH));
        spec.blocks.put(BlockPos.asLong(3, 63, 1), Blocks.GRASS_BLOCK.defaultBlockState());
        var level = FakeLevel.create(official, 1L);
        level.blocks.putAll(spec.blocks);
        level.spawnerScene = true;
        level.spawnerPlayer = new Vec3(8.5, 64.0, 8.5);
        var cart = new net.minecraft.world.entity.vehicle.minecart.MinecartSpawner(
                EntityTypes.SPAWNER_MINECART, level);
        var initial = new net.minecraft.nbt.CompoundTag();
        initial.putShort("Delay", (short) 0);
        initial.putInt("SpawnCount", 1);
        initial.putInt("MinSpawnDelay", 7);
        initial.putInt("MaxSpawnDelay", 8);
        var pig = new net.minecraft.nbt.CompoundTag();
        pig.putString("id", "minecraft:pig");
        pig.store("Pos", Vec3.CODEC, new Vec3(3.5, 64.0, 1.5));
        var spawnData = new net.minecraft.nbt.CompoundTag();
        spawnData.put("entity", pig);
        initial.put("SpawnData", spawnData);
        var reporter = net.minecraft.util.ProblemReporter.DISCARDING;
        cart.getSpawner().load(level, new BlockPos(0, 64, 0),
                net.minecraft.world.level.storage.TagValueInput.create(reporter, official.registries, initial));
        cart.setPos(0.5, 64.0625, 0.9);
        cart.setDeltaMovement(0.0, 0.0, 0.3);
        level.tracked = List.of(cart);
        var saved = net.minecraft.world.level.storage.TagValueOutput.createWithContext(reporter, official.registries);
        cart.save(saved);
        cart.commonTick();
        cart.tick();
        var after = net.minecraft.world.level.storage.TagValueOutput.createWithContext(reporter, official.registries);
        cart.getSpawner().save(after);
        StringBuilder mobs = new StringBuilder();
        for (Entity entity : level.fresh) {
            if (!mobs.isEmpty()) {
                mobs.append(',');
            }
            Vec3 p = entity.position();
            mobs.append('[').append(BuiltInRegistries.ENTITY_TYPE.getId(entity.getType()))
                    .append(',').append(Double.doubleToRawLongBits(p.x))
                    .append(',').append(Double.doubleToRawLongBits(p.y))
                    .append(',').append(Double.doubleToRawLongBits(p.z)).append(']');
        }
        out.write("{\"type\":\"spawnerMinecart\",\"before\":" + jsonString(saved.buildResult().toString())
                + ",\"after\":" + jsonString(after.buildResult().toString())
                + ",\"mobs\":[" + mobs + "],\"blocks\":" + blockArray(spec.blocks)
                + ",\"seed\":" + levelSeed(level)
                + ",\"levelEvents\":" + level.spawnerLevelEvents
                + ",\"cartEvents\":" + level.spawnerCartEvents + "}\n");
        return 1;
    }

    private static int namedVehicle(Official official, Writer out, boolean boat) throws Exception {
        FakeLevel level = FakeLevel.create(official, 1L);
        level.blocks.put(BlockPos.asLong(0, 63, 16), Blocks.STONE.defaultBlockState());
        ItemStack stack = new ItemStack(boat ? Items.OAK_CHEST_BOAT : Items.CHEST_MINECART);
        int item = BuiltInRegistries.ITEM.getId(stack.getItem());
        var name = Component.literal(boat ? "Cargo Ferry" : "Parcel Cart").withStyle(net.minecraft.ChatFormatting.GOLD);
        stack.set(net.minecraft.core.component.DataComponents.CUSTOM_NAME, name);
        Entity entity;
        if (boat) {
            var factory = net.minecraft.world.item.BoatItem.class.getDeclaredMethod(
                    "getBoat", Level.class, net.minecraft.world.phys.HitResult.class, ItemStack.class, Player.class);
            factory.setAccessible(true);
            entity = (Entity) factory.invoke(stack.getItem(), level,
                    new net.minecraft.world.phys.BlockHitResult(new Vec3(0.5, 64.0, 16.5),
                            Direction.UP, new BlockPos(0, 63, 16), false), stack, null);
        } else {
            var pos = new BlockPos(0, 64, 16);
            level.blocks.put(pos.asLong(), rail(RailShape.NORTH_SOUTH));
            var hit = new net.minecraft.world.phys.BlockHitResult(
                    new Vec3(0.5, 64.0625, 16.5), Direction.UP, pos, false);
            stack.getItem().useOn(new NamedMinecartContext(level, stack, hit));
            entity = level.fresh.getFirst();
        }
        seedIdentity(entity, RandomSource.create(ENTITY_RANDOM_SEED).nextLong());
        var menu = (net.minecraft.world.MenuProvider) entity;
        var componentCodec = net.minecraft.network.chat.ComponentSerialization.CODEC;
        var ops = net.minecraft.nbt.NbtOps.INSTANCE;
        var title = componentCodec.encodeStart(ops, menu.getDisplayName()).getOrThrow();
        var reporter = net.minecraft.util.ProblemReporter.DISCARDING;
        var placed = net.minecraft.world.level.storage.TagValueOutput.createWithContext(reporter, official.registries);
        entity.save(placed);
        entity.setCustomNameVisible(true);
        var visible = net.minecraft.world.level.storage.TagValueOutput.createWithContext(reporter, official.registries);
        entity.save(visible);
        Entity loaded = entity.getType().create(level, EntitySpawnReason.LOAD);
        loaded.load(net.minecraft.world.level.storage.TagValueInput.create(reporter, official.registries, visible.buildResult()));
        var reloaded = net.minecraft.world.level.storage.TagValueOutput.createWithContext(reporter, official.registries);
        loaded.save(reloaded);
        var metadata = loaded.getEntityData().getNonDefaultValues();
        var nameValue = metadata.stream().filter(value -> value.id() == 2).findFirst().orElseThrow();
        var visibleValue = metadata.stream().filter(value -> value.id() == 3).findFirst().orElseThrow();
        if (net.minecraft.network.syncher.EntityDataSerializers.getSerializedId(nameValue.serializer()) != 6
                || net.minecraft.network.syncher.EntityDataSerializers.getSerializedId(visibleValue.serializer()) != 8) {
            throw new IllegalStateException("unexpected vehicle metadata serializers");
        }
        Component syncedName = (Component) ((java.util.Optional<?>) nameValue.value()).orElseThrow();
        var metadataName = componentCodec.encodeStart(ops, syncedName).getOrThrow();

        level.fresh.clear();
        entity.hurtServer(level, level.damageSources().generic(), 5.0F);
        List<String> drops = new ArrayList<>();
        for (Entity fresh : level.fresh) {
            if (fresh instanceof ItemEntity itemEntity) {
                var dropped = itemEntity.getItem();
                var droppedName = dropped.get(net.minecraft.core.component.DataComponents.CUSTOM_NAME);
                String tag = droppedName == null ? "null" : jsonString(componentCodec.encodeStart(ops, droppedName).getOrThrow().toString());
                drops.add("[" + BuiltInRegistries.ITEM.getId(dropped.getItem()) + "," + tag + "]");
            }
        }
        out.write("{\"type\":\"namedVehicle\",\"item\":" + item
                + ",\"name\":" + jsonString(componentCodec.encodeStart(ops, name).getOrThrow().toString())
                + ",\"title\":" + jsonString(title.toString())
                + ",\"placed\":" + jsonString(placed.buildResult().toString())
                + ",\"visible\":" + jsonString(visible.buildResult().toString())
                + ",\"reloaded\":" + jsonString(reloaded.buildResult().toString())
                + ",\"metadataName\":" + jsonString(metadataName.toString())
                + ",\"metadataVisible\":" + visibleValue.value()
                + ",\"drops\":[" + String.join(",", drops) + "]}\n");
        return 1;
    }

    private static final class NamedMinecartContext extends net.minecraft.world.item.context.UseOnContext {
        NamedMinecartContext(Level level, ItemStack stack, net.minecraft.world.phys.BlockHitResult hit) {
            super(level, null, InteractionHand.MAIN_HAND, stack, hit);
        }
    }

    /** 造一辆官方矿车、逐刻跑、把每刻的实体状态写成一题 case。 */
    private static int playMinecart(Official official, Writer out, MinecartSpec spec) throws Exception {
        FakeLevel level = FakeLevel.create(official, spec.levelSeed);
        level.nextId = FIRST_ITEM_ID;
        level.firstId = FIRST_ITEM_ID;
        level.blocks.putAll(spec.blocks);
        Scene scene = new Scene(level);
        AbstractMinecart cart;
        if (spec.type == EntityTypes.CHEST_MINECART) {
            cart = new MinecartChest(EntityTypes.CHEST_MINECART, level);
        } else if (spec.type == EntityTypes.FURNACE_MINECART) {
            cart = new MinecartFurnace(EntityTypes.FURNACE_MINECART, level);
        } else if (spec.type == EntityTypes.TNT_MINECART) {
            cart = new MinecartTNT(EntityTypes.TNT_MINECART, level);
        } else if (spec.type == EntityTypes.HOPPER_MINECART) {
            cart = new MinecartHopper(EntityTypes.HOPPER_MINECART, level);
        } else {
            cart = new Minecart(EntityTypes.MINECART, level);
        }
        level.addFreshEntity(cart);
        cart.setPos(spec.px, spec.py, spec.pz);
        cart.setDeltaMovement(spec.vx, spec.vy, spec.vz);
        long seed = level.entitySeed(cart.getId());
        setRandom(cart, seed);
        if (cart instanceof MinecartFurnace furnace) {
            set(MinecartFurnace.class, furnace, "fuel", Integer.valueOf(spec.fuel));
            furnace.push = new Vec3(spec.pushX, 0.0, spec.pushZ);
        }
        if (cart instanceof net.minecraft.world.entity.vehicle.minecart.AbstractMinecartContainer container) {
            for (int[] slot : spec.chest) {
                container.setItem(slot[0], new ItemStack(BuiltInRegistries.ITEM.byId(slot[1]), slot[2]));
            }
        }
        scene.active.add(cart);
        if (spec.hopperSlots != null) {
            int[] slots = spec.hopperSlots;
            BlockPos pos = new BlockPos(slots[0], slots[1], slots[2]);
            HopperBlockEntity hopper = new HopperBlockEntity(pos, level.getBlockState(pos));
            hopper.setItem(0, new ItemStack(BuiltInRegistries.ITEM.byId(slots[3]), slots[4]));
            level.blockEntities.put(pos.asLong(), hopper);
            scene.hoppers.add(hopper);
        }
        if (spec.animal != null) {
            var mob = spec.animal.create(level, EntitySpawnReason.COMMAND);
            level.addFreshEntity(mob);
            mob.setNoAi(true);
            mob.setPos(spec.animalX, 64.0, spec.animalZ);
            setRandom(mob, level.entitySeed(mob.getId()));
            scene.active.add(mob);
            scene.tickRiders = true;
        }
        for (double[] extra : spec.extras) {
            scene.spawnItem(
                    extra[0],
                    extra[1],
                    extra[2],
                    new ItemStack(BuiltInRegistries.ITEM.byId((int) extra[3]), (int) extra[4]),
                    10);
        }
        level.fresh.clear();
        level.tracked = scene.active;

        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        for (int tick = 0; tick < spec.ticks; tick++) {
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"" + spec.name + "\",\"kind\":\"minecart\",\"state\":0");
        out.write(",\"x\":0,\"y\":0,\"z\":0");
        out.write(",\"levelSeed\":" + spec.levelSeed + ",\"entitySeed\":" + seed);
        out.write(",\"hurts\":null,\"fuse\":null,\"firstEntityId\":" + FIRST_ITEM_ID);
        out.write(",\"entityType\":" + BuiltInRegistries.ENTITY_TYPE.getId(spec.type));
        out.write(",\"px\":" + spec.px + ",\"py\":" + spec.py + ",\"pz\":" + spec.pz);
        out.write(",\"vx\":" + spec.vx + ",\"vy\":" + spec.vy + ",\"vz\":" + spec.vz);
        out.write(",\"saveAt\":" + spec.saveAt);
        out.write(",\"fuel\":" + spec.fuel + ",\"pushX\":" + spec.pushX + ",\"pushZ\":" + spec.pushZ);
        if (spec.hopperSlots != null) {
            int[] slots = spec.hopperSlots;
            out.write(",\"minecartHopperSource\":[" + slots[0] + "," + slots[1] + "," + slots[2]
                    + "," + slots[3] + "," + slots[4] + "]");
        }
        if (spec.animal != null) {
            out.write(",\"minecartAnimal\":{\"type\":" + BuiltInRegistries.ENTITY_TYPE.getId(spec.animal)
                    + ",\"x\":" + spec.animalX + ",\"z\":" + spec.animalZ + "}");
        }
        if (spec.chest.length > 0) {
            out.write(",\"chest\":[");
            for (int i = 0; i < spec.chest.length; i++) {
                if (i > 0) out.write(',');
                out.write("[" + spec.chest[i][0] + "," + spec.chest[i][1] + "," + spec.chest[i][2] + "]");
            }
            out.write(']');
        }
        if (spec.extras.length > 0) {
            out.write(",\"extras\":[");
            for (int i = 0; i < spec.extras.length; i++) {
                if (i > 0) out.write(',');
                out.write("{\"item\":" + (int) spec.extras[i][3]
                        + ",\"count\":" + (int) spec.extras[i][4]
                        + ",\"x\":" + spec.extras[i][0]
                        + ",\"y\":" + spec.extras[i][1]
                        + ",\"z\":" + spec.extras[i][2] + "}");
            }
            out.write(']');
        }
        out.write(",\"blocks\":");
        writeBlocks(out, spec.blocks);
        out.append(",\"steps\":");
        out.append(steps);
        out.append("}\n");
        return 1;
    }

    /** 一题船场景的参数。 */
    private static final class BoatSpec {
        String name;
        boolean chestBoat;
        double px = 0.5, py = 64.3, pz = 0.5;
        double vx, vy, vz, yaw;
        float initialDamage;
        int initialFire;
        int[][] chest = new int[0][];
        double[][] animals = new double[0][];
        Long2ObjectOpenHashMap<BlockState> blocks = new Long2ObjectOpenHashMap<>();
        int ticks = 12;
        long levelSeed = 1L;
        int saveAt = -1;
    }

    /** 静水里的船：漂浮、上下起伏、阻力。 */
    private static int boatStillWater(Official official, Writer out) throws Exception {
        BoatSpec spec = new BoatSpec();
        spec.name = "boat_still_water";
        for (int x = -2; x <= 2; x++) {
            for (int z = -2; z <= 2; z++) {
                spec.blocks.put(BlockPos.asLong(x, 64, z), Blocks.WATER.defaultBlockState());
                spec.blocks.put(BlockPos.asLong(x, 63, z), Blocks.STONE.defaultBlockState());
            }
        }
        spec.py = 64.3;
        spec.vx = 0.05;
        spec.vy = -0.1;
        spec.vz = -0.03;
        spec.ticks = 20;
        return playBoat(official, out, spec);
    }

    /** 冰面上的船：地面摩擦把水平速度一点点吃掉。 */
    private static int boatIceSlide(Official official, Writer out) throws Exception {
        BoatSpec spec = new BoatSpec();
        spec.name = "boat_ice_slide";
        for (int x = -2; x <= 2; x++) {
            for (int z = -2; z <= 2; z++) {
                spec.blocks.put(BlockPos.asLong(x, 63, z), Blocks.ICE.defaultBlockState());
            }
        }
        spec.py = 64.0;
        spec.vx = 0.3;
        spec.vz = 0.15;
        spec.ticks = 15;
        return playBoat(official, out, spec);
    }

    /** 有水位梯度的流动水：`getFlow` 把船往低水位一侧推。 */
    private static int boatWaterCurrent(Official official, Writer out) throws Exception {
        BoatSpec spec = new BoatSpec();
        spec.name = "boat_water_current";
        for (int x = -2; x <= 2; x++) {
            for (int z = -2; z <= 2; z++) {
                // `LiquidBlock.LEVEL` 1..5：水位从西到东递减，形成稳定的水流。
                BlockState water = Blocks.WATER.defaultBlockState()
                        .setValue(net.minecraft.world.level.block.LiquidBlock.LEVEL, 1 + (x + 2));
                spec.blocks.put(BlockPos.asLong(x, 64, z), water);
            }
        }
        spec.py = 64.3;
        spec.ticks = 12;
        return playBoat(official, out, spec);
    }

    /** 岩浆里的船：环境伤害累计到阈值后 `destroy`，掉出船物品实体。 */
    private static int boatBreakDrop(Official official, Writer out) throws Exception {
        BoatSpec spec = new BoatSpec();
        spec.name = "boat_break_drop";
        for (int x = -1; x <= 1; x++) {
            for (int z = -1; z <= 1; z++) {
                spec.blocks.put(BlockPos.asLong(x, 64, z), Blocks.LAVA.defaultBlockState());
            }
        }
        spec.py = 64.0;
        spec.ticks = 4;
        return playBoat(official, out, spec);
    }

    /** 运输船：存档里带来的 27 格物品逐刻保持不变。 */
    private static int boatChestSave(Official official, Writer out) throws Exception {
        BoatSpec spec = new BoatSpec();
        spec.name = "boat_chest_save";
        spec.chestBoat = true;
        for (int x = -2; x <= 2; x++) {
            for (int z = -2; z <= 2; z++) {
                spec.blocks.put(BlockPos.asLong(x, 64, z), Blocks.WATER.defaultBlockState());
            }
        }
        spec.py = 64.3;
        spec.chest = new int[][] {
                {0, BuiltInRegistries.ITEM.getId(Items.DIAMOND), 3},
                {5, BuiltInRegistries.ITEM.getId(Items.BREAD), 1},
                {26, BuiltInRegistries.ITEM.getId(Items.IRON_INGOT), 7},
        };
        // 第一次 tick 之前做存档往返：此时船的逐刻累积字段还没有值，
        // 往返只验证 27 格物品栏和存档内容，不会重置 outOfControlTicks。
        spec.saveAt = 0;
        spec.ticks = 8;
        return playBoat(official, out, spec);
    }

    /** 船里没骑东西的牛在 `AbstractBoat.tick` 末尾 `startRiding(boat)`。 */
    private static int boatAnimalBoard(Official official, Writer out) throws Exception {
        BoatSpec spec = new BoatSpec();
        spec.name = "boat_animal_board";
        // 陆地上眼睛不在水里，`canAddPassenger` 才允许牛上船。
        for (int x = -2; x <= 2; x++) {
            for (int z = -2; z <= 2; z++) {
                spec.blocks.put(BlockPos.asLong(x, 63, z), Blocks.STONE.defaultBlockState());
            }
        }
        spec.py = 64.0;
        spec.animals = new double[][] {{0.5, 64.0, 0.5}};
        spec.ticks = 4;
        return playBoat(official, out, spec);
    }

    /** 造一艘官方船、逐刻跑、把每刻的实体状态写成一题 case。 */
    /**
     * 船第二期的四个静态事实：菜单标题（船自己的显示名）、重叠容器实体的随机选择、
     * 生物乘客的船专用落位、运输船整棵 NBT 的 `saveWithoutId` → `load` → 再保存。
     *
     * Four boat facts: the menu title, the randomly chosen overlapping entity
     * container, a mob passenger's boat dismount location and the chest boat's
     * full save/load/save NBT.
     */
    private static int boatFacts(Official official, Writer out) throws Exception {
        FakeLevel level = FakeLevel.create(official, 1L);
        level.nextId = FIRST_ITEM_ID;
        level.firstId = FIRST_ITEM_ID;
        for (int x = -2; x <= 2; x++) {
            for (int z = -2; z <= 2; z++) {
                level.blocks.put(BlockPos.asLong(x, 63, z), Blocks.STONE.defaultBlockState());
            }
        }
        // 两艘重叠的运输船，都在漏斗上方 1×1×1 格里；各自的槽 0 放不同物品。
        AbstractBoat first = new ChestBoat(EntityTypes.OAK_CHEST_BOAT, level, () -> Items.OAK_CHEST_BOAT);
        AbstractBoat second = new ChestBoat(EntityTypes.SPRUCE_CHEST_BOAT, level, () -> Items.SPRUCE_CHEST_BOAT);
        level.addFreshEntity(first);
        level.addFreshEntity(second);
        for (AbstractBoat boat : new AbstractBoat[] {first, second}) {
            boat.setPos(0.5, 64.0, 0.5);
            seedIdentity(boat, level.entitySeed(boat.getId()));
        }
        ((AbstractChestBoat) first).setItem(0, new ItemStack(Items.DIAMOND, 3));
        ((AbstractChestBoat) second).setItem(0, new ItemStack(Items.BREAD, 5));
        level.tracked = List.of(first, second);

        // 1. `ServerPlayer.openMenu` 发的标题是 `MenuProvider.getDisplayName()`。
        String title = ((net.minecraft.network.chat.contents.TranslatableContents)
                first.getDisplayName().getContents()).getKey();

        // 2. `getEntityContainer` 用 `level.getRandom().nextInt(size)` 抽一个；记下选中者
        // 和世界随机源在抽数前后各自的种子。
        level.getRandom().setSeed(7L);
        long seedBefore = levelSeed(level);
        net.minecraft.world.Container selected = HopperBlockEntity.getContainerAt(level, new BlockPos(0, 64, 0));
        long seedAfter = levelSeed(level);
        int selectedItem = BuiltInRegistries.ITEM.getId(selected.getItem(0).getItem());

        // 3. `AbstractBoat.getDismountLocationForPassenger`：给牛一个固定的朝向，
        // 用假世界里的石头地面和空气，记官方落位的三个 double 原始位。
        net.minecraft.world.entity.animal.pig.Pig pig =
                (net.minecraft.world.entity.animal.pig.Pig) EntityTypes.PIG.create(level, EntitySpawnReason.COMMAND);
        pig.setPos(0.5, 64.0, 0.5);
        pig.setYRot(45.0F);
        Vec3 landing = first.getDismountLocationForPassenger(pig);

        // 7. 官方 `saveWithoutId` 的完整 NBT，以及 `load` 到一条新船后再保存的 NBT。
        // 带 `id` 是 `saveAsPassenger` 的键，加载时用它选实体类型。
        first.setPos(1.5, 64.25, -2.5);
        first.setYRot(37.0F);
        first.setDeltaMovement(0.25, -0.125, 0.5);
        first.setDamage(3.5F);
        first.setHurtTime(7);
        first.setHurtDir(-1);
        first.setRemainingFireTicks(11);
        var output = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                net.minecraft.util.ProblemReporter.DISCARDING, official.registries);
        // `Entity.save` 的 `saveAsPassenger` 先写 `id` 再调 `saveWithoutId`，是加载时
        // 选实体类型的那条完整存档。Bamboo 的 `write_entity` 与它逐键对应。
        first.save(output);
        String nbt = output.buildResult().toString();
        AbstractBoat copy = new ChestBoat(EntityTypes.OAK_CHEST_BOAT, level, () -> Items.OAK_CHEST_BOAT);
        copy.load(net.minecraft.world.level.storage.TagValueInput.create(
                net.minecraft.util.ProblemReporter.DISCARDING, official.registries, output.buildResult()));
        var again = net.minecraft.world.level.storage.TagValueOutput.createWithContext(
                net.minecraft.util.ProblemReporter.DISCARDING, official.registries);
        // 重存也走 `save`（带 `id`），两边才是同一种存档。
        // Re-save with `save` too (with `id`) so both sides are the same kind of save.
        copy.save(again);
        String reloaded = again.buildResult().toString();

        out.write("{\"type\":\"boatFacts\",\"title\":" + jsonString(title)
                + ",\"entityType\":" + BuiltInRegistries.ENTITY_TYPE.getId(first.getType())
                + ",\"seedBefore\":" + seedBefore + ",\"seedAfter\":" + seedAfter
                + ",\"selectedItem\":" + selectedItem
                + ",\"landX\":" + Double.doubleToRawLongBits(landing.x)
                + ",\"landY\":" + Double.doubleToRawLongBits(landing.y)
                + ",\"landZ\":" + Double.doubleToRawLongBits(landing.z)
                + ",\"nbt\":" + jsonString(nbt)
                + ",\"reloaded\":" + jsonString(reloaded) + "}\n");
        return 1;
    }

    /**
     * 发射器朝水面放一艘带名字的运输船：直接跑官方 `BoatDispenseItemBehavior`，
     * 比生成实体的类型、精确位置、朝向、名字和整棵存档 NBT。
     *
     * A dispenser places a named chest boat into water: run vanilla's
     * `BoatDispenseItemBehavior` and compare the spawned entity's type, exact
     * position, facing, name and full save NBT.
     */
    private static int dispenserBoat(Official official, Writer out) throws Exception {
        FakeLevel level = FakeLevel.create(official, 1L);
        level.nextId = FIRST_ITEM_ID;
        level.firstId = FIRST_ITEM_ID;
        BlockPos pos = new BlockPos(0, 64, 0);
        Direction facing = Direction.EAST;
        level.blocks.put(BlockPos.asLong(1, 64, 0), Blocks.WATER.defaultBlockState());
        ItemStack stack = new ItemStack(Items.OAK_CHEST_BOAT, 2);
        var name = Component.literal("Cargo Ferry");
        stack.set(DataComponents.CUSTOM_NAME, name);
        var state = Blocks.DISPENSER.defaultBlockState()
                .setValue(net.minecraft.world.level.block.DispenserBlock.FACING, facing);
        var source = new net.minecraft.core.dispenser.BlockSource(level, pos, state, null);
        ItemStack left = net.minecraft.world.level.block.DispenserBlock.DISPENSER_REGISTRY
                .get(stack.getItem()).dispense(source, stack);
        Entity boat = level.fresh.getFirst();
        // 船的实体种子从 Bamboo 的种子源取；存档里的 UUID 按 Bamboo 的实体 ID 规则固定。
        // The entity random comes from Bamboo's seed source; the UUID is the first draw from the entity random source.
        seedIdentity(boat, level.entitySeed(FIRST_ITEM_ID));
        var reporter = net.minecraft.util.ProblemReporter.DISCARDING;
        var saved = net.minecraft.world.level.storage.TagValueOutput.createWithContext(reporter, official.registries);
        boat.save(saved);
        var componentCodec = net.minecraft.network.chat.ComponentSerialization.CODEC;
        var ops = net.minecraft.nbt.NbtOps.INSTANCE;
        out.write("{\"type\":\"dispenserBoat\",\"entityType\":" + BuiltInRegistries.ENTITY_TYPE.getId(boat.getType())
                + ",\"x\":" + Double.doubleToRawLongBits(boat.getX())
                + ",\"y\":" + Double.doubleToRawLongBits(boat.getY())
                + ",\"z\":" + Double.doubleToRawLongBits(boat.getZ())
                + ",\"yaw\":" + Float.floatToRawIntBits(boat.getYRot())
                + ",\"left\":" + left.getCount()
                + ",\"name\":" + jsonString(componentCodec.encodeStart(ops, name).getOrThrow().toString())
                + ",\"nbt\":" + jsonString(saved.buildResult().toString()) + "}\n");
        return 1;
    }

    private static long levelSeed(FakeLevel level) throws Exception {
        Field field = level.getRandom().getClass().getDeclaredField("seed");
        field.setAccessible(true);
        return ((java.util.concurrent.atomic.AtomicLong) field.get(level.getRandom())).get();
    }

    private static String jsonString(String text) {
        StringBuilder result = new StringBuilder("\"");
        for (char c : text.toCharArray()) {
            if (c == '"' || c == '\\') result.append('\\');
            result.append(c);
        }
        return result.append('"').toString();
    }

    private static int playBoat(Official official, Writer out, BoatSpec spec) throws Exception {
        FakeLevel level = FakeLevel.create(official, spec.levelSeed);
        level.nextId = FIRST_ITEM_ID;
        level.firstId = FIRST_ITEM_ID;
        level.blocks.putAll(spec.blocks);
        Scene scene = new Scene(level);
        scene.keepFresh = true;
        AbstractBoat boat = spec.chestBoat
                ? new ChestBoat(EntityTypes.OAK_CHEST_BOAT, level, () -> Items.OAK_CHEST_BOAT)
                : new Boat(EntityTypes.OAK_BOAT, level, () -> Items.OAK_BOAT);
        level.addFreshEntity(boat);
        boat.setPos(spec.px, spec.py, spec.pz);
        boat.setYRot((float) spec.yaw);
        boat.setDeltaMovement(spec.vx, spec.vy, spec.vz);
        boat.setDamage(spec.initialDamage);
        boat.setRemainingFireTicks(spec.initialFire);
        long seed = level.entitySeed(boat.getId());
        setRandom(boat, seed);
        if (boat instanceof AbstractChestBoat chestBoat) {
            for (int[] entry : spec.chest) {
                chestBoat.setItem(entry[0], new ItemStack(Item.byId(entry[1]), entry[2]));
            }
        }
        scene.active.add(boat);
        for (double[] animal : spec.animals) {
            Entity cow = EntityTypes.COW.create(level, EntitySpawnReason.SPAWN_ITEM_USE);
            cow.setPos(animal[0], animal[1], animal[2]);
            level.addFreshEntity(cow);
            setRandom(cow, level.entitySeed(cow.getId()));
            scene.active.add(cow);
        }
        level.fresh.clear();

        StringBuilder steps = new StringBuilder();
        steps.append('[');
        scene.writeStep(steps);
        for (int tick = 0; tick < spec.ticks; tick++) {
            steps.append(',');
            scene.tick();
            scene.writeStep(steps);
        }
        steps.append(']');
        out.write("{\"type\":\"case\",\"name\":\"" + spec.name + "\",\"kind\":\"boat\",\"state\":0");
        out.write(",\"x\":0,\"y\":0,\"z\":0");
        out.write(",\"levelSeed\":" + spec.levelSeed + ",\"entitySeed\":" + seed);
        out.write(",\"hurts\":null,\"fuse\":null,\"firstEntityId\":" + FIRST_ITEM_ID);
        out.write(",\"entityType\":" + (spec.chestBoat
                ? BuiltInRegistries.ENTITY_TYPE.getId(EntityTypes.OAK_CHEST_BOAT)
                : BuiltInRegistries.ENTITY_TYPE.getId(EntityTypes.OAK_BOAT)));
        out.write(",\"px\":" + spec.px + ",\"py\":" + spec.py + ",\"pz\":" + spec.pz);
        out.write(",\"vx\":" + spec.vx + ",\"vy\":" + spec.vy + ",\"vz\":" + spec.vz);
        out.write(",\"yaw\":" + (float) spec.yaw);
        out.write(",\"initialDamage\":" + spec.initialDamage + ",\"initialFire\":" + spec.initialFire);
        out.write(",\"saveAt\":" + spec.saveAt);
        out.append(",\"chest\":[");
        for (int i = 0; i < spec.chest.length; i++) {
            if (i > 0) {
                out.append(',');
            }
            out.append("[" + spec.chest[i][0] + "," + spec.chest[i][1] + "," + spec.chest[i][2] + "]");
        }
        out.append("],\"animals\":[");
        for (int i = 0; i < spec.animals.length; i++) {
            if (i > 0) {
                out.append(',');
            }
            out.append("[" + spec.animals[i][0] + "," + spec.animals[i][1] + "," + spec.animals[i][2] + "]");
        }
        out.append("],\"blocks\":");
        writeBlocks(out, spec.blocks);
        out.append(",\"steps\":");
        out.append(steps);
        out.append("}\n");
        return 1;
    }

    private static final class Scene {
        final FakeLevel level;
        final List<Entity> active = new ArrayList<>();
        /**
         * tick 结束时的实体，包括这一拍刚丢掉的。
         *
         * Entities at the end of the tick, including ones discarded during it.
         */
        final List<Entity> snapshot = new ArrayList<>();
        final List<HopperBlockEntity> hoppers = new ArrayList<>();
        TouchPlayer player;
        boolean spectator;
        boolean ticked;
        boolean tickRiders;
        /** 官方的 `spawnAtLocation` 已经设过拾取延迟；这一拍新生成的物品不用重取速度。 */
        boolean fallingDrops;
        /** 船场景：破坏后掉出的物品实体也要留在快照里（官方 `spawnAtLocation`）。 */
        boolean keepFresh;
        /** 收纳袋被毁题：`ItemUtils.onContainerDestroyed` 生成物品时不设拾取延迟。 */
        boolean bundleDestroy;

        private Scene(FakeLevel level) {
            this.level = level;
        }

        /** 物品场景。实体 ID 从 `1 << 24` 起，和 Bamboo 的第一号非玩家实体一样。 */
        static Scene items(Official official, Long2ObjectMap<BlockState> blocks, boolean hopper) {
            FakeLevel level = FakeLevel.create(official, 1L);
            level.nextId = FIRST_ITEM_ID;
            level.firstId = FIRST_ITEM_ID;
            level.blocks.putAll(blocks);
            Scene scene = new Scene(level);
            if (hopper) {
                long[] keys = blocks.keySet().toLongArray();
                Arrays.sort(keys);
                for (long key : keys) {
                    BlockState state = blocks.get(key);
                    if (state.getBlock() == Blocks.HOPPER) {
                        BlockPos pos = BlockPos.of(key);
                        HopperBlockEntity entity = new HopperBlockEntity(pos, state);
                        level.blockEntities.put(key, entity);
                        scene.hoppers.add(entity);
                    }
                }
            }
            return scene;
        }

        void spawnItem(double x, double y, double z, ItemStack stack, int pickupDelay) {
            spawnItem(x, y, z, stack, pickupDelay, false);
        }

        void spawnItem(double x, double y, double z, ItemStack stack, int pickupDelay, boolean exactDelay) {
            ItemEntity item = new ItemEntity(level, x, y, z, stack);
            level.addFreshEntity(item);
            // 构造函数先用了未设种子的随机源。换成和 Bamboo 一样从种子源取的种子之后，把朝向和速度重新取一遍。
            // The constructor drew from an unseeded random. Reseed like Bamboo, then redraw facing and velocity.
            long seed = level.entitySeed(item.getId());
            seedIdentity(item, seed);
            RandomSource random = item.getRandom();
            random.nextFloat();
            item.setYRot(random.nextFloat() * 360.0F);
            item.setDeltaMovement(random.nextDouble() * 0.2 - 0.1, 0.2, random.nextDouble() * 0.2 - 0.1);
            if (exactDelay) {
                item.setPickUpDelay(pickupDelay);
            } else if (pickupDelay == 0) {
                item.setNoPickUpDelay();
            } else {
                item.setDefaultPickUpDelay();
            }
            active.add(item);
            level.fresh.clear();
        }

        static Scene start(
                Official official,
                String kind,
                BlockState state,
                int x,
                int y,
                int z,
                Long2ObjectMap<BlockState> blocks,
                long levelSeed,
                long entitySeed,
                float[] hurts,
                Integer fuse,
                int firstId) {
            FakeLevel level = FakeLevel.create(official, levelSeed);
            level.nextId = firstId;
            level.firstId = firstId;
            level.blocks.putAll(blocks);
            BlockPos pos = new BlockPos(x, y, z);
            Entity entity;
            if ("falling".equals(kind)) {
                entity = FallingBlockEntity.fall(level, pos, state);
            } else if ("crystal".equals(kind)) {
                entity = new net.minecraft.world.entity.boss.enderdragon.EndCrystal(level, x + 0.5, y, z + 0.5);
                level.addFreshEntity(entity);
            } else {
                entity = new PrimedTnt(level, x + 0.5, y, z + 0.5, null);
                level.addFreshEntity(entity);
            }
            setRandom(entity, entitySeed);
            if (hurts != null && entity instanceof FallingBlockEntity falling) {
                falling.setHurtsEntities(hurts[0], (int) hurts[1]);
            }
            if (fuse != null && entity instanceof PrimedTnt tnt) {
                tnt.setFuse(fuse);
            }
            Scene scene = new Scene(level);
            scene.active.addAll(level.fresh);
            level.fresh.clear();
            return scene;
        }

        void tick() {
            // 玩家不在实体名单里。官方玩家通常先 tick，捡起看到的是物品移动前的位置。
            // The player is not in the entity list. Vanilla players usually tick first, so pickup
            // sees the item where it was before this tick's movement.
            if (player != null && !spectator) {
                AABB reach = new AABB(0.2, 64.0, 0.2, 0.8, 65.8, 0.8).inflate(1.0, 0.5, 1.0);
                for (Entity entity : new ArrayList<>(active)) {
                    if (entity instanceof ItemEntity item && item.getBoundingBox().intersects(reach)) {
                        item.playerTouch(player);
                    }
                }
            }
            // 官方 `ServerLevel.tick` 里实体名单在实体 tick 之前就可见；船 tick 末尾
            // 要靠它找附近可上船的动物。非船场景保持原来的「tick 末尾才同步」。
            if (keepFresh || level.live) {
                level.tracked = active;
            }
            List<Entity> ticking = new ArrayList<>(active);
            level.fresh.clear();
            snapshot.clear();
            for (Entity entity : ticking) {
                if (!entity.isRemoved() && (!tickRiders || !entity.isPassenger())) {
                    entity.commonTick();
                    entity.tick();
                    if (tickRiders) {
                        for (Entity rider : entity.getPassengers()) {
                            rider.commonTick();
                            rider.rideTick();
                        }
                    }
                }
                // 丢掉的实体这一拍还要留下位置，下一拍才从名单里消失。
                // A discarded entity still reports its position for this tick.
                snapshot.add(entity);
            }
            // 这一拍新生成的下落方块、TNT，以及下落方块掉出来的物品都要留在快照里。
            // Fresh falling blocks, TNT and items dropped by falling blocks all stay in the snapshot.
            for (Entity spawned : level.fresh) {
                if (level.live) {
                    // 实时名单里它们生成时就进了 `active`，这里只补进快照。
                    // On the live list they joined `active` when spawned; only snapshot them.
                    if (spawned instanceof FallingBlockEntity
                            || spawned instanceof PrimedTnt
                            || spawned instanceof ItemEntity) {
                        snapshot.add(spawned);
                    }
                    continue;
                }
                if (spawned instanceof ItemEntity item) {
                    if (!fallingDrops && !keepFresh && !bundleDestroy) {
                        continue;
                    }
                    // `RandomSource.create()` 每次运行都换种子。改成和 Bamboo 一样从种子源
                    // 取的种子，再按官方构造顺序重放朝向和速度。
                    // `RandomSource.create()` uses a fresh seed every run. Reseed from the
                    // seed source as Bamboo does, then replay the facing and velocity draws.
                    long seed = level.entitySeed(item.getId());
                    seedIdentity(item, seed);
                    RandomSource random = item.getRandom();
                    random.nextFloat();
                    item.setYRot(random.nextFloat() * 360.0F);
                    item.setDeltaMovement(
                            random.nextDouble() * 0.2 - 0.1,
                            0.2,
                            random.nextDouble() * 0.2 - 0.1);
                    if (!bundleDestroy) {
                        item.setDefaultPickUpDelay();
                    }
                    snapshot.add(spawned);
                    active.add(spawned);
                } else if (spawned instanceof FallingBlockEntity || spawned instanceof PrimedTnt) {
                    snapshot.add(spawned);
                    active.add(spawned);
                }
            }
            // 官方 `ServerLevel.tick`：实体之后才是方块实体。漏斗在这里吸上方的物品。
            // 被漏斗丢掉的物品要等这一拍结束才离开名单，下一拍不再出现。
            // Vanilla ticks block entities after entities. An item the hopper discards leaves the list
            // at the end of this tick, and is absent next tick.
            level.tracked = active;
            for (HopperBlockEntity hopper : hoppers) {
                BlockPos pos = hopper.getBlockPos();
                HopperBlockEntity.pushItemsTick(level, pos, level.getBlockState(pos), hopper);
            }
            active.removeIf(Entity::isRemoved);
            ticked = true;
        }

        void writeStep(StringBuilder out) {
            List<Entity> snapped = ticked ? snapshot : active;
            out.append("{\"entities\":[");
            for (int i = 0; i < snapped.size(); i++) {
                if (i > 0) {
                    out.append(',');
                }
                writeEntity(out, snapped.get(i));
            }
            out.append("],\"blocks\":");
            out.append(blockArray(level.blocks));
            out.append(",\"containers\":");
            out.append(containerArray(hoppers));
            if (player != null) {
                out.append(",\"inventory\":");
                out.append(inventoryArray(player.getInventory()));
            }
            out.append('}');
        }
    }

    private static String containerArray(List<HopperBlockEntity> hoppers) {
        StringBuilder out = new StringBuilder();
        out.append('[');
        boolean first = true;
        for (HopperBlockEntity hopper : hoppers) {
            BlockPos pos = hopper.getBlockPos();
            for (int slot = 0; slot < hopper.getContainerSize(); slot++) {
                ItemStack stack = hopper.getItem(slot);
                if (stack.isEmpty()) {
                    continue;
                }
                if (!first) {
                    out.append(',');
                }
                first = false;
                out.append('[')
                        .append(pos.getX())
                        .append(',')
                        .append(pos.getY())
                        .append(',')
                        .append(pos.getZ())
                        .append(',')
                        .append(BuiltInRegistries.ITEM.getId(stack.getItem()))
                        .append(',')
                        .append(stack.getCount())
                        .append(']');
            }
        }
        out.append(']');
        return out.toString();
    }

    private static void writeEntity(StringBuilder out, Entity entity) {
        Vec3 pos = entity.position();
        Vec3 delta = entity.getDeltaMovement();
        String kind = entity instanceof ItemEntity ? "item"
                : entity instanceof PrimedTnt ? "tnt"
                : entity instanceof AbstractMinecart
                        ? BuiltInRegistries.ENTITY_TYPE.getKey(entity.getType()).getPath()
                : entity instanceof AbstractBoat ? "boat"
                : entity instanceof net.minecraft.world.entity.LivingEntity ? "mob"
                : entity instanceof net.minecraft.world.entity.boss.enderdragon.EndCrystal ? "end_crystal"
                : "falling";
        int block = entity instanceof FallingBlockEntity falling ? Block.getId(falling.getBlockState()) : -1;
        int fuse = entity instanceof PrimedTnt tnt ? tnt.getFuse() : -1;
        int item = -1;
        int count = 0;
        int age = -1;
        int pickup = -1;
        int health = -1;
        if (entity instanceof ItemEntity ground) {
            ItemStack stack = ground.getItem();
            item = BuiltInRegistries.ITEM.getId(stack.getItem());
            count = stack.getCount();
            age = ground.getAge();
            pickup = readInt(ground, "pickupDelay");
            health = readInt(ground, "health");
        }
        out.append("{\"kind\":\"").append(kind).append('"');
        out.append(",\"removed\":").append(entity.isRemoved());
        out.append(",\"onGround\":").append(entity.onGround());
        out.append(",\"x\":").append(Double.doubleToRawLongBits(pos.x));
        out.append(",\"y\":").append(Double.doubleToRawLongBits(pos.y));
        out.append(",\"z\":").append(Double.doubleToRawLongBits(pos.z));
        out.append(",\"dx\":").append(Double.doubleToRawLongBits(delta.x));
        out.append(",\"dy\":").append(Double.doubleToRawLongBits(delta.y));
        out.append(",\"dz\":").append(Double.doubleToRawLongBits(delta.z));
        out.append(",\"block\":").append(block);
        out.append(",\"fuse\":").append(fuse);
        out.append(",\"item\":").append(item);
        out.append(",\"count\":").append(count);
        out.append(",\"age\":").append(age);
        out.append(",\"pickup\":").append(pickup);
        out.append(",\"health\":").append(health);
        if (entity instanceof net.minecraft.world.entity.LivingEntity living) {
            // 生物的血量按 `float` 原始位比，受伤和死亡计时一起比。
            // A living entity's health compares as raw `float` bits, with its hurt and death timers.
            out.append(",\"mobHealth\":").append(Float.floatToRawIntBits(living.getHealth()));
            out.append(",\"hurtTime\":").append(living.hurtTime);
            out.append(",\"deathTime\":").append(living.deathTime);
        }
        if (entity instanceof AbstractBoat boat) {
            out.append(",\"entityType\":").append(BuiltInRegistries.ENTITY_TYPE.getId(boat.getType()));
            // 官方构造时 `status` 还是 null，第一次 tick 才判成 IN_AIR(4)。Bamboo 的初值就是 IN_AIR。
            Object status = read(boat, AbstractBoat.class, "status");
            out.append(",\"status\":").append(status == null ? 4 : ((Enum<?>) status).ordinal());
            out.append(",\"hurtTime\":").append(boat.getHurtTime());
            out.append(",\"hurtDir\":").append(boat.getHurtDir());
            out.append(",\"damage\":").append(Float.floatToRawIntBits(boat.getDamage()));
            out.append(",\"yaw\":").append(Float.floatToRawIntBits(boat.getYRot()));
            out.append(",\"eyeInWater\":").append(boat.isEyeInFluid(FluidTags.WATER));
            out.append(",\"waterLevel\":")
                    .append(Double.doubleToRawLongBits((Double) read(boat, AbstractBoat.class, "waterLevel")));
            out.append(",\"lastYd\":")
                    .append(Double.doubleToRawLongBits((Double) read(boat, AbstractBoat.class, "lastYd")));
            out.append(",\"landFriction\":")
                    .append(Float.floatToRawIntBits((Float) read(boat, AbstractBoat.class, "landFriction")));
            out.append(",\"outOfControl\":")
                    .append(Float.floatToRawIntBits((Float) read(boat, AbstractBoat.class, "outOfControlTicks")));
            float[] paddles = (float[]) read(boat, AbstractBoat.class, "paddlePositions");
            out.append(",\"paddle0\":").append(Float.floatToRawIntBits(paddles[0]));
            out.append(",\"paddle1\":").append(Float.floatToRawIntBits(paddles[1]));
            out.append(",\"passengers\":[");
            List<Entity> riders = boat.getPassengers();
            for (int i = 0; i < riders.size(); i++) {
                if (i > 0) {
                    out.append(',');
                }
                out.append(riders.get(i).getId());
            }
            out.append("],\"chest\":[");
            if (boat instanceof AbstractChestBoat chestBoat) {
                boolean first = true;
                for (int slot = 0; slot < chestBoat.getContainerSize(); slot++) {
                    ItemStack stack = chestBoat.getItem(slot);
                    if (stack.isEmpty()) {
                        continue;
                    }
                    if (!first) {
                        out.append(',');
                    }
                    first = false;
                    out.append('[').append(slot).append(',')
                            .append(BuiltInRegistries.ITEM.getId(stack.getItem()))
                            .append(',').append(stack.getCount()).append(']');
                }
            }
            out.append(']');
        }
        // 矿车统一输出注册类型；容器矿车再和船共用一个 chest 字段，逐刻比较吸进去的 5 / 27 格。
        if (entity instanceof AbstractMinecart cart) {
            out.append(",\"entityType\":").append(BuiltInRegistries.ENTITY_TYPE.getId(cart.getType()));
            out.append(",\"passengers\":[");
            for (int i = 0; i < cart.getPassengers().size(); i++) {
                if (i > 0) {
                    out.append(',');
                }
                out.append(cart.getPassengers().get(i).getId());
            }
            out.append(']');
        }
        if (entity instanceof net.minecraft.world.entity.vehicle.minecart.AbstractMinecartContainer cart) {
            out.append(",\"chest\":[");
            boolean first = true;
            for (int slot = 0; slot < cart.getContainerSize(); slot++) {
                ItemStack stack = cart.getItem(slot);
                if (stack.isEmpty()) {
                    continue;
                }
                if (!first) {
                    out.append(',');
                }
                first = false;
                out.append('[').append(slot).append(',')
                        .append(BuiltInRegistries.ITEM.getId(stack.getItem()))
                        .append(',').append(stack.getCount()).append(']');
            }
            out.append(']');
        }
        out.append('}');
    }

    /** 官方私有字段：`status`、`waterLevel`、`paddlePositions` 这些没有公共 getter。 */
    private static Object read(Object target, Class<?> owner, String name) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            return field.get(target);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static int readInt(Object target, String name) {
        try {
            Field field = ItemEntity.class.getDeclaredField(name);
            field.setAccessible(true);
            return field.getInt(target);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static String blockArray(Long2ObjectMap<BlockState> blocks) {
        long[] keys = blocks.keySet().toLongArray();
        Arrays.sort(keys);
        StringBuilder out = new StringBuilder();
        out.append('[');
        boolean first = true;
        for (long key : keys) {
            BlockState state = blocks.get(key);
            if (state.isAir()) {
                continue;
            }
            if (!first) {
                out.append(',');
            }
            first = false;
            BlockPos pos = BlockPos.of(key);
            out.append('[').append(pos.getX()).append(',').append(pos.getY()).append(',').append(pos.getZ());
            out.append(',').append(Block.getId(state)).append(']');
        }
        out.append(']');
        return out.toString();
    }

    /**
     * 把实体自己的随机源换成固定种子。这个字段是 final，普通反射写不进去。
     *
     * Replace the entity's own random source with a fixed seed. The field is final, so plain reflection does not stick.
     */
    private static void seedIdentity(Entity entity, long seed) {
        setRandom(entity, seed);
        entity.setUUID(net.minecraft.util.Mth.createInsecureUUID(entity.getRandom()));
    }

    private static void setRandom(Entity entity, long seed) {
        try {
            Field field = Entity.class.getDeclaredField("random");
            field.setAccessible(true);
            UNSAFE.putObject(entity, UNSAFE.objectFieldOffset(field), RandomSource.create(seed));
        } catch (ReflectiveOperationException error) {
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

    @SuppressWarnings("unchecked")
    private static <T> T allocate(Class<T> type) {
        try {
            return (T) UNSAFE.allocateInstance(type);
        } catch (InstantiationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static String inventoryArray(Inventory inventory) {
        StringBuilder out = new StringBuilder();
        out.append('[');
        boolean first = true;
        for (int slot = 0; slot < 36; slot++) {
            first = appendSlot(out, first, slot, inventory.getItem(slot));
        }
        appendSlot(out, first, 40, inventory.getItem(40));
        out.append(']');
        return out.toString();
    }

    private static boolean appendSlot(StringBuilder out, boolean first, int slot, ItemStack stack) {
        if (stack.isEmpty()) {
            return first;
        }
        if (!first) {
            out.append(',');
        }
        out.append('[')
                .append(slot)
                .append(',')
                .append(BuiltInRegistries.ITEM.getId(stack.getItem()))
                .append(',')
                .append(stack.getCount())
                .append(']');
        return false;
    }

    /** `abilities` 和 `inventory` 是 final，普通反射写不进去。 */
    private static void put(Object target, Class<?> owner, String name, Object value) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            if (field.getType().isPrimitive()
                    || (value != null && !field.getType().isInstance(value))) {
                // `Unsafe.putObject` 按偏移写引用，类型不对会悄悄写坏堆。
                // `Unsafe.putObject` writes a reference by offset; a wrong type corrupts the heap.
                throw new IllegalStateException(owner.getName() + "." + name + ": field is "
                        + field.getType().getName() + ", value is "
                        + (value == null ? "null" : value.getClass().getName()));
            }
            UNSAFE.putObject(target, UNSAFE.objectFieldOffset(field), value);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static final class TouchPlayer extends ServerPlayer {
        /** `ExperienceOrb` 场景记下的 score 和 `take` 次数。 */
        int xpScore;
        int takeCount;

        private TouchPlayer() {
            super(null, null, null, null);
        }

        @Override
        public void take(Entity entity, int orgCount) {
            if (containerMenu != null) super.take(entity, orgCount);
            takeCount += 1;
        }

        @Override
        public void increaseScore(int amount) {
            xpScore += amount;
        }

        @Override
        public void awardStat(Stat<?> stat, int count) {}

        @Override
        public void onItemPickup(ItemEntity entity) {}
    }

    private static void set(Class<?> owner, Object target, String name, Object value) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            field.set(target, value);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    private static final class Official {
        final RegistryAccess registries;
        final Holder<DimensionType> overworld;
        final Holder<Biome> plains;
        final DamageSources damageSources;
        final FakeServer server;
        final GameRules gameRules = new GameRules(FeatureFlags.DEFAULT_FLAGS);
        final WorldBorder border = new WorldBorder();
        final LevelData levelData = new FixedLevelData();
        EnvironmentAttributeSystem attributes;

        private Official(ReloadableServerResources managers) {
            this.registries = (RegistryAccess) managers.fullRegistries().lookup();
            this.overworld = registries.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.OVERWORLD);
            this.plains = registries.lookupOrThrow(Registries.BIOME).getOrThrow(Biomes.PLAINS);
            this.damageSources = new DamageSources(registries);
            this.server = FakeServer.create(managers, gameRules);
        }

        static Official load(CloseableResourceManager resources) throws Exception {
            var initial = RegistryLayer.createRegistryAccess();
            List<Registry.PendingTags<?>> staticTags =
                    TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
            RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
            List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
            RegistryAccess.Frozen world = RegistryDataLoader
                    .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                    .join();
            var layers = initial.replaceFrom(RegistryLayer.WORLD, world);
            ReloadableServerResources managers = ReloadableServerResources
                    .loadResources(
                            resources,
                            layers,
                            staticTags,
                            FeatureFlags.DEFAULT_FLAGS,
                            net.minecraft.commands.Commands.CommandSelection.DEDICATED,
                            LevelBasedPermissionSet.GAMEMASTER,
                            ForkJoinPool.commonPool(),
                            Runnable::run)
                    .get();
            managers.updateComponentsAndStaticRegistryTags();
            managers.getRecipeManager().finalizeRecipeLoading(FeatureFlags.DEFAULT_FLAGS);
            Official official = new Official(managers);
            FakeLevel sample = FakeLevel.create(official, 0L);
            official.attributes = EnvironmentAttributeSystem.builder().addStaticLayers(sample).build();
            set(ServerLevel.class, sample, "environmentAttributes", official.attributes);
            return official;
        }
    }

    private static final class FakeServer extends DedicatedServer {
        private ReloadableServerResources managers;
        private GameRules rules;
        private ServerDebugSubscribers debugSubscribers;
        ChatCapture capture;

        private FakeServer() {
            super(null, null, null, null, null, null, null, null, null, null);
        }

        static FakeServer create(ReloadableServerResources managers, GameRules rules) {
            FakeServer server = allocate(FakeServer.class);
            server.managers = managers;
            server.rules = rules;
            server.debugSubscribers = new ServerDebugSubscribers(server);
            return server;
        }

        @Override
        public int getScaledTrackingDistance(int distance) {
            return distance;
        }

        @Override
        public net.minecraft.commands.Commands getCommands() {
            return managers.getCommands();
        }

        @Override
        public RegistryAccess.Frozen registryAccess() {
            return (RegistryAccess.Frozen) managers.fullRegistries().lookup();
        }

        @Override
        public net.minecraft.server.dedicated.DedicatedPlayerList getPlayerList() {
            return capture;
        }

        @Override
        public ServerDebugSubscribers debugSubscribers() {
            return debugSubscribers;
        }

        @Override
        public net.minecraft.world.item.crafting.RecipeManager getRecipeManager() {
            return managers.getRecipeManager();
        }

        @Override
        public ReloadableServerRegistries.Holder reloadableRegistries() {
            return new NoLoot(managers.fullRegistries().lookup());
        }

        @Override
        public GameRules getGameRules() {
            return rules;
        }

        /** 场景里没有出生点保护。 */
        @Override
        public boolean isUnderSpawnProtection(ServerLevel level, BlockPos pos, Player player) {
            return false;
        }
    }

    /** 落地时 onPlace 会排计划刻，只需要游戏时间，别的都用不到。 */
    private static final class FixedLevelData implements LevelData {
        @Override
        public LevelData.RespawnData getRespawnData() {
            return LevelData.RespawnData.DEFAULT;
        }

        @Override
        public long getGameTime() {
            return 0L;
        }

        @Override
        public boolean isHardcore() {
            return false;
        }

        @Override
        public Difficulty getDifficulty() {
            return Difficulty.NORMAL;
        }

        @Override
        public boolean isDifficultyLocked() {
            return false;
        }
    }

    /** 空的战利品表，这样爆炸破坏方块时不从世界随机源取掉落用的数。 */
    private static final class NoLoot extends ReloadableServerRegistries.Holder {
        NoLoot(HolderLookup.Provider registries) {
            super(registries);
        }

        @Override
        public LootTable getLootTable(ResourceKey<LootTable> id) {
            return LootTable.EMPTY;
        }
    }

    private static final class FakeLevel extends ServerLevel {
        private DecorPackets snowflakes;

        @Override
        public <T extends net.minecraft.core.particles.ParticleOptions> int sendParticles(T particle,
                boolean overrideLimiter, boolean alwaysShow, double x, double y, double z, int count,
                double xDist, double yDist, double zDist, double xSpeed, double ySpeed, double zSpeed,
                net.minecraft.network.protocol.game.ClientboundLevelParticlesPacket.RandomizationType type) {
            if (snowflakes != null && particle.getType() == net.minecraft.core.particles.ParticleTypes.SNOWFLAKE) {
                snowflakes.add(new net.minecraft.network.protocol.game.ClientboundLevelParticlesPacket(particle,
                        overrideLimiter, alwaysShow, x, y, z, (float) xDist, (float) yDist, (float) zDist,
                        (float) xSpeed, (float) ySpeed, (float) zSpeed, count, type));
            }
            return 0;
        }
        private Official official;
        private Long2ObjectOpenHashMap<BlockState> blocks;
        private List<Entity> fresh;
        private boolean fullBlockChunks;
        private List<Entity> tracked = new ArrayList<>();
        /**
         * 新题用的实时名单：`addFreshEntity` 当场进名单，移除了的当场查不到，和真实世界一样。
         * 旧题的名单在一拍结束时才同步。
         *
         * The live list of newer cases: `addFreshEntity` joins it at once and removed
         * entities stop being found at once, as in a real level. Older cases sync the
         * list at the end of a tick.
         */
        private boolean live;
        /** `EntitySelector.pushableBy` 要一个非空的记分板（无队伍时队伍规则恒 ALWAYS）。 */
        private ServerScoreboard scoreboard;
        private Long2ObjectOpenHashMap<BlockEntity> blockEntities;
        private LevelTicks<Block> blockTicks;
        private LevelTicks<Fluid> fluidTicks;
        private ServerChunkCache chunkSource;
        private int nextId = 1;
        /** 这个场景第一个实体的 ID：Bamboo 的种子源从它起按生成先后取数。 */
        private int firstId = 1;
        private FluidChunk fluidChunk;
        /**
         * 方块实体题才开：`setBlock` 照 `LevelChunk.setBlockState` 给新方块建方块实体。
         *
         * <p>Only the block-entity cases turn this on: `setBlock` creates the block entity of
         * the new block as `LevelChunk.setBlockState` does.
         */
        boolean createBlockEntities;

        /**
         * Bamboo 的岛实体种子源：种子源从 {@code ENTITY_RANDOM_SEED} 开始，第 k 个生成的实体
         * 取第 k 个 {@code nextLong}。ID 也按生成先后分配，所以第 k 个就是 {@code id - firstId}。
         *
         * <p>Bamboo's island entity seed source: the k-th spawned entity takes the k-th
         * {@code nextLong}. Ids follow spawn order too, so k is {@code id - firstId}.
         */
        long entitySeed(int id) {
            RandomSource seeds = RandomSource.create(ENTITY_RANDOM_SEED);
            long seed = 0L;
            for (int i = firstId; i <= id; i++) {
                seed = seeds.nextLong();
            }
            return seed;
        }

        long gameTime;
        boolean spawnerScene;
        Vec3 spawnerPlayer;
        List<List<Integer>> spawnerLevelEvents;
        List<Integer> spawnerCartEvents;


        @Override
        public long getGameTime() {
            return gameTime;
        }

        // `NeutralMob.readPersistentAngerSaveData` 按 `angry_at` 去找实体；假世界没有服务器的
        // 维度表，按「没找到」处理：愤怒对象留着 UUID、原样写回，只有 `Mob.target` 是空的。
        // `NeutralMob.readPersistentAngerSaveData` looks `angry_at` up; the fake world has no
        // server dimension map, so model "not found": the anger target keeps its UUID and is
        // written back, only `Mob.target` stays empty.
        @Override
        public Entity getEntityInAnyDimension(UUID uuid) {
            return null;
        }

        private FakeLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        static FakeLevel create(Official official, long seed) {
            FakeLevel level = allocate(FakeLevel.class);
            level.official = official;
            level.fresh = new ArrayList<>();
            level.tracked = new ArrayList<>();
            level.scoreboard = new ServerScoreboard(official.server);
            level.spawnerLevelEvents = new ArrayList<>();
            level.spawnerCartEvents = new ArrayList<>();
            level.blockEntities = new Long2ObjectOpenHashMap<>();
            level.nextId = 1;
            level.blocks = new Long2ObjectOpenHashMap<>();
            level.blockTicks = new LevelTicks<>(key -> true);
            level.fluidTicks = new LevelTicks<>(key -> true);
            level.chunkSource = chunkSource();
            set(FakeLevel.class, level, "scoreboard", new ServerScoreboard(official.server));
            set(Level.class, level, "neighborUpdater", new CollectingNeighborUpdater(level, 1_000_000));
            set(Level.class, level, "random", RandomSource.create(seed));
            set(Level.class, level, "soundSeedGenerator", RandomSource.createThreadSafe());
            set(Level.class, level, "dimensionTypeRegistration", official.overworld);
            set(Level.class, level, "dimension", Level.OVERWORLD);
            set(Level.class, level, "registryAccess", official.registries);
            set(Level.class, level, "palettedContainerFactory", net.minecraft.world.level.chunk.PalettedContainerFactory.create(official.registries));
            set(Level.class, level, "damageSources", official.damageSources);
            set(Level.class, level, "thread", Thread.currentThread());
            set(ServerLevel.class, level, "players", new ArrayList<ServerPlayer>());
            set(ServerLevel.class, level, "server", official.server);
            set(ServerLevel.class, level, "chunkSource", level.chunkSource);
            // 生物死透后 `LivingEntity.onRemoval` 要从路标管理器里摘掉自己。
            // `LivingEntity.onRemoval` untracks a dead mob from the waypoint manager.
            put(level, ServerLevel.class, "waypointManager", new net.minecraft.server.waypoints.ServerWaypointManager());
            if (official.attributes != null) {
                set(ServerLevel.class, level, "environmentAttributes", official.attributes);
            }
            return level;
        }

        private static ServerChunkCache chunkSource() {
            ServerChunkCache source = allocate(ServerChunkCache.class);
            ChunkMap map = allocate(ChunkMap.class);
            set(ChunkMap.class, map, "entityMap", new Int2ObjectOpenHashMap<>());
            set(ServerChunkCache.class, source, "chunkMap", map);
            return source;
        }

        @Override
        public BlockState getBlockState(BlockPos pos) {
            if (!isInsideBuildHeight(pos)) {
                return Blocks.VOID_AIR.defaultBlockState();
            }
            BlockState state = blocks.get(pos.asLong());
            return state != null ? state : Blocks.AIR.defaultBlockState();
        }

        @Override
        public BlockEntity getBlockEntity(BlockPos pos) {
            return blockEntities.get(pos.asLong());
        }

        @Override
        public FluidState getFluidState(BlockPos pos) {
            return isInsideBuildHeight(pos) ? getBlockState(pos).getFluidState() : net.minecraft.world.level.material.Fluids.EMPTY.defaultFluidState();
        }

        @Override
        public boolean setBlock(BlockPos pos, BlockState state, int flags, int limit) {
            if (!isInsideBuildHeight(pos)) {
                return false;
            }
            BlockState old = getBlockState(pos);
            if (old == state) {
                return false;
            }
            blocks.put(pos.asLong(), state);
            boolean movedByPiston = (flags & 64) != 0;
            if (!old.is(state.getBlock()) && ((flags & 1) != 0 || movedByPiston)) {
                old.affectNeighborsAfterRemoval(this, pos, movedByPiston);
            }
            if (!getBlockState(pos).is(state.getBlock())) {
                return false;
            }
            if ((flags & 512) == 0) {
                state.onPlace(this, pos, old, movedByPiston);
            }
            if (createBlockEntities) {
                BlockEntity existing = blockEntities.get(pos.asLong());
                if (existing != null && !existing.isValidBlockState(state)) {
                    blockEntities.remove(pos.asLong());
                    existing = null;
                }
                if (existing == null
                        && state.hasBlockEntity()
                        && state.getBlock() instanceof net.minecraft.world.level.block.EntityBlock entityBlock) {
                    BlockEntity created = entityBlock.newBlockEntity(pos, state);
                    if (created != null) {
                        created.setLevel(this);
                        blockEntities.put(pos.asLong(), created);
                    }
                }
            }
            if (getBlockState(pos) == state && (flags & 1) != 0) {
                updateNeighborsAt(pos, old.getBlock());
                if (state.hasAnalogOutputSignal()) {
                    updateNeighbourForOutputSignal(pos, state.getBlock());
                }
            }
            if ((flags & 16) == 0 && limit > 0) {
                int neighbourFlags = flags & -34;
                old.updateIndirectNeighbourShapes(this, pos, neighbourFlags, limit - 1);
                state.updateNeighbourShapes(this, pos, neighbourFlags, limit - 1);
                state.updateIndirectNeighbourShapes(this, pos, neighbourFlags, limit - 1);
            }
            return true;
        }

        @Override
        public LevelData.RespawnData getRespawnData() {
            return LevelData.RespawnData.DEFAULT;
        }

        @Override
        public void addDuringTeleport(Entity entity) {
            fresh.add(entity);
        }

        @Override
        public boolean addFreshEntity(Entity entity) {
            // 构造函数里已经调用过 `getNextEntityId`。这里再分配一次会把 ID 错开一号。
            // The constructor already called `getNextEntityId`. Assigning again would shift the id by one.
            fresh.add(entity);
            if (live) {
                if (entity instanceof ItemEntity item) {
                    // 和 `Scene.tick` 一样换成 Bamboo 种子源的种子、重取朝向和速度；同一刻后面的
                    // 查询会推它，所以生成时就得换好。`spawnAtLocation` 已经设过拾取延迟。
                    // Reseed from Bamboo's seed source and redraw facing and velocity as
                    // `Scene.tick` does, but at once: later queries this tick push it.
                    // `spawnAtLocation` already set the pickup delay.
                    seedIdentity(item, entitySeed(item.getId()));
                    RandomSource random = item.getRandom();
                    random.nextFloat();
                    item.setYRot(random.nextFloat() * 360.0F);
                    item.setDeltaMovement(random.nextDouble() * 0.2 - 0.1, 0.2, random.nextDouble() * 0.2 - 0.1);
                }
                // 和真实世界一样当场进名单，同一刻后面的查询就看得见。
                // Into the list at once, as in a real level, so later queries this tick see it.
                tracked.add(entity);
            }
            return true;
        }

        @Override
        public int getNextEntityId() {
            return nextId++;
        }

        @Override
        public int getMinY() {
            return MIN_Y;
        }

        @Override
        public int getHeight() {
            return HEIGHT;
        }

        @Override
        public int getSeaLevel() {
            return 63;
        }

        @Override
        public LevelTicks<Block> getBlockTicks() {
            return blockTicks;
        }

        @Override
        public LevelTicks<Fluid> getFluidTicks() {
            return fluidTicks;
        }

        @Override
        public ServerChunkCache getChunkSource() {
            return chunkSource;
        }

        @Override
        public BlockGetter getChunkForCollisions(int chunkX, int chunkZ) {
            return this;
        }

        @Override
        public ChunkAccess getChunk(int chunkX, int chunkZ, ChunkStatus status, boolean loadOrGenerate) {
            // 坐垫场景：`BlockScanUtils` 按区块段扫方块，给它一个按 `blocks` 填好的区块。
            // Cushion scenes: `BlockScanUtils` scans chunk sections, so hand it a chunk filled
            // from `blocks`.
            if (sounds != null || fullBlockChunks) {
                var chunk = new net.minecraft.world.level.chunk.LevelChunk(
                        this, new net.minecraft.world.level.ChunkPos(chunkX, chunkZ));
                for (var entry : blocks.long2ObjectEntrySet()) {
                    BlockPos pos = BlockPos.of(entry.getLongKey());
                    if (pos.getX() >> 4 != chunkX || pos.getZ() >> 4 != chunkZ) {
                        continue;
                    }
                    chunk.getSection(chunk.getSectionIndex(pos.getY()))
                            .setBlockState(pos.getX() & 15, pos.getY() & 15, pos.getZ() & 15, entry.getValue(), false);
                }
                return chunk;
            }
            // 流体扫描先问区块的 section 有没有流体。不加载的那一次只为了这个检查。
            // The fluid scan asks whether a chunk section contains fluid. The non-loading call is only that check.
            if (loadOrGenerate) {
                return null;
            }
            if (fluidChunk == null) {
                fluidChunk = new FluidChunk(this);
            }
            return fluidChunk;
        }

        /** 漏斗 `setChanged` 会来问区块。假世界没有区块，标记存档这一步空着。 */
        @Override
        public void blockEntityChanged(BlockPos pos) {}

        @Override
        public boolean hasChunk(int chunkX, int chunkZ) {
            return true;
        }

        @Override
        public boolean isLoaded(BlockPos pos) {
            return isInsideBuildHeight(pos);
        }

        @Override
        public GameRules getGameRules() {
            return official.gameRules;
        }

        @Override
        public ServerScoreboard getScoreboard() {
            return scoreboard;
        }

        /** 假世界没有实体分区管理器；`Entity.isPushable` 只需要这里为真。 */
        @Override
        public boolean isPositionEntityTicking(BlockPos pos) {
            return true;
        }

        @Override
        public WorldBorder getWorldBorder() {
            return official.border;
        }

        @Override
        public LevelData getLevelData() {
            return official.levelData;
        }

        @Override
        public DedicatedServer getServer() {
            return official.server;
        }

        @Override
        public net.minecraft.world.flag.FeatureFlagSet enabledFeatures() {
            return FeatureFlags.DEFAULT_FLAGS;
        }

        @Override
        public EnvironmentAttributeSystem environmentAttributes() {
            return official.attributes;
        }

        @Override
        public Holder<Biome> getNoiseBiome(int quartX, int quartY, int quartZ) {
            return official.plains;
        }

        @Override
        public Holder<Biome> getUncachedNoiseBiome(int quartX, int quartY, int quartZ) {
            return official.plains;
        }

        private boolean peaceful;
        private Player nearest;

        @Override
        public Player getNearestPlayer(Entity entity, double limit) {
            return nearest != null ? nearest : super.getNearestPlayer(entity, limit);
        }

        @Override
        public Difficulty getDifficulty() {
            return peaceful ? Difficulty.PEACEFUL : Difficulty.NORMAL;
        }

        @Override
        public void gameEvent(Holder<GameEvent> gameEvent, Vec3 position, GameEvent.Context context) {}

        @Override
        public void sendBlockUpdated(BlockPos pos, BlockState old, BlockState current, int flags) {}

        @Override
        public void levelEvent(Entity source, int type, BlockPos pos, int data) {
            if (spawnerScene) {
                spawnerLevelEvents.add(List.of(type, pos.getX(), pos.getY(), pos.getZ(), data));
            }
        }

        @Override
        public boolean containsAnyLiquid(AABB bounds) {
            if (!spawnerScene) {
                return super.containsAnyLiquid(bounds);
            }
            for (BlockPos pos : BlockPos.betweenClosed(BlockPos.containing(bounds.minX, bounds.minY, bounds.minZ),
                    BlockPos.containing(bounds.maxX, bounds.maxY, bounds.maxZ))) {
                if (!getFluidState(pos).isEmpty()) {
                    return true;
                }
            }
            return false;
        }

        @Override
        public int getRawBrightness(BlockPos pos, int skyDarken) {
            return spawnerScene ? 15 - skyDarken : super.getRawBrightness(pos, skyDarken);
        }

        @Override
        public boolean hasNearbyAlivePlayer(double x, double y, double z, double distance) {
            return spawnerPlayer != null && spawnerPlayer.distanceToSqr(x, y, z) < distance * distance;
        }

        @Override
        public boolean tryAddFreshEntityWithPassengers(Entity entity) {
            return addFreshEntity(entity);
        }

        @Override
        public void broadcastEntityEvent(Entity entity, byte event) {
            if (spawnerScene && entity instanceof net.minecraft.world.entity.vehicle.minecart.MinecartSpawner) {
                spawnerCartEvents.add((int) event);
            } else if (!spawnerScene) {
                super.broadcastEntityEvent(entity, event);
            }
        }

        /** 坐垫场景开着时记下播过的音效名。 */
        List<String> sounds;
        List<List<Integer>> contactSounds;

        @Override
        public void playSeededSound(
                Entity except, double x, double y, double z, Holder<net.minecraft.sounds.SoundEvent> sound,
                net.minecraft.sounds.SoundSource source, float volume, float pitch, long seed) {
            if (contactSounds != null) {
                contactSounds.add(List.of(BuiltInRegistries.SOUND_EVENT.getId(sound.value()), source.ordinal(),
                        Float.floatToIntBits(volume), Float.floatToIntBits(pitch)));
            }
            if (sounds != null) {
                sounds.add(sound.unwrapKey().orElseThrow().identifier().toString());
            }
        }

        @Override
        public void playSeededSound(
                Entity except, Entity sourceEntity, Holder<net.minecraft.sounds.SoundEvent> sound,
                net.minecraft.sounds.SoundSource source, float volume, float pitch, long seed) {}

        @Override
        public Collection<EnderDragonPart> dragonParts() {
            return List.of();
        }

        private LevelEntityGetter<Entity> sections;

        @Override
        protected LevelEntityGetter<Entity> getEntities() {
            if (sections != null) return sections;
            return new TrackedEntities(tracked, live);
        }

        @Override
        public void updatePOIOnBlockStateChange(BlockPos pos, BlockState oldState, BlockState newState) {}

        @Override
        public StructureManager structureManager() {
            throw new UnsupportedOperationException("structure");
        }
    }

    private static final class TrackedEntities implements LevelEntityGetter<Entity> {
        private final List<Entity> entities;
        /**
         * 实时名单：移除了的实体当场查不到，和真实世界的分区存储一样。
         *
         * A live list: removed entities stop being found at once, as with a real
         * level's section storage.
         */
        private final boolean skipRemoved;

        TrackedEntities(List<Entity> entities, boolean skipRemoved) {
            this.entities = entities;
            this.skipRemoved = skipRemoved;
        }

        private boolean hidden(Entity entity) {
            return skipRemoved && entity.isRemoved();
        }

        @Override
        public Entity get(int id) {
            for (Entity entity : entities) {
                if (entity.getId() == id && !hidden(entity)) {
                    return entity;
                }
            }
            return null;
        }

        @Override
        public Entity get(UUID id) {
            for (Entity entity : entities) {
                if (entity.getUUID().equals(id) && !hidden(entity)) {
                    return entity;
                }
            }
            return null;
        }

        @Override
        public Iterable<Entity> getAll() {
            return skipRemoved ? entities.stream().filter(entity -> !entity.isRemoved()).toList() : entities;
        }

        @Override
        public <U extends Entity> void get(EntityTypeTest<Entity, U> type, AbortableIterationConsumer<U> consumer) {
            for (Entity entity : List.copyOf(entities)) {
                U cast = type.tryCast(entity);
                if (cast != null && !hidden(entity) && consumer.accept(cast).shouldAbort()) {
                    return;
                }
            }
        }

        @Override
        public void get(AABB box, Consumer<Entity> output) {
            for (Entity entity : List.copyOf(entities)) {
                if (!hidden(entity) && entity.getBoundingBox().intersects(box)) {
                    output.accept(entity);
                }
            }
        }

        @Override
        public <U extends Entity> void get(EntityTypeTest<Entity, U> type, AABB box, AbortableIterationConsumer<U> consumer) {
            for (Entity entity : List.copyOf(entities)) {
                U cast = type.tryCast(entity);
                if (cast != null && !hidden(entity) && entity.getBoundingBox().intersects(box)
                        && consumer.accept(cast).shouldAbort()) {
                    return;
                }
            }
        }
    }

    /**
     * 流体扫描只看 section 的 `hasFluid`。方块本身仍由 {@code FakeLevel} 回答。
     *
     * The fluid scan only checks a section's `hasFluid`. Block lookups still go to {@code FakeLevel}.
     */
    private static final class FluidChunk extends ChunkAccess {
        FluidChunk(Level level) {
            super(
                    new net.minecraft.world.level.ChunkPos(0, 0),
                    net.minecraft.world.level.chunk.UpgradeData.EMPTY,
                    level,
                    level.palettedContainerFactory(),
                    0L,
                    null,
                    null);
            try {
                Field field = net.minecraft.world.level.chunk.LevelChunkSection.class.getDeclaredField("fluidCount");
                field.setAccessible(true);
                for (net.minecraft.world.level.chunk.LevelChunkSection section : getSections()) {
                    field.setShort(section, (short) 1);
                }
            } catch (ReflectiveOperationException error) {
                throw new IllegalStateException(error);
            }
        }

        @Override
        public BlockEntity getBlockEntity(BlockPos pos) {
            return null;
        }

        @Override
        public BlockState getBlockState(BlockPos pos) {
            return Blocks.AIR.defaultBlockState();
        }

        @Override
        public net.minecraft.world.level.material.FluidState getFluidState(BlockPos pos) {
            return net.minecraft.world.level.material.Fluids.EMPTY.defaultFluidState();
        }

        @Override
        public BlockState setBlockState(BlockPos pos, BlockState state, int flags) {
            return null;
        }

        @Override
        public void setBlockEntity(BlockEntity blockEntity) {}

        @Override
        public void addEntity(Entity entity) {}

        @Override
        public ChunkStatus getPersistedStatus() {
            return ChunkStatus.FULL;
        }

        @Override
        public void removeBlockEntity(BlockPos pos) {}

        @Override
        public net.minecraft.nbt.CompoundTag getBlockEntityNbtForSaving(BlockPos pos, HolderLookup.Provider registries) {
            return null;
        }

        @Override
        public net.minecraft.world.ticks.TickContainerAccess<Block> getBlockTicks() {
            return null;
        }

        @Override
        public net.minecraft.world.ticks.TickContainerAccess<net.minecraft.world.level.material.Fluid> getFluidTicks() {
            return null;
        }

        @Override
        public PackedTicks getTicksForSerialization(long gameTime) {
            return null;
        }
    }

    private EntityOracle() {}
}
