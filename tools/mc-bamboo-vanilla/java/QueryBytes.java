import java.io.*;
import java.lang.reflect.*;
import java.net.*;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import net.minecraft.server.ServerInterface;
import net.minecraft.server.rcon.thread.QueryThreadGs4;

// 只调用查询包处理器，收集官方写出的字节。
// Collect the bytes written by the query packet handler.
class QueryBytes {
    static class Capture extends DatagramSocket {
        byte[] bytes;
        Capture() throws IOException { super((SocketAddress) null); }
        @Override public void send(DatagramPacket p) {
            bytes = Arrays.copyOfRange(p.getData(), p.getOffset(), p.getOffset() + p.getLength());
        }
    }

    static int challenge(byte[] bytes) {
        return Integer.parseInt(new String(bytes, 5, bytes.length - 6, StandardCharsets.UTF_8));
    }

    static byte[] exchange(DatagramSocket socket, byte[] bytes) throws IOException {
        socket.send(new DatagramPacket(bytes, bytes.length));
        DatagramPacket reply = new DatagramPacket(new byte[2048], 2048);
        socket.receive(reply);
        return Arrays.copyOf(reply.getData(), reply.getLength());
    }

    public static void main(String[] args) throws Exception {
        int game = Integer.parseInt(args[0]);
        var server = (ServerInterface) java.lang.reflect.Proxy.newProxyInstance(
            QueryBytes.class.getClassLoader(), new Class<?>[]{ServerInterface.class},
            (proxy, method, params) -> switch (method.getName()) {
                case "getServerName" -> "竹林";
                case "getServerIp" -> "127.0.0.1";
                case "getServerVersion" -> "26.3";
                case "getPluginNames" -> "";
                case "getLevelIdName" -> "maps/竹";
                case "getServerPort" -> game;
                case "getMaxPlayers" -> 20;
                case "getPlayerCount" -> 1;
                case "getPlayerNames" -> new String[]{"Kitten"};
                default -> throw new AssertionError(method);
            });
        var constructor = QueryThreadGs4.class.getDeclaredConstructor(ServerInterface.class, int.class);
        constructor.setAccessible(true);
        int port = Integer.parseInt(args[1]);
        Object listener = constructor.newInstance(server, port);
        Method process = QueryThreadGs4.class.getDeclaredMethod("processPacket", DatagramPacket.class);
        process.setAccessible(true);
        Field sink = QueryThreadGs4.class.getDeclaredField("socket");
        sink.setAccessible(true);
        var address = new InetSocketAddress("127.0.0.1", port);
        try (var capture = new Capture(); var client = new DatagramSocket(34275, InetAddress.getLoopbackAddress())) {
            sink.set(listener, capture);
            client.connect(address);
            client.setSoTimeout(3000);
            byte[] handshake = {(byte)254,(byte)253,9,65,66,67,68};
            process.invoke(listener, new DatagramPacket(handshake, handshake.length, address));
            int oracleToken = challenge(capture.bytes);
            byte[] actualHandshake = exchange(client, handshake);
            int token = challenge(actualHandshake);
            String expected = new String(capture.bytes, StandardCharsets.UTF_8)
                .replace(Integer.toString(oracleToken), Integer.toString(token));
            if (!Arrays.equals(actualHandshake, expected.getBytes(StandardCharsets.UTF_8))) throw new AssertionError("handshake");
            for (int length : new int[]{11, 15, 15}) {
                byte[] request = Arrays.copyOf(handshake, length);
                request[2] = 0;
                ByteBuffer.wrap(request).putInt(7, oracleToken);
                process.invoke(listener, new DatagramPacket(request, request.length, address));
                ByteBuffer.wrap(request).putInt(7, token);
                if (!Arrays.equals(capture.bytes, exchange(client, request))) throw new AssertionError("status " + length);
            }
        }
    }
}
