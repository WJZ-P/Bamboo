import java.io.Writer;
import java.util.ArrayList;
import java.util.List;
import java.util.function.BooleanSupplier;
import net.minecraft.core.BlockPos;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ChunkMap;
import net.minecraft.server.level.DistanceManager;
import net.minecraft.server.level.SimulationChunkTracker;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.vehicle.minecart.Minecart;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.border.WorldBorder;
import net.minecraft.world.ticks.LevelChunkTicks;
import net.minecraft.world.ticks.ScheduledTick;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.ServerTickRateManager;
import net.minecraft.server.permissions.LevelBasedPermissionSet;

/** 同一主控上连续执行，保留每次返回值与反馈。 / Consecutive commands on one server clock. */
final class TickCommandCases {
    private record Feedback(List<com.google.gson.JsonElement> messages) implements net.minecraft.commands.CommandSource {
        public void sendSystemMessage(net.minecraft.network.chat.Component message) {
            var tag = net.minecraft.network.chat.ComponentSerialization.CODEC
                    .encodeStart(net.minecraft.nbt.NbtOps.INSTANCE, message).getOrThrow();
            messages.add(net.minecraft.nbt.NbtOps.INSTANCE.convertTo(com.mojang.serialization.JsonOps.INSTANCE, tag));
        }
        public boolean acceptsFailure() { return true; }
        public boolean acceptsSuccess() { return true; }
        public boolean shouldInformAdmins() { return false; }
    }

    static void run(Writer out, ExecuteOracle.Official official, String[] lines) throws Exception {
        var scene = new ExecuteOracle.Scene(official, false);
        var manager = new ServerTickRateManager(official.server);
        ExecuteOracle.set(MinecraftServer.class, official.server, "tickRateManager", manager);
        long[] times = new long[100];
        times[0] = 15_000_000L;
        ExecuteOracle.set(MinecraftServer.class, official.server, "tickTimesNanos", times);
        ExecuteOracle.set(MinecraftServer.class, official.server, "aggregatedTickTimesNanos", times[0]);
        ExecuteOracle.set(MinecraftServer.class, official.server, "tickCount", 2);
        var operator = scene.source.withPermission(LevelBasedPermissionSet.ADMIN);
        var gson = new com.google.gson.GsonBuilder().serializeNulls().create();
        for (String line : lines) {
            List<com.google.gson.JsonElement> feedback = new ArrayList<>();
            List<com.google.gson.JsonElement> reports = new ArrayList<>();
            official.server.tickReportSource = operator.withSource(new Feedback(reports));
            Integer[] result = {null};
            var source = operator.withSource(new Feedback(feedback))
                    .withCallback((ok, value) -> result[0] = ok ? value : null);
            official.commands.performCommand(official.commands.getDispatcher().parse(line, source), line);
            record Row(String type, String line, Integer result, List<com.google.gson.JsonElement> feedback,
                       List<com.google.gson.JsonElement> reports) {}
            out.write(gson.toJson(new Row("tick", line, result[0], feedback, reports)) + "\n");
            if (line.equals("tick sprint 1s")) {
                manager.tick();
                if (!manager.checkShouldSprintThisTick()) throw new AssertionError("missing sprint tick");
                manager.endTickWork();
                ExecuteOracle.set(ServerTickRateManager.class, manager, "sprintTimeSpend", 4_125_000L);
            }
        }
        world(out, official);
    }

    // 在实体阶段之后结束夹具，存档、调试订阅和地形回收没有接到假世界上。
    // End the fixture after entities, before unrelated storage and debug services.
    private static final class Measured extends RuntimeException {}
    private static final class Level extends ExecuteOracle.FakeLevel {
        WorldBorder border;
        long time;
        @Override public boolean canHaveWeather() { return false; }
        @Override public boolean isRaining() { return false; }
        @Override public WorldBorder getWorldBorder() { return border; }
        @Override public void updateSkyBrightness() {}
        @Override protected void tickTime() { time++; }
        @Override public long getGameTime() { return time; }
        @Override public void tickNonPassenger(Entity entity) { entity.tickCount++; }
        @Override public void tickBlockEntities() { throw new Measured(); }
    }
    private static final class Chunks extends ExecuteOracle.FakeChunkCache {
        @Override public void tick(BooleanSupplier budget, boolean simulate) {}
        @Override public boolean hasActiveTickets() { return true; }
    }

    private static void world(Writer out, ExecuteOracle.Official official) throws Exception {
        var level = ExecuteOracle.allocate(Level.class);
        var chunks = ExecuteOracle.allocate(Chunks.class);
        var scene = new ExecuteOracle.Scene(official, false, level, chunks);
        var manager = new ServerTickRateManager(official.server);
        ExecuteOracle.set(MinecraftServer.class, official.server, "tickRateManager", manager);
        level.border = new WorldBorder();
        ExecuteOracle.set(ServerLevel.class, level, "environmentAttributes",
                net.minecraft.world.attribute.EnvironmentAttributeSystem.builder().build());
        ExecuteOracle.set(ServerLevel.class, level, "sleepStatus", new net.minecraft.server.players.SleepStatus());
        ExecuteOracle.set(ServerLevel.class, level, "raids", new net.minecraft.world.entity.raid.Raids());
        ExecuteOracle.set(ServerLevel.class, level, "blockEventsToReschedule", new ArrayList<>());
        ExecuteOracle.set(ServerLevel.class, level, "blockEvents", new it.unimi.dsi.fastutil.objects.ObjectLinkedOpenHashSet<>());
        var distance = ExecuteOracle.allocate(Class.forName("net.minecraft.server.level.ChunkMap$DistanceManager"));
        var tracker = ExecuteOracle.allocate(SimulationChunkTracker.class);
        ExecuteOracle.set(SimulationChunkTracker.class, tracker, "chunks", new it.unimi.dsi.fastutil.longs.Long2ByteOpenHashMap());
        ExecuteOracle.set(DistanceManager.class, distance, "simulationChunkTracker", tracker);
        ExecuteOracle.set(ChunkMap.class, chunks.chunkMap, "distanceManager", distance);
        var entities = new net.minecraft.world.level.entity.EntityTickList();
        ExecuteOracle.set(ServerLevel.class, level, "entityTickList", entities);
        var empty = new Minecart(EntityTypes.MINECART, level);
        var ridden = new Minecart(EntityTypes.MINECART, level);
        ExecuteOracle.set(Entity.class, ridden, "passengers", com.google.common.collect.ImmutableList.of(scene.player));
        entities.add(empty);
        entities.add(ridden);
        var pos = new BlockPos(5, -59, 5);
        level.getBlockTicks().addContainer(new net.minecraft.world.level.ChunkPos(0, 0), new LevelChunkTicks<>());
        level.getBlockTicks().schedule(new ScheduledTick<>(Blocks.STONE, pos, 3, 0));
        for (int i = 0; i < 10; i++) {
            if (i == 1) manager.setFrozen(true);
            if (i == 3) manager.stepGameIfPaused(3);
            if (i == 8) manager.setFrozen(false);
            manager.tick();
            try { level.tick(() -> true); }
            catch (Measured done) {}
            out.write("{\"type\":\"tick_world\",\"trace\":[" + level.time + "," + empty.tickCount + ","
                    + ridden.tickCount + "," + level.getBlockTicks().count() + "]}\n");
        }
    }
}
