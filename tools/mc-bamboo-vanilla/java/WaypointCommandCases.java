import com.google.gson.GsonBuilder;
import io.netty.buffer.Unpooled;
import java.io.Writer;
import java.util.ArrayList;
import java.util.List;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.game.ClientboundTrackedWaypointPacket;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.waypoints.ServerWaypointManager;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.ai.attributes.AttributeMap;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.waypoints.Waypoint;

/** 连续修改同一个发射方，不推进刻。 / Consecutive transmitter changes without advancing a tick. */
final class WaypointCommandCases {
    static void run(Writer out, ExecuteOracle.Official official) throws Exception {
        var other = new ExecuteOracle.Scene(official, true);
        var scene = new ExecuteOracle.Scene(official, true);
        var receiver = other.player;
        var manager = new ServerWaypointManager();
        ExecuteOracle.set(ServerLevel.class, scene.level, "waypointManager", manager);
        for (var player : List.of(scene.player, receiver)) {
            player.setChunkTrackingView(net.minecraft.server.level.ChunkTrackingView.EMPTY);
            ExecuteOracle.set(LivingEntity.class, player, "attributes", new AttributeMap(Player.createAttributes().build()));
            ExecuteOracle.set(LivingEntity.class, player, "locatorBarIcon", new Waypoint.Icon());
        }
        ExecuteOracle.set(Entity.class, receiver, "id", 2);
        receiver.setUUID(new java.util.UUID(0, 2));
        ExecuteOracle.set(Entity.class, receiver, "level", scene.level);
        ExecuteOracle.set(Entity.class, receiver, "position", new Vec3(900.5, -60.0, 8.5));
        receiver.getAttribute(Attributes.WAYPOINT_TRANSMIT_RANGE).setBaseValue(0.0);
        var listener = (ExecuteOracle.SilentListener) receiver.connection;
        listener.capture = new ArrayList<>();
        for (int i = 1; i <= 2; i++) scene.tracked.get(i).setUUID(new java.util.UUID(0, 99+i));
        var refresh = LivingEntity.class.getDeclaredMethod("refreshDirtyAttributes");
        refresh.setAccessible(true);
        for (var entity : scene.tracked) {
            if (entity instanceof LivingEntity living) {
                living.getAttributes().getAttributesToUpdate().clear();
                ExecuteOracle.set(Entity.class, entity, "firstTick", false);
            }
        }
        manager.addPlayer(receiver);
        manager.trackWaypoint(scene.player);
        var gson = new GsonBuilder().serializeNulls().create();
        var rows = new ArrayList<>();
        record Step(String line, Integer result, List<com.google.gson.JsonElement> feedback, List<List<Integer>> packets) {}
        for (String line : List.of("waypoint list", "waypoint modify @s color black", "waypoint modify @s color black",
                "waypoint modify @s color hex F0a", "waypoint modify @s style set example:pin", "waypoint list",
                "waypoint modify @s style reset", "waypoint modify @s color reset",
                "waypoint modify @p[name=Nobody] color red", "waypoint modify @s color hex FFFF",
                "waypoint modify @s color hex G00", "waypoint modify @s color hex 0x1Z00",
                "waypoint modify @s color hex -00000",
                "waypoint modify @e[type=cow,sort=nearest,limit=1] color hex 09f",
                "waypoint list", "team add pins", "team modify pins prefix \"[\"",
                "team join pins @e[type=cow]", "waypoint list",
                "waypoint modify @s color red", "waypoint list",
                "attribute @s waypoint_receive_range base set 0 ;; waypoint list",
                "attribute @s waypoint_transmit_range base set 4000 ;; waypoint list",
                "attribute @s waypoint_transmit_range base set 5000 ;; waypoint list",
                "attribute @s waypoint_transmit_range base set 0 ;; waypoint list",
                "waypoint modify @s color red ;; waypoint list",
                "attribute @s waypoint_receive_range base set 4000 ;; waypoint list",
                "attribute @s waypoint_receive_range base set 0 ;; waypoint list",
                "attribute @e[type=cow,sort=nearest,limit=1] waypoint_transmit_range base set 4000 ;; waypoint list",
                "attribute @e[type=cow,sort=nearest,limit=1] waypoint_transmit_range base set 0 ;; waypoint list",
                "attribute @e[type=cow,sort=nearest,limit=1] waypoint_transmit_range base set 5000 ;; waypoint list",
                "attribute @e[type=cow,sort=furthest,limit=1] waypoint_transmit_range base set 5000 ;; waypoint list",
                "attribute @s waypoint_transmit_range base set 60000000 ;; waypoint list",
                "attribute @s waypoint_receive_range base set 60000000 ;; waypoint list")) {
            listener.capture.clear();
            List<com.google.gson.JsonElement> feedback = new ArrayList<>();
            Integer[] result = {null};
            var source = scene.source.withSource(new TickCommandCases.Feedback(feedback))
                    .withCallback((ok, value) -> result[0] = ok ? value : null);
            String[] parts = line.split(" ;; ");
            if (parts.length == 2) {
                ExecuteOracle.perform(official, scene.source, parts[0]);
                for (var entity : scene.tracked) {
                    if (entity instanceof LivingEntity living) refresh.invoke(living);
                }
            }
            String command = parts[parts.length - 1];
            official.commands.performCommand(official.commands.getDispatcher().parse(command, source), command);
            var packets = packets(official, listener);
            if (command.startsWith("waypoint modify @s ") && result[0] != null && packets.size() != 2) {
                throw new IllegalStateException("expected disconnect and reconnect for " + line + ": " + packets);
            }
            rows.add(new Step(line, result[0], feedback, packets));
        }
        out.write(gson.toJson(java.util.Map.of("type", "waypoint", "steps", rows)) + "\n");
        verifyForeignRegistration(out, official, scene, receiver, manager, listener);
    }

    private static void verifyForeignRegistration(Writer out, ExecuteOracle.Official official,
            ExecuteOracle.Scene scene, net.minecraft.server.level.ServerPlayer receiver,
            ServerWaypointManager manager, ExecuteOracle.SilentListener listener) throws Exception {
        var nether = DimensionCommandCases.level(official, scene, net.minecraft.world.level.Level.NETHER, official.nether);
        var foreign = new ServerWaypointManager();
        ExecuteOracle.set(ServerLevel.class, nether, "waypointManager", foreign);
        manager.removePlayer(receiver);
        ExecuteOracle.set(Entity.class, receiver, "level", nether);
        foreign.addPlayer(receiver);
        var fromNether = scene.source.withLevel(nether);
        List<List<List<Integer>>> batches = new ArrayList<>();
        for (int i = 0; i < 2; i++) {
            listener.capture.clear();
            ExecuteOracle.perform(official, fromNether, "waypoint modify @s color red");
            batches.add(packets(official, listener));
        }
        boolean nativeBefore = manager.transmitters().contains(scene.player);
        boolean foreignBefore = foreign.transmitters().contains(scene.player);
        manager.removePlayer(scene.player);
        foreign.breakAllConnections();
        listener.capture.clear();
        foreign.updatePlayer(receiver);
        batches.add(packets(official, listener));
        var counts = batches.stream().map(List::size).toList();
        if (!nativeBefore || !foreignBefore || manager.transmitters().contains(scene.player)
                || !foreign.transmitters().contains(scene.player) || !counts.equals(List.of(1, 2, 1))) {
            throw new IllegalStateException("foreign transmitter membership or packet counts: " + counts);
        }
        out.write(new GsonBuilder().create().toJson(java.util.Map.of("type", "foreign_waypoint", "batches", batches)) + "\n");
    }

    private static List<List<Integer>> packets(ExecuteOracle.Official official, ExecuteOracle.SilentListener listener) {
        List<List<Integer>> packets = new ArrayList<>();
        for (var sent : listener.capture) {
            if (sent instanceof ClientboundTrackedWaypointPacket packet) {
                var buf = new RegistryFriendlyByteBuf(Unpooled.buffer(), official.registries);
                try {
                    ClientboundTrackedWaypointPacket.STREAM_CODEC.encode(buf, packet);
                    List<Integer> bytes = new ArrayList<>();
                    while (buf.isReadable()) bytes.add((int) buf.readUnsignedByte());
                    packets.add(bytes);
                } finally { buf.release(); }
            }
        }
        return packets;
    }
}
