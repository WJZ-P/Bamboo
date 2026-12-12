// 注册表、协议分派、名单文件和设置使用官方实现。替身只接住玩家连接、存盘和停服。
// Use the real registries, dispatch, list files and settings. Intercept player IO, saves and shutdown.

import com.google.gson.*;
import com.mojang.authlib.GameProfile;
import io.netty.channel.embedded.EmbeddedChannel;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.CompletableFuture;
import java.util.function.Supplier;
import java.util.stream.Stream;
import net.minecraft.SharedConstants;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.DisconnectionDetails;
import net.minecraft.network.chat.Component;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.dedicated.*;
import net.minecraft.server.jsonrpc.*;
import net.minecraft.server.jsonrpc.internalapi.*;
import net.minecraft.server.jsonrpc.methods.*;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.notifications.NotificationManager;
import net.minecraft.server.permissions.*;
import net.minecraft.server.players.*;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.gamerules.*;
import net.minecraft.world.level.storage.WorldData;

public final class ManagementOracle {
    static final String[] FILES = {"whitelist.json", "ops.json", "banned-players.json", "banned-ips.json"};
    static final Date NOW = new Date(1700000000000L);
    static final String ONLINE = "Keeper";
    final NotificationManager events = new NotificationManager();
    final EmbeddedChannel channel = new EmbeddedChannel();
    final JsonRpcLogger logger = new JsonRpcLogger();
    final GameRules rules = new GameRules(FeatureFlags.DEFAULT_FLAGS);
    final Lists lists = allocate(Lists.class);
    final Host host = allocate(Host.class);
    final ServerPlayer player = allocate(ServerPlayer.class);
    final Connection connection;
    final Method handle;
    final Path dir;
    boolean connected;

    static <T> T allocate(Class<T> type) throws Exception {
        var unsafe = Class.forName("sun.misc.Unsafe");
        var field = unsafe.getDeclaredField("theUnsafe");
        field.setAccessible(true);
        return type.cast(unsafe.getMethod("allocateInstance", Class.class).invoke(field.get(null), type));
    }

    static void field(Class<?> owner, Object receiver, String key, Object value) throws Exception {
        var field = owner.getDeclaredField(key);
        field.setAccessible(true);
        field.set(receiver, value);
    }

    static final class StreamOnly extends ManagementServer {
        private StreamOnly() { super(null, null, null); }
        @Override public boolean scheduleHeartbeat(NotificationManager events, long period) { return true; }
    }

    static final class Listener extends ServerGamePacketListenerImpl {
        private Listener() { super(null, null, null, null); }
        @Override public void disconnect(DisconnectionDetails details) {}
    }

    static final class Host extends DedicatedServer {
        private Host() { super(null, null, null, null, null, null, null, null, null, null); }
        @Override public net.minecraft.core.RegistryAccess.Frozen registryAccess() { return net.minecraft.core.RegistryAccess.EMPTY; }
        Lists lists;
        GameRules rules;
        boolean autosave, stopped, flushed;
        @Override public DedicatedPlayerList getPlayerList() { return lists; }
        @Override public GameRules getGameRules() { return rules; }
        @Override public boolean isReady() { return true; }
        @Override public void kickUnlistedPlayers() {}
        @Override public void halt(boolean wait) { stopped = true; }
        @Override public boolean saveEverything(boolean silent, boolean flush, boolean force) {
            flushed = flush;
            return silent && force;
        }
        @Override protected void forceDifficulty() {}
        @Override public int enforceGameTypeForPlayers(GameType type) { return 0; }
        @Override public boolean isAutoSave() { return autosave; }
        @Override public boolean setAutoSave(boolean on) {
            boolean changed = autosave != on;
            autosave = on;
            return changed;
        }
    }

    static final class Lists extends DedicatedPlayerList {
        private Lists() { super(null, null, null); }
        @Override public List<ServerPlayer> getPlayers() { return List.of(); }
        UserBanList bans;
        IpBanList ips;
        ServerOpList ops;
        UserWhiteList allow;
        @Override public UserWhiteList getWhiteList() { return allow; }
        @Override public ServerOpList getOps() { return ops; }
        @Override public UserBanList getBans() { return bans; }
        @Override public IpBanList getIpBans() { return ips; }
        @Override public void setViewDistance(int d) {}
        @Override public void setSimulationDistance(int d) {}
        @Override public void op(NameAndId p, Optional<LevelBasedPermissionSet> level, Optional<Boolean> bypass) {
            ops.add(new ServerOpListEntry(p, level.orElseGet(() -> LevelBasedPermissionSet.forLevel(PermissionLevel.OWNERS)), bypass.orElse(false)));
        }
        @Override public void deop(NameAndId p) { ops.remove(p); }
        @Override public void broadcastSystemMessage(Component component, boolean overlay) {}
    }

    // 固定写入文件的创建时刻。 / Freeze the creation instant at the persistence boundary.
    final class Bans extends MinecraftBanListServiceImpl {
        Bans() { super(events,logger); }
        @Override public void addUserBan(UserBanListEntry e, ClientInfo client) {
            super.addUserBan(new UserBanListEntry(e.getUser(),NOW,e.getSource(),e.getExpires(),e.getReason()),client);
        }
        @Override public void addIpBan(IpBanListEntry e, ClientInfo client) {
            super.addIpBan(new IpBanListEntry(e.getUser(),NOW,e.getSource(),e.getExpires(),e.getReason()),client);
        }
    }

    final class Players implements MinecraftPlayerListService {
        public List<ServerPlayer> getPlayers() { return connected ? List.of(player) : List.of(); }
        public ServerPlayer getPlayer(UUID id) { return connected && id.equals(player.getGameProfile().id()) ? player : null; }
        public ServerPlayer getPlayerByName(String name) { return connected && name.equalsIgnoreCase(ONLINE) ? player : null; }
        public Optional<ServerPlayer> getPlayer(Optional<UUID> id, Optional<String> name) {
            return id.isPresent() ? id.map(this::getPlayer) : name.map(this::getPlayerByName);
        }
        public List<ServerPlayer> getPlayersWithAddress(String ip) { return List.of(); }
        public Optional<NameAndId> getCachedUserById(UUID id) { return Optional.empty(); }
        public Optional<NameAndId> fetchUserById(UUID id) { return Optional.empty(); }
        public Optional<NameAndId> fetchUserByName(String name) { return Optional.of(NameAndId.createOffline(name)); }
        public void remove(ServerPlayer p, ClientInfo client) { connected = false; }
    }

    static final class Inline implements MinecraftExecutorService {
        public <V> CompletableFuture<V> submit(Supplier<V> task) { return CompletableFuture.completedFuture(task.get()); }
        public CompletableFuture<Void> submit(Runnable task) { task.run(); return CompletableFuture.completedFuture(null); }
    }

    ManagementOracle(Path path) throws Exception {
        dir = path;
        host.lists = lists;
        host.rules = rules;
        host.autosave = true;
        var settingsFile = path.resolve("server.properties");
        Files.writeString(settingsFile,"white-list=false\n");
        var settings = new DedicatedServerSettings(settingsFile);
        settings.forceSave();
        var stream = allocate(StreamOnly.class);
        field(ManagementServer.class,stream,"connections",new HashSet<Connection>());
        field(DedicatedServer.class,host,"settings",settings);
        field(DedicatedServer.class,host,"jsonRpcServer",stream);
        field(MinecraftServer.class,host,"notificationManager",events);
        field(MinecraftServer.class,host,"worldData",Proxy.newProxyInstance(
            WorldData.class.getClassLoader(),new Class[]{WorldData.class},(p,m,a)->switch(m.getName()){
                case "getDifficulty" -> settings.getProperties().difficulty.get();
                case "getGameType" -> settings.getProperties().gameMode.get();
                case "setGameType" -> null;
                default -> throw new UnsupportedOperationException(m.getName());
            }));
        field(Player.class,player,"gameProfile",new GameProfile(new UUID(0,1),ONLINE));
        field(ServerPlayer.class,player,"connection",allocate(Listener.class));
        lists.allow = new UserWhiteList(path.resolve(FILES[0]).toFile(),events);
        lists.ops = new ServerOpList(path.resolve(FILES[1]).toFile(),events);
        lists.bans = new UserBanList(path.resolve(FILES[2]).toFile(),events);
        lists.ips = new IpBanList(path.resolve(FILES[3]).toFile(),events);
        for (var list : List.of(lists.allow,lists.ops,lists.bans,lists.ips)) list.save();
        var gameRules = new MinecraftGameRuleServiceImpl(events,logger) {
            // 规则的输入次序统一取注册顺序。 / Supply the same registry order to both encoders.
            @Override public Stream<GameRule<?>> getAvailableGameRules() {
                return rules.availableRules().sorted(Comparator.comparingInt(BuiltInRegistries.GAME_RULE::getId));
            }
        };
        var api = new MinecraftApi(events,new MinecraftAllowListServiceImpl(events,logger),new Bans(),
            new Players(),gameRules,new MinecraftOperatorListServiceImpl(events,logger),
            new MinecraftServerSettingsServiceImpl(events,logger),
            new MinecraftServerStateServiceImpl(events,logger),new Inline());
        connection = new Connection(channel,stream,api,logger);
        field(ManagementServer.class,stream,"connections",Set.of(connection));
        events.registerService(new JsonRpcNotificationService(api,stream));
        handle = Connection.class.getDeclaredMethod("handleJsonObject",JsonObject.class);
        handle.setAccessible(true);
    }

    JsonObject step(JsonObject input) throws Exception {
        var row = new JsonObject();
        if (input.has("event")) {
            switch (input.get("event").getAsString()) {
                case "started" -> { events.setServer(host); events.serverStarted(); }
                case "stopping" -> events.serverShuttingDown();
                case "saving" -> events.serverSaveStarted();
                case "saved" -> events.serverSaveCompleted();
                case "activity" -> events.serverActivityOccured();
                case "upgrade_started" -> events.worldUpgradeStarted();
                case "upgrade_progress" -> events.worldUpgradeProgress(0.25f);
                case "upgrade_finished" -> events.worldUpgradeFinished();
                case "upgrade_failed" -> events.worldUpgradeFailed("interrupted");
                case "joined" -> { connected = true; events.playerJoined(player); }
                case "left" -> { connected = false; events.playerLeft(player); }
                case "heartbeat" -> events.statusHeartbeat();
                default -> throw new IllegalArgumentException(input.toString());
            }
        } else {
            var method = input.get("method").getAsString();
            row.add("response",(JsonObject)handle.invoke(connection,input));
            if (method.matches("minecraft:(allowlist|operators|bans|ip_bans).*")) {
                var files = new JsonObject();
                for (var name : FILES) files.add(name,JsonParser.parseString(Files.readString(dir.resolve(name))));
                row.add("files",files);
            }
            if (method.startsWith("minecraft:serversettings/")) {
                var stored = new Properties();
                try (var reader = Files.newBufferedReader(dir.resolve("server.properties"))) {
                    stored.load(reader);
                }
                var snapshot = new JsonObject();
                for (String key : List.of(
                        "player-idle-timeout", "difficulty", "enforce-whitelist",
                        "white-list", "max-players", "pause-when-empty-seconds",
                        "allow-flight", "motd", "spawn-protection",
                        "force-gamemode", "gamemode", "view-distance",
                        "simulation-distance", "accepts-transfers", "status-heartbeat-interval",
                        "op-permission-level", "hide-online-players", "enable-status",
                        "entity-broadcast-range-percentage")) {
                    snapshot.addProperty(key, stored.getProperty(key));
                }
                row.add("settings", snapshot);
            }
            if (method.contains("gamerules")) {
                var values = new JsonObject();
                rules.availableRules().forEach(r -> values.addProperty(r.id(),rules.getAsString(r)));
                row.add("rules",values);
            }
            if (method.endsWith("server/save")) row.addProperty("flushed",host.flushed);
            if (method.endsWith("server/stop")) row.addProperty("stopped",host.stopped);
        }
        var notifications = new JsonArray();
        JsonElement packet;
        while ((packet = channel.readOutbound()) != null) notifications.add(packet);
        row.add("notifications",notifications);
        return row;
    }

    public static void main(String[] args) throws Exception {
        TimeZone.setDefault(TimeZone.getTimeZone("UTC"));
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var fixture = new ManagementOracle(Path.of(args[0]));
        var output = new JsonArray();
        for (var item : JsonParser.parseString(Files.readString(Path.of(args[1]))).getAsJsonArray()) {
            output.add(fixture.step(item.getAsJsonObject()));
        }
        Files.writeString(Path.of(args[2]),output.toString());
    }
}
