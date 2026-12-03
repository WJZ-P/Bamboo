import com.google.gson.GsonBuilder;
import io.netty.buffer.Unpooled;
import java.io.Writer;
import java.util.ArrayList;
import java.util.List;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.common.ClientboundPostEffectsPacket;
import net.minecraft.world.entity.player.Player;

/** 比较连续命令的反馈、有序列表和同步包。 / Compare feedback, ordering and packets across commands. */
final class PostEffectCases {
    static void run(Writer out, ExecuteOracle.Official official) throws Exception {
        var scene = new ExecuteOracle.Scene(official, true);
        ExecuteOracle.set(Player.class, scene.player, "postEffects", new ArrayList<>());
        var listener = (ExecuteOracle.SilentListener) scene.player.connection;
        var gson = new GsonBuilder().serializeNulls().create();
        var rows = new ArrayList<>();
        record Step(String line, Integer result, List<com.google.gson.JsonElement> feedback, List<Integer> packet) {}
        for (String line : List.of("posteffect list @s", "posteffect add @s blur",
                "posteffect add @s example:second", "posteffect add @s blur", "posteffect list @s",
                "posteffect remove @s blur", "posteffect remove @s blur", "posteffect clear @s",
                "posteffect clear @s", "posteffect list @s")) {
            List<com.google.gson.JsonElement> feedback = new ArrayList<>();
            Integer[] result = {null};
            var source = scene.source.withSource(new TickCommandCases.Feedback(feedback))
                    .withCallback((ok, value) -> result[0] = ok ? value : null);
            official.commands.performCommand(official.commands.getDispatcher().parse(line, source), line);
            listener.capture = new ArrayList<>();
            scene.player.sendPostEffects();
            var packet = (ClientboundPostEffectsPacket) listener.capture.getFirst();
            var buf = new FriendlyByteBuf(Unpooled.buffer());
            List<Integer> bytes = new ArrayList<>();
            try {
                ClientboundPostEffectsPacket.STREAM_CODEC.encode(buf, packet);
                while (buf.isReadable()) bytes.add((int) buf.readUnsignedByte());
            } finally {
                buf.release();
            }
            rows.add(new Step(line, result[0], feedback, bytes));
        }
        out.write(gson.toJson(java.util.Map.of("type", "post_effects", "steps", rows)) + "\n");
    }
}
