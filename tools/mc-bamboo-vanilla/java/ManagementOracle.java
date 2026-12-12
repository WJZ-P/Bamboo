// 只引导注册表，调用管理协议的真实分派和编解码。
// Bootstrap the registries and exercise the protocol dispatcher and codecs in process.

import com.google.gson.*;
import java.nio.file.*;
import net.minecraft.SharedConstants;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.jsonrpc.*;
import net.minecraft.server.jsonrpc.internalapi.*;

public final class ManagementOracle {
    private ManagementOracle() {}

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var api = new MinecraftApi(null, null, null, null, null, null, null, null, null);
        var connection = new Connection(null, null, api, new JsonRpcLogger());
        var handle = Connection.class.getDeclaredMethod("handleJsonObject", JsonObject.class);
        handle.setAccessible(true);
        var call = JsonParser.parseString("{\"id\":1,\"jsonrpc\":\"2.0\",\"method\":\"rpc.discover\"}");
        var result = (JsonObject) handle.invoke(connection, call.getAsJsonObject());
        Files.writeString(Path.of(args[0]), result.toString());
    }
}
