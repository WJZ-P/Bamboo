import com.google.gson.Gson;
import java.io.PrintStream;
import java.util.ArrayList;
import java.util.List;
import java.util.Set;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.world.Difficulty;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.PathfinderMob;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.ai.memory.MemoryModuleType;
import net.minecraft.world.entity.ai.sensing.HoglinSpecificSensor;
import net.minecraft.world.entity.ai.sensing.PiglinSpecificSensor;
import net.minecraft.world.entity.monster.zombie.Zombie;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.PathNavigationRegion;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.block.state.properties.DoubleBlockHalf;
import net.minecraft.world.level.pathfinder.Node;
import net.minecraft.world.level.pathfinder.Path;
import net.minecraft.world.level.pathfinder.PathFinder;
import net.minecraft.world.level.pathfinder.PathType;
import net.minecraft.world.level.pathfinder.PathfindingContext;
import net.minecraft.world.level.pathfinder.WalkNodeEvaluator;

/** 直接比较求值器和寻路器的输出，避开导航随后做的裁剪。
 * Compare evaluator and pathfinder output before navigation trims the path. */
public final class PathOracle {
    private static final Gson JSON = new Gson();
    private final MobOracle.Official official;
    private final PrintStream out;
    private final String prefix;
    private int cases;

    private PathOracle(MobOracle.Official official, PrintStream out, String prefix) {
        this.official = official;
        this.out = out;
        this.prefix = prefix;
    }

    public static void main(String[] args) {
        PrintStream out = System.out;
        System.setOut(System.err);
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var repository = ServerPacksSource.createVanillaTrustedRepository();
            repository.reload();
            repository.setSelected(List.of("vanilla"));
            try (var resources = new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected())) {
                var official = MobOracle.Official.load(resources);
                MobOracle.installPlayerList(official);
                var oracle = new PathOracle(official, out, args.length == 0 ? "" : args[0]);
                oracle.ground();
                oracle.water();
                oracle.walls();
                oracle.aerial();
                oracle.doors();
                oracle.nether();
                oracle.sizes();
                oracle.riders();
                oracle.hazards();
                oracle.cases += NavigationOracle.run(official, out, oracle.prefix);
                var version = SharedConstants.getCurrentVersion();
                out.println(JSON.toJson(new End(version.id(), version.protocolVersion(), oracle.cases)));
            }
        } catch (Exception error) {
            error.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    private record End(String version, int protocol, int cases) {}
    private record Result(boolean reached, int[] target, int distance, int visited,
            boolean truncated, List<int[]> nodes) {}
    private record Case(String type, String name, String mob, List<int[]> fills, int[] missing,
            int[] start, boolean grounded, int[] goal, float distance, int range,
            int limit, float multiplier, boolean breaker, boolean sample, List<int[]> samples,
            List<Long> targets, boolean baby, int[] size, String mount, boolean passive,
            boolean borrowed, boolean neutral, long nextRandom, Result result) {}

    private static int bits(float value) {
        return Float.floatToRawIntBits(value);
    }

    private static Result snapshot(Path path) {
        if (path == null) return null;
        List<int[]> nodes = new ArrayList<>();
        for (int i = 0; i < path.getNodeCount(); i++) {
            Node n = path.getNode(i);
            nodes.add(new int[] {n.x, n.y, n.z, n.type.ordinal(), bits(n.costMalus), bits(n.g),
                    bits(n.h), bits(n.f), bits(n.walkedDistance), n.closed ? 1 : 0});
        }
        // 第一次达到上限时尚未出堆，命中目标的节点也不会加入调试闭集。
        // The limit is checked before popping, and the goal skips the debug closed set.
        var debug = path.debugData();
        boolean truncated = !path.canReach() && !debug.openSet().isEmpty();
        int visited = debug.closedSet().size() + (truncated || path.canReach() ? 1 : 0);
        BlockPos target = path.getTarget();
        return new Result(path.canReach(), new int[] {target.getX(), target.getY(), target.getZ()},
                bits(path.getDistToTarget()), visited, truncated, nodes);
    }

    static final class Terrain {
        final List<int[]> fills = new ArrayList<>();
        int[] missing;
        boolean breaker;
        boolean baby;
        EntityType<? extends Mob> mount;
        boolean passive;
        boolean neutral;
        boolean sample;

        Terrain() {
            fill(-6, 59, -6, 28, 59, 12, Blocks.STONE.defaultBlockState());
        }

        Terrain fill(int x, int y, int z, int endX, int endY, int endZ, BlockState state) {
            fills.add(new int[] {x, y, z, endX, endY, endZ, Block.getId(state)});
            return this;
        }

        Terrain barrier(BlockState state) {
            return fill(15, 60, 0, 15, 60, 4, state);
        }

        Terrain door(Block door, boolean open) {
            BlockState state = door.defaultBlockState().setValue(BlockStateProperties.OPEN, open);
            return fill(15, 60, -1, 15, 62, 5, Blocks.STONE.defaultBlockState())
                    .fill(15, 60, 2, 15, 60, 2, state)
                    .fill(15, 61, 2, 15, 61, 2, state.setValue(BlockStateProperties.DOUBLE_BLOCK_HALF, DoubleBlockHalf.UPPER));
        }

        void place(MobOracle.FakeLevel level) {
            level.injectedSeaLevel = 63;
            if (missing != null) level.missingPathChunk = new ChunkPos(missing[0], missing[1]);
            for (int[] fill : fills) {
                BlockState state = Block.stateById(fill[6]);
                for (BlockPos pos : BlockPos.betweenClosed(fill[0], fill[1], fill[2], fill[3], fill[4], fill[5])) {
                    level.blocks.put(pos.asLong(), state);
                }
            }
        }
    }

    private void check(String name, EntityType<? extends Mob> type, Terrain terrain, int[] start,
            boolean grounded, int[] goal, float distance, int range, int limit, float multiplier) throws Exception {
        if (!name.startsWith(prefix)) return;
        var level = MobOracle.FakeLevel.create(official);
        terrain.place(level);
        if (terrain.breaker) level.setPathDifficulty(Difficulty.HARD);
        Mob mob = type.create(level, EntitySpawnReason.LOAD);
        if (terrain.baby) mob.setBaby(true);
        if (terrain.neutral) {
            for (PathType hazard : List.of(PathType.FIRE, PathType.FIRE_IN_NEIGHBOR, PathType.DAMAGING,
                    PathType.DAMAGING_IN_NEIGHBOR, PathType.DAMAGE_CAUTIOUS, PathType.POWDER_SNOW,
                    PathType.ON_TOP_OF_POWDER_SNOW, PathType.BIG_MOBS_CLOSE_TO_DANGER)) {
                mob.setPathfindingMalus(hazard, 0);
            }
        }
        if (terrain.breaker) ((Zombie) mob).setCanBreakDoors(true);
        mob.snapTo(start[0] + .5, start[1], start[2] + .5, 0, 0);
        mob.setOnGround(grounded);
        var update = Entity.class.getDeclaredMethod("updateFluidInteraction");
        update.setAccessible(true);
        update.invoke(mob);
        boolean borrowed = false;
        if (terrain.mount != null) {
            var vehicle = terrain.mount.create(level, EntitySpawnReason.LOAD);
            vehicle.snapTo(mob.getX(), mob.getY(), mob.getZ(), 0, 0);
            vehicle.setOnGround(grounded);
            if (vehicle instanceof net.minecraft.world.entity.animal.chicken.Chicken chicken) {
                chicken.setChickenJockey(true);
            }
            vehicle.setNoAi(terrain.passive);
            update.invoke(vehicle);
            if (!mob.startRiding(vehicle, true, false)) throw new IllegalStateException(name);
            var owner = net.minecraft.world.entity.ai.navigation.PathNavigation.class.getDeclaredField("mob");
            owner.setAccessible(true);
            mob = (Mob) owner.get(mob.getNavigation());
            borrowed = mob == vehicle;
        }
        var region = new PathNavigationRegion(level, new BlockPos(-16, 38, -32), new BlockPos(47, 84, 31));
        List<Long> targets = name.startsWith("nether_") ? walkTargets(level, (PathfinderMob) mob) : List.of();
        var evaluator = mob.getNavigation().getNodeEvaluator();
        List<int[]> samples = new ArrayList<>();
        if (terrain.sample) {
            // 也查最终路径绕开的格子，包括不能进入的障碍物。
            // Include avoided cells, even when the obstacle itself is impassable.
            var walk = (WalkNodeEvaluator) evaluator;
            walk.prepare(region, mob);
            var context = new PathfindingContext(region, mob);
            for (int x = 14; x <= 16; x++) {
                for (int y = 59; y <= 61; y++) {
                    var cell = walk.getPathTypeOfMob(context, x, y, 2, mob);
                    samples.add(new int[] {x, y, 2, cell.ordinal(), bits(mob.getPathfindingMalus(cell))});
                }
            }
            walk.done();
        }
        var finder = new PathFinder(evaluator, limit);
        finder.setCaptureDebug(() -> true);
        MobOracle.setRandom(mob, 31L);
        Path path = finder.findPath(region, mob, Set.of(new BlockPos(goal[0], goal[1], goal[2])),
                distance, range, multiplier);
        out.println(JSON.toJson(new Case("path", name, BuiltInRegistries.ENTITY_TYPE.getKey(type).toString(),
                terrain.fills, terrain.missing, start, grounded, goal, distance, range,
                limit, multiplier, terrain.breaker, terrain.sample, samples, targets, terrain.baby,
                new int[]{bits(mob.getBbWidth()), bits(mob.getBbHeight())},
                terrain.mount == null ? null : BuiltInRegistries.ENTITY_TYPE.getKey(terrain.mount).toString(),
                terrain.passive, borrowed, terrain.neutral, mob.getRandom().nextLong(), snapshot(path))));
        cases++;
    }

    private static final int[] START = {11, 60, 2};
    private static final int[] END = {20, 60, 2};

    private void walk(String name, EntityType<? extends Mob> type, Terrain terrain) throws Exception {
        check("ground_" + name, type, terrain, START, true, END, 20, 0, 192, 1);
    }

    private void ground() throws Exception {
        walk("boundary", EntityTypes.ZOMBIE, new Terrain());
        Terrain missing = new Terrain();
        missing.missing = new int[] {1, 0};
        walk("unloaded", EntityTypes.ZOMBIE, missing);
        check("ground_negative_boundary", EntityTypes.COW, new Terrain(), new int[]{-4, 60, 2},
                true, new int[]{4, 60, 5}, 20, 0, 96, 1);
        for (int limit : new int[] {1, 2, 5, 10, 11, 32}) {
            check("ground_limit_" + limit, EntityTypes.ZOMBIE, new Terrain(), START, true, END, 20, 0, limit, 1);
        }
        check("ground_multiplier", EntityTypes.ZOMBIE, new Terrain(), START, true, END, 20, 0, 17, .5f);
        check("ground_range", EntityTypes.COW, new Terrain(), START, true, END, 20, 2, 40, 1);
        check("ground_distance", EntityTypes.COW, new Terrain(), START, true, END, 6, 0, 192, 1);
        walk("wood", EntityTypes.ZOMBIE, new Terrain().door(Blocks.OAK_DOOR, false));
        walk("wood_open", EntityTypes.ZOMBIE, new Terrain().door(Blocks.OAK_DOOR, true));
        walk("wood_villager", EntityTypes.VILLAGER, new Terrain().door(Blocks.OAK_DOOR, false));
        walk("iron_villager", EntityTypes.VILLAGER, new Terrain().door(Blocks.IRON_DOOR, false));
        for (Block obstacle : List.of(Blocks.OAK_FENCE, Blocks.OAK_FENCE_GATE, Blocks.WATER, Blocks.LAVA,
                Blocks.HONEY_BLOCK, Blocks.SCAFFOLDING, Blocks.POWDER_SNOW, Blocks.CACTUS,
                Blocks.FIRE, Blocks.SWEET_BERRY_BUSH, Blocks.CAMPFIRE, Blocks.STONE)) {
            walk(BuiltInRegistries.BLOCK.getKey(obstacle).getPath(), EntityTypes.COW,
                    new Terrain().barrier(obstacle.defaultBlockState()));
        }
        walk("magma", EntityTypes.COW, new Terrain().fill(14, 59, 1, 17, 59, 3, Blocks.MAGMA_BLOCK.defaultBlockState()));
        walk("drop", EntityTypes.COW, new Terrain().fill(15, 59, -1, 16, 59, 4, Blocks.AIR.defaultBlockState())
                .fill(15, 56, -1, 16, 56, 4, Blocks.STONE.defaultBlockState()));
    }

    static Terrain pool() {
        return new Terrain().fill(7, 60, -2, 24, 64, 7, Blocks.WATER.defaultBlockState());
    }

    private void water() throws Exception {
        int[] submerged = {11, 61, 2};
        int[] far = {20, 63, 4};
        for (var type : List.of(EntityTypes.COD, EntityTypes.DOLPHIN, EntityTypes.GUARDIAN,
                EntityTypes.AXOLOTL, EntityTypes.TURTLE, EntityTypes.FROG)) {
            boolean amphibious = type == EntityTypes.AXOLOTL || type == EntityTypes.TURTLE || type == EntityTypes.FROG;
            String group = amphibious ? "amphibious_" : "swim_";
            String name = group + BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            check(name + "_rise", type, pool(), submerged, false, far, 20, 0, 320, 1);
            check(name + "_limit", type, pool(), submerged, false, far, 20, 0, 17, .5f);
            check(name + "_wall", type, pool().fill(15, 60, -1, 15, 63, 5, Blocks.STONE.defaultBlockState()),
                    submerged, false, far, 20, 0, 320, 1);
            check(name + "_dive", type, pool(), far, false, submerged, 20, 0, 320, 1);
            Terrain missing = pool();
            missing.missing = new int[] {1, 0};
            check(name + "_unloaded", type, missing, submerged, false, far, 20, 0, 128, 1);
            Terrain shore = new Terrain().fill(7, 60, -2, 15, 60, 7, Blocks.WATER.defaultBlockState());
            if (amphibious) {
                check(name + "_land", type, shore, START, false, END, 20, 0, 320, 1);
                check(name + "_enter", type, shore, END, true, START, 20, 0, 320, 1);
                Terrain deep = new Terrain().fill(7, 45, -2, 24, 54, 7, Blocks.WATER.defaultBlockState());
                check(name + "_deep", type, deep, new int[]{11, 50, 2}, false, new int[]{20, 51, 4}, 20, 0, 320, 1);
            } else {
                check(name + "_breach", type, pool(), submerged, false, new int[]{16, 65, 2}, 20, 0, 192, 1);
                check(name + "_shallows", type, shore, START, false, new int[]{15, 60, 3}, 20, 0, 192, 1);
                check(name + "_kelp", type, pool().fill(14, 60, 1, 15, 62, 4, Blocks.KELP_PLANT.defaultBlockState()),
                        submerged, false, far, 20, 0, 320, 1);
            }
        }
    }

    private void walls() throws Exception {
        for (var type : List.of(EntityTypes.SPIDER, EntityTypes.CAVE_SPIDER)) {
            String name = "climb_" + BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            Terrain tower = new Terrain().fill(15, 60, 0, 18, 65, 4, Blocks.STONE.defaultBlockState());
            check(name + "_top", type, tower, START, true, new int[]{16, 66, 2}, 20, 0, 192, 1);
            check(name + "_detour", type, tower, START, true, END, 20, 0, 192, 1);
            check(name + "_limit", type, tower, START, true, END, 20, 0, 6, 1);
            check(name + "_ledge", type, tower, new int[]{16, 66, 2}, true, END, 20, 0, 192, 1);
            check(name + "_gap", type, new Terrain().door(Blocks.OAK_DOOR, true), START, true, END, 20, 0, 192, 1);
            check(name + "_fence", type, new Terrain().barrier(Blocks.OAK_FENCE.defaultBlockState()),
                    START, true, END, 20, 0, 192, 1);
            tower.missing = new int[]{1, 0};
            check(name + "_unloaded", type, tower, START, true, END, 20, 0, 192, 1);
        }
    }

    private void aerial() throws Exception {
        int[] from = {11, 62, 2};
        int[] to = {20, 64, 5};
        for (var type : List.of(EntityTypes.PARROT, EntityTypes.ALLAY, EntityTypes.BEE)) {
            String name = "fly_" + BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
            check(name + "_blocked", type, new Terrain()
                    .fill(11, 62, 2, 11, 62, 2, Blocks.STONE.defaultBlockState()), from, false, to, 20, 0, 192, 1);
            check(name + "_slot", type, new Terrain()
                    .fill(10, 61, 1, 12, 63, 3, Blocks.STONE.defaultBlockState())
                    .fill(12, 62, 1, 12, 63, 3, Blocks.AIR.defaultBlockState()), from, false, to, 20, 0, 192, 1);
            check(name + "_sealed", type, new Terrain()
                    .fill(10, 61, 1, 12, 63, 3, Blocks.STONE.defaultBlockState()), from, false, to, 20, 0, 192, 1);
            check(name + "_diagonal", type, new Terrain(), from, false, to, 20, 0, 192, 1);
            check(name + "_cut", type, new Terrain(), from, false, to, 20, 0, 5, 1);
            check(name + "_skim", type, new Terrain(), START, true, END, 20, 0, 192, 1);
            check(name + "_surface", type, pool(), from, false, to, 20, 1, 192, 1);
            check(name + "_hazard", type, new Terrain().barrier(Blocks.FIRE.defaultBlockState()),
                    START, true, END, 20, 0, 224, 1);
            for (boolean open : List.of(true, false)) {
                check(name + (open ? "_open" : "_closed"), type, new Terrain().door(Blocks.OAK_DOOR, open),
                        START, true, END, 20, 0, 256, 1);
            }
            Terrain wall = new Terrain().fill(15, 60, -2, 15, 66, 7, Blocks.STONE.defaultBlockState())
                    .fill(15, 61, 3, 15, 61, 3, Blocks.AIR.defaultBlockState());
            check(name + "_gap", type, wall, from, false, to, 20, 0, 256, 1);
            Terrain missing = new Terrain().fill(16, 60, 0, 23, 69, 10, Blocks.STONE.defaultBlockState());
            missing.missing = new int[] {1, 0};
            check(name + "_unloaded", type, missing, from, false, to, 20, 0, 192, 1);
        }
    }

    private void special(String name, EntityType<? extends Mob> type, Terrain terrain) throws Exception {
        terrain.sample = true;
        check(name, type, terrain, START, true, END, 20, 0, 256, 1);
    }

    private void doors() throws Exception {
        for (String actor : List.of("villager", "zombie", "breaker")) {
            var type = actor.equals("villager") ? EntityTypes.VILLAGER : EntityTypes.ZOMBIE;
            for (Block block : List.of(Blocks.OAK_DOOR, Blocks.IRON_DOOR, Blocks.OAK_TRAPDOOR,
                    Blocks.IRON_TRAPDOOR, Blocks.OAK_FENCE_GATE)) {
                for (boolean open : List.of(false, true)) {
                    var terrain = new Terrain();
                    if (block == Blocks.OAK_DOOR || block == Blocks.IRON_DOOR) {
                        terrain.door(block, open);
                    } else {
                        terrain.barrier(block.defaultBlockState().setValue(BlockStateProperties.OPEN, open));
                    }
                    terrain.breaker = actor.equals("breaker");
                    String key = BuiltInRegistries.BLOCK.getKey(block).getPath();
                    special("doors_" + actor + "_" + key + (open ? "_open" : "_closed"), type, terrain);
                }
            }
        }
    }

    // 驱赶物在大脑里影响选点。与 A* 的节点惩罚分开核对。
    // Repellents affect goal selection separately from the A* node penalty.
    private static List<Long> walkTargets(MobOracle.FakeLevel level, PathfinderMob mob) throws Exception {
        long repellent = Long.MIN_VALUE;
        if (mob.getType() != EntityTypes.STRIDER) {
            var sensor = mob.getType() == EntityTypes.HOGLIN ? new HoglinSpecificSensor() : new PiglinSpecificSensor();
            var scan = sensor.getClass().getDeclaredMethod("doTick", net.minecraft.server.level.ServerLevel.class, LivingEntity.class);
            scan.setAccessible(true);
            scan.invoke(sensor, level, mob);
            repellent = mob.getBrain().getMemory(MemoryModuleType.NEAREST_REPELLENT)
                    .map(BlockPos::asLong).orElse(Long.MIN_VALUE);
        }
        var first = Entity.class.getDeclaredField("firstTick");
        first.setAccessible(true);
        first.setBoolean(mob, false);
        List<Long> targets = new ArrayList<>();
        targets.add(repellent);
        for (int x : new int[]{7, 8, 14, 15, 16, 22, 23}) {
            targets.add((long) bits(mob.getWalkTargetValue(new BlockPos(x, 60, 2))));
        }
        return targets;
    }

    private void nether() throws Exception {
        for (var type : List.of(EntityTypes.PIGLIN, EntityTypes.HOGLIN)) {
            String name = "nether_" + BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath() + "_";
            for (Block block : List.of(Blocks.WARPED_FUNGUS, Blocks.CRIMSON_FUNGUS, Blocks.NETHER_PORTAL,
                    Blocks.RESPAWN_ANCHOR, Blocks.SOUL_FIRE, Blocks.SOUL_TORCH, Blocks.SOUL_LANTERN,
                    Blocks.SOUL_CAMPFIRE, Blocks.AIR)) {
                var terrain = new Terrain().fill(6, 59, 1, 24, 59, 4, Blocks.CRIMSON_NYLIUM.defaultBlockState())
                        .fill(15, 60, 2, 15, 60, 2, block.defaultBlockState());
                special(name + BuiltInRegistries.BLOCK.getKey(block).getPath(), type, terrain);
            }
            special(name + "unlit", type, new Terrain().barrier(Blocks.SOUL_CAMPFIRE.defaultBlockState()
                    .setValue(BlockStateProperties.LIT, false)));
            special(name + "nearest", type, new Terrain().barrier(Blocks.WARPED_FUNGUS.defaultBlockState())
                    .fill(10, 60, 0, 10, 60, 0, Blocks.SOUL_TORCH.defaultBlockState())
                    .fill(13, 60, 2, 13, 60, 2, Blocks.RESPAWN_ANCHOR.defaultBlockState()));
        }
        for (int depth : new int[]{1, 3}) {
            Terrain sea = new Terrain().fill(7, 58, -2, 24, 59 + depth, 6, Blocks.LAVA.defaultBlockState());
            sea.sample = true;
            check("nether_strider_sea_" + depth, EntityTypes.STRIDER, sea, START, true,
                    new int[]{20, 59 + depth, 2}, 20, 0, 224, 1);
            sea.fill(15, 58, 0, 16, 60 + depth, 4, Blocks.BASALT.defaultBlockState());
            check("nether_strider_island_" + depth, EntityTypes.STRIDER, sea, START, true,
                    new int[]{20, 59 + depth, 2}, 20, 0, 224, 1);
        }
        for (Block block : List.of(Blocks.LAVA, Blocks.FIRE, Blocks.MAGMA_BLOCK, Blocks.WATER)) {
            special("nether_strider_" + BuiltInRegistries.BLOCK.getKey(block).getPath(), EntityTypes.STRIDER,
                    new Terrain().barrier(block.defaultBlockState()));
        }
    }

    private static Terrain passage(int width, int height) {
        return new Terrain().fill(14, 60, -2, 16, 64, 7, Blocks.STONE.defaultBlockState())
                .fill(14, 60, 2, 16, 59 + height, 1 + width, Blocks.AIR.defaultBlockState());
    }

    private void sizes() throws Exception {
        for (var type : List.of(EntityTypes.RAVAGER, EntityTypes.SPIDER, EntityTypes.IRON_GOLEM,
                EntityTypes.COW, EntityTypes.VILLAGER, EntityTypes.ZOMBIE, EntityTypes.CHICKEN)) {
            boolean ageable = type == EntityTypes.COW || type == EntityTypes.VILLAGER
                    || type == EntityTypes.ZOMBIE || type == EntityTypes.CHICKEN;
            for (boolean baby : ageable ? List.of(false, true) : List.of(false)) {
                String name = "size_" + BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath()
                        + (baby ? "_baby_" : "_adult_");
                for (int width = 1; width <= 2; width++) {
                    for (int height = 1; height <= 3; height++) {
                        var terrain = passage(width, height);
                        terrain.baby = baby;
                        special(name + width + "x" + height, type, terrain);
                    }
                }
                Terrain leaves = new Terrain().fill(15, 60, 0, 15, 63, 5, Blocks.OAK_LEAVES.defaultBlockState());
                leaves.baby = baby;
                special(name + "leaves", type, leaves);
            }
        }
    }

    private void riders() throws Exception {
        for (var mount : List.of(EntityTypes.SKELETON_HORSE, EntityTypes.SPIDER, EntityTypes.CHICKEN)) {
            for (boolean passive : List.of(false, true)) {
                var rider = mount == EntityTypes.CHICKEN ? EntityTypes.ZOMBIE : EntityTypes.SKELETON;
                String name = "rider_" + BuiltInRegistries.ENTITY_TYPE.getKey(mount).getPath()
                        + (passive ? "_passive_" : "_active_");
                for (String obstacle : List.of("low", "narrow", "water", "fence", "door")) {
                    var terrain = switch (obstacle) {
                        case "low" -> passage(2, 1);
                        case "narrow" -> passage(1, 3);
                        case "water" -> new Terrain().barrier(Blocks.WATER.defaultBlockState());
                        case "fence" -> new Terrain().barrier(Blocks.OAK_FENCE.defaultBlockState());
                        default -> new Terrain().door(Blocks.OAK_DOOR, true);
                    };
                    terrain.baby = mount == EntityTypes.CHICKEN;
                    terrain.mount = mount;
                    terrain.passive = passive;
                    special(name + obstacle, rider, terrain);
                }
            }
        }
    }

    private void hazards() throws Exception {
        for (Block block : List.of(Blocks.FIRE, Blocks.SOUL_FIRE, Blocks.MAGMA_BLOCK, Blocks.SWEET_BERRY_BUSH,
                Blocks.CACTUS, Blocks.WITHER_ROSE, Blocks.POWDER_SNOW, Blocks.SNOW, Blocks.SNOW_BLOCK)) {
            for (var type : List.of(EntityTypes.COW, EntityTypes.WOLF, EntityTypes.PIGLIN, EntityTypes.RAVAGER)) {
                for (boolean neutral : List.of(false, true)) {
                    int y = block == Blocks.MAGMA_BLOCK || block == Blocks.SNOW_BLOCK ? 59 : 60;
                    var terrain = new Terrain().fill(15, y, 0, 15, y, 4, block.defaultBlockState());
                    terrain.neutral = neutral;
                    String key = BuiltInRegistries.BLOCK.getKey(block).getPath();
                    String species = BuiltInRegistries.ENTITY_TYPE.getKey(type).getPath();
                    special("hazard_" + key + "_" + species + (neutral ? "_neutral" : "_normal"), type, terrain);
                }
            }
        }
    }
}
