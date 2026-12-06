// 无头的原版 26.3 客户端，模拟玩家跑图，用官方代码检查 Bamboo 发来的每个包。
//
// 网络管线是官方的 `Connection.configureSerialization`（`Varint21FrameDecoder`、
// `CompressionDecoder` 开 `validateDecompressed`，和远程客户端一样、`PacketDecoder` 不许剩字节）。
// 在这之上，凡是能直接调官方客户端处理逻辑的都直接调：
//
// - 区块：`LevelChunkSection.read` 逐段读完（不许剩字节、方块状态和群系 ID 合法），
//   再 `LevelChunk.replaceWithPacketData` 读进一个真的区块；高度图类型和长度；方块实体的
//   类型、位置在本区块内、`BlockEntity.loadWithComponents` 读得进。
// - 光照：四个位集不越过 26 个光照段、互不相交，数组个数等于位集里的位数，每个 2048 字节。
// - 实体：`EntityType.create` 后 `Entity.recreateFromPacket`；`SetEntityData` 的每一项先对官方
//   `SynchedEntityData` 的槽位和序列化器（不对就是原版客户端 `assignValue` 抛异常断线），再
//   `assignValues` 跑 `onSyncedDataUpdated`；装备、属性、乘客、移动都照官方解一遍。
// - 顺序：`ChunkBatchStart` / `ChunkBatchFinished` 配对且个数对，区块包在
//   `SetChunkCacheCenter` 之后、落在客户端的区块范围里，`ForgetLevelChunk` 只发给加载着的区块。
//
// 客户端照原版的节奏回包：每刻一个移动包加 `ClientTickEnd`，每批区块回 `ChunkBatchReceived`，
// 心跳原样回。两种飞法：`creative` 创造模式疾跑飞行，`elytra` 穿鞘翅滑翔、每两秒放一枚烟花；
// 速度（格/秒）和路线（`straight` 直线、`turns` 每 20 秒转 60 度、`backforth` 来回折返、
// `mixed` 混合）由参数给。原版客户端会因此崩溃或断线的问题记成 ERROR，其余异常记成 WARN；
// 退出码是 ERROR 的个数是否为 0。每 10 秒发一次 `/tick query` 记服务端的刻耗时。
//
// 用法（工作目录是 target/vanilla，classpath 是官方 jar）：
//   java -cp <官方 jar> ExploreVerifier.java <host> <port> <秒> <格每秒> <路线> [creative|elytra] [玩家名] [视距]
// 一般用 tools/mc-bamboo-vanilla/explore.sh，它按玩家的配置起 Bamboo、跑这个客户端、收集刻耗时。
//
// A headless vanilla 26.3 client that explores like a player and checks every packet
// Bamboo sends with official code. The network pipeline is the official one
// (`Varint21FrameDecoder`, `CompressionDecoder` validating like a remote client,
// `PacketDecoder` rejecting trailing bytes). On top of that, wherever the client's own
// handling can be called directly it is: chunk sections through `LevelChunkSection.read`
// and `LevelChunk.replaceWithPacketData`, heightmaps, block entities through
// `loadWithComponents`, light masks and arrays, entities through `recreateFromPacket`,
// and every `SetEntityData` item against the official `SynchedEntityData` slot and
// serializer (a mismatch makes the vanilla client's `assignValue` throw and disconnect)
// before `assignValues`. Ordering: batch start/finish pairing and counts, chunks after
// `SetChunkCacheCenter` and inside the client's chunk range, `ForgetLevelChunk` only for
// loaded chunks. The client answers like vanilla (a move packet and `ClientTickEnd` per
// tick, `ChunkBatchReceived` per batch, keep-alives) and flies in creative (sprinting)
// or with an elytra and a firework every two seconds, at the given speed along the
// given route. Problems that would crash or disconnect a vanilla client are ERRORs,
// other anomalies WARNs; the exit code says whether there were no ERRORs. A
// `/tick query` every 10 s records the server tick times. Usually run through
// tools/mc-bamboo-vanilla/explore.sh.

import com.mojang.authlib.GameProfile;
import com.mojang.serialization.Lifecycle;
import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import io.netty.channel.Channel;
import io.netty.channel.ChannelHandlerContext;
import io.netty.channel.ChannelInboundHandlerAdapter;
import io.netty.channel.ChannelInitializer;
import io.netty.channel.ChannelPipeline;
import io.netty.channel.embedded.EmbeddedChannel;
import it.unimi.dsi.fastutil.ints.Int2ObjectOpenHashMap;
import it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap;
import java.io.IOException;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Proxy;
import java.net.Socket;
import java.net.SocketTimeoutException;
import java.util.ArrayList;
import java.util.BitSet;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.UUID;
import java.util.concurrent.ForkJoinPool;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.Consumer;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.core.UUIDUtil;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.network.Connection;
import net.minecraft.network.DisconnectionDetails;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.PacketDecoder;
import net.minecraft.network.ProtocolInfo;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.VarInt;
import net.minecraft.network.chat.Component;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.common.ClientboundDisconnectPacket;
import net.minecraft.network.protocol.common.ClientboundKeepAlivePacket;
import net.minecraft.network.protocol.common.ServerboundClientInformationPacket;
import net.minecraft.network.protocol.common.ServerboundCustomPayloadPacket;
import net.minecraft.network.protocol.common.ServerboundKeepAlivePacket;
import net.minecraft.network.protocol.common.custom.BrandPayload;
import net.minecraft.network.protocol.configuration.ClientConfigurationPacketListener;
import net.minecraft.network.protocol.configuration.ClientboundSelectKnownPacks;
import net.minecraft.network.protocol.configuration.ConfigurationProtocols;
import net.minecraft.network.protocol.configuration.ServerboundFinishConfigurationPacket;
import net.minecraft.network.protocol.configuration.ServerboundSelectKnownPacks;
import net.minecraft.network.protocol.game.ClientGamePacketListener;
import net.minecraft.network.protocol.game.ClientboundAddEntityPacket;
import net.minecraft.network.protocol.game.ClientboundAnimatePacket;
import net.minecraft.network.protocol.game.ClientboundBlockEntityDataPacket;
import net.minecraft.network.protocol.game.ClientboundBlockEventPacket;
import net.minecraft.network.protocol.game.ClientboundBlockUpdatePacket;
import net.minecraft.network.protocol.game.ClientboundBundlePacket;
import net.minecraft.network.protocol.game.ClientboundChunkBatchFinishedPacket;
import net.minecraft.network.protocol.game.ClientboundChunkBatchStartPacket;
import net.minecraft.network.protocol.game.ClientboundDamageEventPacket;
import net.minecraft.network.protocol.game.ClientboundEntityEventPacket;
import net.minecraft.network.protocol.game.ClientboundEntityPositionSyncPacket;
import net.minecraft.network.protocol.game.ClientboundForgetLevelChunkPacket;
import net.minecraft.network.protocol.game.ClientboundHurtAnimationPacket;
import net.minecraft.network.protocol.game.ClientboundLevelChunkWithLightPacket;
import net.minecraft.network.protocol.game.ClientboundLightUpdatePacket;
import net.minecraft.network.protocol.game.ClientboundLightUpdatePacketData;
import net.minecraft.network.protocol.game.ClientboundLoginPacket;
import net.minecraft.network.protocol.game.ClientboundMoveEntityPacket;
import net.minecraft.network.protocol.game.ClientboundPlayerAbilitiesPacket;
import net.minecraft.network.protocol.game.ClientboundPlayerPositionPacket;
import net.minecraft.network.protocol.game.ClientboundRemoveEntitiesPacket;
import net.minecraft.network.protocol.game.ClientboundRemoveMobEffectPacket;
import net.minecraft.network.protocol.game.ClientboundRotateHeadPacket;
import net.minecraft.network.protocol.game.ClientboundSectionBlocksUpdatePacket;
import net.minecraft.network.protocol.game.ClientboundSetChunkCacheCenterPacket;
import net.minecraft.network.protocol.game.ClientboundSetChunkCacheRadiusPacket;
import net.minecraft.network.protocol.game.ClientboundSetEntityDataPacket;
import net.minecraft.network.protocol.game.ClientboundSetEntityLinkPacket;
import net.minecraft.network.protocol.game.ClientboundSetEntityMotionPacket;
import net.minecraft.network.protocol.game.ClientboundSetEquipmentPacket;
import net.minecraft.network.protocol.game.ClientboundSetPassengersPacket;
import net.minecraft.network.protocol.game.ClientboundSystemChatPacket;
import net.minecraft.network.protocol.game.ClientboundTeleportEntityPacket;
import net.minecraft.network.protocol.game.ClientboundUpdateAttributesPacket;
import net.minecraft.network.protocol.game.ClientboundUpdateMobEffectPacket;
import net.minecraft.network.protocol.game.GameProtocols;
import net.minecraft.network.protocol.game.ServerboundAcceptTeleportationPacket;
import net.minecraft.network.protocol.game.ServerboundChatCommandPacket;
import net.minecraft.network.protocol.game.ServerboundChunkBatchReceivedPacket;
import net.minecraft.network.protocol.game.ServerboundClientTickEndPacket;
import net.minecraft.network.protocol.game.ServerboundMovePlayerPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerAbilitiesPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerCommandPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket;
import net.minecraft.network.protocol.game.ServerboundUseItemPacket;
import net.minecraft.world.InteractionHand;
import net.minecraft.network.protocol.login.ClientLoginPacketListener;
import net.minecraft.network.protocol.login.ClientboundLoginCompressionPacket;
import net.minecraft.network.protocol.login.ClientboundLoginDisconnectPacket;
import net.minecraft.network.protocol.login.ClientboundLoginFinishedPacket;
import net.minecraft.network.protocol.login.ServerboundHelloPacket;
import net.minecraft.network.protocol.login.ServerboundLoginAcknowledgedPacket;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ReloadableServerRegistries;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.level.ChunkMap;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ParticleStatus;
import net.minecraft.server.level.ServerChunkCache;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.Mth;
import net.minecraft.util.ProblemReporter;
import net.minecraft.util.RandomSource;
import net.minecraft.util.SimpleBitStorage;
import net.minecraft.util.debug.ServerDebugSubscribers;
import net.minecraft.world.Difficulty;
import net.minecraft.world.attribute.EnvironmentAttributeSystem;
import net.minecraft.world.damagesource.DamageSources;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.HumanoidArm;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.Relative;
import net.minecraft.world.entity.ai.attributes.AttributeInstance;
import net.minecraft.world.entity.ai.attributes.AttributeModifier;
import net.minecraft.world.entity.player.Abilities;
import net.minecraft.world.entity.player.ChatVisiblity;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.Biomes;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.entity.BlockEntityType;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.border.WorldBorder;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.LevelChunkSection;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.material.Fluid;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.level.material.Fluids;
import net.minecraft.network.protocol.game.VecDeltaCodec;
import net.minecraft.world.level.redstone.CollectingNeighborUpdater;
import net.minecraft.world.level.storage.LevelData;
import net.minecraft.world.level.storage.PrimaryLevelData;
import net.minecraft.world.level.storage.TagValueInput;
import net.minecraft.world.level.storage.WorldData;
import net.minecraft.world.level.storage.loot.LootTable;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.ticks.LevelTicks;
import sun.misc.Unsafe;

public final class ExploreVerifier {
    private static final int OVERWORLD_SECTIONS = 24;
    /** y = 64..79，统计跑过的群系用。 / y = 64..79, for the biome tally. */
    private static final int SEA_LEVEL_SECTION = 8;
    private static final int OVERWORLD_LIGHT_LAYERS = 26;
    private static final int OVERWORLD_MIN_Y = -64;
    private static final int OVERWORLD_HEIGHT = 384;
    private static final Unsafe UNSAFE = loadUnsafe();
    private static final Field ITEMS_BY_ID_FIELD = loadField(SynchedEntityData.class, "itemsById");

    public static void main(String[] args) throws Exception {
        if (args.length < 5) {
            System.err.println("Usage: ExploreVerifier <host> <port> <durationSec> <speedBps>"
                    + " <straight|turns|backforth|mixed> [creative|elytra] [playerName] [viewDist]");
            System.exit(2);
        }
        String host = args[0];
        int port = Integer.parseInt(args[1]);
        int durationSec = Integer.parseInt(args[2]);
        double speedBps = Double.parseDouble(args[3]);
        String pattern = args[4];
        boolean elytra = args.length >= 6 && args[5].equals("elytra");
        if (args.length >= 6 && !elytra && !args[5].equals("creative")) {
            System.err.println("flight mode must be creative or elytra, got " + args[5]);
            System.exit(2);
        }
        String playerName = args.length >= 7 ? args[6] : "Explorer";
        int viewDist = args.length >= 8 ? Integer.parseInt(args[7]) : 8;

        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repo = ServerPacksSource.createVanillaTrustedRepository();
        repo.reload();
        repo.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                new MultiPackResourceManager(PackType.SERVER_DATA, repo.openAllSelected())) {
            Official official = Official.load(resources);
            ExplorerClient client = new ExplorerClient(host, port, official, playerName, viewDist, speedBps, pattern, elytra);
            int failures = client.run(durationSec);
            System.exit(failures == 0 ? 0 : 1);
        }
    }

    private static final class ExplorerClient {
        private final String host;
        private final int port;
        private final Official official;
        private final FakeLevel fakeLevel;
        private final String playerName;
        private final UUID offlineUuid;
        private final int viewDist;
        private final double speedBps;
        private final String pattern;
        private final boolean elytra;
        private int serverChunkRadius = -1;
        private int useItemSequence;
        private int fireworksUsed;
        private int chunksOutsideClientRange;

        private final Connection connection = new Connection(PacketFlow.CLIENTBOUND);
        private final EmbeddedChannel channel;
        private final Socket socket;
        private final byte[] ioBuf = new byte[1 << 16];

        private int threshold = -1;
        private int lastFrameCompressedLen;
        private int lastFrameDeclaredUncompressed;
        private int lastPacketId = -1;
        private int lastPacketSize;
        private String lastPacketHex = "";

        private volatile boolean inPlay;
        private volatile boolean disconnected;
        private volatile String disconnectReason = "";
        private volatile boolean spawnAccepted;
        private volatile boolean initialTpDone;
        private volatile boolean flyingEnabled;
        private int selfEntityId = -1;
        private FakePlayer selfPlayer;

        private double posX, posY, posZ;
        private float yRot, xRot;
        private double originX, originZ;
        private int centerX, centerZ;
        private boolean hasChunkCenter;
        private boolean inChunkBatch;
        private int currentBatchChunks;
        private int totalChunksReceived;
        private int totalChunksForgotten;
        private int totalBatches;
        private int totalLightUpdates;
        private int totalBlockEntities;
        private int totalEntitiesAdded;
        private int totalEntitiesRemoved;
        private int totalEntityDataPackets;
        private int totalPullbacks;
        private int keepAlives;
        private int tickCount;

        private final Map<Long, LevelChunk> loadedChunks = new HashMap<>();
        private final Map<Integer, Entity> entities = new HashMap<>();
        private final Map<Integer, EntityType<?>> entityTypes = new HashMap<>();
        private final Map<Integer, UUID> entityUuids = new HashMap<>();
        private final Map<Integer, Vec3> entityPositions = new HashMap<>();
        private final Map<Integer, VecDeltaCodec> entityCodecs = new HashMap<>();
        private final Set<UUID> activeUuids = new HashSet<>();
        private final Map<String, Integer> packetCounts = new TreeMap<>();
        private final Map<String, Integer> entityTypeCounts = new TreeMap<>();
        private final Map<String, Integer> blockEntityTypeCounts = new TreeMap<>();
        private final Map<String, Integer> biomeCounts = new TreeMap<>();
        private final Map<String, Integer> warnings = new TreeMap<>();
        private final List<String> errors = new ArrayList<>();
        private final AtomicInteger errorCount = new AtomicInteger();

        // Stats for non-fatal anomalies we still want to inspect
        private int forgetUnloadedCount;
        private int lightUpdateUnloadedCount;
        private int entityUpdateAfterChunkForget;
        private int entitySpawnInUnloadedChunk;
        private int setEntityDataUnknownEntity;
        private int removeUnknownEntity;
        private int blockEntityMismatchState;
        private int blockEntityNbtProblems;
        private int maxPacketBytes;
        private int maxCompressedBytes;

        ExplorerClient(String host, int port, Official official, String playerName, int viewDist, double speedBps,
                String pattern, boolean elytra) throws IOException {
            this.host = host;
            this.port = port;
            this.official = official;
            this.fakeLevel = FakeLevel.create(official, 0L);
            this.playerName = playerName;
            this.offlineUuid = UUIDUtil.createOfflinePlayerUUID(playerName);
            this.viewDist = viewDist;
            this.speedBps = speedBps;
            this.pattern = pattern;
            this.elytra = elytra;

            this.socket = new Socket(host, port);
            this.socket.setSoTimeout(5);
            this.socket.setTcpNoDelay(true);
            this.channel = new EmbeddedChannel(new ChannelInitializer<Channel>() {
                @Override
                protected void initChannel(Channel created) {
                    ChannelPipeline pipeline = created.pipeline();
                    Connection.configureSerialization(pipeline, PacketFlow.CLIENTBOUND, false, null);
                    connection.configurePacketHandler(pipeline);
                    pipeline.addBefore("packet_handler", "exception_tap", new ChannelInboundHandlerAdapter() {
                        @Override
                        public void exceptionCaught(ChannelHandlerContext ctx, Throwable cause) {
                            recordError("PIPELINE EXCEPTION (lastPacketId=0x"
                                    + Integer.toHexString(lastPacketId) + " size=" + lastPacketSize
                                    + " hex=" + lastPacketHex + "): " + cause);
                            cause.printStackTrace(System.out);
                            ctx.fireExceptionCaught(cause);
                        }
                    });
                }
            });
        }

        private void installFrameAndPacketTaps() {
            ChannelPipeline p = channel.pipeline();
            if (p.get("decompress") != null && p.get("frame_tap") == null) {
                p.addBefore("decompress", "frame_tap", new ChannelInboundHandlerAdapter() {
                    @Override
                    public void channelRead(ChannelHandlerContext ctx, Object msg) {
                        if (msg instanceof ByteBuf buf && buf.isReadable()) {
                            int frameLen = buf.readableBytes();
                            if (frameLen > maxCompressedBytes) {
                                maxCompressedBytes = frameLen;
                            }
                            lastFrameCompressedLen = frameLen;
                            ByteBuf dup = buf.duplicate();
                            int declared = VarInt.read(dup);
                            lastFrameDeclaredUncompressed = declared;
                            if (declared > 0 && declared < threshold) {
                                recordError("COMPRESSION: declared uncompressed " + declared + " < threshold " + threshold);
                            }
                            if (declared > 8388608) {
                                recordError("COMPRESSION: declared uncompressed " + declared + " > 8388608");
                            }
                        }
                        ctx.fireChannelRead(msg);
                    }
                });
            }
            if (p.get("decoder") != null && p.get("raw_packet_tap") == null) {
                p.addBefore("decoder", "raw_packet_tap", new ChannelInboundHandlerAdapter() {
                    @Override
                    public void channelRead(ChannelHandlerContext ctx, Object msg) {
                        if (msg instanceof ByteBuf buf && buf.isReadable()) {
                            int len = buf.readableBytes();
                            if (len > maxPacketBytes) {
                                maxPacketBytes = len;
                            }
                            ByteBuf dup = buf.duplicate();
                            int id = VarInt.read(dup);
                            lastPacketId = id;
                            lastPacketSize = len;
                            int dump = Math.min(buf.readableBytes(), 96);
                            byte[] raw = new byte[dump];
                            buf.getBytes(buf.readerIndex(), raw);
                            StringBuilder sb = new StringBuilder(dump * 2);
                            for (byte b : raw) {
                                sb.append(String.format("%02x", b));
                            }
                            lastPacketHex = sb.toString();
                        }
                        ctx.fireChannelRead(msg);
                    }
                });
            }
        }

        private void recordError(String msg) {
            int n = errorCount.incrementAndGet();
            String line = String.format("[tick=%d pos=(%.1f,%.1f,%.1f)] ERROR #%d: %s", tickCount, posX, posY, posZ, n, msg);
            System.out.println(line);
            if (errors.size() < 200) {
                errors.add(line);
            }
        }

        private void recordWarning(String key, String detail) {
            int c = warnings.merge(key, 1, Integer::sum);
            if (c <= 5) {
                System.out.printf("[tick=%d pos=(%.1f,%.1f,%.1f)] WARN (%s #%d): %s%n", tickCount, posX, posY, posZ, key, c, detail);
            }
        }

        int run(int durationSec) throws Exception {
            startLogin();
            long loginDeadline = System.currentTimeMillis() + 30_000;
            while (!spawnAccepted && !disconnected && channel.isOpen() && System.currentTimeMillis() < loginDeadline) {
                pump();
            }
            if (!spawnAccepted) {
                recordError("Failed to finish login/spawn within 30s (disconnected=" + disconnected + " reason=" + disconnectReason + ")");
                close();
                return errorCount.get();
            }
            System.out.printf("JOINED as %s (id=%d) at (%.2f, %.2f, %.2f) speed=%.1f b/s pattern=%s mode=%s duration=%ds%n",
                    playerName, selfEntityId, posX, posY, posZ, speedBps, pattern,
                    elytra ? "elytra" : "creative", durationSec);

            // 创造模式；创造飞行时打开飞行并疾跑，鞘翅时穿上鞘翅、手里拿烟花。然后传送到高处。
            // Creative mode; creative flight turns flying and sprinting on, elytra flight
            // equips an elytra and holds fireworks. Then teleport up high.
            connection.send(new ServerboundChatCommandPacket("gamemode creative"));
            if (elytra) {
                connection.send(new ServerboundChatCommandPacket("item replace entity @s armor.chest with minecraft:elytra"));
                connection.send(new ServerboundChatCommandPacket("item replace entity @s weapon.mainhand with minecraft:firework_rocket 64"));
            } else {
                Abilities abilities = new Abilities();
                abilities.flying = true;
                abilities.mayfly = true;
                abilities.instabuild = true;
                abilities.invulnerable = true;
                connection.send(new ServerboundPlayerAbilitiesPacket(abilities));
                flyingEnabled = true;
                connection.send(new ServerboundPlayerCommandPacket(selfPlayer, ServerboundPlayerCommandPacket.Action.START_SPRINTING));
            }
            connection.send(new ServerboundChatCommandPacket("tp @s ~ 200 ~"));
            flushOutbound();

            long tpDeadline = System.currentTimeMillis() + 5_000;
            while (!initialTpDone && !disconnected && channel.isOpen() && System.currentTimeMillis() < tpDeadline) {
                pump();
            }

            double targetY = 160.0;
            originX = posX;
            originZ = posZ;

            long startMs = System.currentTimeMillis();
            long endMs = startMs + durationSec * 1000L;
            long nextTickMs = startMs;
            long lastReportMs = startMs;
            long lastTickQueryMs = startMs;
            double stepPerTick = speedBps / 20.0;
            double headingRad = 0.37; // slight diagonal to cross both X and Z chunk borders constantly
            int lastPullbackTick = -100;

            while (System.currentTimeMillis() < endMs && !disconnected && channel.isOpen()) {
                pump();
                long now = System.currentTimeMillis();
                if (now >= nextTickMs) {
                    nextTickMs += 50;
                    if (now - nextTickMs > 500) {
                        nextTickMs = now;
                    }
                    tickCount++;

                    // Compute horizontal movement based on pattern
                    double dx, dz;
                    switch (pattern) {
                        case "straight" -> {
                            dx = Math.cos(headingRad) * stepPerTick;
                            dz = Math.sin(headingRad) * stepPerTick;
                        }
                        case "turns" -> {
                            // Turn 60 degrees every 20 seconds
                            int leg = tickCount / 400;
                            double angle = leg * (Math.PI / 3.0) + 0.25;
                            dx = Math.cos(angle) * stepPerTick;
                            dz = Math.sin(angle) * stepPerTick;
                        }
                        case "backforth" -> {
                            // Fly 15s forward, 10s backward (revisit + reload), then shift direction 75 deg
                            int cycle = tickCount % 500;
                            int epoch = tickCount / 500;
                            double baseAngle = epoch * 1.31 + 0.2;
                            double dir = (cycle < 300) ? 1.0 : -1.0;
                            dx = Math.cos(baseAngle) * stepPerTick * dir;
                            dz = Math.sin(baseAngle) * stepPerTick * dir;
                        }
                        default -> { // "mixed": straight + turns + backforth + speed bursts
                            int phase = (tickCount / 400) % 4;
                            double mult = (phase == 3) ? 1.4 : 1.0;
                            double angle = switch (phase) {
                                case 0 -> 0.42;
                                case 1 -> 0.42 + (tickCount % 400) * 0.008;
                                case 2 -> ((tickCount % 200) < 100) ? 1.95 : (1.95 + Math.PI);
                                default -> -0.78;
                            };
                            dx = Math.cos(angle) * stepPerTick * mult;
                            dz = Math.sin(angle) * stepPerTick * mult;
                        }
                    }

                    // Look ahead at terrain surface so we stay 35-55 blocks above ground (keeps ground mobs in tracking range, avoids mountains/trees)
                    double surfaceAhead = Math.max(sampleSurfaceY(posX, posZ),
                            Math.max(sampleSurfaceY(posX + dx * 4, posZ + dz * 4),
                                     Math.max(sampleSurfaceY(posX + dx * 12, posZ + dz * 12),
                                              sampleSurfaceY(posX + dx * 24, posZ + dz * 24))));
                    targetY = Math.min(260.0, Math.max(105.0, surfaceAhead + 40.0));

                    double dy = targetY - posY;
                    if (Math.abs(dy) > 1.5) {
                        posY += Math.signum(dy) * 1.5;
                    } else {
                        posY = targetY;
                    }

                    // Only step horizontally if target chunk is loaded AND air at (nextX, posY..posY+2, nextZ)
                    double nextX = posX + dx;
                    double nextZ = posZ + dz;
                    int nextCx = Mth.floor(nextX) >> 4;
                    int nextCz = Mth.floor(nextZ) >> 4;
                    if (loadedChunks.containsKey(ChunkPos.pack(nextCx, nextCz))) {
                        if (isClearForFlight(nextX, posY, nextZ)) {
                            posX = nextX;
                            posZ = nextZ;
                        } else {
                            posY = Math.min(280.0, posY + 1.5);
                        }
                    }
                    yRot = (float) Math.toDegrees(Math.atan2(-dx, dz));
                    xRot = 0.0f;

                    connection.send(new ServerboundMovePlayerPacket.PosRot(posX, posY, posZ, yRot, xRot, false, false));
                    if (elytra) {
                        // 没在滑翔就（重新）开始滑翔：官方 `handlePlayerCommand` 对已经在滑翔的
                        // 玩家再收到 START_FALL_FLYING 会停下，所以只在自己的标志位掉了时发。
                        // (Re)start gliding only when the own flag is off: vanilla
                        // `handlePlayerCommand` stops a player who is already gliding.
                        if (selfPlayer != null && !selfPlayer.isFallFlying() && tickCount % 5 == 0) {
                            connection.send(new ServerboundPlayerCommandPacket(selfPlayer,
                                    ServerboundPlayerCommandPacket.Action.START_FALL_FLYING));
                        }
                        if (tickCount % 40 == 0 && selfPlayer != null && selfPlayer.isFallFlying()) {
                            useItemSequence += 1;
                            fireworksUsed += 1;
                            connection.send(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, useItemSequence, yRot, xRot));
                        }
                    }
                    connection.send(ServerboundClientTickEndPacket.INSTANCE);
                    flushOutbound();

                    // Periodic /tick query every 10s to log server MSPT
                    if (now - lastTickQueryMs >= 10_000) {
                        lastTickQueryMs = now;
                        connection.send(new ServerboundChatCommandPacket("tick query"));
                        flushOutbound();
                    }

                    // Periodic status report every 30s
                    if (now - lastReportMs >= 30_000) {
                        lastReportMs = now;
                        long elapsed = (now - startMs) / 1000;
                        System.out.printf("PROGRESS t=%ds pos=(%.0f,%.0f,%.0f) chunks=%d(loaded=%d,forgot=%d) light=%d be=%d entAdd=%d(live=%d) entData=%d pullbacks=%d errors=%d%n",
                                elapsed, posX, posY, posZ, totalChunksReceived, loadedChunks.size(), totalChunksForgotten,
                                totalLightUpdates, totalBlockEntities, totalEntitiesAdded, entities.size(),
                                totalEntityDataPackets, totalPullbacks, errorCount.get());
                    }
                }
            }

            // Final drain
            long drainEnd = System.currentTimeMillis() + 1000;
            while (System.currentTimeMillis() < drainEnd && channel.isOpen()) {
                pump();
            }

            if (disconnected) {
                recordError("Disconnected unexpectedly: " + disconnectReason);
            }
            if (!channel.isOpen() && !disconnected) {
                recordError("Channel closed unexpectedly (likely decoder exception)");
            }

            printSummary((System.currentTimeMillis() - startMs) / 1000.0);
            close();
            return errorCount.get();
        }

        private void printSummary(double elapsedSec) {
            System.out.println("=== EXPLORE VERIFIER SUMMARY ===");
            System.out.printf("Elapsed: %.1fs, ticks=%d, finalPos=(%.1f, %.1f, %.1f), distFromOrigin=%.1f%n",
                    elapsedSec, tickCount, posX, posY, posZ, Math.hypot(posX - originX, posZ - originZ));
            System.out.printf("Chunks: received=%d, forgotten=%d, currentlyLoaded=%d, batches=%d, lightUpdates=%d, blockEntities=%d%n",
                    totalChunksReceived, totalChunksForgotten, loadedChunks.size(), totalBatches, totalLightUpdates, totalBlockEntities);
            System.out.printf("Entities: added=%d, removed=%d, live=%d, entityDataPkts=%d, distinctTypes=%d%n",
                    totalEntitiesAdded, totalEntitiesRemoved, entities.size(), totalEntityDataPackets, entityTypeCounts.size());
            System.out.printf("Frames: maxCompressed=%d bytes, maxUncompressedPacket=%d bytes, keepAlives=%d, pullbacks=%d, fireworks=%d, chunksOutsideClientRange=%d%n",
                    maxCompressedBytes, maxPacketBytes, keepAlives, totalPullbacks, fireworksUsed, chunksOutsideClientRange);
            System.out.printf("Anomalies: forgetUnloaded=%d, lightUnloaded=%d, entitySpawnUnloaded=%d, entityUpdateAfterForget=%d, setDataUnknownEnt=%d, removeUnknownEnt=%d, beStateMismatch=%d, beNbtProblems=%d%n",
                    forgetUnloadedCount, lightUpdateUnloadedCount, entitySpawnInUnloadedChunk, entityUpdateAfterChunkForget,
                    setEntityDataUnknownEntity, removeUnknownEntity, blockEntityMismatchState, blockEntityNbtProblems);
            System.out.println("Packet counts: " + packetCounts);
            System.out.println("Entity types seen: " + entityTypeCounts);
            System.out.println("BlockEntity types seen: " + blockEntityTypeCounts);
            System.out.println("Biomes seen (chunks at y=64): " + biomeCounts);
            if (!warnings.isEmpty()) {
                System.out.println("Warnings summary: " + warnings);
            }
            System.out.println("TOTAL ERRORS: " + errorCount.get());
        }

        private void startLogin() {
            connection.initiateServerboundPlayConnection(host, port, listener(ClientLoginPacketListener.class, Map.of(
                    "handleCompression", v -> onCompression((ClientboundLoginCompressionPacket) v),
                    "handleLoginFinished", v -> onLoginFinished((ClientboundLoginFinishedPacket) v),
                    "handleDisconnect", v -> {
                        disconnected = true;
                        disconnectReason = ((ClientboundLoginDisconnectPacket) v).reason().getString();
                        recordError("Login disconnected: " + disconnectReason);
                    }
            )));
            connection.send(new ServerboundHelloPacket(playerName, offlineUuid));
        }

        private void onCompression(ClientboundLoginCompressionPacket packet) {
            threshold = packet.getCompressionThreshold();
            // IMPORTANT: validateDecompressed = true, matching remote vanilla client!
            connection.setupCompression(threshold, true);
            installFrameAndPacketTaps();
        }

        private void onLoginFinished(ClientboundLoginFinishedPacket packet) {
            installFrameAndPacketTaps();
            connection.setupInboundProtocol(ConfigurationProtocols.CLIENTBOUND, listener(
                    ClientConfigurationPacketListener.class, Map.of(
                            "handleSelectKnownPacks", v -> {
                                var p = (ClientboundSelectKnownPacks) v;
                                connection.send(new ServerboundSelectKnownPacks(p.knownPacks()));
                            },
                            "handleConfigurationFinished", v -> onConfigurationFinished(),
                            "handleDisconnect", v -> onDisconnect((ClientboundDisconnectPacket) v)
                    )));
            connection.send(ServerboundLoginAcknowledgedPacket.INSTANCE);
            connection.setupOutboundProtocol(ConfigurationProtocols.SERVERBOUND);
            connection.send(new ServerboundCustomPayloadPacket(new BrandPayload("vanilla")));
            connection.send(new ServerboundClientInformationPacket(
                    new ClientInformation("en_us", viewDist, ChatVisiblity.FULL, true, 0x7f, HumanoidArm.RIGHT, false, true, ParticleStatus.ALL)));
        }

        private void onConfigurationFinished() {
            ProtocolInfo<ClientGamePacketListener> inbound =
                    GameProtocols.CLIENTBOUND_TEMPLATE.bind(RegistryFriendlyByteBuf.decorator(official.registries));
            connection.setupInboundProtocol(inbound, listener(ClientGamePacketListener.class, playHandlers()));
            connection.send(ServerboundFinishConfigurationPacket.INSTANCE);
            connection.setupOutboundProtocol(GameProtocols.SERVERBOUND_TEMPLATE.bind(
                    RegistryFriendlyByteBuf.decorator(official.registries), new GameProtocols.Context() {
                        @Override
                        public boolean hasInfiniteMaterials() { return true; }
                        @Override
                        public boolean canUseCommandBlocks() { return false; }
                    }));
            inPlay = true;
        }

        private Map<String, Consumer<Object>> playHandlers() {
            Map<String, Consumer<Object>> h = new HashMap<>();
            h.put("handleLogin", v -> onLogin((ClientboundLoginPacket) v));
            h.put("handleMovePlayer", v -> onPlayerPosition((ClientboundPlayerPositionPacket) v));
            h.put("handleKeepAlive", v -> onKeepAlive((ClientboundKeepAlivePacket) v));
            h.put("handleDisconnect", v -> onDisconnect((ClientboundDisconnectPacket) v));
            h.put("handleBundlePacket", v -> onBundle((ClientboundBundlePacket) v));
            h.put("handleSetChunkCacheCenter", v -> onChunkCenter((ClientboundSetChunkCacheCenterPacket) v));
            h.put("handleSetChunkCacheRadius", v -> {
                var p = (ClientboundSetChunkCacheRadiusPacket) v;
                if (p.getRadius() < 2 || p.getRadius() > 32) {
                    recordError("Invalid chunk cache radius: " + p.getRadius());
                }
                serverChunkRadius = p.getRadius();
            });
            h.put("handleChunkBatchStart", v -> onChunkBatchStart((ClientboundChunkBatchStartPacket) v));
            h.put("handleChunkBatchFinished", v -> onChunkBatchFinished((ClientboundChunkBatchFinishedPacket) v));
            h.put("handleLevelChunkWithLight", v -> onChunk((ClientboundLevelChunkWithLightPacket) v));
            h.put("handleForgetLevelChunk", v -> onForgetChunk((ClientboundForgetLevelChunkPacket) v));
            h.put("handleLightUpdatePacket", v -> onLightUpdate((ClientboundLightUpdatePacket) v));
            h.put("handleBlockUpdate", v -> onBlockUpdate((ClientboundBlockUpdatePacket) v));
            h.put("handleChunkBlocksUpdate", v -> onSectionBlocksUpdate((ClientboundSectionBlocksUpdatePacket) v));
            h.put("handleBlockEntityData", v -> onBlockEntityData((ClientboundBlockEntityDataPacket) v));
            h.put("handleBlockEvent", v -> onBlockEvent((ClientboundBlockEventPacket) v));
            h.put("handleAddEntity", v -> onAddEntity((ClientboundAddEntityPacket) v));
            h.put("handleSetEntityData", v -> onSetEntityData((ClientboundSetEntityDataPacket) v));
            h.put("handleRemoveEntities", v -> onRemoveEntities((ClientboundRemoveEntitiesPacket) v));
            h.put("handleMoveEntity", v -> onMoveEntity((ClientboundMoveEntityPacket) v));
            h.put("handleEntityPositionSync", v -> onEntityPositionSync((ClientboundEntityPositionSyncPacket) v));
            h.put("handleTeleportEntity", v -> onTeleportEntity((ClientboundTeleportEntityPacket) v));
            h.put("handleRotateMob", v -> onRotateHead((ClientboundRotateHeadPacket) v));
            h.put("handleSetEntityMotion", v -> onSetEntityMotion((ClientboundSetEntityMotionPacket) v));
            h.put("handleSetEquipment", v -> onSetEquipment((ClientboundSetEquipmentPacket) v));
            h.put("handleUpdateAttributes", v -> onUpdateAttributes((ClientboundUpdateAttributesPacket) v));
            h.put("handleSetEntityPassengersPacket", v -> onSetPassengers((ClientboundSetPassengersPacket) v));
            h.put("handleSetEntityLinkPacket", v -> onSetEntityLink((ClientboundSetEntityLinkPacket) v));
            h.put("handleEntityEvent", v -> onEntityEvent((ClientboundEntityEventPacket) v));
            h.put("handleUpdateMobEffect", v -> onUpdateMobEffect((ClientboundUpdateMobEffectPacket) v));
            h.put("handleRemoveMobEffect", v -> onRemoveMobEffect((ClientboundRemoveMobEffectPacket) v));
            h.put("handleAnimate", v -> onAnimate((ClientboundAnimatePacket) v));
            h.put("handleHurtAnimation", v -> onHurtAnimation((ClientboundHurtAnimationPacket) v));
            h.put("handleDamageEvent", v -> onDamageEvent((ClientboundDamageEventPacket) v));
            h.put("handleSystemChat", v -> onSystemChat((ClientboundSystemChatPacket) v));
            h.put("handlePlayerAbilities", v -> {
                var p = (ClientboundPlayerAbilitiesPacket) v;
                if (p.canFly() && !p.isFlying() && flyingEnabled) {
                    Abilities a = new Abilities();
                    a.flying = true;
                    a.mayfly = true;
                    a.instabuild = true;
                    a.invulnerable = true;
                    connection.send(new ServerboundPlayerAbilitiesPacket(a));
                }
            });
            return h;
        }

        private void onLogin(ClientboundLoginPacket packet) {
            selfEntityId = packet.playerId();
            serverChunkRadius = packet.chunkRadius();
            selfPlayer = new FakePlayer(fakeLevel, new GameProfile(offlineUuid, playerName));
            selfPlayer.setId(selfEntityId);
        }

        private void onPlayerPosition(ClientboundPlayerPositionPacket packet) {
            var incoming = packet.change().position();
            var rel = packet.relatives();
            double nx = rel.contains(Relative.X) ? posX + incoming.x : incoming.x;
            double ny = rel.contains(Relative.Y) ? posY + incoming.y : incoming.y;
            double nz = rel.contains(Relative.Z) ? posZ + incoming.z : incoming.z;
            if (!Double.isFinite(nx) || !Double.isFinite(ny) || !Double.isFinite(nz)) {
                recordError("Non-finite player position: " + incoming);
            }
            if (!spawnAccepted) {
                spawnAccepted = true;
                posX = nx; posY = ny; posZ = nz;
                connection.send(new ServerboundAcceptTeleportationPacket(packet.id(), posX, posY, posZ, 0f, 0f));
                connection.send(new ServerboundPlayerLoadedPacket());
            } else if (!initialTpDone) {
                initialTpDone = true;
                posX = nx; posY = ny; posZ = nz;
                connection.send(new ServerboundAcceptTeleportationPacket(packet.id(), posX, posY, posZ, yRot, xRot));
            } else {
                totalPullbacks++;
                recordWarning("pullback", String.format("Server teleported us from (%.2f,%.2f,%.2f) to (%.2f,%.2f,%.2f)",
                        posX, posY, posZ, nx, ny, nz));
                posX = nx; posY = ny; posZ = nz;
                connection.send(new ServerboundAcceptTeleportationPacket(packet.id(), posX, posY, posZ, yRot, xRot));
            }
        }

        private void onKeepAlive(ClientboundKeepAlivePacket packet) {
            keepAlives++;
            connection.send(new ServerboundKeepAlivePacket(packet.getId()));
        }

        private void onDisconnect(ClientboundDisconnectPacket packet) {
            disconnected = true;
            disconnectReason = packet.reason().getString();
        }

        private void onSystemChat(ClientboundSystemChatPacket packet) {
            String msg = packet.content().getString();
            if (msg.contains("ms") || msg.contains("tick") || msg.contains("MSPT") || msg.contains("Average")) {
                System.out.printf("[tick=%d] SERVER CHAT: %s%n", tickCount, msg);
            }
        }

        @SuppressWarnings("unchecked")
        private void onBundle(ClientboundBundlePacket packet) {
            ClientGamePacketListener gl = (ClientGamePacketListener) connection.getPacketListener();
            for (Packet<? super ClientGamePacketListener> sub : packet.subPackets()) {
                packetCounts.merge("bundle:" + sub.getClass().getSimpleName(), 1, Integer::sum);
                sub.handle(gl);
            }
        }

        private void onChunkCenter(ClientboundSetChunkCacheCenterPacket packet) {
            centerX = packet.getX();
            centerZ = packet.getZ();
            hasChunkCenter = true;
        }

        private void onChunkBatchStart(ClientboundChunkBatchStartPacket packet) {
            if (inChunkBatch) {
                recordError("ChunkBatchStart received while already in a chunk batch (count=" + currentBatchChunks + ")");
            }
            inChunkBatch = true;
            currentBatchChunks = 0;
        }

        private void onChunkBatchFinished(ClientboundChunkBatchFinishedPacket packet) {
            if (!inChunkBatch) {
                recordError("ChunkBatchFinished received without matching ChunkBatchStart (size=" + packet.batchSize() + ")");
            }
            if (packet.batchSize() != currentBatchChunks) {
                recordError("ChunkBatchFinished batchSize=" + packet.batchSize() + " != received chunks=" + currentBatchChunks);
            }
            inChunkBatch = false;
            totalBatches++;
            connection.send(new ServerboundChunkBatchReceivedPacket(20.0f));
        }

        private void onChunk(ClientboundLevelChunkWithLightPacket packet) {
            int cx = packet.x();
            int cz = packet.z();
            if (!hasChunkCenter) {
                recordError("LevelChunkWithLight (" + cx + "," + cz + ") arrived before SetChunkCacheCenter");
            }
            if (!inChunkBatch) {
                recordError("LevelChunkWithLight (" + cx + "," + cz + ") arrived outside ChunkBatchStart..Finished");
            }
            // 原版 `ClientChunkCache` 的范围是 `max(2, 服务端视距) + 3`，范围外的区块直接丢掉（出现空洞）。
            // The vanilla `ClientChunkCache` range is `max(2, server view distance) + 3`;
            // chunks outside it are dropped (holes in the world).
            int clientRange = Math.max(2, serverChunkRadius) + 3;
            if (serverChunkRadius >= 0 && hasChunkCenter
                    && (Math.abs(cx - centerX) > clientRange || Math.abs(cz - centerZ) > clientRange)) {
                chunksOutsideClientRange++;
                recordWarning("chunk_outside_client_range", "LevelChunkWithLight (" + cx + "," + cz
                        + ") is outside the client range " + clientRange + " of center (" + centerX + "," + centerZ + ")");
            }
            currentBatchChunks++;
            totalChunksReceived++;

            var chunkData = packet.chunkData();

            // 1. Validate raw section buffer consumes exact bytes and all blockstates & biomes are valid
            try {
                FriendlyByteBuf buf = chunkData.getReadBuffer();
                PalettedContainerFactory factory = PalettedContainerFactory.create(official.registries);
                for (int s = 0; s < OVERWORLD_SECTIONS; s++) {
                    LevelChunkSection sec = new LevelChunkSection(factory);
                    sec.read(buf);
                    if (s == SEA_LEVEL_SECTION) {
                        sec.getNoiseBiome(2, 0, 2).unwrapKey().ifPresent(key ->
                                biomeCounts.merge(key.identifier().getPath(), 1, Integer::sum));
                    }
                    // Sample all block states and biomes to ensure no invalid IDs in GlobalPalette
                    for (int y = 0; y < 16; y++) {
                        for (int z = 0; z < 16; z++) {
                            for (int x = 0; x < 16; x++) {
                                BlockState st = sec.getBlockState(x, y, z);
                                if (st == null) {
                                    recordError("Null BlockState at chunk (" + cx + "," + cz + ") sec=" + s + " (" + x + "," + y + "," + z + ")");
                                }
                            }
                        }
                    }
                    for (int by = 0; by < 4; by++) {
                        for (int bz = 0; bz < 4; bz++) {
                            for (int bx = 0; bx < 4; bx++) {
                                Holder<Biome> b = sec.getNoiseBiome(bx, by, bz);
                                if (b == null) {
                                    recordError("Null Biome at chunk (" + cx + "," + cz + ") sec=" + s + " (" + bx + "," + by + "," + bz + ")");
                                }
                            }
                        }
                    }
                }
                if (buf.readableBytes() != 0) {
                    recordError("Chunk (" + cx + "," + cz + ") section buffer has " + buf.readableBytes() + " trailing bytes!");
                }
            } catch (Throwable t) {
                recordError("Chunk (" + cx + "," + cz + ") section decode FAILED: " + t);
                t.printStackTrace(System.out);
                return;
            }

            // 2. Validate heightmaps
            try {
                int bits = Mth.ceillog2(OVERWORLD_HEIGHT + 1);
                for (var entry : chunkData.getHeightmaps().entrySet()) {
                    Heightmap.Types type = entry.getKey();
                    long[] data = entry.getValue();
                    if (!type.sendToClient()) {
                        recordError("Chunk (" + cx + "," + cz + ") sent non-client heightmap type " + type);
                    }
                    SimpleBitStorage storage = new SimpleBitStorage(bits, 256, data);
                    for (int i = 0; i < 256; i++) {
                        int val = storage.get(i);
                        if (val < 0 || val > OVERWORLD_HEIGHT) {
                            recordError("Chunk (" + cx + "," + cz + ") heightmap " + type + " out of range value " + val + " at " + i);
                            break;
                        }
                    }
                }
            } catch (Throwable t) {
                recordError("Chunk (" + cx + "," + cz + ") heightmap validation FAILED: " + t);
                t.printStackTrace(System.out);
            }

            // 3. Call official LevelChunk.replaceWithPacketData!
            LevelChunk chunk = new LevelChunk(fakeLevel, new ChunkPos(cx, cz));
            try {
                chunk.replaceWithPacketData(cx, cz, chunkData);
            } catch (Throwable t) {
                recordError("LevelChunk.replaceWithPacketData FAILED for (" + cx + "," + cz + "): " + t);
                t.printStackTrace(System.out);
            }
            loadedChunks.put(ChunkPos.pack(cx, cz), chunk);

            // 4. Thoroughly validate every block entity entry in the chunk packet
            chunkData.forEachBlockEntityTag(cx, cz, (pos, type, tag) -> {
                totalBlockEntities++;
                String typeName = type == null ? "null" : String.valueOf(BuiltInRegistries.BLOCK_ENTITY_TYPE.getKey(type));
                blockEntityTypeCounts.merge(typeName, 1, Integer::sum);

                if (type == null) {
                    recordError("Chunk (" + cx + "," + cz + ") block entity at " + pos + " has null type");
                    return;
                }
                if ((pos.getX() >> 4) != cx || (pos.getZ() >> 4) != cz
                        || pos.getY() < OVERWORLD_MIN_Y || pos.getY() >= OVERWORLD_MIN_Y + OVERWORLD_HEIGHT) {
                    recordError("Chunk (" + cx + "," + cz + ") block entity " + typeName + " out of chunk bounds at " + pos);
                    return;
                }
                BlockState state = chunk.getBlockState(pos);
                if (!type.isValid(state)) {
                    blockEntityMismatchState++;
                    recordWarning("be_state_mismatch",
                            "Chunk (" + cx + "," + cz + ") BE " + typeName + " at " + pos + " invalid for block " + state);
                }
                if (tag != null) {
                    try {
                        BlockEntity be = chunk.getBlockEntity(pos, LevelChunk.EntityCreationType.IMMEDIATE);
                        if (be != null && be.getType() == type) {
                            ProblemReporter.Collector collector = new ProblemReporter.Collector();
                            be.loadWithComponents(TagValueInput.create(collector, official.registries, tag));
                            if (!collector.isEmpty()) {
                                blockEntityNbtProblems++;
                                recordWarning("be_nbt_problem",
                                        "BE " + typeName + " at " + pos + " NBT problems: " + collector.getReport() + " tag=" + tag);
                            }
                        }
                    } catch (Throwable t) {
                        recordError("BE " + typeName + " at " + pos + " loadWithComponents THREW: " + t + " tag=" + tag);
                        t.printStackTrace(System.out);
                    }
                }
            });

            // 5. Validate light data
            checkLightData("chunk(" + cx + "," + cz + ")", packet.lightData());
        }

        private void onForgetChunk(ClientboundForgetLevelChunkPacket packet) {
            totalChunksForgotten++;
            long key = packet.pos().pack();
            if (loadedChunks.remove(key) == null) {
                forgetUnloadedCount++;
                recordError("ForgetLevelChunk for chunk not loaded: " + packet.pos());
            }
        }

        private void onLightUpdate(ClientboundLightUpdatePacket packet) {
            totalLightUpdates++;
            int x = packet.x();
            int z = packet.z();
            if (!loadedChunks.containsKey(ChunkPos.pack(x, z))) {
                lightUpdateUnloadedCount++;
            }
            checkLightData("light_update(" + x + "," + z + ")", packet.lightData());
        }

        private void checkLightData(String scope, ClientboundLightUpdatePacketData light) {
            BitSet sky = light.skyYMask();
            BitSet block = light.blockYMask();
            BitSet emptySky = light.emptySkyYMask();
            BitSet emptyBlock = light.emptyBlockYMask();
            if (sky.length() > OVERWORLD_LIGHT_LAYERS || block.length() > OVERWORLD_LIGHT_LAYERS
                    || emptySky.length() > OVERWORLD_LIGHT_LAYERS || emptyBlock.length() > OVERWORLD_LIGHT_LAYERS) {
                recordError(scope + ": light mask bit index out of range 0..25: sky=" + sky.length()
                        + " block=" + block.length() + " emptySky=" + emptySky.length() + " emptyBlock=" + emptyBlock.length());
            }
            if (sky.intersects(emptySky)) {
                recordError(scope + ": skyYMask intersects emptySkyYMask: sky=" + sky + " empty=" + emptySky);
            }
            if (block.intersects(emptyBlock)) {
                recordError(scope + ": blockYMask intersects emptyBlockYMask: block=" + block + " empty=" + emptyBlock);
            }
            if (light.skyUpdates().size() != sky.cardinality()) {
                recordError(scope + ": skyUpdates.size()=" + light.skyUpdates().size() + " != skyYMask.cardinality()=" + sky.cardinality());
            }
            if (light.blockUpdates().size() != block.cardinality()) {
                recordError(scope + ": blockUpdates.size()=" + light.blockUpdates().size() + " != blockYMask.cardinality()=" + block.cardinality());
            }
            for (byte[] arr : light.skyUpdates()) {
                if (arr.length != 2048) {
                    recordError(scope + ": sky light DataLayer length=" + arr.length + " != 2048");
                }
            }
            for (byte[] arr : light.blockUpdates()) {
                if (arr.length != 2048) {
                    recordError(scope + ": block light DataLayer length=" + arr.length + " != 2048");
                }
            }
        }

        private double sampleSurfaceY(double wx, double wz) {
            int bx = Mth.floor(wx);
            int bz = Mth.floor(wz);
            LevelChunk chunk = loadedChunks.get(ChunkPos.pack(bx >> 4, bz >> 4));
            if (chunk == null) {
                return 140.0;
            }
            return chunk.getHeight(Heightmap.Types.WORLD_SURFACE, bx & 15, bz & 15);
        }

        private boolean isClearForFlight(double wx, double wy, double wz) {
            int bx = Mth.floor(wx);
            int by = Mth.floor(wy);
            int bz = Mth.floor(wz);
            for (int ox = -1; ox <= 1; ox++) {
                for (int oz = -1; oz <= 1; oz++) {
                    LevelChunk c = loadedChunks.get(ChunkPos.pack((bx + ox) >> 4, (bz + oz) >> 4));
                    if (c == null) return false;
                    for (int oy = 0; oy <= 2; oy++) {
                        if (!c.getBlockState(new BlockPos(bx + ox, by + oy, bz + oz)).isAir()) {
                            return false;
                        }
                    }
                }
            }
            return true;
        }

        private void applyBlockUpdateToSection(LevelChunk chunk, BlockPos pos, BlockState state) {
            int secIdx = chunk.getSectionIndex(pos.getY());
            if (secIdx >= 0 && secIdx < OVERWORLD_SECTIONS) {
                chunk.getSection(secIdx).setBlockState(pos.getX() & 15, pos.getY() & 15, pos.getZ() & 15, state, false);
            }
        }

        private void onBlockUpdate(ClientboundBlockUpdatePacket packet) {
            BlockPos pos = packet.getPos();
            BlockState state = packet.getBlockState();
            if (state == null) {
                recordError("BlockUpdate at " + pos + " has null state");
                return;
            }
            LevelChunk chunk = loadedChunks.get(ChunkPos.pack(pos.getX() >> 4, pos.getZ() >> 4));
            if (chunk != null) {
                try {
                    applyBlockUpdateToSection(chunk, pos, state);
                } catch (Throwable t) {
                    recordError("BlockUpdate setBlockState failed at " + pos + ": " + t);
                }
            }
        }

        private void onSectionBlocksUpdate(ClientboundSectionBlocksUpdatePacket packet) {
            packet.runUpdates((pos, state) -> {
                if (state == null) {
                    recordError("SectionBlocksUpdate at " + pos + " has null state");
                    return;
                }
                LevelChunk chunk = loadedChunks.get(ChunkPos.pack(pos.getX() >> 4, pos.getZ() >> 4));
                if (chunk != null) {
                    try {
                        applyBlockUpdateToSection(chunk, pos, state);
                    } catch (Throwable t) {
                        recordError("SectionBlocksUpdate setBlockState failed at " + pos + ": " + t);
                    }
                }
            });
        }

        private void onBlockEntityData(ClientboundBlockEntityDataPacket packet) {
            BlockPos pos = packet.getPos();
            BlockEntityType<?> type = packet.getType();
            CompoundTag tag = packet.getTag();
            if (type == null) {
                recordError("BlockEntityData at " + pos + " has null type");
                return;
            }
            LevelChunk chunk = loadedChunks.get(ChunkPos.pack(pos.getX() >> 4, pos.getZ() >> 4));
            if (chunk != null && tag != null) {
                try {
                    BlockEntity be = chunk.getBlockEntity(pos, LevelChunk.EntityCreationType.IMMEDIATE);
                    if (be != null && be.getType() == type) {
                        ProblemReporter.Collector collector = new ProblemReporter.Collector();
                        be.loadWithComponents(TagValueInput.create(collector, official.registries, tag));
                        if (!collector.isEmpty()) {
                            blockEntityNbtProblems++;
                            recordWarning("be_data_nbt_problem",
                                    "BlockEntityData " + BuiltInRegistries.BLOCK_ENTITY_TYPE.getKey(type)
                                            + " at " + pos + " problems: " + collector.getReport() + " tag=" + tag);
                        }
                    }
                } catch (Throwable t) {
                    recordError("BlockEntityData loadWithComponents THREW at " + pos + ": " + t);
                    t.printStackTrace(System.out);
                }
            }
        }

        private void onBlockEvent(ClientboundBlockEventPacket packet) {
            if (packet.getBlock() == null) {
                recordError("BlockEvent at " + packet.getPos() + " has null block");
            }
        }

        private void onAddEntity(ClientboundAddEntityPacket packet) {
            totalEntitiesAdded++;
            int id = packet.getId();
            EntityType<?> type = packet.getType();
            String typeName = type == null ? "null" : String.valueOf(BuiltInRegistries.ENTITY_TYPE.getKey(type));
            entityTypeCounts.merge(typeName, 1, Integer::sum);

            if (type == null) {
                recordError("AddEntity id=" + id + " has null EntityType");
                return;
            }
            if (id == selfEntityId) {
                recordError("AddEntity reused selfEntityId=" + id);
            }
            if (entities.containsKey(id)) {
                recordError("AddEntity duplicate entityId=" + id + " newType=" + typeName + " existingType=" + entityTypes.get(id));
            }
            if (!activeUuids.add(packet.getUUID())) {
                recordError("AddEntity duplicate UUID=" + packet.getUUID() + " id=" + id + " type=" + typeName);
            }
            double x = packet.getX(), y = packet.getY(), z = packet.getZ();
            if (!Double.isFinite(x) || !Double.isFinite(y) || !Double.isFinite(z)) {
                recordError("AddEntity id=" + id + " type=" + typeName + " non-finite pos: (" + x + "," + y + "," + z + ")");
            }
            Vec3 mov = packet.getMovement();
            if (!Double.isFinite(mov.x) || !Double.isFinite(mov.y) || !Double.isFinite(mov.z)) {
                recordError("AddEntity id=" + id + " type=" + typeName + " non-finite movement: " + mov);
            }
            int ecx = Mth.floor(x) >> 4;
            int ecz = Mth.floor(z) >> 4;
            if (!loadedChunks.containsKey(ChunkPos.pack(ecx, ecz))) {
                entitySpawnInUnloadedChunk++;
                recordWarning("entity_spawn_unloaded",
                        "AddEntity id=" + id + " type=" + typeName + " at (" + x + "," + y + "," + z + ") chunk (" + ecx + "," + ecz + ") not loaded");
            }

            Entity entity;
            try {
                if (type == EntityTypes.PLAYER) {
                    entity = new FakePlayer(fakeLevel, new GameProfile(packet.getUUID(), "Remote"));
                } else {
                    entity = type.create(fakeLevel, EntitySpawnReason.LOAD);
                }
                if (entity == null) {
                    recordError("EntityType.create returned null for id=" + id + " type=" + typeName);
                    return;
                }
                entity.recreateFromPacket(packet);
            } catch (Throwable t) {
                recordError("AddEntity recreateFromPacket THREW for id=" + id + " type=" + typeName + " data=" + packet.getData() + ": " + t);
                t.printStackTrace(System.out);
                return;
            }
            entities.put(id, entity);
            entityTypes.put(id, type);
            entityUuids.put(id, packet.getUUID());
            Vec3 p = new Vec3(x, y, z);
            entityPositions.put(id, p);
            VecDeltaCodec codec = new VecDeltaCodec();
            codec.setBase(p);
            entityCodecs.put(id, codec);
        }

        private void onSetEntityData(ClientboundSetEntityDataPacket packet) {
            totalEntityDataPackets++;
            int id = packet.id();
            Entity entity = (id == selfEntityId) ? selfPlayer : entities.get(id);
            if (entity == null) {
                setEntityDataUnknownEntity++;
                recordWarning("set_data_unknown_entity",
                        "SetEntityData for unknown/removed entity id=" + id + " items=" + describeDataValues(packet.packedItems()));
                return;
            }
            String typeName = (id == selfEntityId) ? "self:player"
                    : String.valueOf(BuiltInRegistries.ENTITY_TYPE.getKey(entity.getType()));
            try {
                SynchedEntityData data = entity.getEntityData();
                SynchedEntityData.DataItem<?>[] items = (SynchedEntityData.DataItem<?>[]) ITEMS_BY_ID_FIELD.get(data);
                for (SynchedEntityData.DataValue<?> val : packet.packedItems()) {
                    int slot = val.id();
                    if (slot < 0 || slot >= items.length || items[slot] == null) {
                        recordError("SetEntityData OUT OF BOUNDS slot=" + slot + " (max=" + (items.length - 1)
                                + ") on entity id=" + id + " type=" + typeName
                                + " serializerId=" + EntityDataSerializers.getSerializedId(val.serializer())
                                + " value=" + val.value());
                        return;
                    }
                    var expectedSer = items[slot].getAccessor().serializer();
                    if (!val.serializer().equals(expectedSer)) {
                        recordError("SetEntityData SERIALIZER MISMATCH slot=" + slot
                                + " on entity id=" + id + " type=" + typeName
                                + " gotSerId=" + EntityDataSerializers.getSerializedId(val.serializer())
                                + " expectedSerId=" + EntityDataSerializers.getSerializedId(expectedSer)
                                + " val=" + val.value() + " existing=" + items[slot].getValue());
                        return;
                    }
                }
                // Run official assignValues + onSyncedDataUpdated!
                data.assignValues(packet.packedItems());
            } catch (Throwable t) {
                recordError("SetEntityData assignValues THREW on entity id=" + id + " type=" + typeName
                        + " items=" + describeDataValues(packet.packedItems()) + ": " + t);
                t.printStackTrace(System.out);
            }
        }

        private static String describeDataValues(List<SynchedEntityData.DataValue<?>> list) {
            StringBuilder sb = new StringBuilder("[");
            for (int i = 0; i < list.size(); i++) {
                if (i > 0) sb.append(", ");
                var v = list.get(i);
                sb.append("{id=").append(v.id())
                  .append(",ser=").append(EntityDataSerializers.getSerializedId(v.serializer()))
                  .append(",val=").append(v.value()).append("}");
            }
            sb.append("]");
            return sb.toString();
        }

        private void onRemoveEntities(ClientboundRemoveEntitiesPacket packet) {
            packet.entityIds().forEach((int id) -> {
                totalEntitiesRemoved++;
                Entity removed = entities.remove(id);
                entityTypes.remove(id);
                entityPositions.remove(id);
                entityCodecs.remove(id);
                UUID uuid = entityUuids.remove(id);
                if (uuid != null) {
                    activeUuids.remove(uuid);
                }
                if (removed == null) {
                    removeUnknownEntity++;
                }
            });
        }

        private void checkEntityLoadedChunk(String pkt, int id) {
            Vec3 p = entityPositions.get(id);
            if (p != null) {
                int ecx = Mth.floor(p.x) >> 4;
                int ecz = Mth.floor(p.z) >> 4;
                if (!loadedChunks.containsKey(ChunkPos.pack(ecx, ecz))) {
                    entityUpdateAfterChunkForget++;
                    recordWarning("entity_update_unloaded_chunk",
                            pkt + " for entity id=" + id + " type=" + entityTypes.get(id)
                                    + " in unloaded chunk (" + ecx + "," + ecz + ")");
                }
            }
        }

        private void onMoveEntity(ClientboundMoveEntityPacket packet) {
            Entity e = packet.getEntity(fakeLevel);
            if (e != null) {
                int id = e.getId();
                if (packet.hasPosition()) {
                    VecDeltaCodec codec = entityCodecs.get(id);
                    if (codec != null) {
                        Vec3 end = packet.getPositionDelta().decode(codec).endPosition();
                        codec.setBase(end);
                        entityPositions.put(id, end);
                    }
                }
                checkEntityLoadedChunk("MoveEntity", id);
            }
        }

        private void onEntityPositionSync(ClientboundEntityPositionSyncPacket packet) {
            int id = packet.id();
            var pos = packet.position().endPosition();
            if (!Double.isFinite(pos.x) || !Double.isFinite(pos.y) || !Double.isFinite(pos.z)) {
                recordError("EntityPositionSync non-finite pos for id=" + id + ": " + pos);
            }
            if (id != selfEntityId && !entities.containsKey(id)) {
                recordWarning("pos_sync_unknown_entity", "EntityPositionSync for unknown entity id=" + id);
            } else if (id != selfEntityId) {
                entityPositions.put(id, pos);
                VecDeltaCodec codec = entityCodecs.get(id);
                if (codec != null) codec.setBase(pos);
                checkEntityLoadedChunk("EntityPositionSync", id);
            }
        }

        private void onTeleportEntity(ClientboundTeleportEntityPacket packet) {
            int id = packet.id();
            var pos = packet.change().position();
            if (!Double.isFinite(pos.x) || !Double.isFinite(pos.y) || !Double.isFinite(pos.z)) {
                recordError("TeleportEntity non-finite pos for id=" + id + ": " + pos);
            }
            if (id != selfEntityId && entities.containsKey(id)) {
                entityPositions.put(id, pos);
                checkEntityLoadedChunk("TeleportEntity", id);
            }
        }

        private void onRotateHead(ClientboundRotateHeadPacket packet) {
            Entity e = packet.getEntity(fakeLevel);
            if (e != null) {
                checkEntityLoadedChunk("RotateHead", e.getId());
            }
        }

        private void onSetEntityMotion(ClientboundSetEntityMotionPacket packet) {
            Vec3 m = packet.movement();
            if (!Double.isFinite(m.x) || !Double.isFinite(m.y) || !Double.isFinite(m.z)) {
                recordError("SetEntityMotion non-finite movement for id=" + packet.id() + ": " + m);
            }
        }

        private void onSetEquipment(ClientboundSetEquipmentPacket packet) {
            int id = packet.getEntity();
            Entity entity = (id == selfEntityId) ? selfPlayer : entities.get(id);
            if (entity == null) {
                recordWarning("set_equipment_unknown_entity", "SetEquipment for unknown entity id=" + id);
                return;
            }
            if (!(entity instanceof LivingEntity living)) {
                recordError("SetEquipment sent for non-LivingEntity id=" + id + " type=" + entity.getType());
                return;
            }
            try {
                for (var pair : packet.getSlots()) {
                    living.setItemSlot(pair.getFirst(), pair.getSecond());
                }
            } catch (Throwable t) {
                recordError("SetEquipment failed for id=" + id + " type=" + entity.getType() + ": " + t);
                t.printStackTrace(System.out);
            }
        }

        private void onUpdateAttributes(ClientboundUpdateAttributesPacket packet) {
            int id = packet.getEntityId();
            Entity entity = (id == selfEntityId) ? selfPlayer : entities.get(id);
            if (entity == null) {
                recordWarning("update_attrs_unknown_entity", "UpdateAttributes for unknown entity id=" + id);
                return;
            }
            if (!(entity instanceof LivingEntity living)) {
                recordError("UpdateAttributes sent for non-LivingEntity id=" + id + " type=" + entity.getType());
                return;
            }
            try {
                var attrs = living.getAttributes();
                for (var snap : packet.getValues()) {
                    if (!Double.isFinite(snap.base())) {
                        recordError("UpdateAttributes non-finite base=" + snap.base() + " attr=" + snap.attribute() + " id=" + id);
                    }
                    AttributeInstance inst = attrs.getInstance(snap.attribute());
                    if (inst != null) {
                        inst.setBaseValue(snap.base());
                        inst.removeModifiers();
                        for (AttributeModifier mod : snap.modifiers()) {
                            if (!Double.isFinite(mod.amount())) {
                                recordError("UpdateAttributes non-finite modifier amount=" + mod.amount() + " id=" + id);
                            }
                            inst.addPermanentModifier(mod);
                        }
                    }
                }
            } catch (Throwable t) {
                recordError("UpdateAttributes failed for id=" + id + " type=" + entity.getType() + ": " + t);
                t.printStackTrace(System.out);
            }
        }

        private void onSetPassengers(ClientboundSetPassengersPacket packet) {
            int vehicleId = packet.getVehicle();
            if (vehicleId != selfEntityId && !entities.containsKey(vehicleId)) {
                recordWarning("set_passengers_unknown_vehicle", "SetPassengers unknown vehicle id=" + vehicleId);
            }
            for (int pid : packet.getPassengers()) {
                if (pid == vehicleId) {
                    recordError("SetPassengers self-riding cycle id=" + pid);
                }
                if (pid != selfEntityId && !entities.containsKey(pid)) {
                    recordWarning("set_passengers_unknown_passenger", "SetPassengers unknown passenger id=" + pid + " for vehicle=" + vehicleId);
                }
            }
        }

        private void onSetEntityLink(ClientboundSetEntityLinkPacket packet) {
            int src = packet.getSourceId();
            if (src != selfEntityId && !entities.containsKey(src)) {
                recordWarning("set_link_unknown_src", "SetEntityLink unknown source id=" + src);
            }
        }

        private void onEntityEvent(ClientboundEntityEventPacket packet) {
            // Checked via decoder
        }

        private void onUpdateMobEffect(ClientboundUpdateMobEffectPacket packet) {
            if (packet.getEffect() == null) {
                recordError("UpdateMobEffect null effect for id=" + packet.getEntityId());
            }
        }

        private void onRemoveMobEffect(ClientboundRemoveMobEffectPacket packet) {
            if (packet.effect() == null) {
                recordError("RemoveMobEffect null effect for id=" + packet.entityId());
            }
        }

        private void onAnimate(ClientboundAnimatePacket packet) {
            int id = packet.getId();
            if (id != selfEntityId && !entities.containsKey(id)) {
                recordWarning("animate_unknown_entity", "Animate for unknown entity id=" + id);
            }
        }

        private void onHurtAnimation(ClientboundHurtAnimationPacket packet) {
            if (!Float.isFinite(packet.yaw())) {
                recordError("HurtAnimation non-finite yaw for id=" + packet.id());
            }
        }

        private void onDamageEvent(ClientboundDamageEventPacket packet) {
            if (packet.sourceType() == null) {
                recordError("DamageEvent null sourceType for id=" + packet.entityId());
            }
        }

        private void pump() throws IOException {
            channel.runPendingTasks();
            flushOutbound();
            if (!channel.isOpen()) {
                return;
            }
            try {
                int read = socket.getInputStream().read(ioBuf);
                if (read < 0) {
                    if (!disconnected) {
                        recordError("Server closed socket unexpectedly");
                    }
                    connection.disconnect(Component.literal("server closed socket"));
                    return;
                }
                if (read > 0) {
                    // Connect FakeLevel entity lookup to our live map
                    fakeLevel.liveEntities = entities;
                    channel.writeInbound(Unpooled.copiedBuffer(ioBuf, 0, read));
                }
            } catch (SocketTimeoutException ignored) {
            }
            flushOutbound();
        }

        private void flushOutbound() throws IOException {
            ByteBuf outbound;
            while ((outbound = channel.readOutbound()) != null) {
                byte[] bytes = new byte[outbound.readableBytes()];
                outbound.readBytes(bytes);
                outbound.release();
                socket.getOutputStream().write(bytes);
            }
        }

        private void close() {
            try { socket.close(); } catch (IOException ignored) {}
            try { channel.finishAndReleaseAll(); } catch (Throwable ignored) {}
        }

        @SuppressWarnings("unchecked")
        private <T> T listener(Class<T> type, Map<String, Consumer<Object>> handlers) {
            InvocationHandler inv = (proxy, method, args) -> {
                if (method.getDeclaringClass() == Object.class) {
                    return method.getName().equals("toString") ? "ExplorerListener"
                            : method.getName().equals("hashCode") ? System.identityHashCode(proxy)
                            : proxy == args[0];
                }
                if (method.isDefault()) {
                    return InvocationHandler.invokeDefault(proxy, method, args);
                }
                switch (method.getName()) {
                    case "isAcceptingMessages":
                        return true;
                    case "onDisconnect":
                        if (args != null && args.length > 0 && args[0] instanceof DisconnectionDetails d) {
                            disconnected = true;
                            disconnectReason = d.reason().getString();
                        }
                        return null;
                    case "createDisconnectionInfo":
                        if (args != null && args.length >= 2 && args[1] instanceof Throwable t) {
                            recordError("createDisconnectionInfo caught: " + t);
                            t.printStackTrace(System.out);
                        }
                        return new DisconnectionDetails((Component) args[0]);
                    default:
                        break;
                }
                if (type == ClientGamePacketListener.class) {
                    packetCounts.merge(method.getName(), 1, Integer::sum);
                }
                Consumer<Object> handler = handlers.get(method.getName());
                if (handler != null) {
                    try {
                        handler.accept(args[0]);
                    } catch (Throwable t) {
                        recordError("Handler " + method.getName() + " THREW: " + t);
                        t.printStackTrace(System.out);
                    }
                }
                return null;
            };
            return (T) Proxy.newProxyInstance(type.getClassLoader(), new Class<?>[] {type}, inv);
        }
    }

    private static final class FakePlayer extends Player {
        FakePlayer(Level level, GameProfile profile) {
            super(level, profile);
        }

        @Override
        public GameType gameMode() {
            return GameType.CREATIVE;
        }
    }

    private static final class Official {
        final RegistryAccess.Frozen registries;
        final Holder<DimensionType> overworld;
        final Holder<Biome> plains;
        final DamageSources damageSources;
        final FakeServer server;
        final GameRules gameRules = new GameRules(FeatureFlags.DEFAULT_FLAGS);
        final WorldBorder border = new WorldBorder();
        final LevelData levelData = new FixedLevelData();
        EnvironmentAttributeSystem attributes;

        private Official(ReloadableServerResources managers, RegistryAccess.Frozen registries) {
            this.registries = registries;
            this.overworld = registries.lookupOrThrow(Registries.DIMENSION_TYPE)
                    .getOrThrow(BuiltinDimensionTypes.OVERWORLD);
            this.plains = registries.lookupOrThrow(Registries.BIOME).getOrThrow(Biomes.PLAINS);
            this.damageSources = new DamageSources(registries);
            this.server = FakeServer.create(managers, gameRules);
        }

        static Official load(CloseableResourceManager resources) throws Exception {
            LayeredRegistryAccess<RegistryLayer> initial = RegistryLayer.createRegistryAccess();
            List<Registry.PendingTags<?>> staticTags =
                    TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
            RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
            List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
            RegistryAccess.Frozen world = RegistryDataLoader
                    .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                    .join();
            LayeredRegistryAccess<RegistryLayer> layers = initial.replaceFrom(RegistryLayer.WORLD, world);
            ReloadableServerResources managers = ReloadableServerResources
                    .loadResources(
                            resources, layers, staticTags, FeatureFlags.DEFAULT_FLAGS,
                            Commands.CommandSelection.DEDICATED, LevelBasedPermissionSet.GAMEMASTER,
                            ForkJoinPool.commonPool(), Runnable::run)
                    .get();
            managers.updateComponentsAndStaticRegistryTags();
            managers.getRecipeManager().finalizeRecipeLoading(FeatureFlags.DEFAULT_FLAGS);
            Official official = new Official(managers, layers.compositeAccess());
            FakeLevel sample = FakeLevel.create(official, 0L);
            official.attributes = EnvironmentAttributeSystem.builder().addStaticLayers(sample).build();
            set(ServerLevel.class, sample, "environmentAttributes", official.attributes);
            return official;
        }
    }

    private static final class FakeServer extends DedicatedServer {
        private ReloadableServerResources managers;
        private GameRules rules;
        private ServerDebugSubscribers debugSubscribers;

        private FakeServer() {
            super(null, null, null, null, null, null, null, null, null, null);
        }

        static FakeServer create(ReloadableServerResources managers, GameRules rules) {
            FakeServer server = allocate(FakeServer.class);
            server.managers = managers;
            server.rules = rules;
            server.debugSubscribers = new ServerDebugSubscribers(server);
            return server;
        }

        @Override public ServerDebugSubscribers debugSubscribers() { return debugSubscribers; }
        @Override public net.minecraft.world.item.crafting.RecipeManager getRecipeManager() { return managers.getRecipeManager(); }
        @Override public ReloadableServerRegistries.Holder reloadableRegistries() {
            return new ReloadableServerRegistries.Holder(managers.fullRegistries().lookup()) {
                @Override public LootTable getLootTable(net.minecraft.resources.ResourceKey<LootTable> key) { return LootTable.EMPTY; }
            };
        }
        @Override public GameRules getGameRules() { return rules; }
        @Override public WorldData getWorldData() {
            LevelSettings settings = new LevelSettings("explorer", GameType.CREATIVE,
                    LevelSettings.DifficultySettings.DEFAULT, true, WorldDataConfiguration.DEFAULT);
            return new PrimaryLevelData(settings, PrimaryLevelData.SpecialWorldProperty.NONE, Lifecycle.stable());
        }
    }

    private static final class FixedLevelData implements LevelData {
        @Override public LevelData.RespawnData getRespawnData() { return LevelData.RespawnData.DEFAULT; }
        @Override public long getGameTime() { return 0L; }
        @Override public boolean isHardcore() { return false; }
        @Override public Difficulty getDifficulty() { return Difficulty.NORMAL; }
        @Override public boolean isDifficultyLocked() { return false; }
    }

    private static final class FakeLevel extends ServerLevel {
        private Official official;
        private LevelTicks<Block> blockTicks;
        private LevelTicks<Fluid> fluidTicks;
        private ServerChunkCache chunkSource;
        private net.minecraft.server.ServerScoreboard scoreboard;
        private int nextId = 1;
        Map<Integer, Entity> liveEntities = Collections.emptyMap();

        private FakeLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        static FakeLevel create(Official official, long seed) {
            FakeLevel level = allocate(FakeLevel.class);
            level.official = official;
            level.blockTicks = new LevelTicks<>(key -> true);
            level.fluidTicks = new LevelTicks<>(key -> true);
            level.chunkSource = chunkSource();
            // 凋灵一类在构造时查队伍，要一个空计分板。 / Withers look up teams on creation.
            level.scoreboard = new net.minecraft.server.ServerScoreboard(official.server);
            level.liveEntities = Collections.emptyMap();
            set(Level.class, level, "neighborUpdater", new CollectingNeighborUpdater(level, 1_000_000));
            set(Level.class, level, "random", RandomSource.create(seed));
            set(Level.class, level, "soundSeedGenerator", RandomSource.createThreadSafe());
            set(Level.class, level, "dimensionTypeRegistration", official.overworld);
            set(Level.class, level, "dimension", Level.OVERWORLD);
            set(Level.class, level, "registryAccess", official.registries);
            set(Level.class, level, "palettedContainerFactory", PalettedContainerFactory.create(official.registries));
            set(Level.class, level, "damageSources", official.damageSources);
            set(Level.class, level, "thread", Thread.currentThread());
            set(ServerLevel.class, level, "players", new ArrayList<ServerPlayer>());
            set(ServerLevel.class, level, "server", official.server);
            set(ServerLevel.class, level, "chunkSource", level.chunkSource);
            if (official.attributes != null) {
                set(ServerLevel.class, level, "environmentAttributes", official.attributes);
            }
            return level;
        }

        private static ServerChunkCache chunkSource() {
            ServerChunkCache source = allocate(ServerChunkCache.class);
            ChunkMap map = allocate(ChunkMap.class);
            set(ChunkMap.class, map, "entityMap", new Int2ObjectOpenHashMap<>());
            set(ServerChunkCache.class, source, "chunkMap", map);
            return source;
        }

        @Override public int getSeaLevel() { return 63; }
        @Override public net.minecraft.server.ServerScoreboard getScoreboard() { return scoreboard; }
        @Override public LevelData getLevelData() { return official.levelData; }
        @Override public Entity getEntity(int id) { return liveEntities.get(id); }
        @Override public Entity getEntityInAnyDimension(UUID uuid) { return null; }
        @Override public Player getPlayerInAnyDimension(UUID uuid) { return null; }
        @Override public int getNextEntityId() { return nextId++; }
        @Override public Difficulty getDifficulty() { return Difficulty.NORMAL; }
        @Override public BlockState getBlockState(BlockPos pos) { return Blocks.AIR.defaultBlockState(); }
        @Override public FluidState getFluidState(BlockPos pos) { return Fluids.EMPTY.defaultFluidState(); }
        @Override public LevelTicks<Block> getBlockTicks() { return blockTicks; }
        @Override public LevelTicks<Fluid> getFluidTicks() { return fluidTicks; }
        @Override public void playSeededSound(Entity except, double x, double y, double z,
                Holder<net.minecraft.sounds.SoundEvent> sound, net.minecraft.sounds.SoundSource source,
                float volume, float pitch, long seed) {}
    }

    private static Unsafe loadUnsafe() {
        try {
            Field f = Unsafe.class.getDeclaredField("theUnsafe");
            f.setAccessible(true);
            return (Unsafe) f.get(null);
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(e);
        }
    }

    private static Field loadField(Class<?> cls, String name) {
        try {
            Field f = cls.getDeclaredField(name);
            f.setAccessible(true);
            return f;
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(e);
        }
    }

    @SuppressWarnings("unchecked")
    private static <T> T allocate(Class<T> type) {
        try {
            return (T) UNSAFE.allocateInstance(type);
        } catch (InstantiationException e) {
            throw new IllegalStateException(e);
        }
    }

    private static void set(Class<?> owner, Object target, String name, Object value) {
        try {
            Field f = owner.getDeclaredField(name);
            f.setAccessible(true);
            f.set(target, value);
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(owner.getName() + "." + name, e);
        }
    }
}
