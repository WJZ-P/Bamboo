import java.io.*;
import java.lang.reflect.Method;
import java.net.Socket;
import java.util.Arrays;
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

    public static void main(String[] args) throws Exception {
        try (var sink = new Capture(); var client = new Socket("127.0.0.1", Integer.parseInt(args[1]))) {
            client.setSoTimeout(5000);
            var codec = new RconClient(null, "sesame", sink);
            Method send = RconClient.class.getDeclaredMethod("send", int.class, int.class, String.class);
            Method failure = RconClient.class.getDeclaredMethod("sendAuthFailure");
            Method response = RconClient.class.getDeclaredMethod("sendCmdResponse", int.class, String.class);
            for (Method method : new Method[]{send, failure, response}) method.setAccessible(true);
            int id = 0;
            String list = Component.translatable("commands.list.players", 0, 20, Component.empty()).getString();
            for (String body : new String[]{"bad", "sesame", "list", "other"}) {
                int type = new int[]{3, 3, 2, 72}[id++];
                sink.bytes.reset();
                send.invoke(codec, id, type, body);
                client.getOutputStream().write(sink.bytes.toByteArray());
                sink.bytes.reset();
                switch (id) {
                    case 1 -> failure.invoke(codec);
                    case 2 -> send.invoke(codec, id, 2, "");
                    case 3 -> response.invoke(codec, id, list);
                    case 4 -> response.invoke(codec, id, "Unknown request 48");
                }
                byte[] expected = sink.bytes.toByteArray();
                if (!Arrays.equals(expected, client.getInputStream().readNBytes(expected.length)))
                    throw new AssertionError("response to " + body);
            }
        }
    }
}
