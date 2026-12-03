import java.io.*;
import java.lang.reflect.Method;
import java.net.Socket;
import java.util.Arrays;
import net.minecraft.nbt.ListTag;
import net.minecraft.nbt.NbtUtils;
import net.minecraft.nbt.StringTag;
import net.minecraft.network.chat.Component;
import net.minecraft.server.rcon.thread.RconClient;

// 使用官方帧写入器生成请求和预期应答。
// Use the official frame writer for requests and expected replies.
class RconBytes {
    static class Capture extends Socket {
        final ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        @Override public OutputStream getOutputStream() { return bytes; }
        @Override public void setSoTimeout(int ignored) {}
    }

    final Capture sink = new Capture();
    final RconClient codec = new RconClient(null, "sesame", sink);
    final Method send, failure, response;
    final Socket client;
    int id;

    RconBytes(Socket client) throws Exception {
        this.client = client;
        send = RconClient.class.getDeclaredMethod("send", int.class, int.class, String.class);
        failure = RconClient.class.getDeclaredMethod("sendAuthFailure");
        response = RconClient.class.getDeclaredMethod("sendCmdResponse", int.class, String.class);
        for (Method method : new Method[]{send, failure, response}) method.setAccessible(true);
    }

    void check(int type, String request, String expectedText) throws Exception {
        sink.bytes.reset();
        send.invoke(codec, ++id, type, request);
        client.getOutputStream().write(sink.bytes.toByteArray());
        sink.bytes.reset();
        if (expectedText == null) failure.invoke(codec);
        else if (type == 3) send.invoke(codec, id, 2, "");
        else response.invoke(codec, id, expectedText);
        byte[] expected = sink.bytes.toByteArray();
        if (!Arrays.equals(expected, client.getInputStream().readNBytes(expected.length)))
            throw new AssertionError("response to packet " + id);
    }

    String contents(ListTag values) {
        return Component.translatable("commands.data.storage.query", "test:ops",
            NbtUtils.toPrettyComponent(values)).getString();
    }

    void run() throws Exception {
        check(3, "bad", null);
        check(3, "sesame", "");
        check(2, "list", Component.translatable("commands.list.players", 0, 20, Component.empty()).getString());
        check(72, "other", "Unknown request 48");
        var modified = Component.translatable("commands.data.storage.modified", "test:ops").getString();
        check(2, "data merge storage test:ops {v:[]}", modified);
        var values = new ListTag();
        for (int i = 0; i < 5; ++i) {
            String value = "z".repeat(950);
            if (i == 4) {
                values.add(StringTag.valueOf("MARK"));
                int offset = contents(values).indexOf("MARK");
                values.remove(i);
                value = "x".repeat(4095 - offset) + "🌱tail";
            }
            values.add(StringTag.valueOf(value));
            check(2, "data modify storage test:ops v append value \"" + value + "\"", modified);
        }
        String expected = contents(values);
        if (!Character.isHighSurrogate(expected.charAt(4095))) throw new AssertionError("fragment boundary");
        check(2, "data get storage test:ops v", expected);
    }

    public static void main(String[] args) throws Exception {
        try (var client = new Socket("127.0.0.1", Integer.parseInt(args[1]))) {
            client.setSoTimeout(5000);
            new RconBytes(client).run();
        }
    }
}
