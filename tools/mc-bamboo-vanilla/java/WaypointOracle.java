import io.netty.buffer.ByteBuf;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HexFormat;
import java.util.Optional;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.Vec3i;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.game.ClientboundTrackedWaypointPacket;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.waypoints.TrackedWaypoint;
import net.minecraft.world.waypoints.Waypoint;
import net.minecraft.world.waypoints.WaypointStyleAssets;

/**
 * 定位栏路标包的编码对拍：官方 `ClientboundTrackedWaypointPacket.STREAM_CODEC` 和
 * `TrackedWaypoint.STREAM_CODEC` 对 Bamboo 的 `TrackedWaypoint` 包。
 *
 * <p>Rust 写 cases.txt，每行一题：`序号 操作 标识 样式 颜色 形态 参数... Bamboo 的字节`。
 * 标识是 `u:<32 位十六进制>`（UUID）或 `n:<十六进制 UTF-8>`（名字）；颜色是 `-` 或十进制 int；
 * 方位角给 float 的位模式。本类对 UUID 题按官方工厂方法（`addWaypointPosition` 等）造包，
 * 输出整包和单独路标两段字节；所有题都用官方解码器解 Bamboo 的字节、再编回去，输出
 * 重编的字节和有没有剩余字节。只 Bootstrap，不启服务端、不读存档、不接受 EULA。
 *
 * <p>Encoding oracle for the locator bar's waypoint packet: the official
 * `ClientboundTrackedWaypointPacket.STREAM_CODEC` and `TrackedWaypoint.STREAM_CODEC`
 * against Bamboo's `TrackedWaypoint`. For UUID cases the official factory methods
 * build the packet and both the packet and the bare waypoint are printed; every case
 * also decodes Bamboo's bytes with the official decoder and encodes them again.
 *
 * <p>Usage: WaypointOracle &lt;cases.txt&gt;
 */
public final class WaypointOracle {
    public static void main(String[] args) throws Exception {
        if (args.length != 1) {
            throw new IllegalArgumentException("usage: WaypointOracle <cases.txt>");
        }
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        StringBuilder out = new StringBuilder();
        for (String line : Files.readAllLines(Path.of(args[0]), StandardCharsets.UTF_8)) {
            if (line.isBlank()) {
                continue;
            }
            String[] parts = line.trim().split(" ");
            String index = parts[0];
            String bamboo = parts[parts.length - 1];
            out.append("C ").append(index).append(' ');
            ClientboundTrackedWaypointPacket official = officialPacket(parts);
            if (official == null) {
                out.append("- -");
            } else {
                out.append(encodePacket(official)).append(' ').append(encodeWaypoint(official.waypoint()));
            }
            out.append(' ').append(roundTrip(bamboo)).append('\n');
        }
        System.out.print(out);
    }

    /** UUID 题按官方工厂方法造包；名字题官方没有工厂，返回 null。 */
    // UUID cases go through the official factories; name cases have none, so null.
    private static ClientboundTrackedWaypointPacket officialPacket(String[] parts) {
        String operation = parts[1];
        String id = parts[2];
        if (!id.startsWith("u:")) {
            return null;
        }
        UUID uuid = uuid(id.substring(2));
        Waypoint.Icon icon = new Waypoint.Icon();
        icon.style = ResourceKey.create(WaypointStyleAssets.ROOT_ID, Identifier.parse(parts[3]));
        icon.color = parts[4].equals("-") ? Optional.empty() : Optional.of(Integer.parseInt(parts[4]));
        String shape = parts[5];
        boolean track = operation.equals("track");
        switch (shape) {
            case "empty":
                return ClientboundTrackedWaypointPacket.removeWaypoint(uuid);
            case "vec3i": {
                Vec3i vector = new Vec3i(Integer.parseInt(parts[6]), Integer.parseInt(parts[7]),
                        Integer.parseInt(parts[8]));
                return track
                        ? ClientboundTrackedWaypointPacket.addWaypointPosition(uuid, icon, vector)
                        : ClientboundTrackedWaypointPacket.updateWaypointPosition(uuid, icon, vector);
            }
            case "chunk": {
                ChunkPos chunk = new ChunkPos(Integer.parseInt(parts[6]), Integer.parseInt(parts[7]));
                return track
                        ? ClientboundTrackedWaypointPacket.addWaypointChunk(uuid, icon, chunk)
                        : ClientboundTrackedWaypointPacket.updateWaypointChunk(uuid, icon, chunk);
            }
            case "azimuth": {
                float angle = Float.intBitsToFloat(Integer.parseInt(parts[6]));
                return track
                        ? ClientboundTrackedWaypointPacket.addWaypointAzimuth(uuid, icon, angle)
                        : ClientboundTrackedWaypointPacket.updateWaypointAzimuth(uuid, icon, angle);
            }
            default:
                throw new IllegalArgumentException("unknown shape " + shape);
        }
    }

    private static UUID uuid(String hex) {
        long most = Long.parseUnsignedLong(hex.substring(0, 16), 16);
        long least = Long.parseUnsignedLong(hex.substring(16, 32), 16);
        return new UUID(most, least);
    }

    private static RegistryFriendlyByteBuf buffer(ByteBuf inner) {
        return new RegistryFriendlyByteBuf(inner, RegistryAccess.EMPTY);
    }

    private static String encodePacket(ClientboundTrackedWaypointPacket packet) {
        RegistryFriendlyByteBuf buffer = buffer(Unpooled.buffer());
        ClientboundTrackedWaypointPacket.STREAM_CODEC.encode(buffer, packet);
        return ByteBufUtil.hexDump(buffer);
    }

    private static String encodeWaypoint(TrackedWaypoint waypoint) {
        ByteBuf buffer = Unpooled.buffer();
        TrackedWaypoint.STREAM_CODEC.encode(buffer, waypoint);
        return ByteBufUtil.hexDump(buffer);
    }

    /**
     * 官方解码器解 Bamboo 的包体，再编回去。输出 `重编的字节 剩余字节数`，解不开时是 `! 原因`。
     *
     * <p>Decode Bamboo's body with the official decoder and encode it again: prints the
     * re-encoded bytes and the leftover byte count, or `! reason` when decoding fails.
     */
    private static String roundTrip(String bamboo) {
        try {
            RegistryFriendlyByteBuf input = buffer(Unpooled.wrappedBuffer(HexFormat.of().parseHex(bamboo)));
            ClientboundTrackedWaypointPacket decoded = ClientboundTrackedWaypointPacket.STREAM_CODEC.decode(input);
            int left = input.readableBytes();
            return encodePacket(decoded) + ' ' + left;
        } catch (Exception error) {
            return "! " + String.valueOf(error).replace(' ', '_');
        }
    }
}
