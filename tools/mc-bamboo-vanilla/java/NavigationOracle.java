import com.google.gson.Gson;
import java.io.PrintStream;
import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.List;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Vec3i;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.ai.goal.GoalSelector;
import net.minecraft.world.entity.ai.navigation.PathNavigation;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.phys.Vec3;

/** 只提交一次移动目标，关闭目标选择，让导航和移动控制独立推进。
 * Submit a single destination and disable goal selection while navigation and movement run. */
final class NavigationOracle {
    private static final Gson JSON = new Gson();
    private final MobOracle.Official official;
    private final PrintStream out;
    private final String prefix;
    private int cases;

    private NavigationOracle(MobOracle.Official official, PrintStream out, String prefix) {
        this.official = official;
        this.out = out;
        this.prefix = prefix;
    }

    static int run(MobOracle.Official official, PrintStream out, String prefix) throws Exception {
        var oracle = new NavigationOracle(official, out, prefix);
        oracle.ground();
        oracle.water();
        oracle.fly();
        oracle.climb();
        oracle.changes();
        return oracle.cases;
    }

    private record Case(String type, String name, String mob, List<int[]> fills, int[] start, int[] goal,
            boolean grounded, double speed, float pinned, int ticks, int[][] changes, boolean accepted, List<Frame> frames) {}
    private record Frame(long[] position, long[] velocity, int speed, long[] wanted, long modifier,
            int tick, int index, List<Integer> nodes, boolean reached, boolean done, boolean stuck,
            int waypoint, int lastStuck, long[] lastPos, int[] cached, long timer, long checked,
            long limit, boolean delayed, long recomputed, boolean[] nearby) {}

    private static Field field(String name) {
        try {
            Field field = PathNavigation.class.getDeclaredField(name);
            field.setAccessible(true);
            return field;
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(e);
        }
    }

    private static final Field TICK = field("tick");
    private static final Field LAST_STUCK = field("lastStuckCheck");
    private static final Field LAST_POS = field("lastStuckCheckPos");
    private static final Field TIMER = field("timeoutTimer");
    private static final Field LAST_CHECK = field("lastTimeoutCheck");
    private static final Field LIMIT = field("timeoutLimit");
    private static final Field CACHED = field("timeoutCachedNode");
    private static final Field DELAYED = field("hasDelayedRecomputation");
    private static final Field RECOMPUTED = field("timeLastRecompute");
    private static final Field MODIFIER = field("speedModifier");

    private static long bits(double d) {
        return Double.doubleToRawLongBits(d);
    }

    private static long[] vector(Vec3 v) {
        return new long[]{bits(v.x), bits(v.y), bits(v.z)};
    }

    private static Frame capture(Mob mob) throws Exception {
        var nav = mob.getNavigation();
        var path = nav.getPath();
        var mover = mob.getMoveControl();
        var cached = (Vec3i) CACHED.get(nav);
        List<Integer> nodes = new ArrayList<>();
        if (path != null) {
            for (int i = 0; i < path.getNodeCount(); i++) {
                var n = path.getNode(i);
                nodes.add(n.x);
                nodes.add(n.y);
                nodes.add(n.z);
            }
        }
        return new Frame(vector(mob.position()), vector(mob.getDeltaMovement()), Float.floatToRawIntBits(mob.getSpeed()),
                new long[]{bits(mover.getWantedX()), bits(mover.getWantedY()), bits(mover.getWantedZ()), bits(mover.getSpeedModifier())},
                bits(MODIFIER.getDouble(nav)), TICK.getInt(nav), path == null ? -1 : path.getNextNodeIndex(),
                nodes, path != null && path.canReach(), nav.isDone(), nav.isStuck(),
                Float.floatToRawIntBits(nav.getMaxDistanceToWaypoint()), LAST_STUCK.getInt(nav),
                vector((Vec3) LAST_POS.get(nav)), new int[]{cached.getX(), cached.getY(), cached.getZ()},
                TIMER.getLong(nav), LAST_CHECK.getLong(nav), bits(LIMIT.getDouble(nav)), DELAYED.getBoolean(nav),
                RECOMPUTED.getLong(nav), new boolean[]{
                    nav.shouldRecomputePath(new BlockPos(15, 60, 2)),
                    nav.shouldRecomputePath(new BlockPos(19, 63, 2)),
                    nav.shouldRecomputePath(new BlockPos(0, 60, 2))});
    }

    private void check(String name, EntityType<? extends Mob> type, PathOracle.Terrain terrain, int[] start,
            int[] goal, boolean grounded, double speed, float pinned, int ticks, int[]... changes) throws Exception {
        if (!name.startsWith(prefix)) return;
        var level = MobOracle.FakeLevel.create(official);
        // 流体形状按状态全局缓存，先读露天水面，固定首次取值。
        // Prime the global per-state fluid shape cache at an exposed surface.
        Blocks.WATER.defaultBlockState().getFluidState().getShape(level, new BlockPos(11, 62, 2));
        terrain.place(level);
        level.gameTime = 1000;
        var mob = type.create(level, EntitySpawnReason.LOAD);
        if (changes.length != 0) level.trackNavigation(mob);
        mob.snapTo(start[0] + .5, start[1], start[2] + .5, 0, 0);
        mob.setYHeadRot(0);
        mob.setOnGround(grounded);
        MobOracle.setRandom(mob, 31L);
        mob.getGoalSelector().removeAllGoals(goalToRemove -> true);
        var targets = Mob.class.getDeclaredField("targetSelector");
        targets.setAccessible(true);
        ((GoalSelector) targets.get(mob)).removeAllGoals(goalToRemove -> true);
        var fluid = Entity.class.getDeclaredMethod("updateFluidInteraction");
        fluid.setAccessible(true);
        fluid.invoke(mob);
        if (pinned > 0) mob.setSpeed(pinned);
        var nav = mob.getNavigation();
        boolean accepted = nav.moveTo(goal[0] + .5, goal[1], goal[2] + .5, speed);
        var frames = new ArrayList<Frame>();
        frames.add(capture(mob));
        for (int tick = 1; tick <= ticks; tick++) {
            level.gameTime++;
            for (var change : changes) {
                if (change[0] == tick) {
                    level.changeForNavigation(new BlockPos(change[1], change[2], change[3]),
                            Block.stateById(change[4]), change[5]);
                }
            }
            if (pinned > 0) {
                // 固定实体，只推进导航内部的两种卡住判定。
                // Pin the mob while both navigation stall checks continue to run.
                nav.tick();
            } else {
                mob.commonTick();
                mob.tick();
            }
            frames.add(capture(mob));
        }
        out.println(JSON.toJson(new Case("navigation", name, BuiltInRegistries.ENTITY_TYPE.getKey(type).toString(),
                terrain.fills, start, goal, grounded, speed, pinned, ticks, changes, accepted, frames)));
        cases++;
    }

    private void ground() throws Exception {
        int[] start = {11, 60, 2};
        int[] end = {22, 60, 2};
        check("nav_ground_flat", EntityTypes.COW, new PathOracle.Terrain(), start, end, true, 1.0, 0, 165);
        check("nav_ground_turn", EntityTypes.COW, new PathOracle.Terrain().door(Blocks.IRON_DOOR, false),
                start, end, true, 1.15, 0, 150);
        check("nav_ground_step", EntityTypes.COW, new PathOracle.Terrain().barrier(Blocks.STONE.defaultBlockState()),
                start, end, true, 1.0, 0, 165);
        check("nav_ground_diagonal", EntityTypes.COW, new PathOracle.Terrain(), start, new int[]{21, 60, 8},
                true, 1.8, 0, 90);
        check("nav_ground_stuck", EntityTypes.COW, new PathOracle.Terrain(), start, end, true, 1, .25f, 110);
        check("nav_ground_timeout", EntityTypes.COW, new PathOracle.Terrain(), start, end, true, 1, 2f, 70);
    }

    private void water() throws Exception {
        int[] start = {11, 61, 2};
        int[] end = {22, 63, 4};
        check("nav_water_shortcut", EntityTypes.COD, PathOracle.pool(), start, new int[]{16, 62, 4},
                false, 1.3, 0, 100);
        check("nav_water_rise", EntityTypes.COD, PathOracle.pool(), start, end, false, 1, 0, 140);
        check("nav_water_dive", EntityTypes.COD, PathOracle.pool(), end, start, false, 1.4, 0, 110);
        check("nav_water_wall", EntityTypes.COD, PathOracle.pool()
                .fill(15, 60, -1, 15, 63, 5, Blocks.STONE.defaultBlockState()), start, end, false, 1, 0, 175);
        check("nav_water_diagonal", EntityTypes.COD, PathOracle.pool(), start, new int[]{18, 61, 6},
                false, 1.5, 0, 110);
    }

    private void fly() throws Exception {
        int[] start = {11, 61, 2};
        int[] end = {22, 65, 5};
        check("nav_fly_blocked", EntityTypes.PARROT, new PathOracle.Terrain()
                .fill(11, 61, 2, 11, 61, 2, Blocks.STONE.defaultBlockState()), start, end, false, 1, 0, 110);
        check("nav_fly_rise", EntityTypes.PARROT, new PathOracle.Terrain(), start, end, false, 1, 0, 150);
        check("nav_fly_dive", EntityTypes.PARROT, new PathOracle.Terrain(), end, start, false, .75, 0, 170);
        check("nav_fly_wall", EntityTypes.PARROT, new PathOracle.Terrain()
                .fill(15, 60, -1, 15, 65, 5, Blocks.STONE.defaultBlockState()), start, end, false, 1.2, 0, 105);
        check("nav_fly_flowing", EntityTypes.PARROT, new PathOracle.Terrain()
                .fill(10, 61, 1, 13, 61, 3, Blocks.WATER.defaultBlockState()
                        .setValue(net.minecraft.world.level.block.LiquidBlock.LEVEL, 2)),
                start, end, false, 1, 0, 155);
        check("nav_fly_fluid", EntityTypes.PARROT, new PathOracle.Terrain()
                .fill(10, 60, 1, 13, 62, 3, Blocks.WATER.defaultBlockState()), start, end, false, 1, 0, 160);
    }

    private void climb() throws Exception {
        int[] start = {11, 60, 2};
        int[] end = {22, 60, 2};
        check("nav_climb_flat", EntityTypes.SPIDER, new PathOracle.Terrain(), start, end, true, 1, 0, 110);
        check("nav_climb_wall", EntityTypes.SPIDER, new PathOracle.Terrain()
                .fill(15, 60, -1, 20, 64, 5, Blocks.STONE.defaultBlockState()), start, new int[]{17, 65, 2},
                true, 1, 0, 115);
        check("nav_climb_detour", EntityTypes.SPIDER, new PathOracle.Terrain()
                .fill(15, 60, -1, 15, 63, 4, Blocks.STONE.defaultBlockState()), start, end, true, 1, 0, 130);
        check("nav_climb_air", EntityTypes.SPIDER, new PathOracle.Terrain(), new int[]{11, 63, 2}, end,
                false, 1, 0, 90);
    }

    private static int[] place(int tick, int x, int y, int z, Block block) {
        return new int[]{tick, x, y, z, Block.getId(block.defaultBlockState()),
                Block.UPDATE_CLIENTS | Block.UPDATE_KNOWN_SHAPE};
    }

    private void changes() throws Exception {
        int[] start = {11, 60, 2};
        int[] end = {22, 60, 2};
        var obstacle = place(3, 16, 60, 2, Blocks.STONE);
        var clear = place(8, 16, 60, 2, Blocks.AIR);
        check("nav_change_detour", EntityTypes.COW, new PathOracle.Terrain(), start, end, true, 1, 0, 160,
                obstacle, place(3, 16, 61, 2, Blocks.STONE));
        check("nav_change_delayed", EntityTypes.COW, new PathOracle.Terrain(), start, end, true, 1, .25f, 60,
                obstacle, clear, place(9, 18, 60, 2, Blocks.STONE), place(45, 18, 60, 2, Blocks.AIR));
        check("nav_change_same_shape", EntityTypes.COW, new PathOracle.Terrain(), start, end, true, 1, .25f, 40,
                place(3, 16, 59, 2, Blocks.DIRT), place(6, 17, 60, 2, Blocks.SHORT_GRASS));
        var silent = place(3, 16, 60, 2, Blocks.STONE);
        silent[5] = Block.UPDATE_KNOWN_SHAPE;
        check("nav_change_silent", EntityTypes.COW, new PathOracle.Terrain(), start, end, true, 1, .25f, 45,
                silent, place(7, 0, 60, 2, Blocks.STONE));
        check("nav_change_finished", EntityTypes.COW, new PathOracle.Terrain(), start, new int[]{14, 60, 2},
                true, 1.5, 0, 70, place(60, 14, 60, 2, Blocks.STONE));
        check("nav_change_water", EntityTypes.COD, PathOracle.pool(), new int[]{11, 61, 2}, new int[]{20, 61, 2},
                false, 1, 0, 115, place(3, 15, 61, 2, Blocks.STONE), place(24, 15, 61, 2, Blocks.WATER));
        check("nav_change_fly", EntityTypes.PARROT, new PathOracle.Terrain(), new int[]{11, 62, 2},
                new int[]{22, 62, 2}, false, 1, 0, 120, place(5, 15, 62, 2, Blocks.STONE));
        check("nav_change_climb", EntityTypes.SPIDER, new PathOracle.Terrain(), start, end, true, 1, 0, 110,
                obstacle, clear);
    }
}
