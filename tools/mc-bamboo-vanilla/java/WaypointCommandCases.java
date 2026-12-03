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
        manager.addPlayer(receiver);
        manager.trackWaypoint(scene.player);
        var gson = new GsonBuilder().serializeNulls().create();
        var rows = new ArrayList<>();
        record Step(String line, Integer result, List<com.google.gson.JsonElement> feedback, List<List<Integer>> packets) {}
        for (String line : List.of("waypoint list", "waypoint modify @s color black", "waypoint modify @s color black",
                "waypoint modify @s color hex F0a", "waypoint modify @s style set example:pin", "waypoint list",
                "waypoint modify @s style reset", "waypoint modify @s color reset",
                "waypoint modify @p[name=Nobody] color red", "waypoint modify @s color hex FFFF",
                "waypoint modify @e[type=cow,sort=nearest,limit=1] color hex 09f",
                "waypoint list")) {
            listener.capture.clear();
            List<com.google.gson.JsonElement> feedback = new ArrayList<>();
            Integer[] result = {null};
            var source = scene.source.withSource(new TickCommandCases.Feedback(feedback))
                    .withCallback((ok, value) -> result[0] = ok ? value : null);
            official.commands.performCommand(official.commands.getDispatcher().parse(line, source), line);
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
            if (line.startsWith("waypoint modify @s ") && !line.endsWith("FFFF") && packets.size() != 2) {
                throw new IllegalStateException("expected disconnect and reconnect for " + line + ": " + packets);
            }
            rows.add(new Step(line, result[0], feedback, packets));
        }
        out.write(gson.toJson(java.util.Map.of("type", "waypoint", "steps", rows)) + "\n");
    }
}
