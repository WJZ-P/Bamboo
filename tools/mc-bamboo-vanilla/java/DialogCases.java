import com.google.gson.GsonBuilder;
import io.netty.buffer.Unpooled;
import java.io.Writer;
import java.util.ArrayList;
import java.util.List;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.common.ClientboundClearDialogPacket;
import net.minecraft.network.protocol.common.ClientboundShowDialogPacket;

/** 官方命令的返回值、反馈，以及两阶段对话框的线字节。 / Command results, feedback and dialog bytes. */
final class DialogCases {
    static void run(Writer out, ExecuteOracle.Official official) throws Exception {
        var scene = new ExecuteOracle.Scene(official, true);
        var listener = (ExecuteOracle.SilentListener) scene.player.connection;
        var gson = new GsonBuilder().serializeNulls().create();
        for (String line : List.of(
                "dialog show @s minecraft:server_links",
                "dialog show @s custom_options",
                "dialog show @s quick_actions",
                "dialog show @s {type:'notice',title:'Hi'}",
                "dialog show @s {type:'server_links',title:'Links',button_width:310,columns:1}",
                "dialog show @s {type:'server_links',title:'Links',button_width:150}",
                "dialog show @s {type:'confirmation',title:{translate:'test.title'},yes:{label:'yes'},no:{label:'no'}}",
                "dialog clear @s",
                "dialog clear @a[name=Nobody]",
                "dialog show @s minecraft:missing")) {
            List<com.google.gson.JsonElement> feedback = new ArrayList<>();
            Integer[] result = {null};
            var source = scene.source.withSource(new TickCommandCases.Feedback(feedback))
                    .withCallback((ok, value) -> result[0] = ok ? value : null);
            listener.capture = new ArrayList<>();
            official.commands.performCommand(official.commands.getDispatcher().parse(line, source), line);
            List<List<Integer>> packets = new ArrayList<>();
            List<List<Integer>> config = new ArrayList<>();
            for (Packet<?> packet : listener.capture) {
                var buf = new RegistryFriendlyByteBuf(Unpooled.buffer(), official.registries);
                try {
                    if (packet instanceof ClientboundShowDialogPacket show) {
                        ClientboundShowDialogPacket.STREAM_CODEC.encode(buf, show);
                        packets.add(bytes(buf));
                        if (show.dialog().unwrapKey().isEmpty()) {
                            ClientboundShowDialogPacket.CONTEXT_FREE_STREAM_CODEC.encode(buf.clear(), show);
                            config.add(bytes(buf));
                        }
                    } else if (packet instanceof ClientboundClearDialogPacket clear) {
                        ClientboundClearDialogPacket.STREAM_CODEC.encode(buf, clear);
                        packets.add(bytes(buf));
                        ClientboundClearDialogPacket.STREAM_CODEC.encode(buf.clear(), clear);
                        config.add(bytes(buf));
                    }
                } finally {
                    buf.release();
                }
            }
            record Row(String type, String line, Integer result, List<List<Integer>> packets,
                    List<List<Integer>> config, List<com.google.gson.JsonElement> feedback) {}
            out.write(gson.toJson(new Row("dialog", line, result[0], packets, config, feedback)) + "\n");
        }
    }

    private static List<Integer> bytes(io.netty.buffer.ByteBuf buf) {
        List<Integer> result = new ArrayList<>();
        while (buf.isReadable()) result.add((int) buf.readUnsignedByte());
        return result;
    }
}
