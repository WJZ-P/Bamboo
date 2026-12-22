import com.mojang.authlib.GameProfile;
import com.mojang.authlib.properties.Property;
import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import it.unimi.dsi.fastutil.shorts.ShortIterator;
import it.unimi.dsi.fastutil.shorts.ShortOpenHashSet;
import io.netty.channel.Channel;
import it.unimi.dsi.fastutil.ints.Int2ObjectOpenHashMap;
import io.netty.channel.ChannelHandlerContext;
import io.netty.channel.ChannelInboundHandlerAdapter;
import io.netty.channel.ChannelInitializer;
import io.netty.channel.ChannelPipeline;
import io.netty.channel.embedded.EmbeddedChannel;
import java.io.IOException;
import java.io.InputStream;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Proxy;
import java.math.BigInteger;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.net.Socket;
import java.net.SocketTimeoutException;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.WebSocket;
import java.nio.charset.StandardCharsets;
import java.security.KeyFactory;
import java.security.KeyPairGenerator;
import java.security.PrivateKey;
import java.security.PublicKey;
import java.security.Signature;
import java.security.spec.PKCS8EncodedKeySpec;
import java.time.Duration;
import java.time.Instant;
import java.util.Base64;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.BitSet;
import java.util.Collection;
import java.util.EnumMap;
import java.util.EnumSet;
import java.util.HashMap;
import java.util.HashSet;
import java.util.IdentityHashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.OptionalInt;
import java.util.Set;
import java.util.TreeMap;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ForkJoinPool;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;
import java.util.function.Supplier;
import com.mojang.brigadier.CommandDispatcher;
import com.mojang.brigadier.ParseResults;
import com.mojang.brigadier.arguments.ArgumentType;
import com.mojang.brigadier.arguments.StringArgumentType;
import com.mojang.brigadier.tree.ArgumentCommandNode;
import com.mojang.brigadier.tree.CommandNode;
import com.mojang.brigadier.builder.ArgumentBuilder;
import com.mojang.brigadier.builder.LiteralArgumentBuilder;
import com.mojang.brigadier.builder.RequiredArgumentBuilder;
import com.mojang.brigadier.context.CommandContextBuilder;
import javax.crypto.Cipher;
import javax.crypto.SecretKey;
import net.minecraft.ChatFormatting;
import net.minecraft.SharedConstants;
import net.minecraft.commands.CommandBuildContext;
import net.minecraft.commands.arguments.ArgumentSignatures;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.SectionPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.UUIDUtil;
import net.minecraft.advancements.predicates.ItemPredicate;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.particles.BlockParticleOption;
import net.minecraft.core.particles.ParticleTypes;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtOps;
import net.minecraft.nbt.Tag;
import net.minecraft.network.Connection;
import net.minecraft.network.DisconnectionDetails;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.HashedStack;
import net.minecraft.network.PacketDecoder;
import net.minecraft.network.PacketSendListener;
import net.minecraft.network.VarInt;
import net.minecraft.network.ProtocolInfo;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.LastSeenMessages;
import net.minecraft.network.chat.MessageSignature;
import net.minecraft.network.chat.MessageSignatureCache;
import net.minecraft.network.chat.PlayerChatMessage;
import net.minecraft.network.chat.RemoteChatSession;
import net.minecraft.network.chat.SignedMessageBody;
import net.minecraft.network.chat.SignedMessageChain;
import net.minecraft.network.chat.SignedMessageLink;
import net.minecraft.network.chat.SignedMessageValidator;
import net.minecraft.network.chat.TextColor;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.common.ClientboundDisconnectPacket;
import net.minecraft.network.protocol.common.ClientboundKeepAlivePacket;
import net.minecraft.network.protocol.common.ClientboundUpdateTagsPacket;
import net.minecraft.network.protocol.common.ServerboundClientInformationPacket;
import net.minecraft.network.protocol.common.ServerboundCustomPayloadPacket;
import net.minecraft.network.protocol.common.ServerboundKeepAlivePacket;
import net.minecraft.network.protocol.common.custom.BrandPayload;
import net.minecraft.network.protocol.configuration.ClientConfigurationPacketListener;
import net.minecraft.network.protocol.configuration.ClientboundCodeOfConductPacket;
import net.minecraft.network.protocol.configuration.ClientboundRegistryDataPacket;
import net.minecraft.network.protocol.common.ClientboundResourcePackPushPacket;
import net.minecraft.network.protocol.common.ServerboundResourcePackPacket;
import net.minecraft.network.protocol.game.ClientboundChangeDifficultyPacket;
import net.minecraft.network.protocol.game.ClientboundServerDataPacket;
import net.minecraft.network.protocol.game.ClientboundSetCameraPacket;
import net.minecraft.network.protocol.game.ClientboundSetChunkCacheRadiusPacket;
import net.minecraft.network.protocol.game.ClientboundTagQueryPacket;
import net.minecraft.network.protocol.game.ClientboundTeleportEntityPacket;
import net.minecraft.network.protocol.game.ServerboundChangeDifficultyPacket;
import net.minecraft.network.protocol.game.ServerboundEntityTagQueryPacket;
import net.minecraft.network.protocol.game.ServerboundLockDifficultyPacket;
import net.minecraft.network.protocol.game.ServerboundPickItemFromEntityPacket;
import net.minecraft.network.protocol.configuration.ClientboundSelectKnownPacks;
import net.minecraft.network.protocol.configuration.ClientboundUpdateEnabledFeaturesPacket;
import net.minecraft.network.protocol.configuration.ConfigurationProtocols;
import net.minecraft.network.protocol.configuration.ServerboundAcceptCodeOfConductPacket;
import net.minecraft.network.protocol.configuration.ServerboundFinishConfigurationPacket;
import net.minecraft.network.protocol.configuration.ServerboundSelectKnownPacks;
import net.minecraft.network.protocol.game.ClientGamePacketListener;
import net.minecraft.network.protocol.game.ClientboundAddEntityPacket;
import net.minecraft.network.protocol.game.ClientboundAddTransientBlockPacket;
import net.minecraft.network.protocol.game.ClientboundDebugBlockValuePacket;
import net.minecraft.network.protocol.game.ClientboundDebugChunkValuePacket;
import net.minecraft.network.protocol.game.ClientboundDebugEntityValuePacket;
import net.minecraft.network.protocol.game.ClientboundDebugEventPacket;
import net.minecraft.network.protocol.game.ClientboundDebugSamplePacket;
import net.minecraft.network.protocol.game.ServerboundDebugSubscriptionRequestPacket;
import net.minecraft.util.debug.DebugSubscriptions;
import net.minecraft.util.debug.DebugGoalInfo;
import net.minecraft.util.debug.DebugHiveInfo;
import net.minecraft.network.protocol.game.ClientboundAwardStatsPacket;
import net.minecraft.network.protocol.game.ClientboundBlockChangedAckPacket;
import net.minecraft.network.protocol.game.ClientboundBlockEntityDataPacket;
import net.minecraft.network.protocol.game.ClientboundBlockEventPacket;
import net.minecraft.network.protocol.game.ClientboundBossEventPacket;
import net.minecraft.network.protocol.game.ClientboundResetScorePacket;
import net.minecraft.network.protocol.game.ClientboundSetDisplayObjectivePacket;
import net.minecraft.network.protocol.game.ClientboundSetObjectivePacket;
import net.minecraft.network.protocol.game.ClientboundSetExperiencePacket;
import net.minecraft.network.protocol.game.ClientboundSetHealthPacket;
import net.minecraft.network.protocol.game.ClientboundSetPlayerTeamPacket;
import net.minecraft.network.protocol.game.ClientboundSetScorePacket;
import net.minecraft.network.protocol.game.ClientboundBlockUpdatePacket;
import net.minecraft.network.protocol.game.ClientboundBundlePacket;
import net.minecraft.network.protocol.game.ClientboundChunkBatchFinishedPacket;
import net.minecraft.network.protocol.game.ClientboundCommandSuggestionsPacket;
import net.minecraft.network.protocol.game.ClientboundCommandsPacket;
import net.minecraft.network.protocol.game.ClientboundContainerClosePacket;
import net.minecraft.network.protocol.game.ClientboundEntityEventPacket;
import net.minecraft.network.protocol.game.ClientboundContainerSetContentPacket;
import net.minecraft.network.protocol.game.ClientboundContainerSetDataPacket;
import net.minecraft.network.protocol.game.ClientboundContainerSetSlotPacket;
import net.minecraft.network.protocol.game.ClientboundDisguisedChatPacket;
import net.minecraft.network.protocol.game.ClientboundEntityEventPacket;
import net.minecraft.network.protocol.game.ClientboundEntityPositionSyncPacket;
import net.minecraft.network.protocol.game.ClientboundForgetLevelChunkPacket;
import net.minecraft.network.protocol.game.ClientboundGameEventPacket;
import net.minecraft.network.protocol.game.ClientboundGameRuleValuesPacket;
import net.minecraft.network.protocol.game.ClientboundLevelChunkWithLightPacket;
import net.minecraft.network.protocol.game.ClientboundLevelEventPacket;
import net.minecraft.network.protocol.game.ClientboundLevelParticlesPacket;
import net.minecraft.network.protocol.game.ClientboundLightUpdatePacket;
import net.minecraft.network.protocol.game.ClientboundLightUpdatePacketData;
import net.minecraft.network.protocol.game.ClientboundLoginPacket;
import net.minecraft.network.protocol.game.ClientboundOpenBookPacket;
import net.minecraft.network.protocol.game.ClientboundOpenScreenPacket;
import net.minecraft.network.protocol.game.ClientboundMoveEntityPacket;
import net.minecraft.network.protocol.game.ClientboundOpenSignEditorPacket;
import net.minecraft.network.protocol.game.ClientboundPlayerAbilitiesPacket;
import net.minecraft.network.protocol.game.ClientboundPlayerChatPacket;
import net.minecraft.network.protocol.game.ClientboundPlayerInfoRemovePacket;
import net.minecraft.network.protocol.game.ClientboundPlayerInfoUpdatePacket;
import net.minecraft.network.protocol.game.ClientboundPlayerPositionPacket;
import net.minecraft.network.protocol.game.ClientboundRemoveEntitiesPacket;
import net.minecraft.network.protocol.game.ClientboundRespawnPacket;
import net.minecraft.network.protocol.game.ClientboundRotateHeadPacket;
import net.minecraft.network.protocol.game.ClientboundSectionBlocksUpdatePacket;
import net.minecraft.network.protocol.game.ClientboundInitializeBorderPacket;
import net.minecraft.network.protocol.game.ClientboundSetBorderCenterPacket;
import net.minecraft.network.protocol.game.ClientboundSetBorderLerpSizePacket;
import net.minecraft.network.protocol.game.ClientboundSetBorderSizePacket;
import net.minecraft.network.protocol.game.ClientboundSetBorderWarningDelayPacket;
import net.minecraft.network.protocol.game.ClientboundSetBorderWarningDistancePacket;
import net.minecraft.network.protocol.game.ClientboundSetChunkCacheCenterPacket;
import net.minecraft.network.protocol.game.ClientboundSetEntityDataPacket;
import net.minecraft.network.protocol.game.ClientboundSetEntityMotionPacket;
import net.minecraft.network.protocol.game.ClientboundTakeItemEntityPacket;
import net.minecraft.network.protocol.game.ClientboundTrackedWaypointPacket;
import net.minecraft.network.protocol.game.ClientboundSetEquipmentPacket;
import net.minecraft.network.protocol.game.ClientboundSetHeldSlotPacket;
import net.minecraft.network.protocol.game.ClientboundSetTimePacket;
import net.minecraft.network.protocol.game.ClientboundSoundPacket;
import net.minecraft.network.protocol.game.ClientboundSoundEntityPacket;
import net.minecraft.network.protocol.game.ClientboundCooldownPacket;
import net.minecraft.network.protocol.game.ClientboundSwingAnimationPacket;
import net.minecraft.network.protocol.game.ClientboundSystemChatPacket;
import net.minecraft.network.protocol.game.ClientboundUpdateAttributesPacket;
import net.minecraft.network.protocol.game.GameProtocols;
import net.minecraft.network.protocol.game.ServerboundAcceptTeleportationPacket;
import net.minecraft.network.protocol.game.ServerboundAttackPacket;
import net.minecraft.network.protocol.game.ServerboundClientTickEndPacket;
import net.minecraft.network.protocol.game.ServerboundInteractPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket;
import net.minecraft.network.protocol.game.ServerboundChangeGameModePacket;
import net.minecraft.network.protocol.game.ServerboundChatCommandPacket;
import net.minecraft.network.protocol.game.ServerboundChatCommandSignedPacket;
import net.minecraft.network.protocol.game.ServerboundChatSessionUpdatePacket;
import net.minecraft.network.protocol.game.ServerboundCommandSuggestionPacket;
import net.minecraft.network.protocol.game.ServerboundChatPacket;
import net.minecraft.network.protocol.game.ServerboundChunkBatchReceivedPacket;
import net.minecraft.network.protocol.game.ServerboundClientCommandPacket;
import net.minecraft.network.protocol.game.ServerboundContainerButtonClickPacket;
import net.minecraft.network.protocol.game.ServerboundContainerClickPacket;
import net.minecraft.network.protocol.game.ServerboundContainerClosePacket;
import net.minecraft.network.protocol.game.ServerboundEditBookPacket;
import net.minecraft.network.protocol.game.ServerboundMovePlayerPacket;
import net.minecraft.network.protocol.game.ServerboundPickItemFromBlockPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerAbilitiesPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerActionPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerCommandPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerInputPacket;
import net.minecraft.network.protocol.game.ServerboundPunchPacket;
import net.minecraft.network.protocol.game.ServerboundSetCarriedItemPacket;
import net.minecraft.network.protocol.game.ServerboundSetCreativeModeSlotPacket;
import net.minecraft.network.protocol.game.ServerboundSignUpdatePacket;
import net.minecraft.network.protocol.game.ServerboundSpectatorActionPacket;
import net.minecraft.network.protocol.game.ServerboundUseItemOnPacket;
import net.minecraft.network.protocol.game.ServerboundUseItemPacket;
import net.minecraft.network.protocol.game.VecDeltaCodec;
import net.minecraft.network.protocol.login.ClientLoginPacketListener;
import net.minecraft.network.protocol.login.ClientboundHelloPacket;
import net.minecraft.network.protocol.login.ClientboundLoginCompressionPacket;
import net.minecraft.network.protocol.login.ClientboundLoginDisconnectPacket;
import net.minecraft.network.protocol.login.ClientboundLoginFinishedPacket;
import net.minecraft.network.protocol.login.ServerboundHelloPacket;
import net.minecraft.network.protocol.login.ServerboundKeyPacket;
import net.minecraft.network.protocol.login.ServerboundLoginAcknowledgedPacket;
import net.minecraft.network.protocol.ping.ClientboundPongResponsePacket;
import net.minecraft.network.protocol.ping.ServerboundPingRequestPacket;
import net.minecraft.network.protocol.status.ClientStatusPacketListener;
import net.minecraft.network.protocol.status.ClientboundStatusResponsePacket;
import net.minecraft.network.protocol.status.ServerStatus;
import net.minecraft.network.protocol.status.ServerboundStatusRequestPacket;
import net.minecraft.network.syncher.EntityDataSerializer;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.core.Vec3i;
import net.minecraft.network.protocol.game.ServerboundSetStructureBlockPacket;
import net.minecraft.network.protocol.game.ServerboundSetJigsawBlockPacket;
import net.minecraft.world.Difficulty;
import net.minecraft.world.level.block.Mirror;
import net.minecraft.world.level.block.Rotation;
import net.minecraft.world.level.block.SculkSensorBlock;
import net.minecraft.world.level.block.entity.StructureBlockEntity.UpdateType;
import net.minecraft.world.level.block.entity.JigsawBlockEntity.JointType;
import net.minecraft.world.level.block.state.properties.SculkSensorPhase;
import net.minecraft.world.level.block.state.properties.StructureMode;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.level.ChunkTrackingView;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ParticleStatus;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.sounds.SoundEvents;
import net.minecraft.sounds.SoundSource;
import net.minecraft.stats.Stats;
import net.minecraft.tags.TagLoader;
import net.minecraft.tags.TagNetworkSerialization;
import net.minecraft.util.Crypt;
import net.minecraft.util.SignatureValidator;
import net.minecraft.util.Signer;
import net.minecraft.world.entity.player.ProfilePublicKey;
import net.minecraft.util.SimpleBitStorage;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.HumanoidArm;
import net.minecraft.world.entity.MobCategory;
import net.minecraft.world.entity.Pose;
import net.minecraft.world.entity.PositionPath;
import net.minecraft.world.entity.player.Abilities;
import net.minecraft.world.entity.player.ChatVisiblity;
import net.minecraft.world.entity.player.Input;
import net.minecraft.world.inventory.ContainerInput;
import net.minecraft.world.inventory.MenuType;
import net.minecraft.world.item.DyeColor;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.LockCode;
import net.minecraft.world.entity.Relative;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.block.StairBlock;
import net.minecraft.world.item.SwingAnimationType;
import net.minecraft.world.item.component.WritableBookContent;
import net.minecraft.world.item.component.WrittenBookContent;
import net.minecraft.world.item.component.DebugStickState;
import net.minecraft.world.item.component.ResolvableProfile;
import net.minecraft.world.item.enchantment.Enchantment;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.item.enchantment.ItemEnchantments;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.biome.Biomes;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.DoorBlock;
import net.minecraft.world.level.block.RotatedPillarBlock;
import net.minecraft.world.level.block.SlabBlock;
import net.minecraft.world.level.block.entity.BannerPattern;
import net.minecraft.world.level.block.entity.BannerPatternLayers;
import net.minecraft.world.level.block.entity.BannerPatterns;
import net.minecraft.world.level.block.entity.BlockEntityType;
import net.minecraft.world.level.block.entity.BlockEntityTypes;
import net.minecraft.world.level.block.entity.SignTextSlot;
import net.minecraft.world.level.block.piston.PistonBaseBlock;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.block.state.properties.SlabType;
import net.minecraft.world.level.chunk.DataLayer;
import net.minecraft.world.level.chunk.LevelChunkSection;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.UpgradeData;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.dimension.BuiltinDimensionTypes;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;
import net.minecraft.world.ticks.ProtoChunkTicks;
import sun.misc.Unsafe;

/**
 * 用官方 26.3 的网络代码扮演客户端，检查 Bamboo 发的每个包。
 *
 * <p>第一个客户端完整走一遍进服流程。第二个客户端进来之后，两名玩家轮流走动、转头、跳、潜行、
 * 冲刺、挥手、换手持物、破坏和放置方块、聊天，第三个客户端晚到，检查改过的区块，最后有人离开。
 *
 * <p>帧、数据包和 NBT 的解码全部走官方代码，注册表和标签会和官方算出的结果逐项比较，
 * 区块用官方的 LevelChunkSection 解码后再检查方块。官方解码器发现包末尾有多余字节时会抛异常，
 * 连接随之关闭，这里把原因记成一项失败。
 *
 * <p>官方管线跑在 EmbeddedChannel 上，字节通过阻塞 socket 转发，这样不依赖 NIO。
 * 所以这里验证的是协议内容，不包括 NIO 传输层和客户端的渲染。
 *
 * <p>多给两个参数时，最后一名玩家连的是另一个开了正版验证的服务端，加密和 session server
 * 那一段也跟着检查；参数由 `mc-bamboo-vanilla probe` 传进来，少给就跳过那一段。
 *
 * <p>脚本的每一步都有时限。一步超时后这一段剩下的步骤跳过，下一段继续，结束时列出所有失败。
 */
public final class Probe {
    private static final long PING_VALUE = 0x0123456789ABCDEFL;
    private static final String PLAYER = "Kitten";
    private static final String SECOND_PLAYER = "Mochi";
    private static final String LATE_PLAYER = "Latecomer";
    /** 边界改过之后才进服，检查它的 `initialize_border`。 */
    private static final String BORDER_PLAYER = "BorderLate";
    /** 不在 `ops.json` 里，用来确认没有权限的客户端改不了规则、也切不了模式。 */
    private static final String VISITOR = "Visitor";
    /** 以旁观模式进服，右键工作台。能力包仍是创造模式那一份。 */
    private static final String SPECTATOR_PLAYER = "Spectator";
    /** 以生存模式进服，检查进服能力包、右键穿鞘翅和平地起跳滑翔。 */
    private static final String GLIDER_PLAYER = "Glider";
    /** 走正版验证进服的那名玩家，它连的是另一个服务端，所以用一个别处没有的名字。 */
    private static final String ONLINE_PLAYER = "Sakura";
    /** 客户端请求的视距，和 Bamboo 的默认值相同，所以 chunkRadius 和跟踪范围都用它。 */
    private static final int VIEW_DISTANCE = 8;
    private static final int ALL_SKIN_PARTS = 0x7f;
    private static final int NO_HAT_SKIN_PARTS = 0x3f;
    /** 官方服务器默认的 `network-compression-threshold`。 */
    private static final int COMPRESSION_THRESHOLD = 256;
    /** 出生点所在的区块。 */
    private static final ChunkPos SPAWN_CHUNK = new ChunkPos(0, 0);
    /** 全部区块到齐之后走到这个区块，让服务端发 center、forget 和新区块。 */
    private static final ChunkPos WALK_TARGET = new ChunkPos(1, 0);
    private static final int FIRST_BATCH_CHUNKS = 9;
    /** 第二个心跳能到，说明服务端接受了第一个回应。 */
    private static final int KEEP_ALIVES_TO_ANSWER = 2;
    private static final int SECTIONS = 24;
    private static final int LIGHT_LAYERS = SECTIONS + 2;
    private static final long JOIN_TIMEOUT_MILLIS = 60_000;
    /** 脚本一步的时限。 */
    private static final long STEP_TIMEOUT_MILLIS = 5_000;
    /** 断言“没有收到”之前等的时间，够世界线程跑 6 tick。 */
    private static final long SETTLE_MILLIS = 300;
    private static final long TICK_MILLIS = 50;
    /**
     * 「拴绳结与画」那一段的石台比玩家脚下高多少格：比感测体的 8 格半径多出 4 格，地上的生物（史莱姆跳起来也算）
     * 都够不着感测体。
     *
     * How far above the player's feet the attached destroy platform sits: 4 blocks beyond the
     * sensor's 8-block radius, out of reach for mobs on the ground, jumping slimes included.
     */
    private static final int ATTACHED_PLATFORM_RISE = 12;
    /** 动手前感测体要静多少刻：8 格最长飞 8 刻，再加选中和收包各一刻。 */
    private static final int SENSOR_QUIET_TICKS = 10;
    /**
     * 等待按服务端 tick 计：墙钟到点之后还要等服务端也跑过同样多的 tick（见 {@code TickWait}）。
     * 服务端一直不回时，墙钟过了原时限的这么多倍才放弃。
     *
     * Waits count server ticks: after the wall-clock time the server must also have run as many
     * ticks (see {@code TickWait}). A server that never answers is given up on after this many
     * times the original time.
     */
    private static final long STALLED_SERVER_FACTOR = 12;
    /** 至少等这么久才认定服务端不回了。 */
    private static final long STALLED_SERVER_MIN_MILLIS = 60_000;
    /**
     * 当 tick 栅栏用的补全请求编号从这里起，和脚本自己的编号（7、8）分开，回执也不写进 {@code suggestions}。
     *
     * Suggestion requests used as tick barriers start at this id, apart from the script's own ids
     * (7, 8); their replies never land in {@code suggestions}.
     */
    private static final int SYNC_SUGGESTION_BASE = 1 << 30;
    /** 栅栏请求的文字：不是任何命令的前缀，回执是空列表。 */
    private static final String SYNC_SUGGESTION_TEXT = "/probe-sync";
    /**
     * 所有步骤都有时限，这是最后的保险：比如服务端不读 socket 时写操作会一直挂着。
     * 空闲机器上整套约 3 分钟；等待按服务端 tick 计之后，机器很忙时会成倍拉长，所以留到 20 分钟。
     *
     * Every step has its own limit; this is the last resort, e.g. for a write that hangs because
     * the server stopped reading. The whole probe takes about 3 minutes on an idle machine; with
     * waits counting server ticks a busy machine stretches it several times, hence 20 minutes.
     */
    private static final long WATCHDOG_MILLIS = 1_200_000;
    private static final int READ_TIMEOUT_MILLIS = 5;
    /** 崩溃测试标记方块，位置由脚本给，主脚本不会碰这一格。 */
    private static BlockPos markerPos;
    private static String markerBlock;
    private static String markerCommand;
    private static final double SPAWN_X = 8.5;
    private static final double SPAWN_Y = -60.0;
    private static final double SPAWN_Z = 8.5;
    /** 官方 `respawn_radius` 的缺省值（探针自己的 server.properties 不改它）。 */
    private static final int RESPAWN_RADIUS = 10;
    /** 走路时一步的距离，不是 1/4096 的整数倍，这样取整错了就对不上。 */
    private static final double WALK_STEP = 0.2137;
    private static final int WALK_STEPS = 20;
    /** 定点数的精度。 */
    private static final double POSITION_TOLERANCE = 1.0 / 4096.0;
    private static final int METADATA_SHARED_FLAGS = 0;
    private static final int METADATA_POSE = 6;
    private static final int METADATA_HEALTH = 9;
    /** 烟花火箭 `DATA_ATTACHED_TO_TARGET`：index 9 的 OPTIONAL_UNSIGNED_INT。 */
    private static final int METADATA_FIREWORKS_ATTACHED = 9;
    /** `LivingEntity.DATA_LIVING_ENTITY_FLAGS`：index 8 的字节，位 1 是正在使用物品。 */
    private static final int METADATA_LIVING_FLAGS = 8;
    /** `ExperienceOrb.DATA_VALUE`：index 8 的 INT，球的经验值。 */
    private static final int METADATA_ORB_VALUE = 8;
    private static final int METADATA_MAIN_HAND = 15;
    private static final int METADATA_SKIN_PARTS = 16;
    private static final byte FLAG_SHIFT = 0x02;
    private static final byte FLAG_SPRINTING = 0x08;
    private static final byte FLAG_FALL_FLYING = (byte) 0x80;
    private static final int LEVEL_EVENT_BREAK = 2001;
    /** `EntityEvent.DEATH`。 */
    private static final byte ENTITY_EVENT_DEATH = 3;
    private static final int HOTBAR_START = 36;
    private static final int OFF_HAND_SLOT = 45;
    private static final int STACK = 64;
    private static final String CHAT_TEXT = "你好，竹子🐾";
    private static final String SIGN_TEXT = "竹子会写字";
    /** 改过名的剑，组件 `custom_name` 要发给别的玩家。 */
    private static final String SWORD_NAME = "小猫的剑";
    /** 改过名的箱子，打开时的菜单标题就是它。 */
    private static final String CHEST_NAME = "小猫的箱子";
    private static final String UNKNOWN_COMMAND = "Unknown or incomplete command. See below for error";
    /** `LivingEntity.entityEventForEquipmentBreak` 的主手。 */
    // Main hand in `LivingEntity.entityEventForEquipmentBreak`.
    private static final byte EQUIPMENT_BREAK_MAIN_HAND = 47;

    /** M2 会发的全部包。收到别的说明服务端走了规格之外的路径。 */
    private static final Set<String> M2_PACKETS = Set.of(
        "handlePostEffects",
            "handleRespawn",
            "handleShowDialog",
            "handleClearDialog",
            "handleWaypoint",
            "handleServerData",
            "handleTagQueryPacket",
            "handleAddEntity",
            "handleAddTransientBlockPacket",
            "handleAddObjective",
            "handleDebugBlockValue",
            "handleDebugChunkValue",
            "handleDebugEntityValue",
            "handleDebugEvent",
            "handleDebugSample",
            "handleLowDiskSpaceWarning",
            "handleSetDisplayObjective",
            "handleSetObjective",
            "handleSetScore",
            "handleAwardStats",
            "handleBlockChangedAck",
            "handleBlockDestruction",
            "handleBlockEntityData",
            "handleBlockEvent",
            "handleBlockUpdate",
            // 末地龙战的血条（`EnderDragonFight.dragonEvent`）。
            // The end's dragon fight boss bar (`EnderDragonFight.dragonEvent`).
            "handleBossUpdate",
            "handleBundlePacket",
            "handleChangeDifficulty",
            "handleChunkBatchFinished",
            "handleChunkBatchStart",
            "handleChunkBlocksUpdate",
            "handleCommandSuggestions",
            "handleCommands",
            // 26.3 进度系统：首包、增量包和选中标签页。
            "handleUpdateAdvancementsPacket",
            // 配方同步表和配方书：进服时 `update_recipes`、`recipe_book_settings`、初始
            // `recipe_book_add`，新玩家第一刻的进度奖励还会再加几条。
            // Recipe sync and the recipe book: `update_recipes`, `recipe_book_settings` and
            // the initial `recipe_book_add` on join; a new player's first-tick advancement
            // rewards add a few more.
            "handleUpdateRecipes",
            "handleRecipeBookSettings",
            "handleRecipeBookAdd",
            "handleSelectAdvancementsTab",
            "handleContainerClose",
            "handleContainerContent",
            // 织布机选图案时官方发 `container_set_data`。
            // Vanilla sends `container_set_data` when the loom selects a pattern.
            "handleContainerSetData",
            "handleContainerSetSlot",
            // 受击实体周围看得到它的人也收 `damage_event`（`ServerLevel.broadcastDamageEvent`）。
            // Players tracking a hurt entity also get `damage_event`
            // (`ServerLevel.broadcastDamageEvent`).
            "handleDamageEvent",
            "handleDisconnect",
            // TNT 炸掉旁边的石头时官方发 `explode`（声音、粒子和玩家击退都在这个包里）。
            // Vanilla sends `explode` when the TNT breaks the neighbouring stone (sound,
            // particles and player knockback all travel in this packet).
            "handleExplosion",
            "handleDisguisedChat",
            "handleEntityEvent",
            // 拴绳拴上、解开时官方发 `set_entity_link`（`Leashable.setLeashedTo` / `dropLeash`）。
            // Vanilla sends `set_entity_link` when a lead is tied or comes off
            // (`Leashable.setLeashedTo` / `dropLeash`).
            "handleEntityLinkPacket",
            "handleEntityPositionSync",
            "handleForgetLevelChunk",
            "handleGameEvent",
            "handleGameRuleValues",
            "handleInitializeBorder",
            "handleKeepAlive",
            "handleSetBorderCenter",
            "handleSetBorderLerpSize",
            "handleSetBorderSize",
            "handleSetBorderWarningDelay",
            "handleSetBorderWarningDistance",
            "handleLevelChunkWithLight",
            "handleLevelEvent",
            "handleParticleEvent",
            "handleLightUpdatePacket",
            "handleLogin",
            "handleMoveEntity",
            "handleMovePlayer",
            "handleOpenBook",
            "handleOpenScreen",
            "handleOpenSignEditor",
            "handlePlayerAbilities",
            "handlePlayerChat",
            "handlePlayerInfoRemove",
            "handlePlayerInfoUpdate",
            "handleRemoveEntities",
            "handleRotateMob",
            "handleProjectilePowerPacket",
            "handleSetCamera",
            "handleSetChunkCacheRadius",
            "handleTeleportEntity",
            "handleSetChunkCacheCenter",
            // 光标变化时官方发 `set_cursor_item`。关菜单把材料退回物品栏时发 `set_player_inventory`。
            // Vanilla sends `set_cursor_item` when the cursor changes, and `set_player_inventory` when closing a menu returns items.
            "handleSetCursorItem",
            "handleSetEntityData",
            "handleSetEntityMotion",
            "handleSetEquipment",
            "handleSetExperience",
            "handleSetHealth",
            "handleSetHeldSlot",
            "handleSetPlayerInventory",
            "handleSetSpawn",
            "handleSetTime",
            "handleTickingState",
            "handleTickingStep",
            "handleSoundEvent",
            // 吹山羊角：旁人收到挂在玩家身上的实体音效，吹的人收到冷却包（开始和结束各一个）。
            // A goat horn: others get the entity sound on the player, the player gets the
            // cooldown packets (one when it starts, one when it ends).
            "handleSoundEntityEvent",
            "handleItemCooldown",
            "handleSwingAnimation",
            "handleSystemChat",
            "handleTakeItemEntity",
            "handleUpdateAttributes");

    private static final Map<String, Boolean> CHECKS = new LinkedHashMap<>();
    // 迟到的观察者按其他客户端在起跳和滑翔时收到的速度核对配对包。
    // Late observers check pairing against the velocity other clients saw on jumps and glides.
    private static final Map<UUID, Vec3> PLAYER_MOVEMENT = new HashMap<>();
    /** 第一个玩家进来时世界还没改过，它的第一个区块一定要对一次光照的答案。 */
    private static volatile boolean flatLightChecked;
    private static volatile String statusMotd;
    private static final String DECLINING_PLAYER = "PackDecliner";

    private static void check(String name, boolean passed) {
        CHECKS.merge(name, passed, Boolean::logicalAnd);
    }

    /** 所有客户端一共见过多少次经验球的生成包、多少次生物死亡事件。 */
    /** Experience orb spawns and mob death events seen by all clients together. */
    private static int experienceOrbsSeen;
    private static int mobDeathsSeen;
    /** 挖经验方块那一段：它自己的经验球不算进上面的计数。 / The mining section; its own orbs are not counted above. */
    private static final String MINING_EXPERIENCE = "mining experience";

    /** 正在跑的那一段脚本的名字，失败时写进现场。 / The running section, for failure notes. */
    private static volatile String currentSection = "start";

    /**
     * 检查不过时把现场打出来：偶发的失败没有现场就查不了。`tools/probe.sh` 在有失败时会把这些行一起打印。
     *
     * Check and print the scene when it fails: an occasional failure cannot be looked into
     * without it. `tools/probe.sh` prints these lines whenever a check fails.
     */
    private static void check(String name, boolean passed, Supplier<String> scene) {
        if (!passed && scene != null) {
            System.out.println("PROBE scene of \"" + name + "\" in section \"" + currentSection + "\": " + scene.get());
        }
        check(name, passed);
    }

    public static void main(String[] args) throws Exception {
        String host = args[0];
        int port = Integer.parseInt(args[1]);
        // 多出来的两个参数是开了正版验证的服务端和假 session server，没给就不查那一段。
        String onlineAddress = args.length > 2 ? args[2] : null;
        String sessionUrl = args.length > 3 ? args[3] : null;
        // 崩溃测试给一个额外的 /setblock 命令：主脚本收尾会清掉它自己放的方块，
        // 这一格作为 kill -9 前后都要还在的标记，位置由脚本选在主脚本不碰的地方。
        // The crash test can append a /setblock command; the main probe clears its
        // own blocks, so this marker is used to check persistence across kill -9.
        String marker = args.length > 4 ? args[4] : null;
        String command = args.length > 5 ? args[5] : null;
        if (marker != null && command != null) {
            // 命令形如 "setblock 5 -59 5 minecraft:diamond_block"；按官方
            // BlockPos 的参数顺序解析三个坐标，给收尾阶段留一个不会清掉的方块。
            String[] parts = command.trim().split("\\s+");
            if (parts.length < 4) {
                throw new IllegalArgumentException("bad marker command: " + command);
            }
            markerPos = new BlockPos(Integer.parseInt(parts[1]), Integer.parseInt(parts[2]),
                    Integer.parseInt(parts[3]));
            markerBlock = marker;
            markerCommand = command;
        }
        startWatchdog();
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();

        PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
        repository.reload();
        repository.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected())) {
            LayeredRegistryAccess<RegistryLayer> layers = loadRegistries(resources);
            RegistryAccess.Frozen registries = layers.compositeAccess();
            // 物品的默认组件要绑定之后才能构造 ItemStack。
            BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build((HolderLookup.Provider) registries)
                    .forEach(pending -> pending.apply());
            initEntityDataSchema(registries);
            checkTrailingBytesAreRejected(registries);
            try {
                probeStatus(host, port);
                new Scenario(host, port, layers).run();
                check("chunk: an untouched chunk had its light compared", flatLightChecked);
                if (onlineAddress != null && sessionUrl != null) {
                    probeOnline(onlineAddress, sessionUrl, layers);
                }
            } catch (Exception error) {
                // 官方解码器发现格式错误时会断开连接，这里记成一项失败，照常输出汇总。
                check("connection: no error while talking to the server (" + error + ")", false);
            }
        }

        long failed = CHECKS.values().stream().filter(passed -> !passed).count();
        CHECKS.forEach((name, passed) -> System.out.println("PROBE " + (passed ? "ok   " : "FAIL ") + name));
        System.out.println("PROBE RESULT " + (CHECKS.size() - failed) + "/" + CHECKS.size() + " checks passed");
        System.exit(failed == 0 ? 0 : 1);
    }

    private static void startWatchdog() {
        Thread watchdog = new Thread(() -> {
            try {
                Thread.sleep(WATCHDOG_MILLIS);
            } catch (InterruptedException interrupted) {
                return;
            }
            System.out.println("PROBE FAIL the probe was still running after " + WATCHDOG_MILLIS + " ms");
            Runtime.getRuntime().halt(1);
        }, "probe-watchdog");
        watchdog.setDaemon(true);
        watchdog.start();
    }

    /** 和 WorldLoader.load 的前半段相同，得到官方的注册表和标签。 */
    private static LayeredRegistryAccess<RegistryLayer> loadRegistries(CloseableResourceManager resources) {
        LayeredRegistryAccess<RegistryLayer> initial = RegistryLayer.createRegistryAccess();
        List<Registry.PendingTags<?>> staticTags =
                TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
        RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
        List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
        RegistryAccess.Frozen world = RegistryDataLoader
                .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                .join();
        staticTags.forEach(Registry.PendingTags::apply);
        return initial.replaceFrom(RegistryLayer.WORLD, world);
    }

    /** 确认多余字节真的抓得到：官方解码器要拒绝 block_changed_ack 后面多一个字节的包。 */
    private static void checkTrailingBytesAreRejected(RegistryAccess.Frozen registries) {
        ProtocolInfo<ClientGamePacketListener> protocol =
                GameProtocols.CLIENTBOUND_TEMPLATE.bind(RegistryFriendlyByteBuf.decorator(registries));
        EmbeddedChannel channel = new EmbeddedChannel(new PacketDecoder<>(protocol));
        byte[] packetId = {4};
        byte[] sequence = {1};
        byte[] extra = {0};
        boolean rejected = false;
        try {
            channel.writeInbound(Unpooled.wrappedBuffer(packetId, sequence, extra));
        } catch (Exception error) {
            rejected = String.valueOf(error).contains("larger than I expected");
        }
        check("decode: the official decoder rejects trailing bytes", rejected);
    }

    private static void probeStatus(String host, int port) throws IOException {
        CountDownLatch finished = new CountDownLatch(1);
        try (Bridge bridge = new Bridge(host, port)) {
            Connection connection = bridge.connection;
            connection.initiateServerboundStatusConnection(host, port, new ClientStatusPacketListener() {
                @Override
                public void handleStatusResponse(ClientboundStatusResponsePacket packet) {
                    ServerStatus status = packet.status();
                    statusMotd = status.description().getString();
                    int protocol = SharedConstants.getCurrentVersion().protocolVersion();
                    check("status: protocol matches the official client",
                            status.version().map(version -> version.protocol() == protocol).orElse(false));
                    check("status: player counts are present", status.players().isPresent());
                    connection.send(new ServerboundPingRequestPacket(PING_VALUE));
                }

                @Override
                public void handlePongResponse(ClientboundPongResponsePacket packet) {
                    check("status: pong echoes the ping", packet.time() == PING_VALUE);
                    finished.countDown();
                }

                @Override
                public void onDisconnect(DisconnectionDetails details) {
                    finished.countDown();
                }

                @Override
                public boolean isAcceptingMessages() {
                    return connection.isConnected();
                }
            });
            connection.send(ServerboundStatusRequestPacket.INSTANCE);
            bridge.pumpUntil(finished, 10_000);
        }
    }

    /**
     * 开了正版验证的那一段：这名玩家连另一个服务端，走完官方客户端的加密登录流程。
     *
     * <p>假 session server 由 {@code mc-bamboo-vanilla probe} 启动。客户端先把自己算出的
     * serverId 哈希报给它，服务端随后拿同一个哈希来问才拿得到档案，所以两边的算法必须一致。
     */
    private static void probeOnline(
            String address, String sessionUrl, LayeredRegistryAccess<RegistryLayer> layers) throws IOException {
        int colon = address.lastIndexOf(':');
        String host = address.substring(0, colon);
        int port = Integer.parseInt(address.substring(colon + 1));
        Join sakura = new Join(host, port, layers, ONLINE_PLAYER, HumanoidArm.RIGHT, false, sessionUrl);
        try {
            sakura.start();
            long deadline = System.currentTimeMillis() + JOIN_TIMEOUT_MILLIS;
            while (!sakura.onlineJoinDone() && !sakura.closed && System.currentTimeMillis() < deadline) {
                sakura.pump();
            }
            check("online: " + ONLINE_PLAYER + " joined through the encrypted login", sakura.onlineJoinDone());
            sakura.checkDigestTheServerAsked();
            sakura.finishChecks();
        } finally {
            sakura.close();
        }
        probeSecureChat(host, port, layers, sessionUrl);
    }

    /**
     * 两名正版玩家互发签名消息。接收方用官方 {@code SignedMessageValidator} 验过才算通过。
     * 改过一个字节的签名必须被拒绝，而且下一句也会因为链断了被拒绝。
     *
     * <p>Two online players exchange signed messages. The receiver accepts one only when the official
     * {@code SignedMessageValidator} does. A signature with one flipped byte is rejected, and the
     * next message is rejected because the chain is broken.
     */
    private static void probeSecureChat(
            String host, int port, LayeredRegistryAccess<RegistryLayer> layers, String sessionUrl) throws IOException {
        Join momo = new Join(host, port, layers, "Momo", HumanoidArm.RIGHT, false, sessionUrl);
        Join nori = new Join(host, port, layers, "Nori", HumanoidArm.LEFT, false, sessionUrl);
        try {
            momo.start();
            waitOnline(momo);
            nori.start();
            waitOnline(nori);
            momo.installChatSession(sessionUrl);
            nori.installChatSession(sessionUrl);
            waitUntil(momo, "secure: Momo sees Nori's chat session", () -> momo.hasPeerSession(nori.uuid));
            waitUntil(nori, "secure: Nori sees Momo's chat session", () -> nori.hasPeerSession(momo.uuid));

            momo.sendSignedChat("signed hello");
            waitUntil(nori, "secure: Nori's client verified Momo's chat", () -> nori.verifiedSigned("signed hello"));
            waitUntil(momo, "secure: Momo's client verified its own chat", () -> momo.verifiedSigned("signed hello"));

            int noriBefore = nori.verifiedCount();
            momo.sendTamperedChat("tampered");
            waitUntil(momo, "secure: a tampered signature is rejected",
                    () -> momo.sawTranslation("chat.disabled.invalid_signature"));
            pumpBoth(momo, nori, 400);
            check("secure: the tampered message was not delivered", nori.verifiedCount() == noriBefore);

            momo.sendSignedChat("after the break");
            waitUntil(momo, "secure: the next message is rejected because the chain broke",
                    () -> momo.sawTranslation("chat.disabled.chain_broken"));
            pumpBoth(momo, nori, 400);
            check("secure: a broken chain is not delivered", !nori.verifiedSigned("after the break"));

            nori.sendSignedEmote("waves");
            waitUntil(momo, "secure: Momo's client verified the signed /me", () -> momo.verifiedSigned("waves"));
        } finally {
            momo.close();
            nori.close();
        }
    }

    private static void waitOnline(Join join) throws IOException {
        long deadline = System.currentTimeMillis() + JOIN_TIMEOUT_MILLIS;
        while (!join.onlineJoinDone() && !join.closed && System.currentTimeMillis() < deadline) {
            join.pump();
        }
        check("secure: " + join.player + " joined", join.onlineJoinDone());
    }

    private static void waitUntil(Join join, String what, BooleanSupplier ready) throws IOException {
        long deadline = System.currentTimeMillis() + 10_000;
        while (!ready.getAsBoolean() && !join.closed && System.currentTimeMillis() < deadline) {
            join.pump();
        }
        check(what, ready.getAsBoolean());
    }

    private static void pumpBoth(Join first, Join second, long millis) throws IOException {
        long deadline = System.currentTimeMillis() + millis;
        while (System.currentTimeMillis() < deadline) {
            first.pump();
            second.pump();
        }
    }

    /** 问一次假 session server，回复体当成 UTF-8 文本。 */
    private static String httpGet(String url) throws IOException {
        try (InputStream body = URI.create(url).toURL().openStream()) {
            return new String(body.readAllBytes(), StandardCharsets.UTF_8).trim();
        }
    }

    private static boolean near(Vec3 first, Vec3 second) {
        return Math.abs(first.x - second.x) <= POSITION_TOLERANCE
                && Math.abs(first.y - second.y) <= POSITION_TOLERANCE
                && Math.abs(first.z - second.z) <= POSITION_TOLERANCE;
    }

    /**
     * 从 `from` 之后收到的方块音效。自然生成的生物会发自己的环境音，
     * 这里只数 `SoundSource.BLOCKS` 的包。
     *
     * Block sounds received after `from`. Naturally spawned mobs emit their own
     * ambient sounds, so only the `SoundSource.BLOCKS` packets are counted.
     */
    private static List<ClientboundSoundPacket> blockSoundsSince(Join join, int from) {
        return join.sounds.subList(from, join.sounds.size()).stream()
                .filter(sound -> sound.getSource() == SoundSource.BLOCKS)
                .toList();
    }

    /** 告示牌一面第 `line` 行，`front_text`/`back_text` 里 `messages` 的字符串。 */
    private static String signLine(CompoundTag tag, String side, int line) {
        if (tag == null) {
            return null;
        }
        return tag.getCompound(side)
                .flatMap(text -> text.getList("messages"))
                .filter(messages -> messages.size() > line)
                .flatMap(messages -> messages.getString(line))
                .orElse(null);
    }

    /**
     * `join` 从第 `from` 条起收到的、属于实体 `entity` 的第一个实体事件；还没有就是 null。
     *
     * The first entity event `join` received from index `from` on that belongs to
     * `entity`, or null if none has arrived yet.
     */
    private static Byte entityEventFrom(Join join, int from, int entity) {
        // 网络线程先后追加两张表，读的时候以较短的那张为准。
        // The network thread appends to both lists in turn; read up to the shorter one.
        int size = Math.min(join.entityEvents.size(), join.entityEventSources.size());
        for (int i = from; i < size; i++) {
            if (join.entityEventSources.get(i) == entity) {
                return join.entityEvents.get(i);
            }
        }
        return null;
    }

    /** 官方的包不公开这个字段，客户端要靠 Level 才取得到实体。 */
    private static int privateInt(Object packet, Class<?> owner, String name) {
        try {
            Field field = owner.getDeclaredField(name);
            field.setAccessible(true);
            return field.getInt(packet);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    /** 和客户端 `ClientPacketListener` 一样，把命令包还原成 Brigadier 节点。
     *
     * <p>Rebuild the command packet into Brigadier nodes the same way `ClientPacketListener` does.
     */
    private static ClientboundCommandsPacket.NodeBuilder<Object> commandNodes() {
        return new ClientboundCommandsPacket.NodeBuilder<>() {
            @Override
            public ArgumentBuilder<Object, ?> createLiteral(String id) {
                return LiteralArgumentBuilder.literal(id);
            }

            @Override
            public ArgumentBuilder<Object, ?> createArgument(
                    String id, ArgumentType<?> argumentType, Identifier suggestionId) {
                RequiredArgumentBuilder<Object, ?> builder = RequiredArgumentBuilder.argument(id, argumentType);
                if (Identifier.withDefaultNamespace("ask_server").equals(suggestionId)) {
                    builder.suggests((context, suggestions) -> suggestions.buildFuture());
                }
                return builder;
            }

            @Override
            public ArgumentBuilder<Object, ?> configure(
                    ArgumentBuilder<Object, ?> builder, boolean executable, boolean restricted) {
                if (executable) {
                    builder.executes(context -> 0);
                }
                return builder;
            }
        };
    }

    /** 一步超时了，这一段剩下的步骤没法做。 */
    private static final class StepFailed extends RuntimeException {
        StepFailed(String step) {
            super(step);
        }
    }

    @FunctionalInterface
    private interface Steps {
        void run() throws IOException;
    }

    /** 多名玩家的脚本：所有客户端在一个线程里轮流转发字节，这样脚本可以按顺序写。 */
    private static final class Scenario {
        private final String host;
        private final int port;
        private final LayeredRegistryAccess<RegistryLayer> layers;
        private final List<Join> clients = new ArrayList<>();

        Scenario(String host, int port, LayeredRegistryAccess<RegistryLayer> layers) {
            this.host = host;
            this.port = port;
            this.layers = layers;
        }

        void run() throws IOException {
            if ("1".equals(System.getenv("BAMBOO_PROBE_REQUIRED_PACK"))) {
                Join declining = connect(DECLINING_PLAYER, HumanoidArm.RIGHT, false);
                declining.expectShutdown();
                try {
                    await("configuration: declining the required pack closes the connection", JOIN_TIMEOUT_MILLIS,
                            () -> declining.disconnected && declining.closed);
                    check("configuration: required pack disconnect reason", declining.requiredPackDisconnect);
                } finally {
                    clients.remove(declining);
                    declining.close();
                }
            }
            Join kitten = connect(PLAYER, HumanoidArm.LEFT, true);
            section("first player", () -> {
                await("join: " + PLAYER + " got the spawn chunks and walked", JOIN_TIMEOUT_MILLIS, kitten::walkDone);
                check("tick: join synchronizes rate and remaining steps",
                        kitten.tickState != null && !kitten.tickState.isFrozen()
                                && kitten.tickState.tickRate() == 20.0F && kitten.tickSteps == 0);
            });

            Join mochi = connect(SECOND_PLAYER, HumanoidArm.RIGHT, false);
            section("second player", () -> {
                await("join: " + SECOND_PLAYER + " got the spawn chunks", JOIN_TIMEOUT_MILLIS, mochi::spawnChunksDone);
                checkJoinMessages(kitten, mochi);
            });
            section("pairing", () -> {
                checkPairing(kitten, mochi);
                checkPairing(mochi, kitten);
            });
            String properties = System.getenv("BAMBOO_PROBE_PROPERTIES");
            if (properties != null) {
                section("view distance", () -> viewDistance(kitten, mochi, properties));
            }
            for (Join[] pair : List.of(new Join[] {kitten, mochi}, new Join[] {mochi, kitten})) {
                Join actor = pair[0];
                Join observer = pair[1];
                String names = " (" + actor.player + " seen by " + observer.player + ")";
                section("movement" + names, () -> movement(actor, observer));
                section("metadata" + names, () -> metadata(actor, observer));
                section("swing" + names, () -> swing(actor, observer));
                section("equipment" + names, () -> equipment(actor, observer));
                section("blocks" + names, () -> blocks(actor, observer));
                section("placement" + names, () -> placement(actor, observer));
                section("sounds" + names, () -> sounds(actor, observer));
                section("pistons" + names, () -> pistons(actor, observer));
                section("signs" + names, () -> signs(actor, observer));
                section("inventory" + names, () -> inventory(actor, observer));
                section("ground item" + names, () -> groundItem(actor, observer));
                section("components" + names, () -> components(actor, observer));
                section("chat" + names, () -> chat(actor, observer));
            }

            // 放在所有 `chat` 的 `REQUEST_STATS` 之后：官方 `FireworkRocketItem.use`
            // 会记 `ITEM_USED.FIREWORK_ROCKET`，若放在前面会让「统计为空」的断言
            // 读到这项统计。单独成段，滑翔右键后其它客户端收到带附着 id 的元数据。
            section("firework boost", () -> fireworkBoost(kitten, mochi));
            section("elytra ground start", () -> elytraGroundStart(kitten, mochi));
            section("shield raise", () -> shieldRaise(kitten, mochi));
            section("splash potion", () -> splashPotion(kitten, mochi));
            // 放在 `chat` 的 `REQUEST_STATS` 之后：吹山羊角记 `ITEM_USED.GOAT_HORN`。
            // After the `REQUEST_STATS` of `chat`: tooting awards `ITEM_USED.GOAT_HORN`.
            section("goat horn", () -> goatHorn(kitten, mochi));
            section("tool durability", () -> toolDurability(kitten, mochi));
            section(MINING_EXPERIENCE, () -> miningExperience(kitten));
            section("world entities", () -> worldEntities(kitten, mochi));
            section("attached destroy", () -> attachedDestroy(kitten, mochi));
            section("books", () -> books(kitten));
            section("containers", () -> containers(kitten, mochi));
            section("crafting", () -> crafting(kitten));
            section("loom", () -> loom(kitten));
            section("enchantment", () -> enchantment(kitten));
            section("spectator crafting", () -> spectatorCrafting(kitten));

            Join late = connect(LATE_PLAYER, HumanoidArm.RIGHT, false);
            section("late joiner", () -> {
                await("join: " + LATE_PLAYER + " got the spawn chunks", JOIN_TIMEOUT_MILLIS, late::spawnChunksDone);
                checkEditedChunks(kitten, mochi, late);
                parkObserver(late, kitten, 0, -4);
            });
            section("commands", () -> commands(kitten, mochi, late));
            section("pushed player", () -> pushedPlayer(kitten, mochi));
            section("structure editor", () -> structureEditor(kitten));
            section("gamerules", () -> gamerules(kitten));
            section("leaving", () -> leaving(kitten, mochi, late));
            // 放在离开之后：远处传送会让对方先删一次实体，离开那一段按事件第一次出现的位置比先后。
            // After leaving: a far teleport makes the other side drop the entity once, and the
            // leaving section compares the first occurrence of each event.
            section("dialogs", () -> dialogs(kitten));
            section("locator bar", () -> locatorBar(kitten, late));
            section("world border", () -> worldBorder(kitten, late));
            section("dimension change", () -> dimensionChange(kitten, late));
            section("nether portal", () -> netherPortal(kitten));
            // 龙在末地门之前：末地门一段在 (102, 49, 0) 放的末地传送门方块会让龙战第一次扫描当成
            // 「龙已经被打死过」，不再生龙（官方也是这样）。
            // The dragon goes before the end portal: the end portal block that section
            // places at (102, 49, 0) makes the fight's first scan think the dragon was
            // already killed, so no dragon would spawn (vanilla does the same).
            section("ender dragon", () -> enderDragon(kitten));
            section("end portal", () -> endPortal(kitten));
            section("end gateway", () -> endGateway(kitten));

            section("difficulty buttons", () -> difficultyButtons(kitten, late));
            section("styled sign", () -> styledSign(kitten));
            section("entity teleport", () -> teleportEntity(kitten));
            section("debug subscriptions", () -> debugSubscriptions(kitten, late));
            section("game test", () -> gameTest(kitten, late));

            section("long running", () -> {
                await("play: keep-alives and the latency broadcast arrived", JOIN_TIMEOUT_MILLIS, kitten::longRunningDone);
                await("play: another client received the latency update", JOIN_TIMEOUT_MILLIS,
                        () -> late.latencyUpdated);
            });

            // 崩溃测试的标记方块：探针的全部检查跑完之后放，避免影响任何断言，
            // 也不在探针自己清方块的列表里。等官方客户端收到 change 包再退出。
            if (markerCommand != null) {
                // 用主脚本里已经在 ops.json 的 OP 玩家，不额外加一个没权限的连接。
                Join marker = clients.get(0);
                // 让主脚本放过的方块先被刷到盘上，再放标记方块。
                // 等方块变化包到达后，用第二道 save-all flush 把标记也写下去：
                // 崩溃测试要检查「kill -9 之前改的那一格」，而不是等 D6 冷却。
                marker.send(new ServerboundChatCommandPacket("save-all flush"));
                // `commands.save.saving` 只发给发起者一次；`Saved the game` 会
                // 作为管理员广播再发一次，不能用它数「第几次」。
                await("marker: the first save-all flush finished",
                        () -> marker.systemTexts().stream()
                                .filter(text -> text.contains("Saving the game"))
                                .count() >= 1);
                marker.send(new ServerboundChatCommandPacket(markerCommand));
                await("marker: the block is placed on the running server",
                        () -> {
                            BlockState state = marker.blocks.get(markerPos);
                            return state != null && net.minecraft.core.registries.BuiltInRegistries.BLOCK
                                    .getKey(state.getBlock()).toString().equals(markerBlock);
                        });
                pumpFor(SETTLE_MILLIS * 4);
                marker.send(new ServerboundChatCommandPacket("save-all flush"));
                await("marker: the second save-all flush finished",
                        () -> marker.systemTexts().stream()
                                .filter(text -> text.contains("Saving the game"))
                                .count() >= 2);
                // 两道栅栏都处理完再断开：让 IO 线程把第二道 save-all 的写落盘。
                pumpFor(SETTLE_MILLIS * 20);
            }
            for (Join client : clients) {
                client.finishChecks();
            }
            check("entity: experience orbs only appear when a client saw a mob die",
                    experienceOrbsSeen == 0 || mobDeathsSeen > 0,
                    () -> experienceOrbsSeen + " orb spawns, " + mobDeathsSeen + " mob deaths");
            // 收尾：让管理员 Kitten 执行 /stop，照官方 StopCommand 发
            // commands.stop.stopping，服务端走关服流程并存盘；tools/probe.sh 随后
            // 等进程自己退出，再检查世界目录。只有 BAMBOO_PROBE_STOP=1 才做：
            // 崩溃测试要 kill -9 一个还在跑的服务端，不能先正常关服。
            // Wrap-up: the operator Kitten runs /stop (official StopCommand sends
            // commands.stop.stopping) so the server shuts down and saves; tools/probe.sh
            // then waits for the process to exit and verifies the world dir. Gated on
            // BAMBOO_PROBE_STOP=1: the crash test needs kill -9 to hit a running server.
            if ("1".equals(System.getenv("BAMBOO_PROBE_STOP"))) {
                for (Join client : clients) {
                    client.expectShutdown();
                }
                kitten.send(new ServerboundChatCommandPacket("stop"));
                check("stop: the server acknowledges /stop with commands.stop.stopping",
                        stopAcknowledged(kitten));
            }
            for (Join client : clients) {
                client.close();
            }
        }

        /**
         * 只泵管理员，等 /stop 的 commands.stop.stopping 回执；其他客户端会被关服断开，
         * 不泵它们，免得把「连接被断开」记成失败。
         *
         * <p>Pump only the operator for the commands.stop.stopping acknowledgement; the
         * other clients are disconnected by the shutdown, so leave them unpumped.
         */
        private boolean stopAcknowledged(Join admin) {
            long deadline = System.currentTimeMillis() + STEP_TIMEOUT_MILLIS;
            while (System.currentTimeMillis() < deadline) {
                try {
                    admin.pump();
                } catch (IOException closedByShutdown) {
                    break;
                }
                if (admin.systemTexts().stream()
                        .anyMatch(text -> text.contains("Stopping the server"))) {
                    return true;
                }
            }
            return false;
        }

        private Join connect(String name, HumanoidArm arm, boolean walks) throws IOException {
            Join client = new Join(host, port, layers, name, arm, walks);
            clients.add(client);
            client.start();
            return client;
        }

        /** 一段脚本。超时的步骤已经记成失败，这里只说明后面的步骤跳过了。 */
        private void section(String name, Steps steps) throws IOException {
            currentSection = name;
            try {
                steps.run();
            } catch (StepFailed failed) {
                System.out.println("PROBE stopped section \"" + name + "\" at: " + failed.getMessage());
                check("section: " + name + " ran to the end", false);
            }
        }

        private void pumpAll() throws IOException {
            for (Join client : clients) {
                client.pump();
            }
        }

        /**
         * 泵到墙钟过了 {@code millis}，并且每个在玩的客户端都又走完了 {@code millis / TICK_MILLIS} 次
         * tick 栅栏往返。机器很忙、服务端一刻跑很久时，等的是服务端的 tick，不是墙钟：
         * 前面发的包一定已经处理过，它引起的包也已经到了。
         *
         * Pump until {@code millis} of wall-clock time have passed and every client in play has
         * finished {@code millis / TICK_MILLIS} more tick-barrier round trips. On a busy machine with
         * slow server ticks this waits for server ticks, not the wall clock: earlier packets have
         * been handled and the packets they caused have arrived.
         */
        private void pumpFor(long millis) throws IOException {
            int ticks = (int) Math.max(1, millis / TICK_MILLIS);
            long start = System.currentTimeMillis();
            long deadline = start + millis;
            long stalled = start + stalledAfter(millis);
            Map<Join, Integer> targets = new IdentityHashMap<>();
            while (true) {
                pumpAll();
                boolean ticked = true;
                for (Join client : clients) {
                    if (!client.canSync()) {
                        continue;
                    }
                    int target = targets.computeIfAbsent(client, key -> key.syncsSent() + ticks);
                    if (client.syncsAnswered() < target) {
                        ticked = false;
                        client.syncIfIdle();
                    }
                }
                long now = System.currentTimeMillis();
                if (now >= deadline && ticked || now >= stalled) {
                    return;
                }
            }
        }

        private void await(String what, BooleanSupplier condition) throws IOException {
            await(what, STEP_TIMEOUT_MILLIS, condition);
        }

        /**
         * 等条件成立。墙钟过了时限、服务端也跑过了同样多的 tick 还不成立，才记一项失败，
         * 跳过这一段剩下的步骤。
         *
         * Wait for the condition. Only when the time limit has passed on the wall clock and the
         * server has also run as many ticks is it a failure, which skips the rest of the section.
         */
        private void await(String what, long timeoutMillis, BooleanSupplier condition) throws IOException {
            await(what, timeoutMillis, condition, null);
        }

        /**
         * 同上，到时还不成立时把 {@code scene} 描述的现场打出来。
         *
         * The same, printing the scene described by {@code scene} when the wait runs out.
         */
        private void await(String what, long timeoutMillis, BooleanSupplier condition, Supplier<String> scene)
                throws IOException {
            TickWait wait = new TickWait(timeoutMillis);
            while (!condition.getAsBoolean()) {
                if (wait.expired()) {
                    check(what, false, scene);
                    throw new StepFailed(what);
                }
                pumpAll();
            }
            check(what, true);
        }

        /**
         * 一段等待的时限：墙钟过了 {@code millis}，并且一名在玩的客户端又走完了
         * {@code millis / TICK_MILLIS} 次 tick 栅栏往返，才算到时。还没有在玩的客户端时只看墙钟。
         *
         * A wait's time limit: it is up once {@code millis} of wall-clock time have passed and one
         * client in play has finished {@code millis / TICK_MILLIS} more tick-barrier round trips.
         * Before any client is in play only the wall clock counts.
         */
        private final class TickWait {
            private final int ticks;
            private final long deadline;
            private final long stalled;
            private Join clock;
            private int target;

            TickWait(long millis) {
                long start = System.currentTimeMillis();
                ticks = (int) Math.max(1, millis / TICK_MILLIS);
                deadline = start + millis;
                stalled = start + stalledAfter(millis);
            }

            /** 到时返回 true；没到时顺手保持一个栅栏请求在路上。调用方负责泵。 */
            boolean expired() throws IOException {
                long now = System.currentTimeMillis();
                if (now >= stalled) {
                    return true;
                }
                if (clock == null || !clock.canSync()) {
                    clock = clients.stream().filter(Join::canSync).findFirst().orElse(null);
                    if (clock != null) {
                        target = clock.syncsSent() + ticks;
                    }
                }
                boolean ticked = clock == null || clock.syncsAnswered() >= target;
                if (!ticked) {
                    clock.syncIfIdle();
                }
                return now >= deadline && ticked;
            }
        }

        /** 服务端一直不回时，墙钟等多久才放弃。 */
        private static long stalledAfter(long millis) {
            return Math.max(millis * STALLED_SERVER_FACTOR, STALLED_SERVER_MIN_MILLIS);
        }

        private void checkJoinMessages(Join first, Join second) throws IOException {
            String expected = second.player + " joined the game";
            await("chat: " + first.player + " sees the join message", () -> first.systemTexts().contains(expected));
            check("chat: the join message is yellow",
                    first.systemMessages.stream()
                            .filter(message -> message.content().getString().equals(expected))
                            .allMatch(message -> isColored(message.content(), ChatFormatting.YELLOW)));
            check("chat: the join message is not an overlay",
                    first.systemMessages.stream().noneMatch(ClientboundSystemChatPacket::overlay));
            check("chat: the tab entry comes before the join message",
                    first.eventIndex("tab+ " + second.player) < first.eventIndex("system " + expected));
            await("tab: " + first.player + " lists " + second.player, () -> first.tab.containsKey(second.uuid));
            await("tab: " + second.player + " lists " + first.player, () -> second.tab.containsKey(first.uuid));
            check("chat: a new player does not see its own join message",
                    !second.systemTexts().contains(expected));
        }

        private void checkPairing(Join observer, Join target) throws IOException {
            String names = observer.player + " sees " + target.player;
            await("entity: " + names, () -> observer.remotes.containsKey(target.entityId));
            Remote remote = observer.remotes.get(target.entityId);
            check("entity: uuid matches the tab entry", remote.uuid.equals(target.uuid));
            check("entity: " + names + " at the real position", near(remote.position, target.position));
            check("entity: " + names + " after its tab entry",
                    observer.eventIndex("tab+ " + target.player) < observer.eventIndex("add " + target.entityId));
        }

        private static boolean isColored(Component component, ChatFormatting color) {
            return TextColor.fromLegacyFormat(color).equals(component.getStyle().getColor());
        }

        /**
         * 走一段服务端按「这一 tick 的起点」计量也会接受的路。一步 4 格，两步落在同一个 tick 里仍低于 100。
         *
         * Walk a path the server accepts when it measures from the start of the tick. A 4-block step stays
         * under the 100 limit even if two steps land in the same tick.
         */
        private void moveClose(Join actor, Vec3 target, boolean onGround) throws IOException {
            // 地面上有这一轮放下的方块。先升到它们上面，水平过去，再落下来。
            //
            // This section's blocks sit on the ground. Climb above them, cross, then drop.
            double cruise = Math.max(Math.max(actor.position.y, target.y), -10.0);
            stepTowards(actor, new Vec3(actor.position.x, cruise, actor.position.z));
            stepTowards(actor, new Vec3(target.x, cruise, target.z));
            stepTowards(actor, target);
            if (actor.position.distanceToSqr(target) <= 16.0) {
                actor.moveTo(target, onGround);
                pumpFor(TICK_MILLIS * 2);
            }
        }

        private void stepTowards(Join actor, Vec3 target) throws IOException {
            final double maxStep = 4.0;
            for (int guard = 0; guard < 32 && actor.position.distanceToSqr(target) > maxStep * maxStep; guard += 1) {
                Vec3 before = actor.position;
                Vec3 delta = target.subtract(before);
                double length = Math.sqrt(before.distanceToSqr(target));
                actor.moveTo(before.add(delta.scale(maxStep / length)), false);
                pumpFor(TICK_MILLIS * 2);
                if (actor.position.distanceToSqr(target) > before.distanceToSqr(target) - 1.0) {
                    return;
                }
            }
        }

        private void walkAndWait(Join actor, Join observer, double deltaZ) throws IOException {
            Vec3 start = actor.position;
            for (int step = 1; step <= WALK_STEPS; step += 1) {
                actor.moveTo(start.add(0.0, 0.0, deltaZ * step), true);
                pumpFor(TICK_MILLIS);
            }
            Vec3 end = actor.position;
            await("movement: " + observer.player + " tracks " + actor.player + " to the real position",
                    () -> near(observer.remote(actor).position, end));
        }

        private void movement(Join actor, Join observer) throws IOException {
            // 先让服务端知道这名玩家站在地上，之后 onGround 不再变。
            actor.moveTo(actor.position, true);
            await("movement: " + actor.player + " stands on the ground",
                    () -> observer.remote(actor).onGround);
            Remote remote = observer.remote(actor);

            int syncs = remote.syncs;
            int moves = remote.moves;
            walkAndWait(actor, observer, WALK_STEP);
            check("movement: walking uses deltas", remote.moves - moves >= 5);
            check("movement: walking needs no full sync", remote.syncs == syncs);
            check("movement: walking keeps onGround", remote.onGround);

            actor.send(new ServerboundMovePlayerPacket.Rot(90.0f, -45.0f, true, false));
            await("movement: " + observer.player + " sees the rotation",
                    () -> remote.yRot == 90.0f && remote.xRot == -45.0f);
            await("movement: " + observer.player + " sees the head yaw", () -> remote.yHeadRot == 90.0f);
            actor.send(new ServerboundMovePlayerPacket.Rot(0.0f, 0.0f, true, false));
            await("movement: rotation goes back to zero", () -> remote.yRot == 0.0f && remote.yHeadRot == 0.0f);

            Vec3 ground = actor.position;
            int beforeJump = remote.syncs;
            actor.moveTo(ground.add(0.0, 1.25, 0.0), false);
            await("movement: jumping is a full sync", () -> remote.syncs > beforeJump);
            check("movement: the sync has the jump position", near(remote.position, actor.position));
            check("movement: the sync says the player is in the air", !remote.onGround);

            int beforeLanding = remote.syncs;
            actor.moveTo(ground, true);
            await("movement: landing is a full sync", () -> remote.syncs > beforeLanding);
            check("movement: the sync has the landing position", near(remote.position, ground));
            check("movement: the sync says the player landed", remote.onGround);

            int beforeTeleport = remote.syncs;
            Vec3 far = ground.add(10.0, 0.0, 0.0);
            actor.moveTo(far, true);
            await("movement: a move too big for a delta is a full sync", () -> remote.syncs > beforeTeleport);
            check("movement: the big move ends at the real position", near(remote.position, far));
            actor.moveTo(ground, true);
            await("movement: and back", () -> near(remote.position, ground));

            Vec3 home = ground;
            BlockPos wall = BlockPos.containing(home).offset(1, 0, 0);
            placeStone(actor, wall);
            int beforeWall = actor.pullbacks;
            actor.moveTo(actor.position.add(0.0, 0.0, 0.4), true);
            pumpFor(SETTLE_MILLIS);
            check("movement: walking beside a block is not pulled back", actor.pullbacks == beforeWall);

            Vec3 onGround = actor.position;
            int beforeSolid = actor.pullbacks;
            actor.expectPullback = true;
            actor.moveTo(onGround.add(0.0, -0.2, 0.0), true);
            await("movement: moving into a solid block is pulled back", () -> actor.pullbacks > beforeSolid);
            check("movement: the solid block does not disconnect", !actor.disconnected);
            check("movement: the solid-block pull-back stays put", near(actor.position, onGround));

            BlockPos stepGround = BlockPos.containing(actor.position).offset(0, -1, 1);
            placeSlab(actor, stepGround);
            Vec3 ontoStep = new Vec3(stepGround.getX() + 0.5, stepGround.getY() + 1.5, stepGround.getZ() + 0.5);
            int beforeStep = actor.pullbacks;
            actor.moveTo(ontoStep, true);
            pumpFor(SETTLE_MILLIS);
            check("movement: stepping onto a slab is not pulled back", actor.pullbacks == beforeStep);

            landingParticles(actor, observer, ontoStep);

            Vec3 high = actor.position.add(0.0, 4.0, 0.0);
            int beforeFall = actor.pullbacks;
            actor.moveTo(high, false);
            actor.moveTo(actor.position.add(0.0, -3.0, 0.0), false);
            pumpFor(SETTLE_MILLIS);
            check("movement: a short fall is not pulled back", actor.pullbacks == beforeFall);

            Vec3 beforeLeap = actor.position;
            int beforeLeapBack = actor.pullbacks;
            actor.expectPullback = true;
            actor.moveTo(beforeLeap.add(100.0, 0.0, 0.0), true);
            await("movement: a 100 block move is pulled back", () -> actor.pullbacks > beforeLeapBack);
            check("movement: the pull-back stays at the old position", near(actor.position, beforeLeap));
            check("movement: a pull-back does not disconnect", !actor.disconnected);

            // 拆掉探测放的方块，再走回原来的落点。后面的方块测试仍然对着草方块。
            //
            // Remove the blocks this section placed, then walk back. Later block tests still expect grass.
            clearPlaced(actor, wall);
            clearPlaced(actor, stepGround.above());
            int beforeHome = actor.pullbacks;
            actor.moveTo(home, true);
            pumpFor(SETTLE_MILLIS);
            check("movement: returning home is not pulled back", actor.pullbacks == beforeHome);
        }

        /** 落在单层台阶上，两名客户端都应收到台阶状态和这些下落距离对应的粒子。 */
        private void landingParticles(Join actor, Join observer, Vec3 ground) throws IOException {
            Remote remote = observer.remote(actor);
            Vec3 high = ground.add(0.0, 8.0, 0.0);
            actor.moveTo(high, false);
            await("landing particles: the player is eight blocks above the slab",
                    () -> near(remote.position, high));
            Vec3 approach = ground.add(0.0, 1.0, 0.0);
            actor.moveTo(approach, false);
            await("landing particles: seven blocks of fall distance were reported",
                    () -> near(remote.position, approach));
            int beforeActor = actor.particles.size();
            int beforeObserver = observer.particles.size();
            actor.moveTo(ground, true);
            await("landing particles: the falling player receives the exact slab particles",
                    () -> sawSlabLanding(actor, beforeActor, ground));
            await("landing particles: the observer receives the exact slab particles",
                    () -> sawSlabLanding(observer, beforeObserver, ground));
        }

        private static boolean sawSlabLanding(Join join, int from, Vec3 ground) {
            return join.particles.subList(from, join.particles.size()).stream().anyMatch(packet ->
                    packet.particle() instanceof BlockParticleOption block
                            && block.getType() == ParticleTypes.BLOCK
                            && block.getState() == Blocks.STONE_SLAB.defaultBlockState()
                            && packet.x() == ground.x && packet.y() == ground.y && packet.z() == ground.z
                            && packet.count() == 70
                            && !packet.overrideLimiter() && !packet.alwaysShow()
                            && packet.xDist() == 0.0F && packet.yDist() == 0.0F && packet.zDist() == 0.0F
                            && packet.xMaxSpeed() == 0.15F && packet.yMaxSpeed() == 0.15F
                            && packet.zMaxSpeed() == 0.15F
                            && packet.randomizationType() == ClientboundLevelParticlesPacket.RandomizationType.DEFAULT);
        }

        private void clearPlaced(Join actor, BlockPos at) throws IOException {
            int sequence = actor.nextSequence();
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.START_DESTROY_BLOCK, at, Direction.UP, sequence));
            await("movement: the placed block is gone", () -> {
                BlockState state = actor.blocks.get(at);
                return state != null && state.isAir();
            });
        }

        private void placeStone(Join actor, BlockPos at) throws IOException {
            BlockPos ground = at.below();
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, new ItemStack(Items.STONE)));
            actor.send(new ServerboundSetCarriedItemPacket(0));
            int sequence = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(ground, 1.0), Direction.UP, ground, false),
                    sequence));
            await("movement: the wall block is placed", () -> actor.blocks.get(at) != null && actor.blocks.get(at).is(Blocks.STONE));
        }

        private void placeSlab(Join actor, BlockPos ground) throws IOException {
            BlockPos at = ground.above();
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, new ItemStack(Items.STONE_SLAB)));
            actor.send(new ServerboundSetCarriedItemPacket(0));
            int sequence = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(ground, 1.0), Direction.UP, ground, false),
                    sequence));
            await("movement: the step is placed", () -> actor.blocks.get(at) != null && actor.blocks.get(at).is(Blocks.STONE_SLAB));
        }

        private static Object dataValue(Join viewer, Join target, int index) {
            return viewer.metadata.getOrDefault(target.entityId, Map.of()).get(index);
        }

        private void metadata(Join actor, Join observer) throws IOException {
            actor.send(new ServerboundPlayerInputPacket(new Input(false, false, false, false, false, true, false)));
            for (Join viewer : List.of(actor, observer)) {
                await("metadata: " + viewer.player + " sees " + actor.player + " sneak",
                        () -> Byte.valueOf(FLAG_SHIFT).equals(dataValue(viewer, actor, METADATA_SHARED_FLAGS))
                                && dataValue(viewer, actor, METADATA_POSE) == Pose.CROUCHING);
            }

            actor.send(new ServerboundPlayerInputPacket(Input.EMPTY));
            for (Join viewer : List.of(actor, observer)) {
                await("metadata: " + viewer.player + " sees " + actor.player + " stand up",
                        () -> Byte.valueOf((byte) 0).equals(dataValue(viewer, actor, METADATA_SHARED_FLAGS))
                                && dataValue(viewer, actor, METADATA_POSE) == Pose.STANDING);
            }

            actor.send(actor.playerCommand(ServerboundPlayerCommandPacket.Action.START_SPRINTING));
            await("metadata: " + observer.player + " sees " + actor.player + " sprint",
                    () -> Byte.valueOf(FLAG_SPRINTING).equals(dataValue(observer, actor, METADATA_SHARED_FLAGS)));
            actor.send(actor.playerCommand(ServerboundPlayerCommandPacket.Action.STOP_SPRINTING));
            await("metadata: " + observer.player + " sees " + actor.player + " stop sprinting",
                    () -> Byte.valueOf((byte) 0).equals(dataValue(observer, actor, METADATA_SHARED_FLAGS)));

            // 飞行时按潜行键是下降，只改 0 号的潜行位，姿势不变。
            Abilities flying = new Abilities();
            flying.flying = true;
            actor.send(new ServerboundPlayerAbilitiesPacket(flying));
            actor.send(new ServerboundPlayerInputPacket(new Input(false, false, false, false, false, true, false)));
            await("metadata: flying with shift only sets the flag",
                    () -> Byte.valueOf(FLAG_SHIFT).equals(dataValue(observer, actor, METADATA_SHARED_FLAGS)));
            check("metadata: flying with shift keeps the pose",
                    dataValue(observer, actor, METADATA_POSE) == Pose.STANDING);
            actor.send(new ServerboundPlayerInputPacket(Input.EMPTY));
            actor.send(new ServerboundPlayerAbilitiesPacket(new Abilities()));
            await("metadata: the flag clears again",
                    () -> Byte.valueOf((byte) 0).equals(dataValue(observer, actor, METADATA_SHARED_FLAGS)));

            // 滑翔被拒绝：0 号被强制标脏，本人和观察者都在下一个同步周期收到不带滑翔位的 0 号。
            // `stopFallFlying` 先设再清这一位，`packDirty` 不看值是否变化，
            // `sendDirtyEntityData` 用 `sendToTrackingPlayersAndSelf` 广播。先把两边的 0 号
            // 标成别的值，这样直接断言「收到的是不带 0x80 的当前字节」，不会只验到旧值。
            for (Join viewer : List.of(actor, observer)) {
                viewer.metadata.computeIfAbsent(actor.entityId, id -> new HashMap<>())
                        .put(METADATA_SHARED_FLAGS, FLAG_FALL_FLYING);
            }
            actor.send(actor.playerCommand(ServerboundPlayerCommandPacket.Action.START_FALL_FLYING));
            await("metadata: the observer also receives item 0",
                    () -> Byte.valueOf((byte) 0).equals(dataValue(observer, actor, METADATA_SHARED_FLAGS)));
            await("metadata: the sender also receives item 0",
                    () -> Byte.valueOf((byte) 0).equals(dataValue(actor, actor, METADATA_SHARED_FLAGS)));

            Vec3 ground = actor.position;
            actor.send(new ServerboundSetCreativeModeSlotPacket(6, new ItemStack(Items.ELYTRA)));
            await("metadata: the elytra is equipped",
                    () -> holds(observer.remote(actor), EquipmentSlot.CHEST, Items.ELYTRA, 1));
            actor.moveTo(ground.add(0.0, 3.0, 0.0), false);
            actor.send(actor.playerCommand(ServerboundPlayerCommandPacket.Action.START_FALL_FLYING));
            await("metadata: the observer sees the fall flying flag and pose",
                    () -> Byte.valueOf(FLAG_FALL_FLYING).equals(dataValue(observer, actor, METADATA_SHARED_FLAGS))
                            && dataValue(observer, actor, METADATA_POSE) == Pose.FALL_FLYING);
            actor.moveTo(ground, true);
            await("metadata: landing clears the fall flying flag and pose",
                    () -> Byte.valueOf((byte) 0).equals(dataValue(observer, actor, METADATA_SHARED_FLAGS))
                            && dataValue(observer, actor, METADATA_POSE) == Pose.STANDING);
            actor.send(new ServerboundSetCreativeModeSlotPacket(6, ItemStack.EMPTY));
            await("metadata: the elytra comes off",
                    () -> isEmpty(observer.remote(actor), EquipmentSlot.CHEST));

            actor.send(actor.clientInformation(NO_HAT_SKIN_PARTS, actor.arm));
            await("metadata: " + observer.player + " sees the new skin parts",
                    () -> Byte.valueOf((byte) NO_HAT_SKIN_PARTS).equals(dataValue(observer, actor, METADATA_SKIN_PARTS)));
            await("tab: " + observer.player + " sees the hat go", () -> Boolean.FALSE.equals(observer.hats.get(actor.uuid)));
            actor.send(actor.clientInformation(ALL_SKIN_PARTS, actor.arm));
            await("metadata: the skin parts come back",
                    () -> Byte.valueOf((byte) ALL_SKIN_PARTS).equals(dataValue(observer, actor, METADATA_SKIN_PARTS)));
            await("tab: the hat comes back", () -> Boolean.TRUE.equals(observer.hats.get(actor.uuid)));
        }

        /** 滑翔中右键烟花：其它客户端收到 `DATA_ATTACHED_TO_TARGET`（index 9）里带玩家实体 id 的元数据。 */
        private void fireworkBoost(Join actor, Join observer) throws IOException {
            Vec3 ground = actor.position;
            actor.send(new ServerboundSetCreativeModeSlotPacket(6, new ItemStack(Items.ELYTRA)));
            await("firework: the elytra is equipped",
                    () -> holds(observer.remote(actor), EquipmentSlot.CHEST, Items.ELYTRA, 1));
            actor.moveTo(ground.add(0.0, 3.0, 0.0), false);
            actor.send(actor.playerCommand(ServerboundPlayerCommandPacket.Action.START_FALL_FLYING));
            await("firework: the observer sees the gliding pose",
                    () -> Byte.valueOf(FLAG_FALL_FLYING).equals(dataValue(observer, actor, METADATA_SHARED_FLAGS))
                            && dataValue(observer, actor, METADATA_POSE) == Pose.FALL_FLYING);

            actor.send(new ServerboundSetCreativeModeSlotPacket(
                    HOTBAR_START + 2, new ItemStack(Items.FIREWORK_ROCKET)));
            actor.send(new ServerboundSetCarriedItemPacket(2));
            // 创造模式改槽没有回包；先让服务端把栏位处理完再发 use_item。
            pumpFor(SETTLE_MILLIS);
            int sequence = actor.nextSequence();
            int before = observer.lastFireworkId;
            actor.send(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, sequence, 0.0f, 0.0f));
            await("firework: " + observer.player + " sees " + actor.player
                            + " rocket attached to its own id",
                    () -> observer.lastFireworkId != before
                            && OptionalInt.of(actor.entityId).equals(
                                    observer.metadata
                                            .getOrDefault(observer.lastFireworkId, Map.of())
                                            .get(METADATA_FIREWORKS_ATTACHED)));

            // 复位：落地、卸下鞘翅、清掉烟花和选中的栏位，别影响后面的用例。
            actor.send(new ServerboundSetCarriedItemPacket(0));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 2, ItemStack.EMPTY));
            actor.moveTo(ground, true);
            actor.send(new ServerboundSetCreativeModeSlotPacket(6, ItemStack.EMPTY));
            await("firework: the elytra comes off",
                    () -> isEmpty(observer.remote(actor), EquipmentSlot.CHEST));
        }

        /**
         * 鞘翅平地起跳进入滑翔：覆盖生存进服能力包、`/give` 后右键穿戴、生存平地起跳 7 刻窗口内起飞，
         * 以及创造模式平地起跳超过 7 刻窗口后起飞。
         */
        private void elytraGroundStart(Join actor, Join observer) throws IOException {
            double[] jumpDy = {
                    0.420000, 0.753200, 1.001336, 1.166109, 1.249187,
                    1.252203, 1.176759, 1.024424
            };
            Input jumpInput = new Input(false, false, false, false, true, false, false);

            actor.send(new ServerboundChatCommandPacket("defaultgamemode survival"));
            await("elytra ground: default game mode set to survival",
                    () -> containsText(actor, "Survival Mode"));
            Join glider = null;
            try {
                glider = connect(GLIDER_PLAYER, HumanoidArm.RIGHT, false);
                Join survival = glider;
                await("elytra ground: survival player spawn chunks arrived",
                        JOIN_TIMEOUT_MILLIS, survival::spawnChunksDone);
                await("elytra ground: observer tracks survival player",
                        () -> observer.remotes.containsKey(survival.entityId));

                actor.send(new ServerboundChatCommandPacket("give " + GLIDER_PLAYER + " minecraft:elytra"));
                await("elytra ground: survival player receives elytra",
                        () -> survival.slots.getOrDefault(HOTBAR_START, ItemStack.EMPTY).is(Items.ELYTRA));

                // 右键穿戴鞘翅（官方 `Item.use` -> `Equippable.swapWithEquipmentSlot`）。
                // Right-click equip elytra (vanilla `Item.use` -> `Equippable.swapWithEquipmentSlot`).
                survival.send(new ServerboundUseItemPacket(
                        InteractionHand.MAIN_HAND, survival.nextSequence(), 0.0f, 0.0f));
                await("elytra ground: right-click equips elytra in chest slot",
                        () -> survival.slots.getOrDefault(6, ItemStack.EMPTY).is(Items.ELYTRA)
                                && survival.slots.getOrDefault(HOTBAR_START, ItemStack.EMPTY).isEmpty());
                await("elytra ground: observer sees survival player wearing elytra",
                        () -> holds(observer.remote(survival), EquipmentSlot.CHEST, Items.ELYTRA, 1));

                Vec3 gliderGround = survival.position;
                survival.moveTo(gliderGround, true);
                pumpFor(TICK_MILLIS);
                for (int tick = 0; tick < 5; tick += 1) {
                    survival.send(new ServerboundPlayerInputPacket(tick == 0 ? jumpInput : Input.EMPTY));
                    survival.moveTo(gliderGround.add(0.0, jumpDy[tick], 0.0), false);
                    pumpFor(TICK_MILLIS);
                }
                survival.send(new ServerboundPlayerInputPacket(jumpInput));
                survival.send(survival.playerCommand(ServerboundPlayerCommandPacket.Action.START_FALL_FLYING));
                survival.moveTo(gliderGround.add(0.0, jumpDy[5], 0.0), false);
                survival.send(new ServerboundPlayerInputPacket(Input.EMPTY));
                await("elytra ground: survival jump enters fall flying",
                        () -> Byte.valueOf(FLAG_FALL_FLYING)
                                .equals(dataValue(observer, survival, METADATA_SHARED_FLAGS))
                                && dataValue(observer, survival, METADATA_POSE) == Pose.FALL_FLYING
                                && Byte.valueOf(FLAG_FALL_FLYING)
                                        .equals(dataValue(survival, survival, METADATA_SHARED_FLAGS)));

                survival.moveTo(gliderGround, true);
                await("elytra ground: survival landing clears fall flying",
                        () -> Byte.valueOf((byte) 0)
                                .equals(dataValue(observer, survival, METADATA_SHARED_FLAGS))
                                && dataValue(observer, survival, METADATA_POSE) == Pose.STANDING);
            } finally {
                if (glider != null) {
                    glider.finishChecks();
                    glider.close();
                    clients.remove(glider);
                    await("elytra ground: survival player leaves",
                            () -> actor.systemTexts().contains(GLIDER_PLAYER + " left the game"));
                }
                actor.send(new ServerboundChatCommandPacket("defaultgamemode creative"));
                await("elytra ground: default game mode restored to creative",
                        () -> containsText(actor, "Creative Mode"));
            }

            // 创造模式：胸甲栏装鞘翅，平地起跳 7 刻之后按空格起飞滑翔。
            // Creative mode: equip via creative slot, jump past the 7-tick window, then glide.
            Vec3 actorGround = actor.position;
            actor.send(new ServerboundSetCreativeModeSlotPacket(6, new ItemStack(Items.ELYTRA)));
            await("elytra ground: creative elytra equipped",
                    () -> holds(observer.remote(actor), EquipmentSlot.CHEST, Items.ELYTRA, 1));
            actor.moveTo(actorGround, true);
            pumpFor(TICK_MILLIS);
            for (int tick = 0; tick < 7; tick += 1) {
                actor.send(new ServerboundPlayerInputPacket(tick == 0 ? jumpInput : Input.EMPTY));
                actor.moveTo(actorGround.add(0.0, jumpDy[tick], 0.0), false);
                pumpFor(TICK_MILLIS);
            }
            actor.send(new ServerboundPlayerInputPacket(jumpInput));
            actor.send(actor.playerCommand(ServerboundPlayerCommandPacket.Action.START_FALL_FLYING));
            actor.moveTo(actorGround.add(0.0, jumpDy[7], 0.0), false);
            actor.send(new ServerboundPlayerInputPacket(Input.EMPTY));
            await("elytra ground: creative jump enters fall flying",
                    () -> Byte.valueOf(FLAG_FALL_FLYING)
                            .equals(dataValue(observer, actor, METADATA_SHARED_FLAGS))
                            && dataValue(observer, actor, METADATA_POSE) == Pose.FALL_FLYING);
            actor.moveTo(actorGround, true);
            await("elytra ground: creative landing clears fall flying",
                    () -> Byte.valueOf((byte) 0)
                            .equals(dataValue(observer, actor, METADATA_SHARED_FLAGS))
                            && dataValue(observer, actor, METADATA_POSE) == Pose.STANDING);
            actor.send(new ServerboundSetCreativeModeSlotPacket(6, ItemStack.EMPTY));
            await("elytra ground: creative elytra removed",
                    () -> isEmpty(observer.remote(actor), EquipmentSlot.CHEST));
        }

        /** 举盾：右键之后其它客户端收到「正在使用物品」的生物标志位，松手后清掉。 */
        private void shieldRaise(Join actor, Join observer) throws IOException {
            actor.send(new ServerboundSetCreativeModeSlotPacket(
                    HOTBAR_START + 3, new ItemStack(Items.SHIELD)));
            actor.send(new ServerboundSetCarriedItemPacket(3));
            // 创造模式改槽没有回包；先让服务端把栏位处理完再发 use_item。
            pumpFor(SETTLE_MILLIS);
            actor.send(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, actor.nextSequence(), 0.0f, 0.0f));
            await("shield: " + observer.player + " sees " + actor.player + " raise the shield",
                    () -> Byte.valueOf((byte) 1).equals(dataValue(observer, actor, METADATA_LIVING_FLAGS)));
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.RELEASE_USE_ITEM, BlockPos.ZERO, Direction.DOWN));
            await("shield: " + observer.player + " sees " + actor.player + " lower the shield",
                    () -> Byte.valueOf((byte) 0).equals(dataValue(observer, actor, METADATA_LIVING_FLAGS)));
            // 复位：换回第一格、清掉盾牌，别影响后面的用例。
            actor.send(new ServerboundSetCarriedItemPacket(0));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 3, ItemStack.EMPTY));
            pumpFor(SETTLE_MILLIS);
        }

        /**
         * 吹山羊角（`InstrumentItem.use`）：另一个客户端收到挂在吹的人身上的 `sound_entity`
         * （`item.goat_horn.sound.0`、`RECORDS`、音量 256 / 16 = 16、音高 1），吹的人自己收不到，
         * 只收到 140 刻的 `minecraft:goat_horn` 冷却包。松开以后对方看到使用标志清掉。
         *
         * Toot a goat horn (`InstrumentItem.use`): the other client gets a `sound_entity` on the
         * tooter (`item.goat_horn.sound.0`, `RECORDS`, volume 256 / 16 = 16, pitch 1); the
         * tooter gets none of it, only a 140-tick `minecraft:goat_horn` cooldown. After the
         * release the other side sees the use flag cleared.
         */
        private void goatHorn(Join actor, Join observer) throws IOException {
            actor.send(new ServerboundSetCreativeModeSlotPacket(
                    HOTBAR_START + 3, new ItemStack(Items.GOAT_HORN)));
            actor.send(new ServerboundSetCarriedItemPacket(3));
            // 创造模式改槽没有回包；先让服务端把栏位处理完再发 use_item。
            pumpFor(SETTLE_MILLIS);
            int heard = observer.entitySounds.size();
            int own = actor.entitySounds.size();
            int cooldowns = actor.cooldowns.size();
            actor.send(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, actor.nextSequence(), 0.0f, 0.0f));
            await("goat horn: " + observer.player + " hears " + actor.player + " toot",
                    () -> observer.entitySounds.size() > heard);
            ClientboundSoundEntityPacket toot = observer.entitySounds.get(heard);
            check("goat horn: the sound sits on the tooter", toot.getId() == actor.entityId);
            check("goat horn: the default instrument is ponder",
                    toot.getSound().value().location().equals(
                            Identifier.withDefaultNamespace("item.goat_horn.sound.0")));
            check("goat horn: the sound is a record", toot.getSource() == SoundSource.RECORDS);
            check("goat horn: volume is the range over 16 and pitch is 1",
                    toot.getVolume() == 16.0f && toot.getPitch() == 1.0f);
            await("goat horn: " + actor.player + " gets the cooldown", () -> actor.cooldowns.size() > cooldowns);
            ClientboundCooldownPacket cooldown = actor.cooldowns.get(cooldowns);
            check("goat horn: the cooldown is the horn's use duration",
                    cooldown.cooldownGroup().equals(Identifier.withDefaultNamespace("goat_horn"))
                            && cooldown.duration() == 140);
            await("goat horn: " + observer.player + " sees " + actor.player + " use the horn",
                    () -> Byte.valueOf((byte) 1).equals(dataValue(observer, actor, METADATA_LIVING_FLAGS)));
            check("goat horn: the tooter does not hear its own horn", actor.entitySounds.size() == own);
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.RELEASE_USE_ITEM, BlockPos.ZERO, Direction.DOWN));
            await("goat horn: " + observer.player + " sees " + actor.player + " lower the horn",
                    () -> Byte.valueOf((byte) 0).equals(dataValue(observer, actor, METADATA_LIVING_FLAGS)));
            actor.send(new ServerboundSetCarriedItemPacket(0));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 3, ItemStack.EMPTY));
            pumpFor(SETTLE_MILLIS);
        }

        /**
         * 扔一瓶喷溅水瓶：另一个客户端收到 `splash_potion` 的 add_entity（data 是扔的人的 ID），
         * 随后的元数据里 index 8 是那瓶药水。
         *
         * Throw a splash water bottle: the other client gets a `splash_potion` add_entity whose
         * data is the thrower's id, and index 8 of its metadata is the bottle.
         */
        private void splashPotion(Join actor, Join observer) throws IOException {
            ItemStack bottle = net.minecraft.world.item.alchemy.PotionContents.createItemStack(
                    Items.SPLASH_POTION, net.minecraft.world.item.alchemy.Potions.WATER);
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 3, bottle));
            actor.send(new ServerboundSetCarriedItemPacket(3));
            // 创造模式改槽没有回包；先让服务端把栏位处理完再发 use_item。
            pumpFor(SETTLE_MILLIS);
            int before = observer.lastPotionId;
            actor.send(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, actor.nextSequence(), 0.0f, 0.0f));
            await("splash potion: " + observer.player + " sees " + actor.player + " throw a splash potion",
                    () -> observer.lastPotionId != before && observer.lastPotionOwner == actor.entityId
                            && observer.metadata.getOrDefault(observer.lastPotionId, Map.of())
                                    .get(8) instanceof ItemStack stack && stack.is(Items.SPLASH_POTION));
            actor.send(new ServerboundSetCarriedItemPacket(0));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 3, ItemStack.EMPTY));
            pumpFor(SETTLE_MILLIS);
        }

        private void swing(Join actor, Join observer) throws IOException {
            Remote remote = observer.remote(actor);
            int swings = remote.swings.size();
            actor.send(ServerboundPunchPacket.INSTANCE);
            await("swing: " + observer.player + " sees " + actor.player + " punch", () -> remote.swings.size() > swings);
            ClientboundSwingAnimationPacket packet = remote.swings.getLast();
            check("swing: punching uses the main hand", packet.hand() == InteractionHand.MAIN_HAND);
            check("swing: the animation is the default one",
                    packet.animation().type() == SwingAnimationType.WHACK && packet.animation().duration() == 6);
        }

        private static boolean holds(Remote remote, EquipmentSlot slot, Item item, int count) {
            ItemStack stack = remote.equipment.get(slot);
            return stack != null && stack.is(item) && stack.getCount() == count;
        }

        private static boolean isEmpty(Remote remote, EquipmentSlot slot) {
            ItemStack stack = remote.equipment.get(slot);
            return stack != null && stack.isEmpty();
        }

        private void equipment(Join actor, Join observer) throws IOException {
            Remote remote = observer.remote(actor);
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, new ItemStack(Items.STONE, STACK)));
            await("equipment: " + observer.player + " sees the stone in the main hand",
                    () -> holds(remote, EquipmentSlot.MAINHAND, Items.STONE, STACK));

            actor.send(new ServerboundSetCarriedItemPacket(1));
            await("equipment: changing to an empty slot empties the main hand",
                    () -> isEmpty(remote, EquipmentSlot.MAINHAND));
            actor.send(new ServerboundSetCarriedItemPacket(0));
            await("equipment: changing back shows the stone again",
                    () -> holds(remote, EquipmentSlot.MAINHAND, Items.STONE, STACK));

            actor.send(new ServerboundSetCreativeModeSlotPacket(5, new ItemStack(Items.DIAMOND_HELMET)));
            await("equipment: the helmet is on the head",
                    () -> holds(remote, EquipmentSlot.HEAD, Items.DIAMOND_HELMET, 1));
            actor.send(new ServerboundSetCreativeModeSlotPacket(5, ItemStack.EMPTY));
            await("equipment: the helmet comes off", () -> isEmpty(remote, EquipmentSlot.HEAD));
        }

        private void blocks(Join actor, Join observer) throws IOException {
            BlockPos feet = BlockPos.containing(actor.position);
            BlockPos broken = feet.offset(2, -1, 0);
            BlockPos ground = feet.offset(-2, -1, 0);
            BlockPos placed = ground.above();
            BlockPos chestGround = feet.offset(-2, -1, 2);
            BlockPos chest = chestGround.above();
            actor.edits.add(new Edit(broken, Blocks.AIR.defaultBlockState()));
            actor.edits.add(new Edit(placed, Blocks.STONE.defaultBlockState()));
            BlockState air = Blocks.AIR.defaultBlockState();
            BlockState grass = Blocks.GRASS_BLOCK.defaultBlockState();
            BlockState stone = Blocks.STONE.defaultBlockState();
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, new ItemStack(Items.STONE, STACK)));
            actor.send(new ServerboundSetCarriedItemPacket(0));

            int ownEvents = actor.levelEvents.size();
            int otherEvents = observer.levelEvents.size();
            int sequence = actor.nextSequence();
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.START_DESTROY_BLOCK, broken, Direction.UP, sequence));
            await("blocks: " + actor.player + " gets the ack for breaking", () -> actor.lastAck >= sequence);
            check("blocks: the update comes before the ack",
                    actor.eventIndex("block " + broken.toShortString() + " " + Block.getId(air))
                            < actor.eventIndex("ack " + sequence));
            await("blocks: " + observer.player + " sees the block go", () -> air.equals(observer.blocks.get(broken)));
            // 只数这一格上的事件：世界自己也会发关卡事件（羊吃草就是一条 2001），和这次破坏无关。
            // Count the events of this cell only: the world sends level events of its own (a sheep
            // eating grass is a 2001 too) that have nothing to do with this break.
            List<ClientboundLevelEventPacket> seen = eventsAt(observer, otherEvents, broken);
            check("blocks: the observer gets the break event", seen.size() == 1,
                    () -> "observer " + describeEvents(observer.levelEvents.subList(otherEvents, observer.levelEvents.size()))
                            + ", broken " + broken);
            if (!seen.isEmpty()) {
                ClientboundLevelEventPacket event = seen.getLast();
                check("blocks: the break event is 2001", event.getType() == LEVEL_EVENT_BREAK);
                check("blocks: the break event names the position", event.getPos().equals(broken));
                check("blocks: the break event names the old state", event.getData() == Block.getId(grass));
                check("blocks: the break event is local", !event.isGlobalEvent());
            }
            check("blocks: the event comes before the update",
                    observer.eventIndex("event " + broken.toShortString())
                            < observer.eventIndex("block " + broken.toShortString() + " " + Block.getId(air)));
            pumpFor(SETTLE_MILLIS);
            check("blocks: the breaker gets no break event", eventsAt(actor, ownEvents, broken).isEmpty(),
                    () -> "breaker " + describeEvents(actor.levelEvents.subList(ownEvents, actor.levelEvents.size()))
                            + ", broken " + broken);

            Remote remote = observer.remote(actor);
            int swings = remote.swings.size();
            int observerAcks = observer.acks;
            int placing = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(ground, 1.0), Direction.UP, ground, false),
                    placing));
            await("blocks: " + actor.player + " gets the ack for placing", () -> actor.lastAck >= placing);
            check("blocks: the clicked block is reported", grass.equals(actor.blocks.get(ground)));
            check("blocks: the placed block is reported", stone.equals(actor.blocks.get(placed)));
            check("blocks: the placed block comes before the ack",
                    actor.eventIndex("block " + placed.toShortString() + " " + Block.getId(stone))
                            < actor.eventIndex("ack " + placing));
            await("blocks: " + observer.player + " sees the placed block", () -> stone.equals(observer.blocks.get(placed)));
            await("blocks: " + observer.player + " sees the placing swing", () -> remote.swings.size() > swings);
            pumpFor(SETTLE_MILLIS);
            check("blocks: acks only go to the player who acted", observer.acks == observerAcks);

            // 把方块放进自己身体，只回 ack，世界不变。
            BlockPos underFeet = feet.below();
            int refused = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(underFeet, 1.0), Direction.UP, underFeet, false),
                    refused));
            await("blocks: a refused placement is acked", () -> actor.lastAck >= refused);
            check("blocks: a refused placement reports air", air.equals(actor.blocks.get(feet)));

            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, new ItemStack(Items.CHEST)));
            actor.send(new ServerboundSetCarriedItemPacket(1));
            int chestSequence = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(chestGround, 1.0), Direction.UP, chestGround, false),
                    chestSequence));
            await("blocks: " + observer.player + " sees the chest",
                    () -> observer.blocks.containsKey(chest) && observer.blocks.get(chest).is(Blocks.CHEST));
            actor.edits.add(new Edit(chest, observer.blocks.get(chest)));
            actor.send(new ServerboundSetCarriedItemPacket(0));

            // use_item 没有效果，只要 ack。
            int using = actor.nextSequence();
            actor.send(new ServerboundUseItemPacket(
                    InteractionHand.MAIN_HAND, using, 0.0f, 0.0f));
            await("blocks: use_item is acked", () -> actor.lastAck >= using);
        }

        /**
         * 关卡事件写成「类型@坐标:数据」。
         *
         * Level events as "type@position:data".
         */
        private static String describeEvents(List<ClientboundLevelEventPacket> events) {
            return events.stream().map(event -> event.getType() + "@" + event.getPos().toShortString() + ":" + event.getData())
                    .toList().toString();
        }

        /**
         * `from` 之后收到的、位置在这几格上的关卡事件。
         *
         * The level events received since `from` whose position is one of these cells.
         */
        private static List<ClientboundLevelEventPacket> eventsAt(Join client, int from, BlockPos... cells) {
            List<BlockPos> wanted = List.of(cells);
            return client.levelEvents.subList(from, client.levelEvents.size()).stream()
                    .filter(event -> wanted.contains(event.getPos())).toList();
        }

        /** 放下的方块要和官方算出来的状态一样，失去支撑的方块要和支撑一起消失。 */
        private void placement(Join actor, Join observer) throws IOException {
            BlockPos stone = BlockPos.containing(actor.position).offset(-2, 0, 0);
            BlockPos log = stone.west();
            BlockPos slab = stone.north();
            BlockPos torch = log.above();
            BlockState air = Blocks.AIR.defaultBlockState();
            BlockState sideways = Blocks.OAK_LOG.defaultBlockState().setValue(RotatedPillarBlock.AXIS, Direction.Axis.X);
            BlockState upperSlab = Blocks.OAK_SLAB.defaultBlockState().setValue(SlabBlock.TYPE, SlabType.TOP);
            BlockState standing = Blocks.TORCH.defaultBlockState();
            actor.send(new ServerboundSetCarriedItemPacket(1));

            useOn(actor, Items.OAK_LOG, stone, Direction.WEST, Vec3.atCenterOf(stone).add(-0.5, 0.0, 0.0));
            await("placement: the log lies along the clicked face", () -> sideways.equals(observer.blocks.get(log)));
            useOn(actor, Items.OAK_SLAB, stone, Direction.NORTH, Vec3.atCenterOf(stone).add(0.0, 0.25, -0.5));
            await("placement: the slab goes to the clicked half", () -> upperSlab.equals(observer.blocks.get(slab)));
            useOn(actor, Items.TORCH, log, Direction.UP, Vec3.upFromBottomCenterOf(log, 1.0));
            await("placement: the torch stands on the log", () -> standing.equals(observer.blocks.get(torch)));

            int ownEvents = actor.levelEvents.size();
            int otherEvents = observer.levelEvents.size();
            int ownSections = actor.sectionUpdates.size();
            int otherSections = observer.sectionUpdates.size();
            int breaking = actor.nextSequence();
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.START_DESTROY_BLOCK, log, Direction.UP, breaking));
            await("placement: the torch goes with the log", () -> air.equals(observer.blocks.get(torch)));
            pumpFor(SETTLE_MILLIS);
            // 只数原木和火把这两格上的事件：世界自己也会发关卡事件（羊吃草就是一条 2001），机器忙、
            // 这一段拖得久时正好落进来一条，两项就一起不过。对不上时把这段时间收到的事件全打出来。
            // Count the events of the log and the torch only: the world sends level events of its
            // own (a sheep eating grass is a 2001 too), and on a busy machine one of them lands in
            // this window and fails both checks together. Print everything received when they are off.
            List<ClientboundLevelEventPacket> seenByObserver = eventsAt(observer, otherEvents, log, torch);
            List<ClientboundLevelEventPacket> seenByBreaker = eventsAt(actor, ownEvents, log, torch);
            Supplier<String> scene = () -> "observer "
                    + describeEvents(observer.levelEvents.subList(otherEvents, observer.levelEvents.size()))
                    + ", breaker " + describeEvents(actor.levelEvents.subList(ownEvents, actor.levelEvents.size()))
                    + ", log " + log + ", torch " + torch + ", game time " + observer.gameTime;
            check("placement: the observer gets both break events",
                    seenByObserver.size() == 2
                            && seenByObserver.stream().allMatch(event -> event.getType() == LEVEL_EVENT_BREAK)
                            && seenByObserver.stream().anyMatch(event -> event.getPos().equals(log)
                                    && event.getData() == Block.getId(sideways))
                            && seenByObserver.stream().anyMatch(event -> event.getPos().equals(torch)
                                    && event.getData() == Block.getId(standing)),
                    scene);
            check("placement: the breaker only gets the event of the torch",
                    seenByBreaker.size() == 1
                            && seenByBreaker.getLast().getType() == LEVEL_EVENT_BREAK
                            && seenByBreaker.getLast().getPos().equals(torch)
                            && seenByBreaker.getLast().getData() == Block.getId(standing),
                    scene);

            // 原木和火把在同一段里、同一 tick 没了，官方把两格放进一个 section_blocks_update。
            List<BlockPos> together = officialOrder(log, torch);
            check("placement: the log and the torch arrive in one section update in the official order",
                    observer.sectionUpdates.size() == otherSections + 1
                            && observer.sectionUpdates.getLast().equals(together));
            check("placement: the breaker gets the same section update",
                    actor.sectionUpdates.size() == ownSections + 1
                            && actor.sectionUpdates.getLast().equals(together));
            check("placement: the section update decodes to air",
                    air.equals(observer.blocks.get(log)) && air.equals(observer.blocks.get(torch)));
            check("placement: the section update comes before the ack",
                    actor.eventIndex("block " + torch.toShortString() + " " + Block.getId(air))
                            < actor.eventIndex("ack " + breaking));

            actor.cleared.add(log);
            actor.cleared.add(torch);
            actor.edits.add(new Edit(slab, upperSlab));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, new ItemStack(Items.CHEST)));
            actor.send(new ServerboundSetCarriedItemPacket(0));
        }

        /**
         * 放门和开门都会发声音包，坐标是方块中心，动手的玩家自己听不到。
         * 放下的音量和音高来自 `SoundType`，开门的是随机音高。
         */
        private void sounds(Join actor, Join observer) throws IOException {
            // 两个玩家隔着 16 格。先朝观察者走一格，门的声音才落在 16 格的广播范围内。
            double step = observer.position.x < actor.position.x ? -WALK_STEP : WALK_STEP;
            Vec3 start = actor.position;
            for (int walked = 1; walked <= 5; walked += 1) {
                actor.moveTo(start.add(step * walked, 0.0, 0.0), true);
                pumpFor(TICK_MILLIS);
            }
            // 自己脚下这一格一定是空气，点它就把门放在这一格，声音的坐标就是方块中心。
            BlockPos door = BlockPos.containing(actor.position);
            Vec3 center = Vec3.atCenterOf(door);
            actor.send(new ServerboundSetCarriedItemPacket(1));
            int otherSounds = observer.sounds.size();
            int ownSounds = actor.sounds.size();

            useOn(actor, Items.OAK_DOOR, door, Direction.UP, Vec3.upFromBottomCenterOf(door, 1.0));
            // 放置失败时服务端也会把这一格当空气发回来，所以要看到门本身。
            await("sound: " + observer.player + " sees the door", () -> {
                BlockState state = observer.blocks.get(door);
                return state != null && state.is(Blocks.OAK_DOOR);
            });
            await("sound: " + observer.player + " hears the door being placed",
                    () -> blockSoundsSince(observer, otherSounds).size() == 1);
            ClientboundSoundPacket placed = blockSoundsSince(observer, otherSounds).getFirst();
            check("sound: the place sound is the wood one", placed.getSound().value() == SoundEvents.WOOD_PLACE);
            check("sound: the place sound comes from the block", placed.getSource() == SoundSource.BLOCKS);
            check("sound: the place sound is at the block center",
                    near(center, new Vec3(placed.getX(), placed.getY(), placed.getZ())));
            check("sound: the place sound has the block volume", placed.getVolume() == 1.0f);
            check("sound: the place sound has the block pitch", placed.getPitch() == 0.8f);
            pumpFor(SETTLE_MILLIS);
            check("sound: the placer hears nothing", blockSoundsSince(actor, ownSounds).isEmpty());

            // `DoorBlock.playSound`：`getRandom().nextFloat() * 0.1F + 0.9F`。
            int beforeOpen = observer.sounds.size();
            int ownBeforeOpen = actor.sounds.size();
            int sequence = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.atCenterOf(door), Direction.UP, door, false),
                    sequence));
            await("sound: the door opens", () -> observer.blocks.containsKey(door)
                    && observer.blocks.get(door).getValue(DoorBlock.OPEN));
            await("sound: " + observer.player + " hears the door open",
                    () -> blockSoundsSince(observer, beforeOpen).size() == 1);
            ClientboundSoundPacket opened = blockSoundsSince(observer, beforeOpen).getFirst();
            check("sound: the open sound is the wooden door one",
                    opened.getSound().value() == SoundEvents.WOODEN_DOOR_OPEN);
            check("sound: the open sound comes from the block", opened.getSource() == SoundSource.BLOCKS);
            check("sound: the open sound is at the door",
                    near(center, new Vec3(opened.getX(), opened.getY(), opened.getZ())));
            check("sound: the open sound has volume one", opened.getVolume() == 1.0f);
            check("sound: the open sound has a random pitch",
                    opened.getPitch() >= 0.9f && opened.getPitch() < 1.0f);
            pumpFor(SETTLE_MILLIS);
            check("sound: the door opener hears nothing", blockSoundsSince(actor, ownBeforeOpen).isEmpty());

            // 门会挡住另一个玩家这一段，从下半截破坏，两格一起走。
            int breaking = actor.nextSequence();
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.START_DESTROY_BLOCK, door, Direction.UP, breaking));
            await("sound: the door is gone", () -> actor.lastAck >= breaking);
            actor.cleared.add(door);
            actor.cleared.add(door.above());

            // 走回原来的位置，后面的段落用和以前一样的坐标。
            for (int walked = 4; walked >= 0; walked -= 1) {
                actor.moveTo(start.add(step * walked, 0.0, 0.0), true);
                pumpFor(TICK_MILLIS);
            }
        }

        private static boolean extended(BlockState state) {
            return state != null && state.is(Blocks.STICKY_PISTON) && state.getValue(PistonBaseBlock.EXTENDED);
        }

        private static boolean retracted(BlockState state) {
            return state != null && state.is(Blocks.STICKY_PISTON) && !state.getValue(PistonBaseBlock.EXTENDED);
        }

        /** 粘性活塞推出方块再拉回来：客户端要收到方块事件，被推的方块要出现在新位置。 */
        private void pistons(Join actor, Join observer) throws IOException {
            // 动手的人先往北走了约 4 格，再往南放活塞就出了观察者的 16 格。
            // 朝观察者走近不到一格，活塞放在北面 3 格，测完走回去。
            double step = observer.position.x < actor.position.x ? -WALK_STEP : WALK_STEP;
            Vec3 start = actor.position;
            for (int walked = 1; walked <= 3; walked += 1) {
                actor.moveTo(start.add(step * walked, 0.0, 0.0), true);
                pumpFor(TICK_MILLIS);
            }
            BlockPos ground = BlockPos.containing(actor.position).offset(0, -1, -3);
            BlockPos piston = ground.above();
            BlockPos stone = piston.north();
            BlockPos pushed = stone.north();
            BlockPos power = ground.west().above();
            BlockState air = Blocks.AIR.defaultBlockState();
            BlockState stoneState = Blocks.STONE.defaultBlockState();

            // 朝北放：yaw 0 时官方取玩家的朝向，活塞朝玩家的反方向。
            actor.send(new ServerboundMovePlayerPacket.Rot(0.0f, 0.0f, true, false));
            actor.send(new ServerboundSetCarriedItemPacket(1));
            useOn(actor, Items.STICKY_PISTON, ground, Direction.UP, Vec3.upFromBottomCenterOf(ground, 1.0));
            await("pistons: " + observer.player + " sees the sticky piston",
                    () -> retracted(observer.blocks.get(piston)));
            useOn(actor, Items.STONE, ground.north(), Direction.UP, Vec3.upFromBottomCenterOf(ground.north(), 1.0));
            await("pistons: " + observer.player + " sees the block to push",
                    () -> stoneState.equals(observer.blocks.get(stone)));

            int extending = observer.blockEvents.size();
            int heard = observer.sounds.size();
            useOn(actor, Items.REDSTONE_BLOCK, ground.west(), Direction.UP, Vec3.upFromBottomCenterOf(ground.west(), 1.0));
            await("pistons: the piston extends", () -> extended(observer.blocks.get(piston)));
            await("pistons: the head arrives",
                    () -> observer.blocks.get(stone) != null && observer.blocks.get(stone).is(Blocks.PISTON_HEAD));
            await("pistons: the block lands one step further", () -> stoneState.equals(observer.blocks.get(pushed)));
            pumpFor(SETTLE_MILLIS);
            check("pistons: extending sends one block event", observer.blockEvents.size() == extending + 1);
            ClientboundBlockEventPacket extend = observer.blockEvents.getLast();
            check("pistons: the extension event names the piston",
                    extend.getPos().equals(piston) && extend.getBlock() == Blocks.STICKY_PISTON && extend.getB0() == 0);
            boolean heardExtend = false;
            for (ClientboundSoundPacket sound : observer.sounds.subList(heard, observer.sounds.size())) {
                if (sound.getSound().value() != SoundEvents.PISTON_EXTEND) {
                    continue;
                }
                heardExtend = true;
                check("pistons: the extend sound comes from the block", sound.getSource() == SoundSource.BLOCKS);
                check("pistons: the extend sound is at the piston",
                        near(Vec3.atCenterOf(piston), new Vec3(sound.getX(), sound.getY(), sound.getZ())));
                check("pistons: the extend sound has volume 0.5", sound.getVolume() == 0.5f);
                check("pistons: the extend sound has the piston pitch",
                        sound.getPitch() >= 0.6f && sound.getPitch() < 0.85f);
            }
            check("pistons: the other client hears the piston extend", heardExtend);

            int retracting = observer.blockEvents.size();
            int breaking = actor.nextSequence();
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.START_DESTROY_BLOCK, power, Direction.UP, breaking));
            await("pistons: the power block breaks", () -> actor.lastAck >= breaking);
            await("pistons: the piston retracts", () -> retracted(observer.blocks.get(piston)));
            await("pistons: the block comes back", () -> stoneState.equals(observer.blocks.get(stone)));
            await("pistons: the space behind is open again", () -> air.equals(observer.blocks.get(pushed)));
            pumpFor(SETTLE_MILLIS);
            check("pistons: retracting sends one block event", observer.blockEvents.size() == retracting + 1);
            ClientboundBlockEventPacket retract = observer.blockEvents.getLast();
            check("pistons: the retraction event names the piston",
                    retract.getPos().equals(piston) && retract.getBlock() == Blocks.STICKY_PISTON && retract.getB0() == 1);
            for (int walked = 2; walked >= 0; walked -= 1) {
                actor.moveTo(start.add(step * walked, 0.0, 0.0), true);
                pumpFor(TICK_MILLIS);
            }
        }

        private void pushedPlayer(Join player, Join observer) throws IOException {
            Vec3 home = player.position;
            Vec3 start = new Vec3(26.125, -50.0, 8.5);
            player.send(new ServerboundChatCommandPacket("fill 22 -51 7 27 -51 9 stone"));
            player.send(new ServerboundChatCommandPacket("setblock 23 -50 8 piston[facing=east]"));
            player.send(new ServerboundChatCommandPacket("setblock 24 -50 8 stone"));
            player.send(new ServerboundChatCommandPacket("gamemode survival"));
            await("pushed player: survival movement checks enabled", () -> player.ownGameMode == GameType.SURVIVAL);
            player.expectedTeleports++;
            player.send(new ServerboundChatCommandPacket("tp 26.125 -50 8.5"));
            await("pushed player: at the end of the piston stroke", () -> near(player.position, start));
            player.moveTo(start, true);
            await("pushed player: observer has the starting position and ground flag",
                    () -> observer.remote(player) != null && near(observer.remote(player).position, start)
                            && observer.remote(player).onGround);

            // 只有后半程扫到玩家。先查服务端发给旁观者的原始包，再发客户端预测的位置。
            // Only the second half of the stroke touches. Check the server's raw observer packet before reporting prediction.
            var face = net.minecraft.world.level.block.piston.PistonMath.getMovementArea(
                    new net.minecraft.world.phys.AABB(24.5, -50, 8, 25.5, -49, 9), Direction.EAST, 0.5);
            var body = EntityTypes.PLAYER.getDimensions().makeBoundingBox(start);
            Vec3 predicted = start.add(Math.min(face.maxX - body.minX, 0.5) + 0.01, 0, 0);
            VecDeltaCodec codec = new VecDeltaCodec();
            codec.setBase(start);
            var path = PositionPath.stepped(List.of(new net.minecraft.world.entity.PositionStep(predicted, EntityTypes.PLAYER.updateInterval())));
            var expected = new ClientboundMoveEntityPacket.Pos(player.entityId, codec.tryEncode(path), true);
            RegistryFriendlyByteBuf encoded = new RegistryFriendlyByteBuf(Unpooled.buffer(), observer.registries);
            String expectedBody;
            try {
                GameProtocols.CLIENTBOUND_TEMPLATE.bind(RegistryFriendlyByteBuf.decorator(observer.registries))
                        .codec().encode(encoded, expected);
                expectedBody = io.netty.buffer.ByteBufUtil.hexDump(encoded);
            } finally {
                encoded.release();
            }
            boolean[] received = {false};
            var pipeline = observer.bridge.channel.pipeline();
            pipeline.addBefore(pipeline.context(PacketDecoder.class).name(), "piston-observer", new ChannelInboundHandlerAdapter() {
                @Override public void channelRead(ChannelHandlerContext context, Object message) {
                    if (message instanceof ByteBuf frame && frame.readableBytes() * 2 == expectedBody.length()
                            && expectedBody.equals(io.netty.buffer.ByteBufUtil.hexDump(frame))) received[0] = true;
                    context.fireChannelRead(message);
                }
            });
            int corrections = player.pullbacks;
            int velocities = player.selfMotionPackets;
            try {
                player.send(new ServerboundChatCommandPacket("setblock 23 -50 7 redstone_block"));
                await("pushed player: moving stone reaches its destination",
                        () -> Blocks.STONE.defaultBlockState().equals(observer.blocks.get(new BlockPos(25, -50, 8))));
                await("pushed player: server advanced the player before client input",
                        () -> near(observer.remote(player).position, predicted));
                await("pushed player: official observer packet before client input", () -> received[0]);
                check("pushed player: server and prediction agree", near(observer.remote(player).position, predicted));
                player.moveTo(predicted, true);
                pumpFor(SETTLE_MILLIS);
                check("pushed player: no self teleport or velocity packet", corrections == player.pullbacks
                        && velocities == player.selfMotionPackets && !player.disconnected);
            } finally {
                pipeline.remove("piston-observer");
                player.send(new ServerboundChatCommandPacket("gamemode creative"));
                player.expectedTeleports++;
                player.send(new ServerboundChatCommandPacket("tp " + home.x + " " + home.y + " " + home.z));
                await("pushed player: returned to starting area", () -> near(player.position, home));
                player.send(new ServerboundChatCommandPacket("fill 22 -51 7 27 -50 9 air"));
            }
        }

        /** 放下的告示牌只给放置者打开编辑界面，写进去的字另一个客户端从方块实体数据里读得到。 */
        private void signs(Join actor, Join observer) throws IOException {
            BlockPos ground = BlockPos.containing(actor.position).offset(2, -1, 2);
            BlockPos sign = ground.above();
            BlockState standing = Blocks.OAK_SIGN.defaultBlockState();
            int observerEditors = observer.signEditors.size();

            actor.send(new ServerboundSetCarriedItemPacket(1));
            useOn(actor, Items.OAK_SIGN, ground, Direction.UP, Vec3.upFromBottomCenterOf(ground, 1.0));
            await("signs: " + actor.player + " gets the editor", () -> actor.signEditors.containsKey(sign));
            check("signs: the editor opens on the front", actor.signEditors.get(sign) == SignTextSlot.FRONT);
            await("signs: " + observer.player + " sees the sign", () -> standing.equals(observer.blocks.get(sign)));
            pumpFor(SETTLE_MILLIS);
            check("signs: only the placer gets the editor", observer.signEditors.size() == observerEditors);

            actor.send(new ServerboundSignUpdatePacket(
                    sign, List.of(SIGN_TEXT, "", "", ""), SignTextSlot.FRONT));
            await("signs: " + actor.player + " reads the text back",
                    () -> SIGN_TEXT.equals(signLine(actor.blockEntityTags.get(sign), "front_text", 0)));
            await("signs: " + observer.player + " reads the text",
                    () -> SIGN_TEXT.equals(signLine(observer.blockEntityTags.get(sign), "front_text", 0)));
            actor.edits.add(new Edit(sign, standing));
        }

        /**
         * 官方 `ChunkHolder.blockChanged` 按 `changed` 的先后把段内坐标记进 `ShortOpenHashSet`，
         * `section_blocks_update` 里的格子就是这个集合读出来的顺序。
         */
        private static List<BlockPos> officialOrder(BlockPos... changed) {
            ShortOpenHashSet set = new ShortOpenHashSet();
            for (BlockPos pos : changed) {
                set.add(SectionPos.sectionRelativePos(pos));
            }
            SectionPos section = SectionPos.of(changed[0]);
            List<BlockPos> order = new ArrayList<>();
            for (ShortIterator iterator = set.iterator(); iterator.hasNext(); ) {
                order.add(section.relativeToBlockPos(iterator.nextShort()));
            }
            return order;
        }

        /** 手持 `item` 右键方块，等服务端确认。物品放在第 1 格，这一段开始时已经选中它。 */
        private void useOn(Join actor, Item item, BlockPos clicked, Direction face, Vec3 location) throws IOException {
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, new ItemStack(item)));
            int sequence = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND, new BlockHitResult(location, face, clicked, false), sequence));
            await("placement: " + actor.player + " gets the ack", () -> actor.lastAck >= sequence);
        }

        private void inventory(Join actor, Join observer) throws IOException {
            BlockPos feet = BlockPos.containing(actor.position);
            BlockPos stone = feet.offset(-2, 0, 0);
            BlockPos dirt = feet.below(2);

            // 前面的 placement 段打掉支撑时火把会按战利品表掉在地上，玩家可能已经把它
            // 捡进了快捷栏空格。这一段假设 0 格是石头、1 格是箱子、其余为空，所以先把
            // 2..8 格清空，再摆回这一段的初始物品栏；不能靠前面几段碰巧留下的状态。
            //
            // Breaking the support in the placement section drops the torch as a real
            // item now, and the player may have picked it into an empty hotbar slot.
            // This section assumes slot 0 holds stone, slot 1 a chest and 2..8 are
            // empty, so clear those slots and re-establish that state explicitly.
            for (int menuSlot = HOTBAR_START + 2; menuSlot < HOTBAR_START + 9; menuSlot++) {
                actor.send(new ServerboundSetCreativeModeSlotPacket(menuSlot, ItemStack.EMPTY));
            }
            actor.send(new ServerboundSetCarriedItemPacket(0));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, new ItemStack(Items.STONE, STACK)));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, new ItemStack(Items.CHEST)));
            actor.send(new ServerboundSetCarriedItemPacket(0));
            // 创造模式改槽没有回包，等服务端的世界线程把这几笔处理完再往下走。
            //
            // Creative slot edits get no reply; let the world thread process them.
            pumpFor(SETTLE_MILLIS);

            // 石头在快捷栏第 0 格，选中第 2 格时中键把选中格切回去。
            actor.send(new ServerboundSetCarriedItemPacket(2));
            actor.send(new ServerboundPickItemFromBlockPacket(stone, false));
            await("inventory: picking a block on the hotbar selects it", () -> actor.heldSlot == 0);
            actor.send(new ServerboundSetCarriedItemPacket(0));

            // 泥土不在物品栏里，放进下一个空格：第 0 格是石头，第 1 格是箱子。
            actor.send(new ServerboundPickItemFromBlockPacket(dirt, false));
            await("inventory: picking a new block selects the next empty slot", () -> actor.heldSlot == 2);
            await("inventory: the picked block is in that slot",
                    () -> actor.slots.containsKey(HOTBAR_START + 2) && actor.slots.get(HOTBAR_START + 2).is(Items.DIRT));
            actor.send(new ServerboundSetCarriedItemPacket(2));

            Remote remote = observer.remote(actor);
            await("inventory: the observer sees the picked block",
                    () -> holds(remote, EquipmentSlot.MAINHAND, Items.DIRT, 1));

            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.SWAP_ITEM_WITH_OFFHAND, BlockPos.ZERO, Direction.DOWN));
            await("inventory: swapping hands updates the off hand",
                    () -> actor.slots.containsKey(OFF_HAND_SLOT) && actor.slots.get(OFF_HAND_SLOT).is(Items.DIRT));
            await("inventory: swapping hands empties the main hand",
                    () -> actor.slots.get(HOTBAR_START + 2).isEmpty());
            await("inventory: the observer sees both hands",
                    () -> isEmpty(remote, EquipmentSlot.MAINHAND) && holds(remote, EquipmentSlot.OFFHAND, Items.DIRT, 1));

            actor.send(new ServerboundSetCarriedItemPacket(0));
            await("inventory: the stone is back in the main hand",
                    () -> holds(remote, EquipmentSlot.MAINHAND, Items.STONE, STACK));
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.DROP_ITEM, BlockPos.ZERO, Direction.DOWN));
            await("inventory: Q takes one item", () -> holds(remote, EquipmentSlot.MAINHAND, Items.STONE, STACK - 1));
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.DROP_ALL_ITEMS, BlockPos.ZERO, Direction.DOWN));
            await("inventory: ctrl+Q takes the stack", () -> isEmpty(remote, EquipmentSlot.MAINHAND));
        }

        /**
         * 创造模式按 Q 丢出苹果。另一个客户端看得到地上的物品，走过去能捡起来。
         *
         * Creative mode drops an apple with Q. The other client sees it, and walking onto it
         * picks it up.
         */
        private void groundItem(Join actor, Join observer) throws IOException {
            int slot = HOTBAR_START + 7;
            Vec3 origin = actor.position;
            actor.takenItem = -1;
            observer.takenItem = -1;
            actor.send(new ServerboundSetCreativeModeSlotPacket(slot, new ItemStack(Items.APPLE)));
            actor.send(new ServerboundSetCarriedItemPacket(7));
            // 创造模式改槽、自己换选中格都不回包。观察者的装备同步能看见主手。
            //
            // Creative slot edits and the owner's carried-slot change are not echoed.
            // The observer's equipment sync is what shows the apple.
            Remote remote = observer.remote(actor);
            await("items: the other client sees the apple in the main hand",
                    () -> holds(remote, EquipmentSlot.MAINHAND, Items.APPLE, 1));
            int before = observer.itemIds.size();
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.DROP_ITEM, BlockPos.ZERO, Direction.DOWN));
            await("items: the other client sees the dropped apple", 8_000,
                    () -> addedApple(observer, before) >= 0);
            int droppedId = addedApple(observer, before);
            Remote dropped = observer.remotes.get(droppedId);
            check("items: add_entity data for an item is zero", dropped.data == 0);
            // 丢出的物品 40 刻后才能捡，时限按服务端 tick 算。
            // A thrown item can be picked up only after 40 ticks, so the limit counts server ticks.
            TickWait wait = new TickWait(8_000);
            boolean picked = false;
            boolean observerSaw = false;
            while (!wait.expired()) {
                Remote item = observer.remotes.get(droppedId);
                if (item != null) {
                    // 只在落点变了时才发移动包：每轮都发的话，服务端慢的时候一刻会收到上百个。
                    // Only move when the target changed: one packet per pump floods a slow server.
                    Vec3 target = new Vec3(item.position.x, actor.position.y, item.position.z);
                    if (!target.equals(actor.position)) {
                        actor.moveTo(target, true);
                    }
                }
                pumpAll();
                // 附近还有刚才 Q 丢出的石头，后一次捡起会盖掉 takenItem。苹果这次算过就留着。
                //
                // Stone dropped earlier can be picked up afterwards and overwrite takenItem.
                // Remember that this apple's take packet arrived.
                if (actor.takenItem == droppedId
                        && actor.slots.values().stream().anyMatch(stack -> stack.is(Items.APPLE))) {
                    picked = true;
                }
                if (observer.takenItem == droppedId && observer.takenAmount > 0) {
                    observerSaw = true;
                }
                if (picked && observerSaw) {
                    break;
                }
            }
            check("items: walking onto the apple picks it up", picked);
            check("items: the other client sees the pickup animation", observerSaw);
            // 后面的放置用的是玩家脚下的坐标。捡完走回原地，避免站到刚放下的方块上。
            //
            // Later placements use the block under the player. Walk back so this
            // pickup does not leave them standing on a block the next section edits.
            actor.moveTo(origin, true);
            // 走回去会把脚边的石头也捡起来。创造模式把物品栏清空，后面的段落按空物品栏算。
            //
            // Walking back also picks up the stone. Creative mode then clears the inventory.
            // Later sections assume it is empty.
            // 每批等服务端处理完（tick 栅栏回来）再发下一批：每轮泵都发的话，服务端慢的时候
            // 会排出几千个请求，超过连接上排队请求的上限被断开。
            //
            // Send the next batch only once the server has handled the previous one (the tick
            // barrier is back). A batch per pump piles thousands of requests up behind a slow
            // server, past the connection's limit on queued requests.
            TickWait clearing = new TickWait(2_000);
            // 时限自己也在发栅栏，所以只看「批次之后发出的栅栏」有没有回来，不要求没有栅栏在路上。
            // The time limit sends barriers too, so only ask whether a barrier sent after the
            // batch is back, not whether no barrier is in flight.
            int handled = actor.syncsSent();
            while (!clearing.expired()) {
                if (actor.syncsAnswered() >= handled) {
                    for (int menuSlot = 1; menuSlot < 46; menuSlot++) {
                        actor.send(new ServerboundSetCreativeModeSlotPacket(menuSlot, ItemStack.EMPTY));
                    }
                    actor.send(new ServerboundSetCarriedItemPacket(0));
                    handled = actor.syncsSent() + 1;
                }
                actor.syncIfIdle();
                pumpAll();
            }
            // 小编号的沙砾先 tick。大编号的两件第 2 刻跨格并掉它，先移除小堆，
            // 再同步大堆的 3 件。只走两刻，免得多留一刻也能过。
            // The pair crosses a block boundary on tick two, after the single has ticked.
            // Step exactly twice and require removal before the combined stack update.
            int mergeX = (int) Math.floor(actor.position.x) + 4;
            double mergeZ = Math.floor(actor.position.z) + 0.5;
            int beforeMerge = observer.itemIds.size();
            actor.send(new ServerboundChatCommandPacket("tick freeze"));
            await("items: freeze before laying out the merge", () -> actor.tickState.isFrozen());
            actor.send(new ServerboundChatCommandPacket(
                    "summon minecraft:item " + (mergeX + 0.3) + " -60 " + mergeZ
                            + " {PickupDelay:200,Motion:[0.0d,0.0d,0.0d],Item:{id:\"minecraft:gravel\",count:1}}"));
            actor.send(new ServerboundChatCommandPacket(
                    "summon minecraft:item " + (mergeX - 0.05) + " -60 " + mergeZ
                            + " {PickupDelay:200,Motion:[0.04d,0.0d,0.0d],Item:{id:\"minecraft:gravel\",count:2}}"));
            await("items: two summoned gravel stacks appear for merging", 8_000,
                    () -> gravelItemsSince(observer, beforeMerge).size() >= 2);
            List<Integer> mergeIds = gravelItemsSince(observer, beforeMerge);
            int single = Math.min(mergeIds.get(0), mergeIds.get(1));
            int pair = Math.max(mergeIds.get(0), mergeIds.get(1));
            actor.send(new ServerboundChatCommandPacket("tick step 2"));
            try {
                await("items: merging two ground stacks produces a combined stack", 8_000,
                        () -> hasStackCount(observer, pair, Items.GRAVEL, 3));
                await("items: merging removes the absorbed ground item", 8_000,
                        () -> !observer.remotes.containsKey(single));
                check("items: the absorbed stack is removed before the survivor syncs, without an empty stack update",
                        observer.eventIndex("remove " + single) < observer.eventIndex("stack " + pair + " 3")
                                && hasStackCount(observer, single, Items.GRAVEL, 1));
            } finally {
                actor.send(new ServerboundChatCommandPacket("tick unfreeze"));
                await("items: unfreeze after laying out the merge", () -> !actor.tickState.isFrozen());
            }
            actor.send(new ServerboundChatCommandPacket(
                    "kill @e[type=minecraft:item,x=" + mergeX + ",y=-60,z=" + mergeZ + ",distance=..4]"));
            await("items: merged gravel cleanup removes the survivor", 5_000,
                    () -> !observer.remotes.containsKey(single) && !observer.remotes.containsKey(pair));
        }

        private static List<Integer> gravelItemsSince(Join client, int since) {
            List<Integer> ids = new ArrayList<>();
            for (int index = since; index < client.itemIds.size(); index += 1) {
                int id = client.itemIds.get(index);
                Remote remote = client.remotes.get(id);
                Map<Integer, Object> data = client.metadata.get(id);
                if (remote != null && remote.type == EntityTypes.ITEM && data != null
                        && data.values().stream().anyMatch(
                                value -> value instanceof ItemStack stack && stack.is(Items.GRAVEL))) {
                    ids.add(id);
                }
            }
            return ids;
        }

        private static boolean hasStackCount(Join client, int id, Item item, int count) {
            Map<Integer, Object> data = client.metadata.get(id);
            return data != null && data.values().stream().anyMatch(
                    value -> value instanceof ItemStack stack && stack.is(item) && stack.getCount() == count);
        }

        /**
         * 第 {@code since} 个之后出现的物品里，元数据是苹果的那一个；还没有时返回 -1。
         * 同一时间别处也会冒出物品（自然刷出的生物的掉落），不能只看最近一个。
         *
         * The first item after the {@code since}-th whose metadata is an apple, or -1 if none
         * yet. Items appear elsewhere at the same time (drops of naturally spawned mobs), so the
         * latest one is not enough.
         */
        private static int addedApple(Join client, int since) {
            for (int index = since; index < client.itemIds.size(); index += 1) {
                int id = client.itemIds.get(index);
                Remote remote = client.remotes.get(id);
                Map<Integer, Object> data = client.metadata.get(id);
                if (remote != null && remote.type == EntityTypes.ITEM && data != null
                        && data.values().stream().anyMatch(value -> value instanceof ItemStack stack && stack.is(Items.APPLE))) {
                    return id;
                }
            }
            return -1;
        }

        /**
         * 物品组件：校验过的组件要发给别的玩家，放下的方块实体也要带上物品里的数据。
         *
         * 组件和 NBT 都由官方的编解码器解，所以这些检查过了就说明官方客户端解得开。
         */
        private void components(Join actor, Join observer) throws IOException {
            Remote remote = observer.remote(actor);
            Holder<Enchantment> sharpness = actor.registries
                    .lookupOrThrow(Registries.ENCHANTMENT)
                    .getOrThrow(Enchantments.SHARPNESS);
            ItemEnchantments.Mutable stored = new ItemEnchantments.Mutable(ItemEnchantments.EMPTY);
            stored.set(sharpness, 3);
            ItemStack book = new ItemStack(Items.ENCHANTED_BOOK);
            book.set(DataComponents.STORED_ENCHANTMENTS, stored.toImmutable());
            ItemStack sword = new ItemStack(Items.DIAMOND_SWORD);
            sword.set(DataComponents.CUSTOM_NAME, Component.literal(SWORD_NAME));

            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 2, book));
            actor.send(new ServerboundSetCreativeModeSlotPacket(OFF_HAND_SLOT, sword));
            actor.send(new ServerboundSetCarriedItemPacket(2));
            await("components: the observer sees the enchanted book", () -> {
                ItemStack held = remote.equipment.get(EquipmentSlot.MAINHAND);
                return held != null
                        && held.is(Items.ENCHANTED_BOOK)
                        && held.getOrDefault(DataComponents.STORED_ENCHANTMENTS, ItemEnchantments.EMPTY)
                                .getLevel(sharpness) == 3;
            });
            await("components: the observer sees the renamed sword", () -> {
                ItemStack held = remote.equipment.get(EquipmentSlot.OFFHAND);
                Component name = held == null ? null : held.get(DataComponents.CUSTOM_NAME);
                return name != null && SWORD_NAME.equals(name.getString());
            });

            // `debug_stick_state` 在线上是 NBT，我们只能校验最外层。它属于发来它的玩家：
            // 换手时服务端把主手和副手两格都发回给这个玩家，副手那一份要原样带着组件。
            ItemStack debugStick = new ItemStack(Items.DEBUG_STICK);
            debugStick.set(DataComponents.DEBUG_STICK_STATE, new DebugStickState(Map.of(
                    BuiltInRegistries.BLOCK.wrapAsHolder(Blocks.OAK_LOG), BlockStateProperties.AXIS)));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 2, debugStick));
            actor.send(new ServerboundSetCarriedItemPacket(2));
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.SWAP_ITEM_WITH_OFFHAND, BlockPos.ZERO, Direction.DOWN));
            await("components: the owner gets the components we only shape check after moving them", () -> {
                ItemStack moved = actor.slots.get(OFF_HAND_SLOT);
                if (moved == null || !moved.is(Items.DEBUG_STICK)) {
                    return false;
                }
                DebugStickState state = moved.getOrDefault(DataComponents.DEBUG_STICK_STATE, DebugStickState.EMPTY);
                return state.properties().containsValue(BlockStateProperties.AXIS);
            });

            // 带图案的旗帜：图案要进方块实体，再编成 NBT 发给所有人。
            BlockPos bannerGround = BlockPos.containing(actor.position).offset(2, -1, -2);
            BlockPos banner = bannerGround.above();
            BannerPatternLayers layers = bannerLayers(actor.registries);
            ItemStack bannerItem = new ItemStack(Items.BANNER.white());
            bannerItem.set(DataComponents.BANNER_PATTERNS, layers);
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, bannerItem));
            actor.send(new ServerboundSetCarriedItemPacket(1));
            int placing = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(bannerGround, 1.0), Direction.UP, bannerGround, false),
                    placing));
            await("components: " + actor.player + " gets the ack for the banner", () -> actor.lastAck >= placing);
            await("components: " + observer.player + " sees the banner",
                    () -> observer.blocks.get(banner) != null
                            && observer.blocks.get(banner).is(Blocks.BANNER.white()));
            await("components: the banner patterns reach the observer",
                    () -> layers.equals(bannerPatterns(observer.blockEntityTags.get(banner), observer.registries)));
            await("components: the banner patterns come back to the placer",
                    () -> layers.equals(bannerPatterns(actor.blockEntityTags.get(banner), actor.registries)));
            actor.edits.add(new Edit(banner, observer.blocks.get(banner)));

            // 头颅的档案：我们写的 NBT 要能被官方的 `ResolvableProfile.CODEC` 解回来。
            BlockPos headGround = BlockPos.containing(actor.position).offset(0, -1, -2);
            BlockPos head = headGround.above();
            ResolvableProfile profile = ResolvableProfile.createUnresolved(actor.player);
            ItemStack headItem = new ItemStack(Items.PLAYER_HEAD);
            headItem.set(DataComponents.PROFILE, profile);
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, headItem));
            int placingHead = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(headGround, 1.0), Direction.UP, headGround, false),
                    placingHead));
            await("components: " + actor.player + " gets the ack for the head", () -> actor.lastAck >= placingHead);
            await("components: the head profile reaches the observer",
                    () -> profile.equals(headProfile(observer.blockEntityTags.get(head), observer.registries)));

            // 改了名的箱子：打开时的标题就是那个名字。
            BlockPos chestGround = BlockPos.containing(actor.position).offset(-2, -1, -2);
            BlockPos namedChest = chestGround.above();
            ItemStack chestItem = new ItemStack(Items.CHEST);
            chestItem.set(DataComponents.CUSTOM_NAME, Component.literal(CHEST_NAME));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, chestItem));
            int placingChest = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(chestGround, 1.0), Direction.UP, chestGround, false),
                    placingChest));
            await("components: " + actor.player + " gets the ack for the named chest",
                    () -> actor.lastAck >= placingChest);
            await("components: " + actor.player + " sees the named chest",
                    () -> actor.blocks.get(namedChest) != null && actor.blocks.get(namedChest).is(Blocks.CHEST));
            openChest(actor, namedChest);
            check("components: the menu title is the custom name",
                    actor.openMenuTitle != null && CHEST_NAME.equals(actor.openMenuTitle.getString()));
            actor.send(new ServerboundContainerClosePacket(actor.openContainerId));
            pumpFor(TICK_MILLIS);
            forwardedComponents(actor, observer);

            // 清掉这一段用的槽位，后面几段按空物品栏算。
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, ItemStack.EMPTY));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 2, ItemStack.EMPTY));
            actor.send(new ServerboundSetCreativeModeSlotPacket(OFF_HAND_SLOT, ItemStack.EMPTY));
            actor.send(new ServerboundSetCarriedItemPacket(0));
            await("components: the hands are empty again",
                    () -> isEmpty(remote, EquipmentSlot.OFFHAND) && isEmpty(remote, EquipmentSlot.MAINHAND));
        }

        /**
         * 创造模式放进箱子的锁和自定义文本，另一名玩家打开时要用官方 codec 解得开，内容一样。
         * 带锁的箱子没有钥匙打不开，主手拿着绊线钩才能开。
         */
        private void forwardedComponents(Join actor, Join observer) throws IOException {
            Vec3 actorHome = actor.position;
            Vec3 observerHome = observer.position;
            LockCode key = new LockCode(ItemPredicate.Builder.item()
                    .of(actor.registries.lookupOrThrow(Registries.ITEM), Items.TRIPWIRE_HOOK)
                    .build());
            ItemStack note = new ItemStack(Items.PAPER);
            note.set(DataComponents.CUSTOM_NAME, Component.literal("Sealed Note"));
            note.set(DataComponents.LOCK, key);
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 3, note));
            pumpFor(TICK_MILLIS);

            BlockPos ground = BlockPos.containing(actor.position).offset(3, -1, -1);
            BlockPos chest = ground.above();
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, new ItemStack(Items.CHEST)));
            actor.send(new ServerboundSetCarriedItemPacket(1));
            int placing = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(ground, 1.0), Direction.UP, ground, false),
                    placing));
            await("components: " + actor.player + " gets the ack for the storage chest",
                    () -> actor.lastAck >= placing);
            await("components: " + actor.player + " sees the storage chest",
                    () -> actor.blocks.get(chest) != null && actor.blocks.get(chest).is(Blocks.CHEST));
            openChest(actor, chest);
            int noteSlot = 54 + 3;
            actor.send(actor.click(noteSlot, 0, ContainerInput.QUICK_MOVE));
            await("components: the sealed note moves into the chest",
                    () -> is(actor.menuSlots.get(0), Items.PAPER, 1));
            check("components: the placer still has the custom name",
                    "Sealed Note".equals(actor.menuSlots.get(0).getHoverName().getString()));
            check("components: the placer still has the lock", key.equals(actor.menuSlots.get(0).get(DataComponents.LOCK)));
            actor.send(new ServerboundContainerClosePacket(actor.openContainerId));
            pumpFor(TICK_MILLIS);

            moveClose(observer, new Vec3(chest.getX() + 0.5, SPAWN_Y, chest.getZ() + 1.5), true);
            pumpFor(TICK_MILLIS);
            openChest(observer, chest);
            await("components: the other player sees the sealed note",
                    () -> is(observer.menuSlots.get(0), Items.PAPER, 1));
            ItemStack seen = observer.menuSlots.get(0);
            check("components: the other player reads the same name",
                    "Sealed Note".equals(seen.getHoverName().getString()));
            check("components: the other player reads the same lock", key.equals(seen.get(DataComponents.LOCK)));
            check("components: the lock matches a tripwire hook",
                    seen.get(DataComponents.LOCK).predicate().test(new ItemStack(Items.TRIPWIRE_HOOK)));
            check("components: the lock rejects a stone",
                    !seen.get(DataComponents.LOCK).predicate().test(new ItemStack(Items.STONE)));
            observer.send(new ServerboundContainerClosePacket(observer.openContainerId));
            pumpFor(TICK_MILLIS);

            BlockPos vaultGround = BlockPos.containing(actor.position).offset(3, -1, 1);
            BlockPos vault = vaultGround.above();
            ItemStack locked = new ItemStack(Items.CHEST);
            locked.set(DataComponents.CUSTOM_NAME, Component.literal("Vault"));
            locked.set(DataComponents.LOCK, key);
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, locked));
            actor.send(new ServerboundSetCarriedItemPacket(1));
            int placingVault = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(vaultGround, 1.0), Direction.UP, vaultGround, false),
                    placingVault));
            await("components: " + actor.player + " gets the ack for the locked chest",
                    () -> actor.lastAck >= placingVault);
            await("components: " + actor.player + " sees the locked chest",
                    () -> actor.blocks.get(vault) != null && actor.blocks.get(vault).is(Blocks.CHEST));

            observer.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, ItemStack.EMPTY));
            observer.send(new ServerboundSetCarriedItemPacket(0));
            moveClose(observer, new Vec3(vault.getX() + 0.5, SPAWN_Y, vault.getZ() + 1.5), true);
            pumpFor(TICK_MILLIS);
            observer.openMenuType = null;
            int messages = observer.systemMessages.size();
            int refused = observer.nextSequence();
            observer.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(vault, 1.0), Direction.UP, vault, false),
                    refused));
            await("components: " + observer.player + " gets the ack for the locked chest",
                    () -> observer.lastAck >= refused);
            pumpFor(TICK_MILLIS * 3);
            check("components: a locked chest stays closed without the key", observer.openMenuType == null);
            check("components: the lock notice is an overlay",
                    observer.systemMessages.size() > messages
                            && observer.systemMessages.get(observer.systemMessages.size() - 1).overlay());

            observer.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, new ItemStack(Items.TRIPWIRE_HOOK)));
            observer.send(new ServerboundSetCarriedItemPacket(0));
            pumpFor(TICK_MILLIS);
            openChest(observer, vault);
            check("components: the key opens the locked chest",
                    observer.openMenuTitle != null && "Vault".equals(observer.openMenuTitle.getString()));
            observer.send(new ServerboundContainerClosePacket(observer.openContainerId));
            pumpFor(TICK_MILLIS);
            // 后面的箱子测试还站在原来的箱子旁边。分步走回去：一个包挪太远会被移动校验拉回。
            // The later chest test still stands beside the original chest. Walk back in steps, since one
            // packet that moves too far is pulled back by movement validation.
            moveClose(actor, actorHome, true);
            moveClose(observer, observerHome, true);
            pumpFor(TICK_MILLIS);
        }

        /** 一面红色花朵图案的旗帜，和探针放下去的那一面一样。 */
        private static BannerPatternLayers bannerLayers(RegistryAccess.Frozen registries) {
            Holder<BannerPattern> flower = registries
                    .lookupOrThrow(Registries.BANNER_PATTERN)
                    .getOrThrow(BannerPatterns.FLOWER);
            return new BannerPatternLayers(List.of(new BannerPatternLayers.Layer(flower, DyeColor.RED)));
        }

        /** 方块实体数据里的旗帜图案，按官方 `BannerPatternLayers.CODEC` 解。 */
        private static BannerPatternLayers bannerPatterns(CompoundTag tag, RegistryAccess.Frozen registries) {
            Tag patterns = tag == null ? null : tag.get("patterns");
            if (patterns == null) {
                return null;
            }
            return BannerPatternLayers.CODEC
                    .parse(registries.createSerializationContext(NbtOps.INSTANCE), patterns)
                    .result()
                    .orElse(null);
        }

        /** 方块实体数据里的头颅档案，按官方 `ResolvableProfile.CODEC` 解。 */
        private static ResolvableProfile headProfile(CompoundTag tag, RegistryAccess.Frozen registries) {
            Tag profile = tag == null ? null : tag.get("profile");
            if (profile == null) {
                return null;
            }
            return ResolvableProfile.CODEC
                    .parse(registries.createSerializationContext(NbtOps.INSTANCE), profile)
                    .result()
                    .orElse(null);
        }

        /**
         * 下落的沙子被客户端看到：生成、往下移动、落地后变回方块。
         * 打火石点燃的 TNT 出现，大约 80 tick 后炸掉旁边的石头；红石块也会点燃另一块 TNT。
         *
         * The client sees a falling sand block spawn, move down, and become a block again.
         * Flint-and-steel TNT appears and breaks a neighbouring stone after about 80 ticks.
         * A redstone block lights a second TNT.
         */
        private void worldEntities(Join actor, Join observer) throws IOException {
            Vec3 origin = actor.position;
            BlockPos feet = BlockPos.containing(origin);
            // 柱子要够高，下落才会超过跟踪间隔，客户端才看得到移动。人得跟着往上走，创造模式够不着 40 格。
            // The pillar has to be tall enough that the fall outlasts the tracking interval, so the client
            // sees a move. The player has to climb with it: creative reach cannot touch a 40-block column.
            BlockPos columnBase = feet.offset(4, -1, -4);
            actor.send(new ServerboundSetCarriedItemPacket(1));
            for (int i = 0; i < 40; i++) {
                BlockPos clicked = columnBase.above(i);
                if (i % 3 == 0) {
                    actor.moveTo(new Vec3(clicked.getX() - 1.5, clicked.getY() + 1.0, clicked.getZ() + 0.5), false);
                }
                useOn(actor, Items.STONE, clicked, Direction.UP, Vec3.upFromBottomCenterOf(clicked, 1.0));
            }
            BlockPos support = columnBase.above(40);
            actor.moveTo(new Vec3(support.getX() - 1.5, support.getY(), support.getZ() + 0.5), false);
            useOn(actor, Items.SAND, support, Direction.EAST, Vec3.atCenterOf(support).add(0.5, 0.0, 0.0));
            await("falling: the observer sees the falling block", 10_000,
                    () -> findEntity(observer, EntityTypes.FALLING_BLOCK) != null);
            int fallingId = findEntity(observer, EntityTypes.FALLING_BLOCK);
            Remote falling = observer.remotes.get(fallingId);
            check("falling: the block state is sand", falling.data == Block.getId(Blocks.SAND.defaultBlockState()));
            double spawnedY = falling.position.y;
            int seen = falling.moves + falling.syncs;
            await("falling: the falling block moves", 10_000, () -> {
                Remote remote = observer.remotes.get(fallingId);
                return remote != null && remote.moves + remote.syncs > seen;
            });
            Remote moved = observer.remotes.get(fallingId);
            check("falling: the block is lower than where it spawned", moved != null && moved.position.y < spawnedY);
            BlockPos landing = columnBase.east().above();
            BlockState sand = Blocks.SAND.defaultBlockState();
            await("falling: the sand lands", 15_000, () -> sand.equals(observer.blocks.get(landing)));
            await("falling: the entity is removed", 10_000, () -> !observer.remotes.containsKey(fallingId));
            check("falling: the landing update precedes a matching transient block",
                    sand.equals(observer.transientBlocks.get(landing)));
            String placed = landing.toShortString() + " " + Block.getId(sand);
            check("falling: update and transient block precede removal at the landing position",
                    java.util.Collections.indexOfSubList(observer.events, List.of(
                            "block " + placed, "transient " + placed, "remove " + fallingId)) >= 0);
            actor.edits.add(new Edit(landing, sand));

            BlockPos tntGround = feet.offset(0, -1, 20);
            // 站在旁边，不要站进即将放下去的 TNT 里。
            // Stand beside the spot so the player is not inside the TNT about to be placed.
            moveClose(actor, new Vec3(tntGround.getX() - 1.5, origin.y, tntGround.getZ() + 0.5), true);
            useOn(actor, Items.TNT, tntGround, Direction.UP, Vec3.upFromBottomCenterOf(tntGround, 1.0));
            BlockPos tnt = tntGround.above();
            useOn(actor, Items.STONE, tnt, Direction.NORTH, Vec3.atCenterOf(tnt).add(0.0, 0.0, -0.5));
            BlockPos broken = tnt.north();
            await("tnt: the stone next to it is there", () -> observer.blocks.get(broken) != null && observer.blocks.get(broken).is(Blocks.STONE));
            // 按服务端的游戏刻量引信（时间包每 20 刻一个），机器忙时墙钟会拉长。
            // Time the fuse in server game ticks (a time packet every 20 ticks); a busy machine
            // stretches the wall clock.
            long started = observer.gameTime;
            useOn(actor, Items.FLINT_AND_STEEL, tnt, Direction.UP, Vec3.upFromBottomCenterOf(tnt, 1.0));
            await("tnt: the observer sees the primed tnt", 10_000, () -> findEntity(observer, EntityTypes.TNT) != null);
            int tntId = findEntity(observer, EntityTypes.TNT);
            Remote primed = observer.remotes.get(tntId);
            int primedSeen = primed == null ? 0 : primed.moves + primed.syncs;
            await("tnt: the primed tnt moves", 10_000, () -> {
                Remote remote = observer.remotes.get(tntId);
                return remote != null && remote.moves + remote.syncs > primedSeen;
            });
            await("tnt: the explosion breaks the stone", 20_000,
                    () -> Blocks.AIR.defaultBlockState().equals(observer.blocks.get(broken)));
            long elapsed = observer.gameTime - started;
            check("tnt: the explosion waits about 80 ticks", started >= 0 && elapsed >= 40 && elapsed <= 400);
            await("tnt: the primed tnt is removed", 10_000, () -> !observer.remotes.containsKey(tntId));
            // 爆炸把这两格变回空气。后来的玩家只从区块第 0 段记录 y < -60 的空气，
            // 这里的空气和原来的空气分不出来，所以不记成改动。
            // The blast turns these cells back into air. A later player only records air below y=-60
            // from chunk section 0, so this air is indistinguishable from the original cell.

            BlockPos redGround = feet.offset(-20, -1, 0);
            moveClose(actor, new Vec3(redGround.getX() - 1.5, origin.y, redGround.getZ() + 0.5), true);
            useOn(actor, Items.TNT, redGround, Direction.UP, Vec3.upFromBottomCenterOf(redGround, 1.0));
            BlockPos redTnt = redGround.above();
            useOn(actor, Items.REDSTONE_BLOCK, redTnt, Direction.NORTH, Vec3.atCenterOf(redTnt).add(0.0, 0.0, -0.5));
            await("tnt: redstone lights another primed tnt", 10_000, () -> findEntity(observer, EntityTypes.TNT) != null);
            await("tnt: the redstone-lit block is gone", 10_000,
                    () -> Blocks.AIR.defaultBlockState().equals(observer.blocks.get(redTnt)));
            moveClose(actor, origin, true);
            actor.send(new ServerboundSetCarriedItemPacket(0));
        }

        /**
         * 拴绳结与画的左键摧毁路径：真包验证左键拴绳结移除结、播解绳音、掉拴绳，挂画让旁边的幽匿感测体收到频率 14
         * 的振动（`ENTITY_PLACE`），左键画移除画、播破坏音；两次摧毁都让旁边的感测体收到频率 15 的振动（`ENTITY_DIE`）。
         * 频率靠感测体后面的比较器和红石线读出来：比较器只在感测体激活时输出最后一次振动的频率。
         *
         * <p>场地搭在地面上方 {@link #ATTACHED_PLATFORM_RISE} 格的石台上：感测体只听 8 格以内，超平坦地上自然刷出的
         * 生物（史莱姆区块里的史莱姆落地是频率 2）够不着，台上又离玩家不到 24 格、刷不出生物，所以飞向感测体的振动只会
         * 来自探针自己的动作。每次动手前先确认感测体待命、读数为 0、再过一段也没有振动飞向它；动手后第一道飞向它的振动
         * 必须从动作发生的那一格出发、一格走一刻，读数随后变成预期的频率。中途失败也把人送回原处，后面的段不受连累。
         *
         * <p>Left-click destruction of a leash knot and a painting over real packets: the knot goes,
         * `LEAD_UNTIED` plays and the leashed pig drops its lead; hanging the painting sends a
         * frequency 14 vibration (`ENTITY_PLACE`) to a sculk sensor nearby; the painting goes and its
         * break sound plays; both deaths send a frequency 15 vibration (`ENTITY_DIE`) to the sensor
         * nearby. The frequency is read off a comparator and redstone wire behind the sensor: the
         * comparator outputs the last vibration frequency while the sensor is active.
         *
         * <p>The site sits on a stone platform {@link #ATTACHED_PLATFORM_RISE} blocks above the
         * ground: a sensor only hears 8 blocks, so mobs spawned on the superflat ground (a slime
         * landing in a slime chunk is frequency 2) are out of reach, and nothing spawns on the
         * platform within 24 blocks of the player; every vibration heading for a sensor comes from
         * the probe's own steps. Before each step the sensor must be inactive with no readout and
         * stay quiet for a while; after it the first vibration heading for the sensor must start in
         * the step's cell and travel a tick per block, and the readout must show the expected
         * frequency. A failure midway still sends the player back, so later sections start where
         * they expect.
         */
        private void attachedDestroy(Join actor, Join observer) throws IOException {
            Vec3 origin = actor.position;
            BlockPos feet = BlockPos.containing(origin);
            BlockPos fence = feet.offset(10, ATTACHED_PLATFORM_RISE, 20);
            BlockPos sensor1 = fence.east(2);
            BlockPos wall = fence.south(4);
            BlockPos sensor2 = wall.south().east(2);
            BlockPos paintingCell = wall.south();
            // 猪站在栅栏北边：去墙那边的路离它够远，拴绳掉下来不会被顺手捡走；它离画的感测体也超过 8 格。
            // The pig stands north of the fence, away from the path to the wall, so the lead it drops
            // is not picked up on the way; it is also more than 8 blocks from the painting's sensor.
            Vec3 pigAt = new Vec3(fence.getX() + 0.5, fence.getY(), fence.getZ() - 2.5);
            BlockPos platformFrom = fence.offset(-1, -1, -4);
            BlockPos platformTo = fence.offset(3, -1, 8);
            try {
                actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                        "fill %d %d %d %d %d %d minecraft:stone", platformFrom.getX(), platformFrom.getY(),
                        platformFrom.getZ(), platformTo.getX(), platformTo.getY(), platformTo.getZ())));
                await("attached destroy: the platform appears", 10_000,
                        () -> isStone(actor.blocks.get(platformFrom)) && isStone(actor.blocks.get(platformTo)));
                moveClose(actor, new Vec3(fence.getX() + 0.5, fence.getY(), fence.getZ() + 2.5), true);
                actor.send(new ServerboundSetCarriedItemPacket(1));
                useOn(actor, Items.OAK_FENCE, fence.below(), Direction.UP,
                        Vec3.upFromBottomCenterOf(fence.below(), 1.0));
                placeSensorWithReadout(actor, observer, sensor1, "knot");

                actor.send(new ServerboundChatCommandPacket(
                        "summon minecraft:pig " + pigAt.x + " " + pigAt.y + " " + pigAt.z + " {NoAI:1b}"));
                await("attached destroy: summoned pig appears", 10_000,
                        () -> findEntityNear(observer, EntityTypes.PIG, pigAt, 1.0) != null);
                int pigId = findEntityNear(observer, EntityTypes.PIG, pigAt, 1.0);

                // 给玩家一根拴绳，右键猪拴上，再右键栅栏结上拴绳结。
                // Give the actor a lead, leash the pig, then bind it onto the oak fence.
                actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, new ItemStack(Items.LEAD)));
                actor.send(new ServerboundSetCarriedItemPacket(1));
                int ownSwingsBefore = actor.ownSwings;
                actor.send(new ServerboundInteractPacket(pigId, InteractionHand.MAIN_HAND, Vec3.ZERO, false));
                useOn(actor, Items.LEAD, fence, Direction.UP, Vec3.upFromBottomCenterOf(fence, 1.0));
                Vec3 fenceCenter = Vec3.atCenterOf(fence);
                await("attached destroy: leash knot appears on fence", 10_000,
                        () -> findEntityNear(observer, EntityTypes.LEASH_KNOT, fenceCenter, 1.5) != null);
                int knotId = findEntityNear(observer, EntityTypes.LEASH_KNOT, fenceCenter, 1.5);
                // 拴猪、拴到栅栏上都是 `SUCCESS_SERVER`：服务端让本人也看到自己挥手。
                // Both leash steps answer `SUCCESS_SERVER`: the server shows the actor their own swing.
                await("attached destroy: leashing swings the actor's own arm", 10_000,
                        () -> actor.ownSwings >= ownSwingsBefore + 2);
                // 拴猪和结绳都发振动，感测体先亮一次；等它冷却完、静下来再动手。
                // Leashing and tying vibrate, so the sensor fires once; act only after it is quiet again.
                settleSensor(observer, sensor1, "knot", "the leash");
                awaitQuietSensor(actor, observer, sensor1, "knot");

                // 声音按 16 格广播，观察者离得远；听声音看动手的人。
                // Sounds reach 16 blocks and the observer is farther away; listen on the actor.
                int soundsBefore = actor.sounds.size();
                int itemsBefore = observer.itemIds.size();
                int knotVibrations = vibrationsTo(actor, sensor1).size();
                actor.send(new ServerboundAttackPacket(knotId));
                await("attached destroy: left-click removes leash knot", 10_000,
                        () -> !observer.remotes.containsKey(knotId));
                await("attached destroy: left-click plays lead untied sound", 10_000,
                        () -> hasSoundSince(actor, soundsBefore, SoundEvents.LEAD_UNTIED));
                awaitVibration(actor, observer, sensor1, knotVibrations, fence, 15, "the knot's death");
                await("attached destroy: leashed pig drops a lead item", 10_000,
                        () -> hasItemSince(observer, itemsBefore, Items.LEAD));

                // 沿石台走到墙前（4 格一步），挂一张画在石头南面，再左键打掉。
                // Walk along the platform to the wall (one 4-block step), hang a painting on the south
                // face of a stone block and punch it off.
                actor.moveTo(new Vec3(wall.getX() + 0.5, wall.getY(), wall.getZ() + 2.5), true);
                pumpFor(TICK_MILLIS * 2);
                useOn(actor, Items.STONE, wall.below(), Direction.UP,
                        Vec3.upFromBottomCenterOf(wall.below(), 1.0));
                await("attached destroy: the painting's wall appears", 10_000,
                        () -> isStone(observer.blocks.get(wall)));
                placeSensorWithReadout(actor, observer, sensor2, "painting");
                awaitQuietSensor(actor, observer, sensor2, "painting");
                int hangVibrations = vibrationsTo(actor, sensor2).size();
                useOn(actor, Items.PAINTING, wall, Direction.SOUTH,
                        Vec3.atCenterOf(wall).add(0.0, 0.0, 0.5));
                Vec3 paintingCenter = Vec3.atCenterOf(paintingCell);
                await("attached destroy: painting appears on wall", 10_000,
                        () -> findEntityNear(observer, EntityTypes.PAINTING, paintingCenter, 1.5) != null);
                int paintingId = findEntityNear(observer, EntityTypes.PAINTING, paintingCenter, 1.5);
                // 官方 `HangingEntityItem.useOn` 在画的位置发 `ENTITY_PLACE`。
                // Vanilla `HangingEntityItem.useOn` emits `ENTITY_PLACE` at the painting.
                awaitVibration(actor, observer, sensor2, hangVibrations, paintingCell, 14, "hanging the painting");
                awaitQuietSensor(actor, observer, sensor2, "painting");

                int paintingSoundsBefore = actor.sounds.size();
                int deathVibrations = vibrationsTo(actor, sensor2).size();
                actor.send(new ServerboundAttackPacket(paintingId));
                await("attached destroy: left-click removes painting", 10_000,
                        () -> !observer.remotes.containsKey(paintingId));
                await("attached destroy: left-click plays painting break sound", 10_000,
                        () -> hasSoundSince(actor, paintingSoundsBefore, SoundEvents.PAINTING_BREAK));
                awaitVibration(actor, observer, sensor2, deathVibrations, paintingCell, 15, "the painting's death");
            } finally {
                // 中途失败也回原处：后面几段从这里出发。 / Come back even after a failure: later sections start here.
                moveClose(actor, origin, true);
                actor.send(new ServerboundSetCarriedItemPacket(0));
            }
        }

        private static boolean isStone(BlockState state) {
            return state != null && state.is(Blocks.STONE);
        }

        /**
         * 在 {@code sensor} 放幽匿感测体，南边一格放比较器（玩家面朝南放，比较器朝北，从北边的感测体取信号），
         * 再南一格放红石线；红石线的强度就是感测体激活时最后一次振动的频率。
         *
         * Place a sculk sensor at {@code sensor}, a comparator one block south (placed while
         * facing south, so it faces north and reads the sensor) and redstone wire south of that;
         * the wire's power is the last vibration frequency while the sensor is active.
         */
        private void placeSensorWithReadout(Join actor, Join observer, BlockPos sensor, String what)
                throws IOException {
            BlockPos comparator = sensor.south();
            BlockPos wire = sensor.south(2);
            observer.watch(sensor);
            observer.watch(wire);
            actor.send(new ServerboundMovePlayerPacket.Rot(0.0f, 0.0f, true, false));
            useOn(actor, Items.SCULK_SENSOR, sensor.below(), Direction.UP,
                    Vec3.upFromBottomCenterOf(sensor.below(), 1.0));
            useOn(actor, Items.COMPARATOR, comparator.below(), Direction.UP,
                    Vec3.upFromBottomCenterOf(comparator.below(), 1.0));
            useOn(actor, Items.REDSTONE, wire.below(), Direction.UP,
                    Vec3.upFromBottomCenterOf(wire.below(), 1.0));
            await("attached destroy: the " + what + " sensor and its comparator readout appear", 10_000, () -> {
                BlockState placedSensor = observer.blocks.get(sensor);
                BlockState placedComparator = observer.blocks.get(comparator);
                BlockState placedWire = observer.blocks.get(wire);
                return placedSensor != null && placedSensor.is(Blocks.SCULK_SENSOR)
                        && placedComparator != null && placedComparator.is(Blocks.COMPARATOR)
                        && placedComparator.getValue(net.minecraft.world.level.block.ComparatorBlock.FACING)
                                == Direction.NORTH
                        && placedWire != null && placedWire.is(Blocks.REDSTONE_WIRE);
            });
            // 放这几块本身也是振动。 / Placing these blocks vibrates too.
            settleSensor(observer, sensor, what, "its readout");
        }

        /**
         * 等感测体被前面的动作（{@code cause}）激活过、冷却完回到待命。
         * Wait for the sensor to fire on the preceding step ({@code cause}) and settle.
         */
        private void settleSensor(Join observer, BlockPos sensor, String what, String cause) throws IOException {
            await("attached destroy: " + cause + " fires the " + what + " sensor", 10_000,
                    () -> isSculkPhase(observer.blocks.get(sensor), SculkSensorPhase.ACTIVE),
                    () -> sensorScene(observer, sensor));
            await("attached destroy: the " + what + " sensor settles after " + cause, 10_000,
                    () -> isSculkPhase(observer.blocks.get(sensor), SculkSensorPhase.INACTIVE),
                    () -> sensorScene(observer, sensor));
        }

        /**
         * 动手前感测体要静下来：观察者看到它待命、读数为 0，再过 {@link #SENSOR_QUIET_TICKS} 刻（比 8 格的最长飞行
         * 再多两刻）还是这样，动手的人也没再收到飞向它的振动。石台上没有别的振动源，所以这一步一定成立；不成立就是
         * 服务端多发了振动，打出现场。
         *
         * Before a step the sensor must be quiet: the observer sees it inactive with no readout,
         * still so after {@link #SENSOR_QUIET_TICKS} ticks (the longest 8-block flight plus two),
         * and the actor got no further vibration heading for it. Nothing else vibrates on the
         * platform, so this always holds; when it does not, the server sent an extra vibration and
         * the scene is printed.
         */
        private void awaitQuietSensor(Join actor, Join observer, BlockPos sensor, String what) throws IOException {
            String idle = "attached destroy: the " + what + " sensor is idle with no readout";
            await(idle, 10_000,
                    () -> isSculkPhase(observer.blocks.get(sensor), SculkSensorPhase.INACTIVE)
                            && readoutPower(observer, sensor) == 0,
                    () -> sensorScene(observer, sensor));
            int vibrations = vibrationsTo(actor, sensor).size();
            pumpFor(TICK_MILLIS * SENSOR_QUIET_TICKS);
            String quiet = "attached destroy: nothing else vibrates the " + what + " sensor";
            boolean stayed = vibrationsTo(actor, sensor).size() == vibrations
                    && isSculkPhase(observer.blocks.get(sensor), SculkSensorPhase.INACTIVE)
                    && readoutPower(observer, sensor) == 0;
            check(quiet, stayed, () -> sensorScene(observer, sensor));
            if (!stayed) {
                throw new StepFailed(quiet);
            }
        }

        /**
         * 动手（{@code cause}）之后：第一道飞向感测体的振动从 {@code source} 那一格出发、一格走一刻
         * （`Mth.floor(distance)`），感测体随后以 {@code frequency} 激活，读数就是这个频率。
         *
         * After the step ({@code cause}): the first vibration heading for the sensor starts in the
         * cell {@code source} and travels a tick per block (`Mth.floor(distance)`), and the sensor
         * then fires with the readout at {@code frequency}.
         */
        private void awaitVibration(Join actor, Join observer, BlockPos sensor, int before, BlockPos source,
                int frequency, String cause) throws IOException {
            await("attached destroy: " + cause + " sends a vibration to the sensor", 10_000,
                    () -> vibrationsTo(actor, sensor).size() > before, () -> sensorScene(observer, sensor));
            ClientboundLevelParticlesPacket first = vibrationsTo(actor, sensor).get(before);
            Vec3 from = new Vec3(first.x(), first.y(), first.z());
            int arrival = ((net.minecraft.core.particles.VibrationParticleOption) first.particle()).getArrivalInTicks();
            check("attached destroy: the vibration from " + cause + " starts in its cell",
                    BlockPos.containing(from).equals(source),
                    () -> "from " + from + ", expected the cell " + source.toShortString() + "; "
                            + sensorScene(observer, sensor));
            int travel = net.minecraft.util.Mth.floor((float) from.distanceTo(Vec3.atCenterOf(sensor)));
            check("attached destroy: the vibration from " + cause + " travels a tick per block", arrival == travel,
                    () -> "arrives in " + arrival + " ticks, expected " + travel + "; " + sensorScene(observer, sensor));
            await("attached destroy: " + cause + " reaches the sensor at frequency " + frequency, 10_000,
                    () -> readoutPower(observer, sensor) == frequency, () -> sensorScene(observer, sensor));
        }

        /**
         * {@code client} 收到的、飞向 {@code sensor} 的振动粒子，按到达顺序。官方在振动被选中、开始飞的那一刻
         * 从事件发生的位置发一个，32 格内的玩家都收得到。
         *
         * The vibration particles heading for {@code sensor} that {@code client} received, in
         * order. Vanilla sends one from the event's position when the vibration is picked and
         * starts flying; players within 32 blocks receive it.
         */
        private static List<ClientboundLevelParticlesPacket> vibrationsTo(Join client, BlockPos sensor) {
            List<ClientboundLevelParticlesPacket> found = new ArrayList<>();
            for (ClientboundLevelParticlesPacket packet : client.particles) {
                if (packet.particle() instanceof net.minecraft.core.particles.VibrationParticleOption vibration
                        && vibration.getDestination()
                                instanceof net.minecraft.world.level.gameevent.BlockPositionSource destination
                        && destination.pos().equals(sensor)) {
                    found.add(packet);
                }
            }
            return found;
        }

        /** 感测体后面红石线的强度。 / Power of the wire behind the sensor. */
        private static int readoutPower(Join observer, BlockPos sensor) {
            BlockState wire = observer.blocks.get(sensor.south(2));
            return wire != null && wire.is(Blocks.REDSTONE_WIRE)
                    ? wire.getValue(net.minecraft.world.level.block.RedstoneWireBlock.POWER)
                    : -1;
        }

        /**
         * 等待不过时的现场：感测体、读数、10 格内的实体、各客户端收到的飞向它的振动（起点和飞行刻数），
         * 以及观察者看到的感测体和读数的变化序列（墙钟毫秒、最近的游戏刻）。
         *
         * The scene when a wait fails: the sensor, the readout, entities within 10 blocks, the
         * vibrations heading for it that each client received (start and flight ticks), and the
         * changes of the sensor and its readout the observer saw (wall-clock millisecond, latest
         * game time).
         */
        private String sensorScene(Join observer, BlockPos sensor) {
            StringBuilder nearby = new StringBuilder();
            Vec3 center = Vec3.atCenterOf(sensor);
            for (var entry : observer.remotes.entrySet()) {
                Remote remote = entry.getValue();
                if (remote.position != null && remote.position.distanceToSqr(center) <= 100.0) {
                    nearby.append(' ').append(BuiltInRegistries.ENTITY_TYPE.getKey(remote.type).getPath())
                            .append('@').append(remote.position);
                }
            }
            StringBuilder vibrations = new StringBuilder();
            for (Join client : clients) {
                for (ClientboundLevelParticlesPacket packet : vibrationsTo(client, sensor)) {
                    vibrations.append(' ').append(client.player).append(":(").append(packet.x()).append(", ")
                            .append(packet.y()).append(", ").append(packet.z()).append(")/")
                            .append(((net.minecraft.core.particles.VibrationParticleOption) packet.particle())
                                    .getArrivalInTicks());
                }
            }
            List<String> history = new ArrayList<>();
            for (Map.Entry<BlockPos, String> change : observer.watchLog) {
                if (change.getKey().equals(sensor) || change.getKey().equals(sensor.south(2))) {
                    history.add(change.getValue());
                }
            }
            return "sensor " + observer.blocks.get(sensor) + ", readout " + readoutPower(observer, sensor)
                    + ", within 10:" + nearby + ", vibrations:" + vibrations + ", history: "
                    + String.join(" | ", history);
        }

        /**
         * 观察者看得到的、离 {@code near} 不超过 {@code radius} 的最近一个这种实体，没有时是 null。
         *
         * The nearest entity of this type within {@code radius} of {@code near} that the
         * observer can see, or null.
         */
        private Integer findEntityNear(Join join, EntityType<?> type, Vec3 near, double radius) {
            Integer best = null;
            double bestDistance = radius * radius;
            for (var entry : join.remotes.entrySet()) {
                Remote remote = entry.getValue();
                if (remote.type != type || remote.position == null) {
                    continue;
                }
                double distance = remote.position.distanceToSqr(near);
                if (distance <= bestDistance) {
                    best = entry.getKey();
                    bestDistance = distance;
                }
            }
            return best;
        }

        private static boolean isSculkPhase(BlockState state, SculkSensorPhase expected) {
            return state != null && state.is(Blocks.SCULK_SENSOR)
                    && state.getValue(SculkSensorBlock.PHASE) == expected;
        }

        private static boolean hasSoundSince(Join client, int since, net.minecraft.sounds.SoundEvent expected) {
            for (int i = since; i < client.sounds.size(); i += 1) {
                if (client.sounds.get(i).getSound().value() == expected) {
                    return true;
                }
            }
            return false;
        }

        private static boolean hasItemSince(Join client, int since, Item expected) {
            for (int i = since; i < client.itemIds.size(); i += 1) {
                if (hasStackCount(client, client.itemIds.get(i), expected, 1)) {
                    return true;
                }
            }
            return false;
        }

        /**
         * 观察者目前看得到的这种实体，没有时是 null。
         *
         * The entity of this type the observer can currently see, or null.
         */
        private Integer findEntity(Join join, EntityType<?> type) {
            for (var entry : join.remotes.entrySet()) {
                if (entry.getValue().type == type) {
                    return entry.getKey();
                }
            }
            return null;
        }

        /**
         * 官方客户端保存书与笔再署名。署名不改本地物品，服务端必须把成书同步回来，
         * 标题、作者和页面用官方组件 codec 解出来。
         */
        private void books(Join actor) throws IOException {
            int inventorySlot = 4;
            int menuSlot = HOTBAR_START + inventorySlot;
            List<String> pages = List.of("Hello", "第二页");
            actor.send(new ServerboundSetCreativeModeSlotPacket(menuSlot, new ItemStack(Items.WRITABLE_BOOK)));
            actor.send(new ServerboundEditBookPacket(inventorySlot, pages, Optional.empty()));
            await("book: the edited pages come back", () -> writablePages(actor.slots.get(menuSlot), pages));
            check("book: editing keeps it a book and quill", actor.slots.get(menuSlot).is(Items.WRITABLE_BOOK));

            String title = "My Title";
            actor.send(new ServerboundEditBookPacket(inventorySlot, pages, Optional.of(title)));
            await("book: signing turns it into a written book",
                    () -> actor.slots.getOrDefault(menuSlot, ItemStack.EMPTY).is(Items.WRITTEN_BOOK));
            ItemStack stack = actor.slots.get(menuSlot);
            WrittenBookContent book = stack.get(DataComponents.WRITTEN_BOOK_CONTENT);
            check("book: the written content is present", book != null);
            if (book == null) {
                return;
            }
            check("book: the count is unchanged", stack.getCount() == 1);
            check("book: the title matches", title.equals(book.title().raw()));
            check("book: the title was not filtered", book.title().filtered().isEmpty());
            check("book: the author is the player name", actor.player.equals(book.author()));
            check("book: generation is the original", book.generation() == 0);
            check("book: the book is already resolved", book.resolved());
            check("book: the pages match and were not filtered", writtenPages(book, pages));

            int before = actor.openBooks;
            actor.send(new ServerboundSetCarriedItemPacket(inventorySlot));
            int using = actor.nextSequence();
            actor.send(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, using, 0.0f, 0.0f));
            await("book: using a written book opens it",
                    () -> actor.openBooks == before + 1 && actor.openBook == InteractionHand.MAIN_HAND);
            check("book: the open book is in the main hand", actor.openBook == InteractionHand.MAIN_HAND);

            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 5, new ItemStack(Items.WRITABLE_BOOK)));
            actor.send(new ServerboundSetCarriedItemPacket(5));
            int quill = actor.nextSequence();
            actor.send(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, quill, 0.0f, 0.0f));
            await("book: using a book and quill is acked", () -> actor.lastAck >= quill);
            check("book: a book and quill does not open", actor.openBooks == before + 1);
        }

        /** 书与笔的页面：原文对得上，没有过滤文本。 */
        private static boolean writablePages(ItemStack stack, List<String> pages) {
            if (stack == null || !stack.is(Items.WRITABLE_BOOK)) {
                return false;
            }
            WritableBookContent content = stack.get(DataComponents.WRITABLE_BOOK_CONTENT);
            if (content == null || content.pages().size() != pages.size()) {
                return false;
            }
            for (int i = 0; i < pages.size(); i++) {
                var page = content.pages().get(i);
                if (!pages.get(i).equals(page.raw()) || page.filtered().isPresent()) {
                    return false;
                }
            }
            return true;
        }

        /** 成书的页面是字面文本组件。 */
        private static boolean writtenPages(WrittenBookContent book, List<String> pages) {
            if (book.pages().size() != pages.size()) {
                return false;
            }
            for (int i = 0; i < pages.size(); i++) {
                var page = book.pages().get(i);
                if (!pages.get(i).equals(page.raw().getString()) || page.filtered().isPresent()) {
                    return false;
                }
            }
            return true;
        }

        /**
         * 箱子：打开、放进物品、关上、再打开还在，另一名玩家打开能看到同一份内容。
         * 打开和关闭的人数也通过方块事件同步给附近的人。
         */
        private void containers(Join opener, Join watcher) throws IOException {
            BlockPos chest = chestOf(opener);
            // 快捷栏第 3 格放苹果，后面 Shift 点击把它推进箱子。官方不回应这个包，
            // 所以内容要等打开菜单时的完整内容来确认。
            opener.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 3, new ItemStack(Items.APPLE, 7)));
            pumpFor(TICK_MILLIS);

            int openerEvents = opener.blockEvents.size();
            int watcherEvents = watcher.blockEvents.size();
            int firstId = openChest(opener, chest);
            check("container: the chest menu is three rows", MenuType.GENERIC_9x3.equals(opener.openMenuType));
            check("container: the chest menu has sixty-three slots", opener.lastContent.size() == 63);
            check("container: a new menu starts at state one", opener.lastContentState == 1);
            check("container: the apple is in the opened inventory",
                    is(opener.menuSlots.get(54 + 3), Items.APPLE, 7));
            await("container: the open event reaches both players",
                    () -> chestEventCount(opener, chest, openerEvents) == 1
                            && chestEventCount(watcher, chest, watcherEvents) == 1);
            check("container: opening sets the open count to one", lastChestEvent(opener, chest).getB1() == 1);

            // 箱子有 27 格，后面是玩家背包 27 格，再往后才是快捷栏，所以快捷栏第 3 格是 54 + 3。
            int clickState = opener.menuStateId;
            int hotbarSlot = 54 + 3;
            opener.send(opener.click(hotbarSlot, 0, ContainerInput.QUICK_MOVE));
            await("container: shift-click moves the apple into the chest",
                    () -> is(opener.menuSlots.get(0), Items.APPLE, 7)
                            && opener.menuSlots.getOrDefault(hotbarSlot, ItemStack.EMPTY).isEmpty());
            check("container: two slots changed, one state id each", opener.menuStateId == clickState + 2);
            check("container: the shifted stack keeps its count", opener.menuSlots.get(0).getCount() == 7);

            opener.send(new ServerboundContainerClosePacket(opener.openContainerId));
            await("container: closing brings the open count to zero",
                    () -> isClosedChest(opener, chest));

            // 再打开，苹果还在。菜单 ID 换了，内容从头发。
            int secondId = openChest(opener, chest);
            check("container: reopening uses a new container id", secondId != firstId);
            check("container: the apple was kept", is(opener.menuSlots.get(0), Items.APPLE, 7));
            check("container: the reopened menu starts at state one", opener.lastContentState == 1);

            // 第二名玩家走到箱子旁边再打开，看到同一份内容，开盖人数变成二。
            moveClose(watcher, new Vec3(chest.getX() + 0.5, SPAWN_Y, chest.getZ() + 2.5), true);
            pumpFor(TICK_MILLIS);
            openChest(watcher, chest);
            await("container: the second player sees the apple", () -> is(watcher.menuSlots.get(0), Items.APPLE, 7));
            await("container: the open count reaches two", () -> lastChestEvent(opener, chest).getB1() == 2);
            watcher.send(new ServerboundContainerClosePacket(watcher.openContainerId));
            await("container: the open count goes back to one", () -> lastChestEvent(opener, chest).getB1() == 1);
            opener.send(new ServerboundContainerClosePacket(opener.openContainerId));
            await("container: closing the chest is seen by the watcher",
                    () -> isClosedChest(watcher, chest));
        }

        /**
         * 放下工作台，把一根橡木原木放进合成格，结果格应是四块橡木木板。
         * Place a crafting table, put an oak log in the grid, and expect four oak planks.
         */
        private void crafting(Join actor) throws IOException {
            // (2, -1, 2) 上已经有告示牌。换一格空地，避免放不下去。
            // A sign already stands at (2, -1, 2). Use an empty cell so the table can be placed.
            BlockPos ground = BlockPos.containing(actor.position).offset(1, -1, 2);
            BlockPos table = ground.above();
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 6, new ItemStack(Items.CRAFTING_TABLE)));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 7, new ItemStack(Items.OAK_LOG)));
            actor.send(new ServerboundSetCarriedItemPacket(6));
            int placing = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(ground, 1.0), Direction.UP, ground, false),
                    placing));
            await("crafting: the table is placed",
                    () -> actor.blocks.containsKey(table) && actor.blocks.get(table).is(Blocks.CRAFTING_TABLE));

            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 8, ItemStack.EMPTY));
            actor.send(new ServerboundSetCarriedItemPacket(8));
            actor.openMenuType = null;
            actor.lastContentState = -1;
            actor.menuSlots.clear();
            int opening = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(table, 1.0), Direction.UP, table, false),
                    opening));
            await("crafting: the screen opens", () -> MenuType.CRAFTING.equals(actor.openMenuType));
            await("crafting: the grid arrives", () -> actor.lastContentState >= 0);
            check("crafting: the menu has forty-six slots", actor.lastContent.size() == 46);

            int logSlot = 37 + 7;
            actor.send(actor.click(logSlot, 0, ContainerInput.PICKUP));
            actor.send(actor.click(1, 0, ContainerInput.PICKUP));
            await("crafting: one log becomes four oak planks",
                    () -> is(actor.menuSlots.get(0), Items.OAK_PLANKS, 4)
                            && is(actor.menuSlots.get(1), Items.OAK_LOG, 1));
            actor.send(new ServerboundContainerClosePacket(actor.openContainerId));
            pumpFor(TICK_MILLIS);
        }

        /**
         * 放下织布机，给白色旗帜加一层不需要图案物品的图案。
         * Place a loom and add one pattern that does not need a pattern item to a white banner.
         */
        private void loom(Join actor) throws IOException {
            // 工作台在 offset(1, -1, 2)，告示牌在 (2, -1, 2)。再往旁边放。
            // The crafting table is at offset(1, -1, 2) and the sign is at (2, -1, 2). Step aside.
            BlockPos ground = BlockPos.containing(actor.position).offset(3, -1, 2);
            BlockPos loom = ground.above();
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 4, new ItemStack(Items.LOOM)));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, new ItemStack(Items.BANNER.white(), 2)));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, new ItemStack(Items.DYE.white(), 2)));
            actor.send(new ServerboundSetCarriedItemPacket(4));
            int placing = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(ground, 1.0), Direction.UP, ground, false),
                    placing));
            await("loom: the loom is placed",
                    () -> actor.blocks.containsKey(loom) && actor.blocks.get(loom).is(Blocks.LOOM));

            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 8, ItemStack.EMPTY));
            actor.send(new ServerboundSetCarriedItemPacket(8));
            actor.openMenuType = null;
            actor.lastContentState = -1;
            actor.menuSlots.clear();
            int opening = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(loom, 1.0), Direction.UP, loom, false),
                    opening));
            await("loom: the screen opens", () -> MenuType.LOOM.equals(actor.openMenuType));
            await("loom: the grid arrives", () -> actor.lastContentState >= 0);
            check("loom: the menu has forty slots", actor.lastContent.size() == 40);

            // 快捷栏 0、1 在织布机菜单里是 31、32。
            // Hotbar 0 and 1 are menu slots 31 and 32.
            actor.send(actor.click(31, 0, ContainerInput.PICKUP));
            actor.send(actor.click(0, 0, ContainerInput.PICKUP));
            actor.send(actor.click(32, 0, ContainerInput.PICKUP));
            actor.send(actor.click(1, 0, ContainerInput.PICKUP));
            await("loom: the banner and dye are in the input slots",
                    () -> is(actor.menuSlots.get(0), Items.BANNER.white(), 2)
                            && is(actor.menuSlots.get(1), Items.DYE.white(), 2));
            actor.send(new ServerboundContainerButtonClickPacket(actor.openContainerId, 0));
            await("loom: the result banner has one pattern layer", () -> bannerLayers(actor.menuSlots.get(3)) == 1);
            actor.send(actor.click(3, 0, ContainerInput.PICKUP));
            await("loom: taking the result consumes one banner and one dye",
                    () -> is(actor.menuSlots.get(0), Items.BANNER.white(), 1)
                            && is(actor.menuSlots.get(1), Items.DYE.white(), 1)
                            && bannerLayers(actor.menuSlots.get(3)) == 1);
            actor.send(new ServerboundContainerClosePacket(actor.openContainerId));
            pumpFor(TICK_MILLIS);
        }

        private void enchantment(Join actor) throws IOException {
            BlockPos table = BlockPos.containing(actor.position).offset(-1, 0, 2);
            actor.send(new ServerboundChatCommandPacket("setblock "
                    + table.getX() + " " + table.getY() + " " + table.getZ() + " enchanting_table"));
            await("enchantment: the table is placed",
                    () -> actor.blocks.containsKey(table) && actor.blocks.get(table).is(Blocks.ENCHANTING_TABLE));

            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, new ItemStack(Items.DIAMOND_SWORD)));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 1, new ItemStack(Items.LAPIS_LAZULI, 3)));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 8, ItemStack.EMPTY));
            actor.send(new ServerboundSetCarriedItemPacket(8));
            actor.openMenuType = null;
            actor.lastContentState = -1;
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(table, 0.75), Direction.UP, table, false),
                    actor.nextSequence()));
            await("enchantment: the screen and its slots arrive",
                    () -> MenuType.ENCHANTMENT.equals(actor.openMenuType) && actor.lastContentState >= 0);

            actor.send(actor.click(29, 0, ContainerInput.QUICK_MOVE));
            await("enchantment: the sword is in the input slot",
                    () -> is(actor.menuSlots.get(0), Items.DIAMOND_SWORD, 1));
            actor.send(actor.click(30, 0, ContainerInput.QUICK_MOVE));
            await("enchantment: the table sends a positive cost with sword and lapis",
                    () -> is(actor.menuSlots.get(1), Items.LAPIS_LAZULI, 3)
                            && (actor.menuData.getOrDefault(0, 0) > 0
                                    || actor.menuData.getOrDefault(1, 0) > 0
                                    || actor.menuData.getOrDefault(2, 0) > 0));
            actor.send(new ServerboundContainerClosePacket(actor.openContainerId));
            pumpFor(TICK_MILLIS);
        }

        /** 旗帜上的图案层数。没有这个组件时是 0。 */
        private static int bannerLayers(ItemStack stack) {
            if (stack == null || stack.isEmpty()) {
                return 0;
            }
            BannerPatternLayers layers = stack.get(DataComponents.BANNER_PATTERNS);
            return layers == null ? 0 : layers.layers().size();
        }

        /**
         * 创造模式在出生点放下工作台，旁观者空手右键应打开合成菜单，然后离开。
         * 晚加入的玩家断言 Tab 只有三个人，所以旁观者必须先走。
         * Creative mode places a crafting table at spawn. A spectator's empty right click opens the
         * crafting menu, then that client leaves. The late joiner asserts a tab of three, so the
         * spectator has to disconnect first.
         */
        private void spectatorCrafting(Join creative) throws IOException {
            // 探针的 game_rules.dat 把官方 respawn_radius 设成 0，出生落点固定。
            // The probe's game_rules.dat pins the official respawn_radius to 0,
            // so the landing position is fixed.
            creative.moveTo(new Vec3(SPAWN_X, SPAWN_Y, SPAWN_Z), true);
            BlockPos ground = BlockPos.containing(SPAWN_X, SPAWN_Y, SPAWN_Z).offset(0, -1, 1);
            BlockPos table = ground.above();
            creative.send(new ServerboundSetCreativeModeSlotPacket(
                    HOTBAR_START + 6, new ItemStack(Items.CRAFTING_TABLE)));
            creative.send(new ServerboundSetCarriedItemPacket(6));
            int placing = creative.nextSequence();
            creative.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(ground, 1.0), Direction.UP, ground, false),
                    placing));
            await("spectator: the table is placed",
                    () -> creative.blocks.containsKey(table) && creative.blocks.get(table).is(Blocks.CRAFTING_TABLE));
            creative.send(new ServerboundSetCarriedItemPacket(0));

            Join spectator = connect(SPECTATOR_PLAYER, HumanoidArm.RIGHT, false);
            await("spectator: spawn chunks arrived", JOIN_TIMEOUT_MILLIS, spectator::spawnChunksDone);
            // 进服是创造模式，由管理员用正式的 /gamemode 切成旁观。
            // The player joins in creative; an operator switches them with the real /gamemode.
            creative.send(new ServerboundChatCommandPacket("gamemode spectator " + SPECTATOR_PLAYER));
            await("spectator: the operator switches them to spectator",
                    () -> spectator.ownGameMode == GameType.SPECTATOR);
            spectator.openMenuType = null;
            spectator.lastContentState = -1;
            spectator.menuSlots.clear();
            int opening = spectator.nextSequence();
            spectator.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(table, 1.0), Direction.UP, table, false),
                    opening));
            await("spectator: the crafting screen opens", () -> MenuType.CRAFTING.equals(spectator.openMenuType));
            await("spectator: the grid arrives", () -> spectator.lastContentState >= 0);
            check("spectator: the menu has forty-six slots", spectator.lastContent.size() == 46);
            spectator.send(new ServerboundContainerClosePacket(spectator.openContainerId));
            spectator.expectedTeleports++;
            spectator.send(new ServerboundSpectatorActionPacket(OptionalInt.of(creative.entityId)));
            await("spectator: possession moves the camera to the selected player",
                    () -> spectator.cameraId == creative.entityId && spectator.expectedTeleports == 0
                            && spectator.position.distanceToSqr(creative.position) < 1.0e-6);
            spectator.expectedTeleports++;
            spectator.send(new ServerboundPlayerInputPacket(new Input(false, false, false, false, false, true, false)));
            await("spectator: sneaking returns the camera to the spectator",
                    () -> spectator.cameraId == spectator.entityId && spectator.expectedTeleports == 0);
            spectator.finishChecks();
            spectator.close();
            clients.remove(spectator);
            await("spectator: the creative player sees them leave",
                    () -> creative.systemTexts().contains(SPECTATOR_PLAYER + " left the game"));
        }

        /** 这名玩家在 `blocks` 里放下的箱子。 */
        private static BlockPos chestOf(Join client) {
            for (Edit edit : client.edits) {
                if (edit.state.is(Blocks.CHEST)) {
                    return edit.pos;
                }
            }
            throw new StepFailed(client.player + " placed no chest");
        }

        /** 右键箱子并等到 open_screen 和完整的 container_set_content 都到了，返回菜单 ID。 */
        private int openChest(Join client, BlockPos chest) throws IOException {
            client.openMenuType = null;
            client.lastContentState = -1;
            client.menuSlots.clear();
            int sequence = client.nextSequence();
            client.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(chest, 1.0), Direction.UP, chest, false),
                    sequence));
            await("container: " + client.player + " gets the ack for opening", () -> client.lastAck >= sequence);
            await("container: " + client.player + " gets the chest screen", () -> client.openMenuType != null);
            await("container: " + client.player + " gets the chest content", () -> client.lastContentState >= 0);
            return client.openContainerId;
        }

        private static int chestEventCount(Join client, BlockPos pos, int start) {
            int count = 0;
            for (int index = start; index < client.blockEvents.size(); index += 1) {
                ClientboundBlockEventPacket event = client.blockEvents.get(index);
                if (event.getPos().equals(pos) && event.getB0() == 1 && event.getBlock() == Blocks.CHEST) {
                    count += 1;
                }
            }
            return count;
        }

        private static ClientboundBlockEventPacket lastChestEvent(Join client, BlockPos pos) {
            for (int index = client.blockEvents.size() - 1; index >= 0; index -= 1) {
                ClientboundBlockEventPacket event = client.blockEvents.get(index);
                if (event.getPos().equals(pos) && event.getB0() == 1 && event.getBlock() == Blocks.CHEST) {
                    return event;
                }
            }
            return null;
        }

        /** 最后一条开盖事件是 0，说明服务器认为盖子已经合上。 */
        private static boolean isClosedChest(Join client, BlockPos pos) {
            ClientboundBlockEventPacket event = lastChestEvent(client, pos);
            return event != null && event.getB1() == 0;
        }

        private static boolean is(ItemStack stack, Item item, int count) {
            return stack != null && stack.is(item) && stack.getCount() == count;
        }

        private void chat(Join actor, Join observer) throws IOException {
            String expected = "<" + actor.player + "> " + CHAT_TEXT;
            actor.send(new ServerboundChatPacket(
                    CHAT_TEXT, Instant.now(), 0L, Optional.empty(), new LastSeenMessages.Update(0, new BitSet(), (byte) 1)));
            await("chat: " + actor.player + " sees its own message", () -> actor.chats.contains(expected));
            await("chat: " + observer.player + " sees the message", () -> observer.chats.contains(expected));
            check("chat: the narration names the speaker",
                    actor.narrations.contains(actor.player + " says " + CHAT_TEXT));

            int ownMessages = actor.systemMessages.size();
            int otherMessages = observer.systemMessages.size();
            actor.send(new ServerboundChatCommandPacket("foo bar"));
            await("chat: an unknown command is answered", () -> actor.systemTexts().contains(UNKNOWN_COMMAND));
            ClientboundSystemChatPacket answer = actor.systemMessages.get(ownMessages);
            check("chat: the error is red", isColored(answer.content(), ChatFormatting.RED));
            check("chat: the error is not an overlay", !answer.overlay());
            pumpFor(SETTLE_MILLIS);
            check("chat: the error only goes to the sender", observer.systemMessages.size() == otherMessages);

            int ownStats = actor.stats;
            int otherStats = observer.stats;
            actor.send(new ServerboundClientCommandPacket(ServerboundClientCommandPacket.Action.REQUEST_STATS));
            await("chat: the statistics screen is answered", () -> actor.stats > ownStats);
            Map<net.minecraft.stats.Stat<?>, Integer> first = actor.lastStats;
            checkStatTimers("chat: first statistics", first);
            check("chat: no statistic is negative", first.values().stream().allMatch(value -> value >= 0));
            pumpFor(SETTLE_MILLIS);
            check("chat: statistics only go to the requester", observer.stats == otherStats);

            // 官方 `ServerStatsCounter.sendStats` 只发 `getDirty()`：站着不动等一会儿再要一次，
            // 只有 `ServerPlayer.doTick` 每刻加的计时统计变了，别的一项都不该再发。
            //
            // Official `ServerStatsCounter.sendStats` only sends `getDirty()`: asking again
            // after standing still, only the timers `ServerPlayer.doTick` adds every tick changed,
            // so nothing else may be sent again.
            int secondStats = actor.stats;
            actor.send(new ServerboundClientCommandPacket(ServerboundClientCommandPacket.Action.REQUEST_STATS));
            await("chat: the statistics screen is answered again", () -> actor.stats > secondStats);
            Map<net.minecraft.stats.Stat<?>, Integer> second = actor.lastStats;
            checkStatTimers("chat: second statistics", second);
            Set<net.minecraft.stats.Stat<?>> timers = Set.of(
                    Stats.CUSTOM.get(Stats.PLAY_TIME),
                    Stats.CUSTOM.get(Stats.TOTAL_WORLD_TIME),
                    Stats.CUSTOM.get(Stats.TIME_SINCE_DEATH),
                    Stats.CUSTOM.get(Stats.TIME_SINCE_REST),
                    Stats.CUSTOM.get(Stats.CROUCH_TIME));
            check("chat: a repeated request only resends the tick timers",
                    timers.containsAll(second.keySet()));
            check("chat: play time kept counting",
                    second.get(Stats.CUSTOM.get(Stats.PLAY_TIME)) > first.get(Stats.CUSTOM.get(Stats.PLAY_TIME)));
        }

        /**
         * `ServerPlayer.doTick` 每刻同时加 `PLAY_TIME` 和 `TOTAL_WORLD_TIME`，两项都是脏的、
         * 值相等，并且大于 0。
         *
         * <p>`ServerPlayer.doTick` adds `PLAY_TIME` and `TOTAL_WORLD_TIME` together every tick,
         * so both are dirty, equal, and above 0.
         */
        private void checkStatTimers(String label, Map<net.minecraft.stats.Stat<?>, Integer> sent) {
            Integer play = sent.get(Stats.CUSTOM.get(Stats.PLAY_TIME));
            Integer world = sent.get(Stats.CUSTOM.get(Stats.TOTAL_WORLD_TIME));
            check(label + " carry the play time", play != null && play > 0);
            check(label + " carry an equal total world time", play != null && play.equals(world));
        }

        /**
         * 耐久只剩 1 的镐挖掉一块草方块。先用正式的 `/gamemode survival`（命令包不带前导斜杠），
         * 客户端收到损坏事件，快捷栏那格变空，再用 `/gamemode creative` 回到创造模式。
         *
         * A pickaxe with one durability mines one grass block. The official `/gamemode survival`
         * command (the packet has no leading slash) runs first. The client gets the break event,
         * that hotbar slot becomes empty, then `/gamemode creative` restores creative.
         */
        private void toolDurability(Join actor, Join observer) throws IOException {
            ItemStack pick = new ItemStack(Items.DIAMOND_PICKAXE);
            pick.setDamageValue(pick.getMaxDamage() - 1);
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, pick));
            actor.send(new ServerboundSetCarriedItemPacket(0));
            // 创造模式写槽不回包。清掉旧记录，后面必须看到这一格被写成空。
            //
            // Creative slot writes are not echoed. Drop the old record so the empty slot has to arrive.
            actor.slots.remove(HOTBAR_START);
            BlockPos feet = BlockPos.containing(actor.position);
            BlockPos grass = feet.offset(3, -1, 1);
            actor.edits.add(new Edit(grass, Blocks.AIR.defaultBlockState()));
            int ownEvents = actor.entityEvents.size();
            int otherEvents = observer.entityEvents.size();
            boolean survival = false;
            try {
                actor.gameModeParam = Float.NaN;
                actor.send(new ServerboundChatCommandPacket("gamemode survival"));
                await("durability: the game mode becomes survival", () -> actor.gameModeParam == 0.0f);
                survival = true;
                // 生存模式不会在进度到 1 时自己挖穿，停手后不够 0.7 会转成延迟破坏，几刻后挖掉。
                //
                // Survival does not finish a block when progress reaches 1. Stopping under 0.7 becomes a delayed break.
                int sequence = actor.nextSequence();
                actor.send(new ServerboundPlayerActionPacket(
                        ServerboundPlayerActionPacket.Action.START_DESTROY_BLOCK, grass, Direction.UP, sequence));
                actor.send(new ServerboundPlayerActionPacket(
                        ServerboundPlayerActionPacket.Action.STOP_DESTROY_BLOCK, grass, Direction.UP, actor.nextSequence()));
                await("durability: the pickaxe breaks",
                        () -> entityEventFrom(actor, ownEvents, actor.entityId) != null
                                && actor.slots.containsKey(HOTBAR_START)
                                && actor.slots.get(HOTBAR_START).isEmpty());
                check("durability: the break event is 47",
                        entityEventFrom(actor, ownEvents, actor.entityId) == EQUIPMENT_BREAK_MAIN_HAND);
                await("durability: the observer sees the break",
                        () -> entityEventFrom(observer, otherEvents, actor.entityId) != null);
                check("durability: the observer's break event is 47",
                        entityEventFrom(observer, otherEvents, actor.entityId) == EQUIPMENT_BREAK_MAIN_HAND);
            } finally {
                if (survival) {
                    actor.gameModeParam = Float.NaN;
                    actor.send(new ServerboundChatCommandPacket("gamemode creative"));
                    await("durability: the game mode returns to creative", () -> actor.gameModeParam == 1.0f);
                }
            }
            waterBottleMud(actor, observer, grass.below());
        }

        /**
         * 水瓶浇泥（`PotionItem.useOn`）：创造模式拿水瓶点刚挖开的草下面那格泥土的顶面，两边都看到
         * 它变成泥。创造模式水瓶不少，物品栏里没有玻璃瓶时给一个（`createFilledResult` 的
         * `limitCreative`），测完把它清掉。
         *
         * A water bottle makes mud (`PotionItem.useOn`): in creative, click the top of the dirt
         * under the grass just dug out; both sides see mud. Creative keeps the bottle and gets
         * an empty one when it has none (`createFilledResult` with `limitCreative`), which is
         * cleared afterwards.
         */
        private void waterBottleMud(Join actor, Join observer, BlockPos dirt) throws IOException {
            check("mud: the cell under the grass is dirt",
                    actor.blocks.get(dirt) == null || actor.blocks.get(dirt).is(Blocks.DIRT));
            ItemStack bottle = net.minecraft.world.item.alchemy.PotionContents.createItemStack(
                    Items.POTION, net.minecraft.world.item.alchemy.Potions.WATER);
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 3, bottle));
            actor.send(new ServerboundSetCarriedItemPacket(3));
            pumpFor(SETTLE_MILLIS);
            int sequence = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(dirt, 1.0), Direction.UP, dirt, false),
                    sequence));
            await("mud: " + actor.player + " sees the dirt turn into mud",
                    () -> actor.blocks.get(dirt) != null && actor.blocks.get(dirt).is(Blocks.MUD));
            await("mud: " + observer.player + " sees the mud",
                    () -> observer.blocks.get(dirt) != null && observer.blocks.get(dirt).is(Blocks.MUD));
            actor.edits.add(new Edit(dirt, Blocks.MUD.defaultBlockState()));
            await("mud: creative gets an empty bottle",
                    () -> actor.slots.values().stream().anyMatch(stack -> stack.is(Items.GLASS_BOTTLE)));
            check("mud: creative keeps the water bottle",
                    actor.slots.get(HOTBAR_START + 3) == null || actor.slots.get(HOTBAR_START + 3).is(Items.POTION));
            for (Map.Entry<Integer, ItemStack> slot : List.copyOf(actor.slots.entrySet())) {
                if (slot.getValue().is(Items.GLASS_BOTTLE)) {
                    actor.send(new ServerboundSetCreativeModeSlotPacket(slot.getKey(), ItemStack.EMPTY));
                    actor.slots.put(slot.getKey(), ItemStack.EMPTY);
                }
            }
            actor.send(new ServerboundSetCarriedItemPacket(0));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 3, ItemStack.EMPTY));
            pumpFor(SETTLE_MILLIS);
        }

        /**
         * 生存模式挖经验方块：`ServerPlayerGameMode.destroyBlock` → `Block.playerDestroy` →
         * `spawnAfterBreak(level, pos, tool, true)`。三格都在草方块下面一层的泥土里、四面封死，
         * 经验球和掉落物出不来，玩家捡不到，经验值不变（后面的 `commands` 段要看到零经验）。
         * 只查必然成立的事：普通铁镐挖钻石矿（3..7）至少有一颗球、值加起来在 3 到 7 之间
         * （同值的球并在一起时客户端只看到一颗，总数只会少不会多，最少也有 3）；精准采集一颗都
         * 没有；刷怪笼不过附魔，精准采集照样有球。最后把洞里的球和掉落物清掉。
         *
         * Mining experience blocks in survival: `ServerPlayerGameMode.destroyBlock` →
         * `Block.playerDestroy` → `spawnAfterBreak(level, pos, tool, true)`. All three cells are
         * in the dirt under the grass, closed on every side, so orbs and drops stay inside, the
         * player cannot pick them up and keeps zero experience (the later `commands` section
         * expects that). Only certain facts are checked: a plain iron pickaxe gets at least one
         * orb from diamond ore (3..7) worth 3 to 7 in total (orbs of the same value may merge and
         * the client then sees one, so the total can only shrink, and never below 3); silk touch
         * gets none; a spawner skips the enchantment step, so silk touch still gets orbs. The
         * orbs and drops in the holes are removed at the end.
         */
        private void miningExperience(Join actor) throws IOException {
            BlockPos feet = BlockPos.containing(actor.position);
            BlockPos plain = new BlockPos(feet.getX() - 3, -62, feet.getZ() + 2);
            BlockPos silk = new BlockPos(feet.getX() - 3, -62, feet.getZ() - 2);
            BlockPos spawner = new BlockPos(feet.getX() + 3, -62, feet.getZ() - 2);
            List<BlockPos> cells = List.of(plain, silk, spawner);
            Holder<Enchantment> silkTouch = actor.registries
                    .lookupOrThrow(Registries.ENCHANTMENT)
                    .getOrThrow(Enchantments.SILK_TOUCH);
            ItemEnchantments.Mutable enchantments = new ItemEnchantments.Mutable(ItemEnchantments.EMPTY);
            enchantments.set(silkTouch, 1);
            ItemStack silkPickaxe = new ItemStack(Items.IRON_PICKAXE);
            silkPickaxe.set(DataComponents.ENCHANTMENTS, enchantments.toImmutable());
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 2, new ItemStack(Items.IRON_PICKAXE)));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 3, silkPickaxe));
            actor.send(new ServerboundChatCommandPacket("setblock " + plain.getX() + " " + plain.getY() + " "
                    + plain.getZ() + " minecraft:diamond_ore"));
            actor.send(new ServerboundChatCommandPacket("setblock " + silk.getX() + " " + silk.getY() + " "
                    + silk.getZ() + " minecraft:diamond_ore"));
            actor.send(new ServerboundChatCommandPacket("setblock " + spawner.getX() + " " + spawner.getY() + " "
                    + spawner.getZ() + " minecraft:spawner"));
            await("mining experience: the ores and the spawner are in place",
                    () -> isBlock(actor, plain, Blocks.DIAMOND_ORE) && isBlock(actor, silk, Blocks.DIAMOND_ORE)
                            && isBlock(actor, spawner, Blocks.SPAWNER));
            for (BlockPos cell : cells) {
                actor.edits.add(new Edit(cell, Blocks.AIR.defaultBlockState()));
            }
            boolean survival = false;
            try {
                actor.gameModeParam = Float.NaN;
                actor.send(new ServerboundChatCommandPacket("gamemode survival"));
                await("mining experience: the game mode becomes survival", () -> actor.gameModeParam == 0.0f);
                survival = true;

                List<Integer> plainOrbs = mineForOrbs(actor, 2, plain, "a plain pickaxe mines diamond ore");
                check("mining experience: a plain pickaxe gets experience orbs from diamond ore",
                        !plainOrbs.isEmpty(), () -> "orb values " + plainOrbs);
                int plainTotal = plainOrbs.stream().mapToInt(Integer::intValue).sum();
                check("mining experience: the diamond ore orbs are worth 3 to 7",
                        plainOrbs.stream().allMatch(value -> value > 0) && plainTotal >= 3 && plainTotal <= 7,
                        () -> "orb values " + plainOrbs);

                List<Integer> silkOrbs = mineForOrbs(actor, 3, silk, "silk touch mines diamond ore");
                check("mining experience: silk touch gets no orbs from diamond ore",
                        silkOrbs.isEmpty(), () -> "orb values " + silkOrbs);

                List<Integer> spawnerOrbs = mineForOrbs(actor, 3, spawner, "silk touch mines a spawner");
                check("mining experience: a spawner gives orbs even with silk touch",
                        !spawnerOrbs.isEmpty() && spawnerOrbs.stream().mapToInt(Integer::intValue).sum() <= 43,
                        () -> "orb values " + spawnerOrbs);
                check("mining experience: the player picked up nothing", actor.totalExperience == 0,
                        () -> "total experience " + actor.totalExperience);
            } finally {
                if (survival) {
                    actor.gameModeParam = Float.NaN;
                    actor.send(new ServerboundChatCommandPacket("gamemode creative"));
                    await("mining experience: the game mode returns to creative", () -> actor.gameModeParam == 1.0f);
                }
                actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 2, ItemStack.EMPTY));
                actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START + 3, ItemStack.EMPTY));
                actor.send(new ServerboundSetCarriedItemPacket(0));
                // 洞里的球和掉落物留着会在后来的玩家那里再生成一次，这里清掉。
                // Orbs and drops left in the holes would spawn again for the late joiner; remove them.
                for (BlockPos cell : cells) {
                    actor.send(new ServerboundChatCommandPacket("kill @e[type=!minecraft:player,x=" + cell.getX()
                            + ".5,y=" + cell.getY() + ".5,z=" + cell.getZ() + ".5,distance=..1]"));
                }
                await("mining experience: the holes are emptied", () -> cells.stream().allMatch(cell -> {
                    Vec3 center = Vec3.atCenterOf(cell);
                    return actor.remotes.values().stream().noneMatch(remote -> remote.type != EntityTypes.PLAYER
                            && remote.position != null && remote.position.distanceToSqr(center) <= 1.0);
                }));
            }
        }

        private static boolean isBlock(Join client, BlockPos pos, net.minecraft.world.level.block.Block block) {
            BlockState state = client.blocks.get(pos);
            return state != null && state.is(block);
        }

        /**
         * 拿快捷栏第 {@code slot} 格挖 {@code pos}：开始挖就松手，没挖够 0.7 转成延迟破坏，下一刻挖掉。
         * 方块变成空气后再等十刻，返回生成在这一格中心的经验球的值（`ExperienceOrb.DATA_VALUE`）。
         *
         * Mine {@code pos} with hotbar slot {@code slot}: start and stop at once, which becomes a
         * delayed break below 0.7 and finishes on the next tick. Ten ticks after the block turns
         * to air, return the values (`ExperienceOrb.DATA_VALUE`) of the orbs spawned at its centre.
         */
        private List<Integer> mineForOrbs(Join actor, int slot, BlockPos pos, String label) throws IOException {
            actor.send(new ServerboundSetCarriedItemPacket(slot));
            int before = actor.orbAdds.size();
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.START_DESTROY_BLOCK, pos, Direction.UP, actor.nextSequence()));
            actor.send(new ServerboundPlayerActionPacket(
                    ServerboundPlayerActionPacket.Action.STOP_DESTROY_BLOCK, pos, Direction.UP, actor.nextSequence()));
            await("mining experience: " + label, () -> isBlock(actor, pos, Blocks.AIR));
            pumpFor(TICK_MILLIS * 10);
            Vec3 center = Vec3.atCenterOf(pos);
            List<Integer> values = new ArrayList<>();
            for (OrbAdd add : actor.orbAdds.subList(before, actor.orbAdds.size())) {
                if (add.at().distanceToSqr(center) <= 0.75 * 0.75) {
                    Object value = actor.metadata.getOrDefault(add.id(), Map.of()).get(METADATA_ORB_VALUE);
                    values.add(value instanceof Integer number ? number : 0);
                }
            }
            return values;
        }

        // 多个观察者都停在出生点会互相推挤。各自站定，避免跨连接比较到不同刻的速度。
        // Keep idle observers apart so pushes cannot change velocity between two clients' reads.
        private void parkObserver(Join client, Join witness, int dx, int dz) throws IOException {
            Vec3 at = client.position.add(dx, 0, dz);
            client.moveTo(at, true);
            await("pairing: " + client.player + " stands clear of spawn", () -> {
                Remote remote = witness.remotes.get(client.entityId);
                return remote != null && near(remote.position, at);
            });
        }

        /** 后来的玩家看到的区块要有之前所有的改动，方块实体也要在列表里。 */
        private void checkEditedChunks(Join first, Join second, Join late) throws IOException {
            await("late: the tab list holds three players", () -> late.tab.size() == 3);
            await("late: " + LATE_PLAYER + " sees both players",
                    () -> late.remotes.containsKey(first.entityId) && late.remotes.containsKey(second.entityId));
            for (Join editor : List.of(first, second)) {
                for (Edit edit : editor.edits) {
                    check("late: the chunk has every edit", edit.state.equals(late.blocks.get(edit.pos)));
                    if (edit.state.is(Blocks.CHEST)) {
                        check("late: the chest is in the block entity list",
                                late.blockEntities.get(edit.pos) == BlockEntityTypes.CHEST);
                    }
                    if (edit.state.is(Blocks.OAK_SIGN)) {
                        check("late: the sign is in the block entity list",
                                late.blockEntities.get(edit.pos) == BlockEntityTypes.SIGN);
                        check("late: the chunk carries the sign text",
                                SIGN_TEXT.equals(signLine(late.blockEntityTags.get(edit.pos), "front_text", 0)));
                    }
                    if (edit.state.is(Blocks.BANNER.white())) {
                        check("late: the banner is in the block entity list",
                                late.blockEntities.get(edit.pos) == BlockEntityTypes.BANNER);
                        check("late: the chunk carries the banner patterns",
                                bannerLayers(late.registries)
                                        .equals(bannerPatterns(late.blockEntityTags.get(edit.pos), late.registries)));
                    }
                }
                for (BlockPos pos : editor.cleared) {
                    check("late: blocks that went away are not in the chunk", !late.blocks.containsKey(pos));
                }
            }
        }

        /**
         * 用客户端收到的命令树解析，再把几条命令真的发出去。
         *
         * <p>Parse with the command tree the client received, then send a few commands for real.
         */
        private void commands(Join actor, Join observer, Join late) throws IOException {
            actor.send(new ServerboundChatCommandPacket("tick freeze"));
            await("tick: freeze reaches operator and observer",
                    () -> actor.tickState.isFrozen() && observer.tickState.isFrozen());
            actor.send(new ServerboundChatCommandPacket("tick step 5"));
            await("tick: both clients decode five steps", () -> actor.tickSteps == 5 && observer.tickSteps == 5);
            actor.send(new ServerboundChatCommandPacket("tick unfreeze"));
            await("tick: both clients resume", () -> !actor.tickState.isFrozen() && !observer.tickState.isFrozen());
            check("commands: literals the client can run parse",
                    actor.commandParses("list")
                            && actor.commandParses("help")
                            && actor.commandParses("gamemode survival")
                            && actor.commandParses("tp ~1 ~ ~")
                            && actor.commandParses("teleport " + observer.player)
                            && actor.commandParses("time set noon")
                            && actor.commandParses("time query gametime")
                            && actor.commandParses("give " + actor.player + " stone 3")
                            && actor.commandParses("clear " + actor.player + " stone")
                            && actor.commandParses("setblock 4 -59 4 stone")
                            && actor.commandParses("setblock 4 -58 4 oak_stairs[facing=east]")
                            && actor.commandParses("fill 6 -59 6 7 -59 7 dirt")
                            && actor.commandParses("say hi")
                            && actor.commandParses("me waves")
                            && actor.commandParses("msg " + observer.player + " ping")
                            && actor.commandParses("tell " + observer.player + " ping")
                            && actor.commandParses("w " + late.player + " ping")
                            && actor.commandParses("kick " + late.player)
                            && actor.commandParses("gamerule random_tick_speed")
                            && actor.commandParses("gamerule random_tick_speed 1")
                            && actor.commandParses("gamerule minecraft:tnt_explodes false")
                            && actor.commandParses("summon minecraft:cow 12 -60 8"));
            check("commands: incomplete or unknown input fails in the client tree",
                    !actor.commandParses("nope")
                            && !actor.commandParses("gamemode")
                            && !actor.commandParses("time set")
                            && !actor.commandParses("give " + actor.player)
                            && !actor.commandParses("setblock 1 2 3")
                            && !actor.commandParses("setblock 4 -58 4 oak_stairs[facing=foo]")
                            && !actor.commandParses("kick")
                            && !actor.commandParses("gamerule")
                            && !actor.commandParses("gamerule nope")
                            && !actor.commandParses("gamerule max_minecart_speed"));

            // 官方新世界时钟一直在走：先 `/time pause` 冻结，再显式设到正午，
            // 让时间标记稳定命中「已经在那儿」；之后 resume 恢复官方流速。
            //
            // Official fresh clocks keep running: pause first, set noon explicitly,
            // then let the marker hit the "already there" branch; resume afterwards.
            actor.send(new ServerboundChatCommandPacket("time pause"));
            await("commands: the clock is paused", () -> containsText(actor, "Paused clock minecraft:overworld"));
            actor.send(new ServerboundChatCommandPacket("time set 6000"));
            await("commands: noon is set", () -> containsText(actor, "Set minecraft:overworld to 6000 tick(s)"));
            actor.send(new ServerboundChatCommandPacket("time set noon"));
            await("commands: noon is already the clock",
                    () -> containsText(actor, "already at time marker"));

            actor.send(new ServerboundChatCommandPacket("time set 1000"));
            await("commands: time set is announced", () -> containsText(actor, "Set minecraft:overworld to 1000 tick(s)"));
            actor.send(new ServerboundChatCommandPacket("time resume"));
            await("commands: the clock is resumed", () -> containsText(actor, "Resumed clock minecraft:overworld"));
            // 本人的回应当场就发，别人的到刻末才发，所以要等。
            // The actor is answered at once, everyone else at the end of the tick, so wait.
            await("commands: other ops see the admin broadcast",
                    () -> containsText(observer, "[Kitten: Set minecraft:overworld to 1000 tick(s)]"));

            // 这个场景断言的是「世界里恰好有这些东西」，自然刷怪会在正午的平原上刷出
            // 生物，所以先关掉（和随机刻速度一样属于场景校准）。这个 Gamerule 在 26.3
            // 叫 `spawn_mobs`。
            //
            // This scene asserts an exact set of entities, and natural spawning adds
            // mobs to a plains world at noon, so turn it off (scene calibration, like
            // the random tick speed). The 26.3 game rule is called `spawn_mobs`.
            actor.send(new ServerboundChatCommandPacket("gamerule spawn_mobs false"));
            await("commands: mob spawning is off",
                    () -> containsText(actor, "Game rule spawn_mobs is now set to false"));

            BlockPos stone = new BlockPos(4, -59, 4);
            BlockPos stairs = new BlockPos(4, -58, 4);
            actor.send(new ServerboundChatCommandPacket("setblock 4 -59 4 stone"));
            await("commands: setblock places stone", () -> actor.blocks.get(stone) != null && actor.blocks.get(stone).is(Blocks.STONE));
            await("commands: the other player sees the stone",
                    () -> observer.blocks.get(stone) != null && observer.blocks.get(stone).is(Blocks.STONE));
            check("commands: setblock announces the position", containsText(actor, "Changed the block at 4, -59, 4"));

            actor.send(new ServerboundChatCommandPacket("setblock 4 -58 4 oak_stairs[facing=east]"));
            await("commands: stairs keep the named facing", () -> {
                BlockState state = actor.blocks.get(stairs);
                return state != null && state.is(Blocks.OAK_STAIRS) && state.getValue(StairBlock.FACING) == Direction.EAST;
            });

            // 牛的生成包、元数据、属性包和之后的移动包，都要能被官方的包定义解析。
            // The cow's spawn, metadata, attributes and later movement packets must
            // all decode with the official packet definitions.
            // 牛的自然生成可能在这个场景之前就刷出过牛，所以按「这一次 summoned 多加了一头」
            // 来数，而不是「全服一共只有一头」。
            //
            // Natural spawning may already have added cows before this scene, so count
            // "this summon added one" instead of "there is exactly one cow in total".
            // 召唤出来的那头按位置认：别的牛这时走进视野也会多一个生成包。
            // The summoned cow is told apart by where it stands: another cow walking into view at
            // this moment adds a spawn packet too.
            int cowsBeforeSummon = actor.cowAdds;
            actor.summonSpot = actor.position.add(1.0, 0.0, 0.0);
            actor.send(new ServerboundChatCommandPacket("summon minecraft:cow ~1 ~ ~"));
            await("cow: /summon sends an add_entity",
                    () -> actor.summonSpot == null && actor.cowAdds > cowsBeforeSummon);
            await("cow: the pairing bundle carries metadata", () -> actor.cowData >= 1);
            await("cow: the pairing bundle carries attributes", () -> actor.cowAttributes >= 1);
            check("cow: the client knows the new entity", actor.remotes.containsKey(actor.lastCowId));
            check("cow: the client sees a cow",
                    actor.remotes.get(actor.lastCowId).type == EntityTypes.COW);
            int cowId = actor.lastCowId;
            actor.send(new ServerboundEntityTagQueryPacket(731, cowId));
            await("cow: tag query returns the matching transaction and entity position",
                    () -> actor.queriedCow != null && actor.queriedCow.contains("Pos")
                            && !actor.queriedCow.contains("id"));
            actor.send(new ServerboundPickItemFromEntityPacket(cowId, false));
            await("cow: picking the cow selects its spawn egg", () ->
                    actor.slots.getOrDefault(HOTBAR_START + actor.heldSlot, ItemStack.EMPTY).is(Items.COW_SPAWN_EGG));
            await("cow: the cow moves or turns as the ticks pass", () -> {
                Remote cow = actor.remotes.get(actor.lastCowId);
                return cow != null && (cow.moves + cow.syncs > 0);
            });

            actor.send(new ServerboundChatCommandPacket("fill 6 -59 6 7 -59 7 dirt"));
            await("commands: fill covers the rectangle", () -> filledWithDirt(actor));
            check("commands: fill announces the count", containsText(actor, "Successfully filled 4 block(s)"));

            actor.send(new ServerboundChatCommandPacket("gamemode survival"));
            await("commands: gamemode tells the player", () -> containsText(actor, "Set own game mode to Survival Mode"));
            await("commands: the tab list shows survival", () -> actor.ownGameMode == GameType.SURVIVAL);
            check("commands: survival cannot fly", !actor.canFly);

            // 前面的物品栏脚本放过石头。先清掉，再给 3 个，数量才对得上。
            //
            // Earlier inventory steps left stone behind. Clear it first so a give of 3 is exact.
            actor.send(new ServerboundChatCommandPacket("clear " + actor.player + " stone"));
            await("commands: the old stone is gone", () -> stoneCount(actor) == 0);
            actor.send(new ServerboundChatCommandPacket("give " + actor.player + " stone 3"));
            await("commands: give puts three stone in the inventory", () -> stoneCount(actor) == 3);
            check("commands: give announces the stack", containsText(actor, "Gave 3"));
            actor.send(new ServerboundChatCommandPacket("clear " + actor.player + " stone"));
            await("commands: clear removes the three stone", () -> stoneCount(actor) == 0);
            check("commands: clear announces the removal", containsText(actor, "Removed 3 item(s) from player " + actor.player));

            Join.sendLooseCommand(actor, "say hi");
            await("commands: say reaches both players",
                    () -> actor.chats.stream().anyMatch(text -> text.contains("[" + actor.player + "] hi"))
                            && observer.chats.stream().anyMatch(text -> text.contains("[" + actor.player + "] hi")));
            Join.sendLooseCommand(actor, "me waves");
            await("commands: me reaches the other player",
                    () -> observer.chats.stream().anyMatch(text -> text.contains(actor.player) && text.contains("waves")));
            Join.sendLooseCommand(actor, "msg " + observer.player + " ping");
            await("commands: msg shows the outgoing whisper",
                    () -> actor.chats.stream().anyMatch(text -> text.contains("You whisper to " + observer.player + ": ping")));
            await("commands: msg shows the incoming whisper",
                    () -> observer.chats.stream().anyMatch(text -> text.contains("whispers to you: ping")));

            // 展示实体：`/summon minecraft:text_display` 带文字、广告牌、背景和变换，配对包和元数据
            // 都要能被官方解码器读出；`/data merge` 改文字发增量元数据；交互实体的宽高是浮点；
            // 标记从不发给客户端。
            //
            // Displays: a summoned text display with text, billboard, background and a
            // transformation must decode with the official decoders; `/data merge` sends the
            // changed text; an interaction's size arrives as floats; a marker is never sent.
            int textDisplaysBefore = actor.textDisplayAdds;
            actor.send(new ServerboundChatCommandPacket("summon minecraft:text_display 10 -59 8 "
                    + "{text:{text:\"Probe\",color:\"gold\"},billboard:\"center\",background:0,"
                    + "transformation:{translation:[0.0f,0.5f,0.0f],left_rotation:{angle:0.5f,axis:[0.0f,1.0f,0.0f]},"
                    + "scale:[2.0f,2.0f,2.0f],right_rotation:[0.0f,0.0f,0.0f,1.0f]}}"));
            await("text display: /summon sends an add_entity", () -> actor.textDisplayAdds == textDisplaysBefore + 1);
            int textDisplay = actor.lastTextDisplayId;
            await("text display: the metadata carries the text", () -> {
                Object text = actor.metadata.getOrDefault(textDisplay, Map.of()).get(23);
                return text instanceof net.minecraft.network.chat.Component component
                        && component.getString().equals("Probe");
            });
            Map<Integer, Object> displayData = actor.metadata.get(textDisplay);
            check("text display: the client knows a text display",
                    actor.remotes.get(textDisplay) != null && actor.remotes.get(textDisplay).type == EntityTypes.TEXT_DISPLAY);
            check("text display: billboard is center", Byte.valueOf((byte) 3).equals(displayData.get(15)));
            check("text display: the background is cleared", Integer.valueOf(0).equals(displayData.get(25)));
            check("text display: the scale decodes as a vector",
                    displayData.get(12) instanceof org.joml.Vector3fc scale && scale.x() == 2.0f);
            check("text display: the left rotation decodes as a quaternion",
                    displayData.get(13) instanceof org.joml.Quaternionfc rotation && rotation.y() > 0.2f);
            actor.send(new ServerboundChatCommandPacket(
                    "data merge entity @e[type=text_display,limit=1] {text:\"Changed\"}"));
            await("text display: data merge changes the text", () -> {
                Object text = actor.metadata.getOrDefault(textDisplay, Map.of()).get(23);
                return text instanceof net.minecraft.network.chat.Component component
                        && component.getString().equals("Changed");
            });
            actor.send(new ServerboundChatCommandPacket("summon minecraft:text_display 10 -59 8 "
                    + "{CustomName:\"Label\",text:{text:\"Self: \",extra:[{selector:\"@s\"}]}}"));
            await("text display: the first metadata contains the resolved source name", () -> {
                if (actor.textDisplayAdds != textDisplaysBefore + 2 || actor.firstTextDisplayData == null) return false;
                Object text = actor.firstTextDisplayData.get(23);
                return text instanceof net.minecraft.network.chat.Component component
                        && component.getString().equals("Self: Label");
            });
            actor.send(new ServerboundChatCommandPacket(
                    "summon minecraft:interaction 10 -59 9 {width:2.5f,height:0.5f,response:1b}"));
            await("interaction: /summon sends an add_entity", () -> actor.lastInteractionId != -1
                    && actor.metadata.containsKey(actor.lastInteractionId));
            Map<Integer, Object> interactionData = actor.metadata.get(actor.lastInteractionId);
            check("interaction: the width is a float", Float.valueOf(2.5f).equals(interactionData.get(8)));
            check("interaction: response is a boolean", Boolean.TRUE.equals(interactionData.get(10)));
            actor.send(new ServerboundChatCommandPacket("summon minecraft:marker 10 -59 8"));
            await("marker: the summon is announced", () -> containsText(actor, "Summoned new Marker"));
            actor.send(new ServerboundChatCommandPacket("kill @e[type=text_display]"));
            await("text display: kill removes it from the client", () -> !actor.remotes.containsKey(textDisplay));
            actor.send(new ServerboundChatCommandPacket("kill @e[type=interaction]"));
            actor.send(new ServerboundChatCommandPacket("kill @e[type=marker]"));
            await("marker: kill reports it", () -> containsText(actor, "Killed Marker"));
            check("marker: the client never hears of the marker", actor.markerAdds == 0);

            // 命令方块：`/setblock` 放一个脉冲命令方块，`/data merge` 写上 `say`，旁边放红石块通电，
            // 下一刻的计划刻里执行，两名玩家都收到以 `@` 署名的聊天。
            //
            // Command block: place an impulse command block with `/setblock`, write a `say` into
            // it with `/data merge`, power it with a redstone block next to it; the next scheduled
            // tick runs it and both players receive the chat signed `@`.
            BlockPos commandBlock = new BlockPos(10, -59, 4);
            actor.send(new ServerboundChatCommandPacket("setblock 10 -59 4 command_block"));
            await("command block: setblock places it", () -> actor.blocks.get(commandBlock) != null
                    && actor.blocks.get(commandBlock).is(Blocks.COMMAND_BLOCK));
            actor.send(new ServerboundChatCommandPacket(
                    "data merge block 10 -59 4 {Command:\"say from a command block\"}"));
            await("command block: data merge writes the command",
                    () -> containsText(actor, "Modified block data of 10, -59, 4"));
            actor.send(new ServerboundChatCommandPacket("setblock 11 -59 4 redstone_block"));
            await("command block: a powered say reaches both players",
                    () -> actor.chats.stream().anyMatch(text -> text.contains("[@] from a command block"))
                            && observer.chats.stream().anyMatch(text -> text.contains("[@] from a command block")));
            actor.send(new ServerboundChatCommandPacket("fill 10 -59 4 11 -59 4 air"));
            await("command block: the test blocks are cleared", () -> actor.blocks.get(commandBlock) != null
                    && actor.blocks.get(commandBlock).isAir());

            actor.send(new ServerboundChatCommandPacket("list"));
            await("commands: list counts the three players", () -> containsText(actor, "There are 3 of a max of"));
            actor.send(new ServerboundChatCommandPacket("help gamemode"));
            await("commands: help prints the gamemode usage", () -> containsText(actor, "/gamemode"));

            // 落在走路之后的区块 (1, 0) 里，避免再改跟踪范围。
            //
            // Land inside chunk (1, 0), where the walk already left the player, so tracking does not change.
            // 整数坐标按官方 `Vec3Argument` 把 x/z 对齐到方块中心。
            //
            // Integer coordinates are centred on the block, matching official `Vec3Argument`.
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket("tp 24 -60 8"));
            await("commands: an absolute teleport moves the player",
                    () -> Math.abs(actor.position.x - 24.5) < 0.01 && Math.abs(actor.position.z - 8.5) < 0.01);
            check("commands: teleport announces the destination", containsText(actor, "Teleported " + actor.player));
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket("tp ~1 ~ ~"));
            await("commands: a relative teleport adds one block", () -> Math.abs(actor.position.x - 25.5) < 0.01);

            actor.suggestions = null;
            actor.send(new ServerboundCommandSuggestionPacket(7, "/g"));
            await("commands: literal suggestions arrive",
                    () -> actor.suggestions != null && actor.suggestions.id() == 7);
            check("commands: g completes gamemode, gamerule and give", suggestionTexts(actor).contains("gamemode")
                    && suggestionTexts(actor).contains("gamerule")
                    && suggestionTexts(actor).contains("give"));
            actor.suggestions = null;
            actor.send(new ServerboundCommandSuggestionPacket(8, "/teleport "));
            await("commands: player-name suggestions arrive",
                    () -> actor.suggestions != null && actor.suggestions.id() == 8);
            check("commands: teleport completes online names",
                    suggestionTexts(actor).contains(actor.player)
                            && suggestionTexts(actor).contains(observer.player)
                            && suggestionTexts(actor).contains(late.player));

            actor.send(new ServerboundChatCommandPacket("gamemode creative"));
            await("commands: creative is restored", () -> actor.ownGameMode == GameType.CREATIVE);
            actor.send(new ServerboundChatCommandPacket("time set 6000"));
            await("commands: the clock returns to noon", () -> containsText(actor, "Set minecraft:overworld to 6000 tick(s)"));

            requestGameRules(actor);
            await("gamerules: the screen receives the values", () -> actor.gameRuleValuesArrived);
            check("gamerules: random tick speed starts at 3", "3".equals(actor.gameRuleValues.get("random_tick_speed")));
            check("gamerules: tnt explodes by default", "true".equals(actor.gameRuleValues.get("tnt_explodes")));
            check("gamerules: the disabled minecart rule is absent", !actor.gameRuleValues.containsKey("max_minecart_speed"));

            actor.send(new ServerboundChatCommandPacket("gamerule random_tick_speed"));
            await("gamerules: a query reports the current value",
                    () -> containsText(actor, "Game rule random_tick_speed is currently set to 3"));
            actor.send(new ServerboundChatCommandPacket("gamerule random_tick_speed 1"));
            await("gamerules: setting a rule is announced",
                    () -> containsText(actor, "Game rule random_tick_speed is now set to 1"));
            // 本人的回应当场就发，别人的到刻末才发，所以要等。
            // The actor is answered at once, everyone else at the end of the tick, so wait.
            await("gamerules: other ops see the admin broadcast",
                    () -> containsText(observer, "[Kitten: Game rule random_tick_speed is now set to 1]"));
            requestGameRules(actor);
            await("gamerules: the screen sees the new value",
                    () -> actor.gameRuleValuesArrived && "1".equals(actor.gameRuleValues.get("random_tick_speed")));
            actor.send(new ServerboundChatCommandPacket("gamerule random_tick_speed 1"));
            await("gamerules: an unchanged value is refused",
                    () -> containsText(actor, "Game rule random_tick_speed is already set to 1"));

            actor.gameModeParam = Float.NaN;
            actor.send(new ServerboundChangeGameModePacket(GameType.SPECTATOR));
            await("gamerules: F3+F4 reaches spectator", () -> actor.gameModeParam == 3.0f);
            await("gamerules: the tab list shows spectator", () -> actor.ownGameMode == GameType.SPECTATOR);
            actor.gameModeParam = Float.NaN;
            actor.send(new ServerboundChangeGameModePacket(GameType.CREATIVE));
            await("gamerules: F3+F4 returns to creative", () -> actor.gameModeParam == 1.0f && actor.ownGameMode == GameType.CREATIVE);

            actor.send(new ServerboundChatCommandPacket("gamerule random_tick_speed 3"));
            await("gamerules: random tick speed is restored",
                    () -> containsText(actor, "Game rule random_tick_speed is now set to 3"));

            // `/experience` 和重定向 `/xp`：语法树、反馈文本、`set_experience` 包。
            // `/experience` and its `/xp` redirect: tree, feedback and the
            // `set_experience` packet.
            String self = actor.player;
            check("experience: add points parses", actor.commandParses("experience add " + self + " 7 points"));
            check("experience: xp add levels parses", actor.commandParses("xp add " + self + " 2 levels"));
            check("experience: set levels parses", actor.commandParses("experience set " + self + " 3 levels"));
            check("experience: xp set points parses", actor.commandParses("xp set " + self + " 5 points"));
            check("experience: query points parses", actor.commandParses("experience query " + self + " points"));
            check("experience: xp query levels parses", actor.commandParses("xp query " + self + " levels"));
            check("experience: bare amount defaults to points", actor.commandParses("experience add " + self + " 7"));
            check("experience: query needs a suffix", !actor.commandParses("xp query " + self));
            check("experience: set_experience arrived on join",
                    actor.experiencePackets > 0 && actor.experienceLevel == 0
                            && actor.totalExperience == 0 && actor.experienceProgress == 0.0f);
            actor.send(new ServerboundChatCommandPacket("xp add @s 7 points"));
            await("experience: add points is announced",
                    () -> containsText(actor, "Gave 7 experience points to " + actor.player));
            await("experience: add points updates the client",
                    () -> actor.experienceLevel == 1 && actor.totalExperience == 7);
            actor.send(new ServerboundChatCommandPacket("experience query @s levels"));
            await("experience: query levels is announced",
                    () -> containsText(actor, actor.player + " has 1 experience levels"));
            actor.send(new ServerboundChatCommandPacket("xp set @s 3 levels"));
            await("experience: set levels is announced",
                    () -> containsText(actor, "Set 3 experience levels on " + actor.player));
            await("experience: set levels updates the client", () -> actor.experienceLevel == 3);
            actor.send(new ServerboundChatCommandPacket("experience query @s points"));
            await("experience: query points is announced",
                    () -> containsText(actor, actor.player + " has 0 experience points"));
            actor.send(new ServerboundChatCommandPacket("xp add @s 10"));
            await("experience: add points without a suffix is points",
                    () -> containsText(actor, "Gave 10 experience points to " + actor.player));
            await("experience: added points update total and progress",
                    () -> actor.totalExperience == 17 && actor.experienceLevel == 3
                            && actor.experienceProgress > 0.0f);
            actor.send(new ServerboundChatCommandPacket("xp set @s 20 points"));
            await("experience: set points above the level maximum is refused",
                    () -> containsText(actor, "Cannot set experience points above the maximum"));
            check("experience: scoreboard criteria parse",
                    actor.commandParses("scoreboard objectives add bamboo_xp xp")
                            && actor.commandParses("scoreboard objectives add bamboo_level level"));
            actor.send(new ServerboundChatCommandPacket("scoreboard objectives add bamboo_xp xp"));
            actor.send(new ServerboundChatCommandPacket("scoreboard objectives add bamboo_level level"));
            // 只有显示中的目标才发 `set_score`（官方 ServerScoreboard 的 tracked 集合）。
            // Only displayed objectives emit `set_score` (official tracked set).
            actor.send(new ServerboundChatCommandPacket("scoreboard objectives setdisplay sidebar bamboo_xp"));
            actor.send(new ServerboundChatCommandPacket("scoreboard objectives setdisplay list bamboo_level"));
            actor.send(new ServerboundChatCommandPacket("xp set @s 5 levels"));
            await("experience: set levels updates the client", () -> actor.experienceLevel == 5);
            actor.send(new ServerboundChatCommandPacket("xp add @s 3 points"));
            await("experience: added points reach total 20",
                    () -> actor.totalExperience == 20 && actor.experienceLevel == 5);
            await("scoreboard: xp criterion follows total experience",
                    () -> Integer.valueOf(20).equals(actor.scores.getOrDefault("bamboo_xp", Map.of())
                            .get(actor.player)));
            await("scoreboard: level criterion follows experience level",
                    () -> Integer.valueOf(5).equals(actor.scores.getOrDefault("bamboo_level", Map.of())
                            .get(actor.player)));
            check("experience: set_experience is resent after a total change",
                    actor.experiencePackets > 1);
        }

        /** 没有权限的客户端：界面要不到规则，F3+F4 和 `/gamerule` 都被拒绝，值不变。 */
        private void gamerules(Join op) throws IOException {
            Join visitor = connect(VISITOR, HumanoidArm.RIGHT, false);
            await("gamerules: the visitor got the spawn chunks", JOIN_TIMEOUT_MILLIS, visitor::spawnChunksDone);
            parkObserver(visitor, op, 0, 4);
            visitor.gameRuleValuesArrived = false;
            visitor.gameModeParam = Float.NaN;
            visitor.send(new ServerboundClientCommandPacket(ServerboundClientCommandPacket.Action.REQUEST_GAMERULE_VALUES));
            visitor.send(new ServerboundChangeGameModePacket(GameType.SPECTATOR));
            visitor.send(new ServerboundChatCommandPacket("gamerule random_tick_speed 9"));
            await("gamerules: a visitor is told the command is unknown", () -> containsText(visitor, UNKNOWN_COMMAND));
            check("gamerules: a visitor is not sent the values", !visitor.gameRuleValuesArrived);
            check("gamerules: a visitor stays creative",
                    Float.isNaN(visitor.gameModeParam) && visitor.ownGameMode == GameType.CREATIVE);
            requestGameRules(op);
            await("gamerules: the operator still sees the restored value",
                    () -> op.gameRuleValuesArrived && "3".equals(op.gameRuleValues.get("random_tick_speed")));
        }

        private static void requestGameRules(Join client) throws IOException {
            client.gameRuleValuesArrived = false;
            client.gameRuleValues.clear();
            client.send(new ServerboundClientCommandPacket(ServerboundClientCommandPacket.Action.REQUEST_GAMERULE_VALUES));
        }

        private static int stoneCount(Join client) {
            return client.slots.values().stream()
                    .filter(stack -> stack.is(Items.STONE))
                    .mapToInt(ItemStack::getCount)
                    .sum();
        }

        private static boolean containsText(Join client, String part) {
            return client.systemTexts().stream().anyMatch(text -> text.contains(part));
        }

        private static boolean filledWithDirt(Join client) {
            for (int x = 6; x <= 7; x += 1) {
                for (int z = 6; z <= 7; z += 1) {
                    BlockState state = client.blocks.get(new BlockPos(x, -59, z));
                    if (state == null || !state.is(Blocks.DIRT)) {
                        return false;
                    }
                }
            }
            return true;
        }

        private static List<String> suggestionTexts(Join client) {
            if (client.suggestions == null) {
                return List.of();
            }
            return client.suggestions.suggestions().stream().map(ClientboundCommandSuggestionsPacket.Entry::text).toList();
        }

        /**
         * 换维度（多维度 D5）：`/execute in minecraft:the_nether run tp` 进下界，客户端收到下界的
         * 重生包（`dataToKeep = 3`）、落在目标点、收到下界的区块，另一名玩家不再看得到他；再
         * `/execute in minecraft:overworld run tp` 回到原来的位置，收到主世界的重生包和区块。
         *
         * Changing dimension (multi-dimension D5): `/execute in minecraft:the_nether run tp`
         * gives the client a nether respawn packet (`dataToKeep = 3`), places it at the target
         * and sends nether chunks while the other player stops seeing it; going back with
         * `/execute in minecraft:overworld run tp` brings the overworld respawn and chunks.
         */
        private void dialogs(Join actor) throws IOException {
            if ("1".equals(System.getenv("BAMBOO_PROBE_REQUIRED_PACK"))) {
                check("dialogs: the configuration supplies the bug report link", actor.bugReportLink);
            }
            actor.send(new ServerboundChatCommandPacket("dialog show @s server_links"));
            await("dialogs: the server links button resolves to the built-in dialog", () ->
                    actor.dialog != null && actor.dialog.is(net.minecraft.server.dialog.Dialogs.SERVER_LINKS)
                            && actor.dialog.value() instanceof net.minecraft.server.dialog.ServerLinksDialog);
            actor.send(new ServerboundChatCommandPacket("dialog show @s {type:'notice',title:'Hello'}"));
            await("dialogs: the client decodes the inline notice", () ->
                    actor.dialog != null && actor.dialog.unwrapKey().isEmpty()
                            && actor.dialog.value().common().title().getString().equals("Hello"));
            actor.send(new net.minecraft.network.protocol.common.ServerboundCustomClickActionPacket(
                    Identifier.parse("probe:clicked"), java.util.Optional.of(net.minecraft.nbt.IntTag.valueOf(7))));
            actor.send(new ServerboundChatCommandPacket("dialog clear @s"));
            await("dialogs: clear closes the open notice", () -> actor.dialog == null);
        }

        /**
         * 定位栏（官方 `ServerWaypointManager`）：两人互相连着；走一步对方收到 UPDATE（方块坐标）；
         * 潜行对方收到 UNTRACK、松开收到 TRACK；传送到 600 格外收到方位角，100 格外收到区块；
         * 规则关掉两边都 UNTRACK，打开又 TRACK。缺省配置下远处那一步落在另一个岛上。
         *
         * <p>The locator bar (official `ServerWaypointManager`): the two are connected; a step sends
         * the other an UPDATE (block position); crouching sends UNTRACK and letting go TRACK; a
         * teleport 600 blocks away sends an azimuth and 100 blocks a chunk; turning the rule off
         * untracks both ways and turning it on tracks again. With the default configuration the far
         * step lands on another island.
         */
        private void locatorBar(Join actor, Join observer) throws IOException {
            Vec3 home = actor.position;
            // 前面几段两人都走过，早就连上了；这里再走一步确认连接在。
            // Both walked in earlier sections and are long connected; one more step confirms it.
            int start = observer.waypoints.size();
            actor.moveTo(home.add(1.0, 0.0, 0.0), true);
            BlockPos stepped = BlockPos.containing(actor.position);
            await("locator: " + observer.player + " gets an UPDATE with " + actor.player + "'s new block",
                    () -> observer.waypointsAbout(actor, start).stream().anyMatch(waypoint ->
                            (waypoint.operation() == WAYPOINT_UPDATE || waypoint.operation() == WAYPOINT_TRACK)
                                    && waypoint.type() == WAYPOINT_VEC3I
                                    && java.util.Arrays.equals(waypoint.coordinates(),
                                            new int[] {stepped.getX(), stepped.getY(), stepped.getZ()})));
            check("locator: nobody gets a waypoint about themselves",
                    actor.waypointsAbout(actor, 0).isEmpty() && observer.waypointsAbout(observer, 0).isEmpty());

            int beforeCrouch = observer.waypoints.size();
            actor.send(new ServerboundPlayerInputPacket(new Input(false, false, false, false, false, true, false)));
            await("locator: crouching sends " + observer.player + " an UNTRACK",
                    () -> observer.sawWaypoint(actor, beforeCrouch, WAYPOINT_UNTRACK, WAYPOINT_EMPTY));
            int beforeStand = observer.waypoints.size();
            actor.send(new ServerboundPlayerInputPacket(Input.EMPTY));
            await("locator: standing up sends " + observer.player + " a block TRACK",
                    () -> observer.sawWaypoint(actor, beforeStand, WAYPOINT_TRACK, WAYPOINT_VEC3I));

            int beforeFar = observer.waypoints.size();
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "tp @s %.4f %.4f %.4f", home.x + 600.0, home.y, home.z)));
            await("locator: " + actor.player + " is 600 blocks away",
                    () -> Math.abs(actor.position.x - (home.x + 600.0)) < 0.01);
            await("locator: 600 blocks away " + observer.player + " gets an azimuth TRACK", JOIN_TIMEOUT_MILLIS,
                    () -> observer.sawWaypoint(actor, beforeFar, WAYPOINT_TRACK, WAYPOINT_AZIMUTH));
            int beforeMiddle = observer.waypoints.size();
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "tp @s %.4f %.4f %.4f", home.x + 200.0, home.y, home.z)));
            await("locator: " + actor.player + " is 200 blocks away",
                    () -> Math.abs(actor.position.x - (home.x + 200.0)) < 0.01);
            await("locator: 200 blocks away " + observer.player + " gets a chunk TRACK", JOIN_TIMEOUT_MILLIS,
                    () -> observer.sawWaypoint(actor, beforeMiddle, WAYPOINT_TRACK, WAYPOINT_CHUNK));
            int beforeHome = observer.waypoints.size();
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "tp @s %.4f %.4f %.4f", home.x, home.y, home.z)));
            await("locator: " + actor.player + " is back", () -> near(actor.position, home));
            await("locator: back home " + observer.player + " gets a block TRACK", JOIN_TIMEOUT_MILLIS,
                    () -> observer.sawWaypoint(actor, beforeHome, WAYPOINT_TRACK, WAYPOINT_VEC3I));

            int actorBeforeRule = actor.waypoints.size();
            int observerBeforeRule = observer.waypoints.size();
            actor.send(new ServerboundChatCommandPacket("gamerule locator_bar false"));
            await("locator: the rule off untracks " + actor.player + " for " + observer.player,
                    () -> observer.sawWaypoint(actor, observerBeforeRule, WAYPOINT_UNTRACK, WAYPOINT_EMPTY));
            await("locator: the rule off untracks " + observer.player + " for " + actor.player,
                    () -> actor.sawWaypoint(observer, actorBeforeRule, WAYPOINT_UNTRACK, WAYPOINT_EMPTY));
            int actorOff = actor.waypoints.size();
            int observerOff = observer.waypoints.size();
            actor.moveTo(home.add(0.0, 0.0, 1.0), true);
            pumpFor(SETTLE_MILLIS);
            check("locator: with the rule off walking sends nothing",
                    observer.waypointsAbout(actor, observerOff).isEmpty()
                            && actor.waypointsAbout(observer, actorOff).isEmpty());
            actor.send(new ServerboundChatCommandPacket("gamerule locator_bar true"));
            await("locator: the rule on tracks " + actor.player + " for " + observer.player + " again",
                    () -> observer.sawWaypoint(actor, observerOff, WAYPOINT_TRACK, WAYPOINT_VEC3I));
            await("locator: the rule on tracks " + observer.player + " for " + actor.player + " again",
                    () -> actor.sawWaypoint(observer, actorOff, WAYPOINT_TRACK, WAYPOINT_VEC3I));
            actor.moveTo(home, true);
            pumpFor(SETTLE_MILLIS);
        }

        private void dimensionChange(Join actor, Join observer) throws IOException {
            Vec3 home = actor.position;
            int before = actor.respawns;
            int observerWaypoints = observer.waypoints.size();
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket("execute in minecraft:the_nether run tp @s 8.5 100 8.5"));
            await("dimension: the nether respawn packet arrives", () -> actor.respawns == before + 1);
            check("dimension: the respawn names the nether", actor.dimension.equals(Level.NETHER) && actor.netherType);
            check("dimension: a dimension change keeps all data",
                    actor.lastDataToKeep == ClientboundRespawnPacket.KEEP_ALL_DATA);
            await("dimension: the client is placed at the nether target",
                    () -> Math.abs(actor.position.x - 8.5) < 0.01 && Math.abs(actor.position.y - 100.0) < 0.01
                            && Math.abs(actor.position.z - 8.5) < 0.01);
            await("dimension: the nether chunk under the player arrives",
                    () -> actor.chunksSinceRespawn.contains(new ChunkPos(0, 0)));
            await("dimension: the other player no longer sees the traveller",
                    () -> !observer.remotes.containsKey(actor.entityId));
            await("locator: the traveller leaves the other player's locator bar",
                    () -> observer.sawWaypoint(actor, observerWaypoints, WAYPOINT_UNTRACK, WAYPOINT_EMPTY));
            int observerInNether = observer.waypoints.size();
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "execute in minecraft:overworld run tp @s %.4f %.4f %.4f", home.x, home.y, home.z)));
            await("dimension: the overworld respawn packet arrives", () -> actor.respawns == before + 2);
            check("dimension: the respawn names the overworld", actor.dimension.equals(Level.OVERWORLD));
            ChunkPos homeChunk = new ChunkPos(net.minecraft.util.Mth.floor(home.x / 16.0),
                    net.minecraft.util.Mth.floor(home.z / 16.0));
            await("dimension: the overworld chunk under the player arrives again",
                    () -> actor.chunksSinceRespawn.contains(homeChunk));
            await("dimension: the other player sees the traveller again",
                    () -> observer.remotes.containsKey(actor.entityId));
            await("locator: the traveller is back on the other player's locator bar",
                    () -> observer.waypointsAbout(actor, observerInNether).stream()
                            .anyMatch(waypoint -> waypoint.operation() == WAYPOINT_TRACK));
        }

        /**
         * 末影龙（多维度 D10）：`/execute in minecraft:the_end run tp` 进末地，龙战把龙生出来，客户端
         * 看到一条在飞、没在死亡阶段（`DATA_PHASE` ≠ 9）的末影龙；`/damage` 打它身体 20 点，只掉
         * `20/4 + 1 = 6` 点血（水晶可能已经回了 1 点）；然后回主世界，落在下界门北边 3 格。
         *
         * The ender dragon (multi-dimension D10): go to the end, the fight spawns a
         * dragon the client sees flying and not dying; `/damage` on its body takes only
         * `20/4 + 1 = 6` health; then go back to the overworld three blocks north of
         * the nether portal.
         */
        private void enderDragon(Join actor) throws IOException {
            // 下界门一段结束时人站在门里；回来时往北让开 3 格，不然冷却过了就又被送去下界。
            // The nether portal section leaves the player in the portal; come back three
            // blocks north of it, or the expired cooldown sends the player to the nether.
            Vec3 home = actor.position.add(0.0, 0.0, -3.0);
            int before = actor.respawns;
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket("execute in minecraft:the_end run tp @s 20.5 90 20.5"));
            // 末地的区块第一次要现生成。 / The end's chunks generate on first use.
            await("dragon: the end respawn packet arrives", JOIN_TIMEOUT_MILLIS, () -> actor.respawns == before + 1);
            check("dragon: the respawn names the end", actor.dimension.equals(Level.END));
            // 龙战要等 (0, 0) 周围 17×17 个区块都载好才扫描、生龙；调试构建现生成末地要一分钟上下。
            // The fight scans and spawns only once the 17x17 arena is loaded; generating
            // it takes about a minute in a debug build.
            long started = System.nanoTime();
            await("dragon: the fight spawns an ender dragon", 3 * JOIN_TIMEOUT_MILLIS, () -> dragonId(actor) != null);
            System.out.println("PROBE note ender dragon: the dragon appeared after "
                    + (System.nanoTime() - started) / 1_000_000 + " ms");
            int id = dragonId(actor);
            Remote dragon = actor.remotes.get(id);
            Vec3 start = dragon.position;
            await("dragon: the dragon flies", JOIN_TIMEOUT_MILLIS,
                    () -> dragon.moves > 3 && dragon.position.distanceToSqr(start) > 1.0);
            // 新生的龙在盘旋，但等它飞起来的这几刻里路径走完就可能换阶段；只看它不在死亡阶段。
            // A new dragon holds its pattern, but it may switch phase while we wait for
            // it to fly; only check that it is not dying.
            await("dragon: the dragon's phase arrives",
                    () -> actor.metadata.getOrDefault(id, Map.of()).get(16) instanceof Integer);
            int phase = (Integer) actor.metadata.get(id).get(16);
            check("dragon: the dragon is not dying (phase " + phase + ")", phase >= 0 && phase <= 10 && phase != 9);
            actor.send(new ServerboundChatCommandPacket(
                    "damage @e[type=minecraft:ender_dragon,limit=1] 20 minecraft:player_attack by @s"));
            // 水晶每 10 刻回 1 点血，客户端可能先看到回过一次的 195。
            // A crystal heals one point every ten ticks, so 195 may show up first.
            await("dragon: the dragon's health drops",
                    () -> actor.metadata.getOrDefault(id, Map.of()).get(9) instanceof Float health && health < 200.0F);
            float health = (Float) actor.metadata.get(id).get(9);
            check("dragon: the body takes a quarter of the damage plus one (" + health + ")",
                    health == 194.0F || health == 195.0F);
            respawnDragon(actor);
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "execute in minecraft:overworld run tp @s %.4f %.4f %.4f", home.x, home.y, home.z)));
            await("dragon: the overworld respawn packet arrives", () -> actor.respawns == before + 2);
            await("dragon: the client is back home",
                    () -> actor.dimension.equals(Level.OVERWORLD) && actor.position.distanceToSqr(home) < 1.0E-4);
            ChunkPos homeChunk = new ChunkPos(net.minecraft.util.Mth.floor(home.x / 16.0),
                    net.minecraft.util.Mth.floor(home.z / 16.0));
            await("dragon: the overworld chunk under the player arrives again",
                    () -> actor.chunksSinceRespawn.contains(homeChunk));
        }

        /**
         * 重生末影龙（多维度 D11）：`/kill` 掉龙，出口门打开；拿着末影水晶在门的北、东、南、西四个基岩边上
         * 各放一颗，第四颗放下以后龙战开始重生：门关上，四颗水晶的光束指向 (0, 128, 0)，站到召唤点
         * 64 格以内收到 3001 世界事件；再 `/kill` 掉这几颗水晶，重生中止，门重新打开。
         *
         * Respawning the dragon (multi-dimension D11): kill the dragon and the exit
         * portal opens; an end crystal on each of the four bedrock rims starts the
         * respawn: the portal closes, the crystals beam at (0, 128, 0) and the 3001
         * level event arrives; killing the crystals aborts it and reopens the portal.
         */
        private void respawnDragon(Join actor) throws IOException {
            actor.send(new ServerboundChatCommandPacket("kill @e[type=minecraft:ender_dragon]"));
            await("respawn: the exit portal opens", () -> exitPortalY(actor) != null);
            int y = exitPortalY(actor);
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, new ItemStack(Items.END_CRYSTAL, 4)));
            actor.send(new ServerboundSetCarriedItemPacket(0));
            int events = actor.levelEvents.size();
            List<Vec3> spots = new ArrayList<>();
            for (Direction direction : Direction.Plane.HORIZONTAL) {
                BlockPos rim = new BlockPos(0, y, 0).relative(direction, 3);
                // 站在基岩边外面两格，够得着它的顶面，也不挡放水晶的那一格。
                // Stand two blocks outside the rim: in reach, clear of the crystal's cell.
                Vec3 stand = Vec3.atBottomCenterOf(rim.relative(direction, 2).above());
                actor.expectedTeleports += 1;
                actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                        "tp @s %.4f %.4f %.4f", stand.x, stand.y, stand.z)));
                await("respawn: the player stands by the " + direction + " rim",
                        () -> actor.position.distanceToSqr(stand) < 1.0E-4);
                Vec3 spot = Vec3.upFromBottomCenterOf(rim, 1.0);
                spots.add(spot);
                int sequence = actor.nextSequence();
                actor.send(new ServerboundUseItemOnPacket(
                        InteractionHand.MAIN_HAND, new BlockHitResult(spot, Direction.UP, rim, false), sequence));
                await("respawn: a crystal stands on the " + direction + " rim", () -> crystalAt(actor, spot) != null);
            }
            // 世界事件只发给 64 格以内的玩家（`PlayerList.broadcast`），站到召唤点下面去听 3001。
            // Level events reach players within 64 blocks only; go under the summoning point.
            Vec3 listen = new Vec3(0.5, 110.0, 0.5);
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket("tp @s 0.5 110 0.5"));
            await("respawn: the player hovers under the summoning point",
                    () -> actor.position.distanceToSqr(listen) < 1.0E-4);
            await("respawn: the exit portal closes", () -> exitPortalY(actor) == null);
            Optional<BlockPos> summon = Optional.of(new BlockPos(0, 128, 0));
            await("respawn: the crystals beam at the summoning point", () -> spots.stream().allMatch(spot -> {
                Integer id = crystalAt(actor, spot);
                return id != null && summon.equals(actor.metadata.getOrDefault(id, Map.of()).get(8));
            }));
            await("respawn: the respawn level event arrives", () -> actor.levelEvents
                    .subList(events, actor.levelEvents.size()).stream().anyMatch(event -> event.getType() == 3001));
            actor.send(new ServerboundChatCommandPacket(
                    "kill @e[type=minecraft:end_crystal,x=0,y=" + (y + 1) + ",z=0,distance=..5]"));
            await("respawn: killing a respawn crystal aborts and opens the portal again",
                    () -> exitPortalY(actor) != null);
        }

        /** 客户端看到的出口门（原点 ±2 格里的末地传送门方块）的高度，没有时是 `null`。 */
        private static Integer exitPortalY(Join actor) {
            for (var entry : actor.blocks.entrySet()) {
                BlockPos pos = entry.getKey();
                if (Math.abs(pos.getX()) <= 2 && Math.abs(pos.getZ()) <= 2 && entry.getValue().is(Blocks.END_PORTAL)) {
                    return pos.getY();
                }
            }
            return null;
        }

        /** 客户端看到的、站在 `spot` 的末影水晶的编号，没有时是 `null`。 */
        private static Integer crystalAt(Join actor, Vec3 spot) {
            for (var entry : actor.remotes.entrySet()) {
                Remote remote = entry.getValue();
                if (remote.type == EntityTypes.END_CRYSTAL && remote.position.distanceToSqr(spot) < 1.0E-4) {
                    return entry.getKey();
                }
            }
            return null;
        }

        /** 客户端看到的末影龙的编号，没有时是 `null`。 */
        private static Integer dragonId(Join actor) {
            for (var entry : actor.remotes.entrySet()) {
                if (entry.getValue().type == EntityTypes.ENDER_DRAGON) {
                    return entry.getKey();
                }
            }
            return null;
        }

        /**
         * 下界传送门：用黑曜石搭框、放火点燃，玩家（创造模式，等待 0 刻）站进门里到下界，出口在
         * 缩放后的位置附近；走出门、等冷却过去再走回门里，回到主世界原来那座门的同一个相对位置。
         *
         * Nether portal: build an obsidian frame, light it with fire, step in (creative, no
         * wait) and reach the nether near the scaled point; step out, let the cooldown pass,
         * step back in and return to the same spot of the original overworld portal.
         */
        private void netherPortal(Join actor) throws IOException {
            // 世界边界一节把边界挪走了：目标点会被夹到边界里，这里先还原成缺省的。
            // The world border section moved the border and the target would be
            // clamped into it; restore the default first.
            actor.send(new ServerboundChatCommandPacket("worldborder center 0 0"));
            actor.send(new ServerboundChatCommandPacket("worldborder set 59999968"));
            pumpFor(SETTLE_MILLIS);
            Vec3 home = actor.position;
            int bx = net.minecraft.util.Mth.floor(home.x) + 2;
            int bz = net.minecraft.util.Mth.floor(home.z) + 4;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "fill %d -61 %d %d -57 %d minecraft:obsidian", bx - 1, bz, bx + 2, bz)));
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "fill %d -60 %d %d -58 %d minecraft:air", bx, bz, bx + 1, bz)));
            pumpFor(SETTLE_MILLIS);
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "setblock %d -60 %d minecraft:fire", bx, bz)));
            pumpFor(SETTLE_MILLIS);
            int before = actor.respawns;
            double entryX = bx + 0.5;
            double entryZ = bz + 0.25;
            // 一次是 /tp，一次是到下界。 / One for /tp, one for the arrival.
            actor.expectedTeleports += 2;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "tp @s %.2f -60 %.2f", entryX, entryZ)));
            await("portal: the player reaches the nether through the lit portal",
                    () -> actor.respawns == before + 1 && actor.dimension.equals(Level.NETHER));
            await("portal: the nether chunk under the player arrives",
                    () -> actor.chunksSinceRespawn.contains(new ChunkPos(
                            net.minecraft.util.Mth.floor(actor.position.x / 16.0),
                            net.minecraft.util.Mth.floor(actor.position.z / 16.0))));
            Vec3 exit = actor.position;
            boolean near = Math.abs(exit.x - entryX / 8.0) <= 17.0 && Math.abs(exit.z - entryZ / 8.0) <= 17.0;
            if (!near) {
                System.out.println("PROBE note portal: entry " + entryX + " " + entryZ + " exit " + exit);
            }
            check("portal: the nether exit is near the scaled entry", near);
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "tp @s %.4f %.4f %.4f", exit.x, exit.y, exit.z + 3.0)));
            await("portal: the player steps out of the nether portal",
                    () -> Math.abs(actor.position.z - (exit.z + 3.0)) < 0.01);
            // 冷却 10 刻。 / The cooldown is 10 ticks.
            pumpFor(1500);
            actor.expectedTeleports += 2;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "tp @s %.4f %.4f %.4f", exit.x, exit.y, exit.z)));
            await("portal: the player comes back to the overworld",
                    () -> actor.respawns == before + 2 && actor.dimension.equals(Level.OVERWORLD));
            // `LivingEntity.resetForwardDirectionOfRelativePortalPosition` 把横穿轴偏移归零，
            // 所以回到原门时 z 居中在 bz + 0.5，沿门轴 x 保持 entryX。
            await("portal: the player is back at the original portal",
                    () -> Math.abs(actor.position.x - entryX) < 0.01 && Math.abs(actor.position.y + 60.0) < 0.01
                            && Math.abs(actor.position.z - (bz + 0.5)) < 0.01);
        }

        /**
         * 末地传送门（多维度 D8）：搭一圈朝里的末地传送门框架、只缺一只眼，用末影之眼补上，中间
         * 九格变成末地传送门；站进门里到末地的出生平台上（`END_SPAWN_POINT` 往下一格）；在末地再
         * 站进一格末地传送门：没看过片尾，收到 `WIN_GAME`（参数 0）；发 `PERFORM_RESPAWN` 以后
         * 在主世界重生，重生包保留属性修饰符。
         *
         * End portal (multi-dimension D8): build a ring of inward frames missing one eye, add
         * it with an ender eye so the nine cells inside become an end portal; step in and land
         * on the end platform (one below `END_SPAWN_POINT`); step into an end portal in the end:
         * without the credits seen, `WIN_GAME` (parameter 0) arrives; after `PERFORM_RESPAWN`
         * the player respawns in the overworld with a respawn packet keeping attribute modifiers.
         */
        private void endPortal(Join actor) throws IOException {
            Vec3 home = actor.position;
            int bx = net.minecraft.util.Mth.floor(home.x) - 6;
            int bz = net.minecraft.util.Mth.floor(home.z) - 6;
            int y = -60;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "fill %d %d %d %d %d %d minecraft:air", bx - 1, y, bz - 1, bx + 3, y + 2, bz + 3)));
            for (int i = 0; i < 3; i += 1) {
                frame(actor, bx + i, y, bz - 1, "south", true);
                frame(actor, bx + i, y, bz + 3, "north", true);
                frame(actor, bx - 1, y, bz + i, "east", true);
                frame(actor, bx + 3, y, bz + i, "west", i != 2);
            }
            pumpFor(SETTLE_MILLIS);
            BlockPos last = new BlockPos(bx + 3, y, bz + 2);
            // 站到最后一个框架旁边，够得着它。 / Stand by the last frame, within reach.
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "tp @s %.2f %d %.2f", bx + 5.5, y, bz + 2.5)));
            await("end portal: the player stands by the last frame",
                    () -> Math.abs(actor.position.x - (bx + 5.5)) < 0.01 && Math.abs(actor.position.z - (bz + 2.5)) < 0.01);
            // 下界门一段结束时人站在门里，传送门冷却（10 刻，末地门共用）一直被续满；走出来等它过去。
            // The nether portal section ends with the player in the portal, which
            // keeps refilling the shared 10-tick portal cooldown; let it run out.
            pumpFor(1500);
            actor.send(new ServerboundSetCarriedItemPacket(1));
            useOn(actor, Items.ENDER_EYE, last, Direction.UP, Vec3.upFromBottomCenterOf(last, 0.8125));
            await("end portal: the twelfth eye opens the portal", () -> {
                for (int x = bx; x <= bx + 2; x += 1) {
                    for (int z = bz; z <= bz + 2; z += 1) {
                        BlockState state = actor.blocks.get(new BlockPos(x, y, z));
                        if (state == null || !state.is(Blocks.END_PORTAL)) {
                            return false;
                        }
                    }
                }
                return true;
            });
            int before = actor.respawns;
            // 一次是 /tp，一次是到末地。 / One for /tp, one for the arrival.
            actor.expectedTeleports += 2;
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "tp @s %.2f %d %.2f", bx + 1.5, y, bz + 1.5)));
            // 末地的区块第一次要现生成（调试构建慢），多等一会儿。
            // The end's chunks generate on first use (slow in debug builds); wait longer.
            long started = System.nanoTime();
            await("end portal: the player reaches the end", 60_000,
                    () -> actor.respawns == before + 1 && actor.dimension.equals(Level.END));
            System.out.println("PROBE note end portal: reached the end after "
                    + (System.nanoTime() - started) / 1_000_000 + " ms");
            check("end portal: going to the end keeps all data",
                    actor.lastDataToKeep == ClientboundRespawnPacket.KEEP_ALL_DATA);
            await("end portal: the player lands on the platform one below END_SPAWN_POINT",
                    () -> Math.abs(actor.position.x - 100.5) < 0.01 && Math.abs(actor.position.y - 49.0) < 0.01
                            && Math.abs(actor.position.z - 0.5) < 0.01);
            await("end portal: the platform chunk arrives",
                    () -> actor.chunksSinceRespawn.contains(new ChunkPos(6, 0)));
            actor.send(new ServerboundChatCommandPacket("setblock 102 49 0 minecraft:end_portal"));
            pumpFor(SETTLE_MILLIS);
            int wins = actor.winGames;
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket("tp @s 102.5 49 0.5"));
            await("end portal: the credits roll on the way back", () -> actor.winGames == wins + 1);
            check("end portal: WIN_GAME carries 0", actor.winGameParam == 0.0F);
            pumpFor(SETTLE_MILLIS);
            check("end portal: nothing respawns before the client asks", actor.respawns == before + 1);
            actor.expectedTeleports += 1;
            actor.send(new ServerboundClientCommandPacket(ServerboundClientCommandPacket.Action.PERFORM_RESPAWN));
            await("end portal: after the credits the player respawns in the overworld",
                    () -> actor.respawns == before + 2 && actor.dimension.equals(Level.OVERWORLD));
            check("end portal: the respawn after the credits keeps attribute modifiers",
                    actor.lastDataToKeep == ClientboundRespawnPacket.KEEP_ATTRIBUTE_MODIFIERS);
            await("end portal: the overworld chunk under the player arrives",
                    () -> actor.chunksSinceRespawn.contains(new ChunkPos(
                            net.minecraft.util.Mth.floor(actor.position.x / 16.0),
                            net.minecraft.util.Mth.floor(actor.position.z / 16.0))));
        }

        /** 放一个末地传送门框架。 / Place one end portal frame. */
        private void frame(Join actor, int x, int y, int z, String facing, boolean eye) throws IOException {
            actor.send(new ServerboundChatCommandPacket(String.format(java.util.Locale.ROOT,
                    "setblock %d %d %d minecraft:end_portal_frame[facing=%s,eye=%s]", x, y, z, facing, eye)));
        }

        private void difficultyButtons(Join actor, Join observer) throws IOException {
            Difficulty original = actor.difficulty.difficulty();
            Difficulty next = original == Difficulty.HARD ? Difficulty.NORMAL : Difficulty.HARD;
            actor.send(new ServerboundChangeDifficultyPacket(next));
            var changed = new ClientboundChangeDifficultyPacket(next, false);
            await("options: the difficulty button updates both players",
                    () -> changed.equals(actor.difficulty) && changed.equals(observer.difficulty));
            actor.send(new ServerboundLockDifficultyPacket(true));
            var locked = new ClientboundChangeDifficultyPacket(next, true);
            await("options: the lock is broadcast",
                    () -> locked.equals(actor.difficulty) && locked.equals(observer.difficulty));
            int updates = observer.difficultyUpdates;
            actor.send(new ServerboundChangeDifficultyPacket(original));
            pumpFor(SETTLE_MILLIS);
            check("options: a locked difficulty ignores a change",
                    observer.difficultyUpdates == updates && locked.equals(actor.difficulty));
            actor.send(new ServerboundLockDifficultyPacket(false));
            actor.send(new ServerboundChangeDifficultyPacket(original));
            var restored = new ClientboundChangeDifficultyPacket(original, false);
            await("options: unlocking permits the original difficulty",
                    () -> restored.equals(actor.difficulty) && restored.equals(observer.difficulty));
        }

        private void viewDistance(Join actor, Join observer, String file) throws IOException {
            // 只读本次临时世界生成的管理凭据。 / Use only this temporary server's credentials.
            var settings = new java.util.Properties();
            try (var input = java.nio.file.Files.newInputStream(java.nio.file.Path.of(file))) {
                settings.load(input);
            }
            var endpoint = URI.create("ws://127.0.0.1:" + settings.getProperty("management-server-port") + "/");
            var small = new HashSet<ChunkPos>();
            ChunkTrackingView.of(observer.spawnChunk, 3).forEach(small::add);
            try (var client = HttpClient.newHttpClient()) {
                WebSocket socket = client.newWebSocketBuilder()
                        .connectTimeout(Duration.ofSeconds(5))
                        .header("Authorization", "Bearer " + settings.getProperty("management-server-secret"))
                        .buildAsync(endpoint, new WebSocket.Listener() {}).join();
                try {
                    setViewDistance(socket, 3);
                    await("view distance: both players receive radius three",
                            () -> actor.cacheRadius == 3 && observer.cacheRadius == 3);
                    await("view distance: distant chunks are forgotten",
                            () -> observer.loadedChunks.equals(small));
                    setViewDistance(socket, VIEW_DISTANCE);
                    await("view distance: restoring the radius resends the missing chunks", JOIN_TIMEOUT_MILLIS,
                            () -> actor.cacheRadius == VIEW_DISTANCE && observer.cacheRadius == VIEW_DISTANCE
                                    && observer.loadedChunks.equals(observer.expectedSpawnChunks));
                } finally {
                    socket.abort();
                }
            }
        }

        private static void setViewDistance(WebSocket socket, int radius) {
            socket.sendText("{\"jsonrpc\":\"2.0\",\"id\":" + radius
                    + ",\"method\":\"minecraft:serversettings/view_distance/set\",\"params\":[" + radius + "]}", true).join();
        }

        private void styledSign(Join actor) throws IOException {
            actor.expectedTeleports++;
            actor.send(new ServerboundChatCommandPacket("tp @s 40.5 -60 40.5"));
            BlockPos sign = new BlockPos(40, -60, 38);
            await("styled sign: the player reaches the work area", () ->
                    actor.position.equals(new Vec3(40.5, -60, 40.5)) && actor.loadedChunks.contains(ChunkPos.containing(sign)));
            actor.send(new ServerboundChatCommandPacket("setblock 40 -60 38 oak_sign[rotation=0]"));
            String command = "setblock ~ ~1 ~ minecraft:gold_block";
            actor.send(new ServerboundChatCommandPacket("data merge block 40 -60 38 {allow_op_features:1b,"
                    + "front_text:{has_glowing_text:1b,color:'blue',messages:[{text:'Press',color:'red',bold:1b,"
                    + "click_event:{action:'run_command',command:'" + command + "'}},{text:''},{text:''},{text:''}]}}"));
            await("styled sign: the glowing front carries a red bold line and a click command", STEP_TIMEOUT_MILLIS,
                    () -> matchesSign(actor.blockEntityTags.get(sign), command),
                    () -> "sign=" + actor.blockEntityTags.get(sign));
            actor.send(new ServerboundSetCarriedItemPacket(0));
            actor.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, ItemStack.EMPTY));
            int sequence = actor.nextSequence();
            actor.send(new ServerboundUseItemOnPacket(InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.atCenterOf(sign), Direction.SOUTH, sign, false), sequence));
            await("styled sign: the click runs relative to the sign", () -> actor.lastAck >= sequence
                    && Blocks.GOLD_BLOCK.defaultBlockState().equals(actor.blocks.get(sign.above())));
            check("styled sign: the click did not open the editor", !actor.signEditors.containsKey(sign));
            actor.send(new ServerboundChatCommandPacket("setblock 40 -59 38 air"));
            actor.send(new ServerboundChatCommandPacket("setblock 40 -60 38 air"));
        }

        private static boolean matchesSign(CompoundTag tag, String command) {
            if (tag == null) return false;
            CompoundTag face = tag.getCompoundOrEmpty("front_text");
            var lines = face.getListOrEmpty("messages");
            if (lines.size() != 4) return false;
            CompoundTag line = lines.getCompoundOrEmpty(0);
            CompoundTag click = line.getCompoundOrEmpty("click_event");
            return face.getBooleanOr("has_glowing_text", false) && face.getStringOr("color", "").equals("blue")
                    && line.getStringOr("text", "").equals("Press") && line.getStringOr("color", "").equals("red")
                    && line.getBooleanOr("bold", false) && click.getStringOr("action", "").equals("run_command")
                    && click.getStringOr("command", "").equals(command);
        }

        private void teleportEntity(Join actor) throws IOException {
            int before = actor.itemIds.size();
            actor.send(new ServerboundChatCommandPacket("summon minecraft:item 44.5 -60 40.5 "
                    + "{PickupDelay:600,Motion:[0.0d,0.0d,0.0d],Item:{id:'minecraft:gravel',count:1}}"));
            await("entity teleport: the observer is tracking the gravel",
                    () -> gravelItemsSince(actor, before).size() == 1);
            int id = gravelItemsSince(actor, before).getFirst();
            String uuid = actor.remotes.get(id).uuid.toString();
            actor.send(new ServerboundChatCommandPacket("tp " + uuid + " 45.25 -57 40.5 30 0"));
            await("entity teleport: the observer gets the item's absolute transition", STEP_TIMEOUT_MILLIS, () -> {
                var packet = actor.entityTeleport;
                return packet != null && packet.id() == id && packet.relatives().isEmpty()
                        && packet.change().position().equals(new Vec3(45.25, -57, 40.5))
                        && packet.change().deltaMovement().equals(Vec3.ZERO)
                        && packet.change().yRot() == 30.0f && packet.change().xRot() == 0.0f;
            }, () -> "item=" + id + ", packet=" + actor.entityTeleport);
            actor.send(new ServerboundChatCommandPacket("kill " + uuid));
        }

        private void debugSubscriptions(Join actor, Join observer) throws IOException {
            actor.send(new ServerboundDebugSubscriptionRequestPacket(Set.of(
                    DebugSubscriptions.DEDICATED_SERVER_TICK_TIME, DebugSubscriptions.BEE_HIVES,
                    DebugSubscriptions.RAIDS, DebugSubscriptions.GOAL_SELECTORS,
                    DebugSubscriptions.NEIGHBOR_UPDATES)));
            await("debug: four tick durations reach the subscribing operator", () -> actor.debugSamples > 0);
            await("debug: the tracked chunk gets its raid centers", () -> actor.debugChunk);
            actor.send(new ServerboundChatCommandPacket("setblock 43 -58 41 minecraft:beehive[honey_level=3]"));
            await("debug: the hive reports its honey and occupants", () -> actor.debugHive);
            await("debug: a neighbor update includes the affected position", () -> actor.debugNeighbor);
            actor.send(new ServerboundChatCommandPacket("summon minecraft:cow 43.5 -60 42.5 {Tags:['f3cow'],NoAI:1b}"));
            await("debug: a tracked cow reports its goals", () -> actor.debugCow);
            check("debug: another operator receives no unsolicited data", observer.debugSamples == 0
                    && !observer.debugChunk && !observer.debugHive && !observer.debugNeighbor && !observer.debugCow);
            actor.send(new ServerboundDebugSubscriptionRequestPacket(Set.of()));
            pumpFor(300);
            int count = actor.debugSamples;
            pumpFor(250);
            check("debug: the empty set stops tick samples", actor.debugSamples == count);
            actor.send(new ServerboundChatCommandPacket("kill @e[tag=f3cow]"));
            actor.send(new ServerboundChatCommandPacket("setblock 43 -58 41 air"));
        }

        private void gameTest(Join actor, Join observer) throws IOException {
            actor.send(new ServerboundChatCommandPacket("test run minecraft:always_pass"));
            await("test: the built-in test broadcasts a pass", STEP_TIMEOUT_MILLIS, () -> observer.systemTexts().stream()
                    .anyMatch(text -> text.startsWith("minecraft:always_pass passed! (")),
                    () -> "test feedback=" + actor.translationsStartingWith("commands.test"));
            await("test: the caller gets the successful summary", () -> actor.sawTranslation("commands.test.summary")
                    && actor.sawTranslation("commands.test.summary.all_required_passed"));
            actor.send(new ServerboundChatCommandPacket("test clearall 8"));
        }

        private void structureEditor(Join actor) throws IOException {
            BlockPos editor = new BlockPos(6, -57, 5);
            BlockPos jigsaw = editor.east();
            BlockPos placed = editor.east(4);
            actor.send(new ServerboundChatCommandPacket("setblock 6 -57 5 structure_block"));
            actor.send(new ServerboundChatCommandPacket("setblock 7 -57 5 jigsaw"));
            await("structure: placement sends the default editor mode", () ->
                    "LOAD".equals(actor.blockEntityTags.getOrDefault(editor, new CompoundTag()).getStringOr("mode", "")));
            actor.send(new ServerboundSetJigsawBlockPacket(jigsaw, Identifier.parse("probe:piece"),
                    Identifier.parse("probe:join"), Identifier.parse("minecraft:empty"), "minecraft:stone",
                    JointType.ALIGNED, 2, 3));
            await("structure: the jigsaw edit reaches the client", () ->
                    actor.blockEntityTags.getOrDefault(jigsaw, new CompoundTag()).getIntOr("placement_priority", -1) == 3);
            String name = "probe:editors/piece";
            actor.send(new ServerboundSetStructureBlockPacket(editor, UpdateType.SAVE_AREA, StructureMode.SAVE,
                    name, new BlockPos(1, 0, 0), new Vec3i(1, 1, 1), Mirror.NONE, Rotation.NONE,
                    "", true, false, true, true, 1.0f, 17L));
            // 存模板是写盘线程上的一次落盘（写临时文件、整盘刷新、改名），回执要等它做完才发，
            // 不跟着 tick 走：盘很忙时一次整盘刷新就能超过一步的时限。所以这一步按「等一件
            // 不由 tick 决定的事」的时限等，到时还没有就把收到的结构方块消息打出来（区分回执
            // 来晚了、来的是失败、还是根本没来）。
            // Saving a template is one durable write on the writer thread (temporary file, full
            // flush, rename) and the reply follows it, not the tick: on a busy disk one full flush
            // alone can outlast a step's limit. So this step waits like the other things ticks do
            // not decide, and prints the structure block messages received when it runs out (to
            // tell a late reply from a failure from none at all).
            await("structure: the save completes", JOIN_TIMEOUT_MILLIS,
                    () -> actor.sawTranslation("structure_block.save_success"),
                    () -> "structure block messages of " + actor.player + ": "
                            + actor.translationsStartingWith("structure_block."));
            actor.send(new ServerboundSetStructureBlockPacket(editor, UpdateType.LOAD_AREA, StructureMode.LOAD,
                    name, new BlockPos(4, 0, 0), Vec3i.ZERO, Mirror.NONE, Rotation.NONE,
                    "", true, false, true, true, 1.0f, 17L));
            await("structure: preparation sends the bounding box", () -> {
                CompoundTag tag = actor.blockEntityTags.get(editor);
                return actor.sawTranslation("structure_block.load_prepare") && tag != null
                        && tag.getIntOr("posX", 0) == 4 && tag.getIntOr("sizeX", 0) == 1
                        && tag.getBooleanOr("showboundingbox", false);
            });
            actor.send(new ServerboundSetStructureBlockPacket(editor, UpdateType.LOAD_AREA, StructureMode.LOAD,
                    name, new BlockPos(4, 0, 0), new Vec3i(1, 1, 1), Mirror.NONE, Rotation.NONE,
                    "", true, false, true, true, 1.0f, 17L));
            await("structure: load restores the jigsaw state and fields", () ->
                    actor.sawTranslation("structure_block.load_success")
                    && actor.blocks.getOrDefault(placed, Blocks.AIR.defaultBlockState()).is(Blocks.JIGSAW)
                    && actor.blockEntityTags.get(jigsaw).equals(actor.blockEntityTags.get(placed)));
            actor.send(new ServerboundChatCommandPacket("fill 6 -57 5 10 -57 5 air"));
        }

        /**
         * 放置折跃门、写入精确出口，穿过后返回并核对新区块携带的年龄。
         * Place a gateway, set an exact exit, then return and check that the resent chunk has the current age.
         */
        private void endGateway(Join actor) throws IOException {
            Vec3 home = actor.position;
            BlockPos gate = BlockPos.containing(home).offset(35, 0, 35);
            BlockPos exit = gate.offset(256, 0, 0);
            String cell = gate.getX() + " " + gate.getY() + " " + gate.getZ();
            await("gateway: the entry chunk arrives",
                    () -> actor.chunksSinceRespawn.contains(ChunkPos.containing(gate)));
            actor.send(new ServerboundChatCommandPacket("setblock " + cell + " minecraft:end_gateway"));
            await("gateway: placement sends the age", () -> {
                CompoundTag tag = actor.blockEntityTags.get(gate);
                return tag != null && tag.getLongOr("Age", -1L) >= 0;
            });
            actor.send(new ServerboundChatCommandPacket("data merge block " + cell + " {exit_portal:[I;"
                    + exit.getX() + "," + exit.getY() + "," + exit.getZ() + "],ExactTeleport:1b}"));
            await("gateway: the exit is synced", () -> {
                CompoundTag tag = actor.blockEntityTags.get(gate);
                return tag != null && tag.getBooleanOr("ExactTeleport", false)
                        && tag.getIntArray("exit_portal")
                                .filter(coords -> java.util.Arrays.equals(coords,
                                        new int[] {exit.getX(), exit.getY(), exit.getZ()}))
                                .isPresent();
            });
            long age = actor.blockEntityTags.get(gate).getLongOr("Age", -1L);
            pumpFor(1500);
            int respawns = actor.respawns;
            actor.expectedTeleports += 2;
            actor.send(new ServerboundChatCommandPacket("tp @s " + (gate.getX() + 0.5)
                    + " " + gate.getY() + " " + (gate.getZ() + 0.5)));
            await("gateway: the player lands at the exact exit", JOIN_TIMEOUT_MILLIS,
                    () -> actor.position.equals(Vec3.atBottomCenterOf(exit)));
            await("gateway: the exit chunk arrives",
                    () -> actor.chunksSinceRespawn.contains(ChunkPos.containing(exit)));
            check("gateway: the player stays in the same dimension",
                    actor.respawns == respawns && actor.dimension.equals(Level.OVERWORLD));

            actor.blockEntityTags.remove(gate);
            actor.expectedTeleports += 1;
            actor.send(new ServerboundChatCommandPacket("tp @s " + home.x + " " + home.y + " " + home.z));
            await("gateway: the resent chunk carries current block entity data", JOIN_TIMEOUT_MILLIS,
                    () -> {
                        CompoundTag tag = actor.blockEntityTags.get(gate);
                        return tag != null && tag.getLongOr("Age", -1L) > age
                                && tag.getBooleanOr("ExactTeleport", false);
                    });
            actor.send(new ServerboundChatCommandPacket("setblock " + cell + " minecraft:air"));
        }

        /**
         * 世界边界：管理员用 {@code /worldborder} 改边界，检查广播的六个包用官方编解码读得开、
         * 字段正确；后进服的玩家拿到当前的 {@code initialize_border}；界外放方块被拒。
         *
         * World border: an operator changes it with {@code /worldborder}, the six broadcast
         * packets must decode with vanilla codecs and carry the right fields, a late joiner
         * gets the current {@code initialize_border}, and placing outside the border is refused.
         */
        private void worldBorder(Join admin, Join observer) throws IOException {
            int sizes = admin.borderSizes.size();
            admin.send(new ServerboundChatCommandPacket("worldborder set 100"));
            await("worldborder: set broadcasts set_border_size to both players",
                    () -> admin.borderSizes.size() > sizes && observer.borderSizes.size() > sizes);
            check("worldborder: set_border_size carries the new size",
                    admin.borderSizes.get(sizes).getSize() == 100.0
                            && observer.borderSizes.get(sizes).getSize() == 100.0);

            int centers = admin.borderCenters.size();
            admin.send(new ServerboundChatCommandPacket("worldborder center 20.5 -30.5"));
            await("worldborder: center broadcasts set_border_center",
                    () -> admin.borderCenters.size() > centers && observer.borderCenters.size() > centers);
            check("worldborder: set_border_center carries the new centre",
                    admin.borderCenters.get(centers).getNewCenterX() == 20.5
                            && admin.borderCenters.get(centers).getNewCenterZ() == -30.5);

            int delays = admin.borderWarningDelays.size();
            admin.send(new ServerboundChatCommandPacket("worldborder warning time 10s"));
            await("worldborder: warning time broadcasts set_border_warning_delay",
                    () -> admin.borderWarningDelays.size() > delays
                            && observer.borderWarningDelays.size() > delays);
            check("worldborder: set_border_warning_delay carries 200 ticks",
                    admin.borderWarningDelays.get(delays).getWarningDelay() == 200);

            int distances = admin.borderWarningDistances.size();
            admin.send(new ServerboundChatCommandPacket("worldborder warning distance 7"));
            await("worldborder: warning distance broadcasts set_border_warning_distance",
                    () -> admin.borderWarningDistances.size() > distances
                            && observer.borderWarningDistances.size() > distances);
            check("worldborder: set_border_warning_distance carries 7 blocks",
                    admin.borderWarningDistances.get(distances).getWarningBlocks() == 7);

            // 官方 `onSetDamagePerBlock` / `onSetSafeZone` 的监听器什么都不做。
            //
            // Vanilla's `onSetDamagePerBlock` / `onSetSafeZone` listeners send nothing.
            int beforeDamage = borderPacketCount(admin);
            admin.send(new ServerboundChatCommandPacket("worldborder damage amount 2"));
            pumpFor(SETTLE_MILLIS);
            check("worldborder: damage amount broadcasts no border packet",
                    borderPacketCount(admin) == beforeDamage);

            Join newcomer = connect(BORDER_PLAYER, HumanoidArm.RIGHT, false);
            await("worldborder: a later player got the spawn chunks", JOIN_TIMEOUT_MILLIS,
                    newcomer::spawnChunksDone);
            await("worldborder: a later player got initialize_border",
                    () -> newcomer.initializeBorder != null);
            parkObserver(newcomer, admin, -4, 0);
            ClientboundInitializeBorderPacket init = newcomer.initializeBorder;
            check("worldborder: initialize_border carries the current border",
                    init.getNewCenterX() == 20.5
                            && init.getNewCenterZ() == -30.5
                            && init.getOldSize() == 100.0
                            && init.getNewSize() == 100.0
                            && init.getLerpTime() == 0L
                            && init.getNewAbsoluteMaxSize() == 29_999_984
                            && init.getWarningBlocks() == 7
                            && init.getWarningTime() == 200);

            int lerps = admin.borderLerpSizes.size();
            admin.send(new ServerboundChatCommandPacket("worldborder add 50 5s"));
            await("worldborder: add with time broadcasts set_border_lerp_size",
                    () -> admin.borderLerpSizes.size() > lerps);
            check("worldborder: set_border_lerp_size carries old size, target and ticks",
                    admin.borderLerpSizes.get(lerps).getOldSize() == 100.0
                            && admin.borderLerpSizes.get(lerps).getNewSize() == 150.0
                            && admin.borderLerpSizes.get(lerps).getLerpTime() == 100L);

            // 把边界挪到离出生点很远的地方，管理员自己就落在界外；在脚下放石头应当被拒。
            //
            // Move the border far away so the operator is outside it; placing a stone at
            // their feet must be refused.
            admin.send(new ServerboundChatCommandPacket("worldborder set 10"));
            admin.send(new ServerboundChatCommandPacket("worldborder center 1000000.0 1000000.0"));
            await("worldborder: the far-away centre arrived",
                    () -> admin.borderCenters.stream()
                            .anyMatch(packet -> packet.getNewCenterX() == 1_000_000.0));
            BlockPos ground = BlockPos.containing(admin.position).below();
            BlockPos at = ground.above();
            admin.blocks.remove(at);
            admin.send(new ServerboundSetCreativeModeSlotPacket(HOTBAR_START, new ItemStack(Items.STONE)));
            admin.send(new ServerboundSetCarriedItemPacket(0));
            admin.send(new ServerboundUseItemOnPacket(
                    InteractionHand.MAIN_HAND,
                    new BlockHitResult(Vec3.upFromBottomCenterOf(ground, 1.0), Direction.UP, ground, false),
                    admin.nextSequence()));
            pumpFor(SETTLE_MILLIS);
            check("worldborder: placing a block outside the border is rejected",
                    admin.blocks.get(at) == null || !admin.blocks.get(at).is(Blocks.STONE));
        }

        private static int borderPacketCount(Join client) {
            return client.borderSizes.size()
                    + client.borderCenters.size()
                    + client.borderLerpSizes.size()
                    + client.borderWarningDelays.size()
                    + client.borderWarningDistances.size();
        }

        private void leaving(Join stays, Join leaves, Join late) throws IOException {
            String expected = leaves.player + " left the game";
            int leaverId = leaves.entityId;
            leaves.finishChecks();
            leaves.close();
            clients.remove(leaves);
            for (Join watcher : List.of(stays, late)) {
                await("leave: " + watcher.player + " sees the left message", () -> watcher.systemTexts().contains(expected));
                await("leave: " + watcher.player + " drops the entity", () -> !watcher.remotes.containsKey(leaverId));
                await("leave: " + watcher.player + " drops the tab entry", () -> !watcher.tab.containsKey(leaves.uuid));
                check("leave: the message comes first",
                        watcher.eventIndex("system " + expected) < watcher.eventIndex("remove " + leaverId));
                check("leave: the entity goes before the tab entry",
                        watcher.eventIndex("remove " + leaverId) < watcher.eventIndex("tab- " + leaves.uuid));
            }
        }
    }

    /** 一次改动：这名玩家让世界的这一格变成了这个状态。 */
    private record Edit(BlockPos pos, BlockState state) {}

    /** 一个经验球生成包：实体 ID 和生成时的位置。 / One orb spawn: entity id and spawn position. */
    private record OrbAdd(int id, Vec3 at) {}

    /** 客户端眼里的另一名玩家。位置用官方的 VecDeltaCodec 累加。 */
    private static final class Remote {
        final UUID uuid;
        final EntityType<?> type;
        final int data;
        final VecDeltaCodec codec = new VecDeltaCodec();
        final Map<EquipmentSlot, ItemStack> equipment = new EnumMap<>(EquipmentSlot.class);
        final List<ClientboundSwingAnimationPacket> swings = new ArrayList<>();
        Vec3 position;
        float yRot;
        float xRot;
        float yHeadRot;
        boolean onGround;
        int moves;
        int syncs;

        Remote(ClientboundAddEntityPacket packet) {
            uuid = packet.getUUID();
            type = packet.getType();
            data = packet.getData();
            position = new Vec3(packet.getX(), packet.getY(), packet.getZ());
            codec.setBase(position);
            yRot = packet.getYRot();
            xRot = packet.getXRot();
            yHeadRot = packet.getYHeadRot();
        }
    }

    /** 一个官方客户端：进服流程，以及它收到的所有东西。 */
    /**
     * 一个路标包的内容：操作（TRACK 0 / UNTRACK 1 / UPDATE 2）、UUID、有没有颜色、类型（EMPTY 0 / VEC3I 1 /
     * CHUNK 2 / AZIMUTH 3）和类型的内容。
     *
     * <p>One waypoint packet: the operation, UUID, whether it has a colour, the type and its contents.
     */
    record Waypoint(int operation, UUID uuid, boolean colored, int type, int[] coordinates, float angle) {
        static Waypoint of(ClientboundTrackedWaypointPacket packet) {
            RegistryFriendlyByteBuf buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), RegistryAccess.EMPTY);
            ClientboundTrackedWaypointPacket.STREAM_CODEC.encode(buffer, packet);
            int operation = buffer.readVarInt();
            UUID uuid = buffer.readBoolean() ? buffer.readUUID() : null;
            buffer.readUtf();
            boolean colored = buffer.readBoolean();
            if (colored) {
                buffer.skipBytes(3);
            }
            int type = buffer.readVarInt();
            int[] coordinates = switch (type) {
                case 1 -> new int[] {buffer.readVarInt(), buffer.readVarInt(), buffer.readVarInt()};
                case 2 -> new int[] {buffer.readVarInt(), buffer.readVarInt()};
                default -> new int[0];
            };
            float angle = type == 3 ? buffer.readFloat() : Float.NaN;
            check("locator: a waypoint packet re-encodes with nothing left over", buffer.readableBytes() == 0);
            return new Waypoint(operation, uuid, colored, type, coordinates, angle);
        }
    }

    private static final int WAYPOINT_TRACK = 0;
    private static final int WAYPOINT_UNTRACK = 1;
    private static final int WAYPOINT_UPDATE = 2;
    private static final int WAYPOINT_EMPTY = 0;
    private static final int WAYPOINT_VEC3I = 1;
    private static final int WAYPOINT_CHUNK = 2;
    private static final int WAYPOINT_AZIMUTH = 3;

    private static final class Join {
        net.minecraft.network.protocol.game.ClientboundTickingStatePacket tickState;
        int tickSteps = -1;
        final String player;
        /** 服务端最后认下来的 UUID。离线模式里它就是客户端自己算出的那个。 */
        UUID uuid;
        final HumanoidArm arm;
        private final String host;
        private final int port;
        private final boolean walks;
        /** 客户端按玩家名算出的 UUID，hello 包里报的就是它。 */
        private final UUID offlineUuid;
        /** 假 session server 的根地址。非空就表示这条连接要走正版验证。 */
        private final String sessionUrl;
        private SignatureValidator serviceValidator;
        private SignedMessageChain.Encoder chatEncoder;
        private final MessageSignatureCache signatureCache = MessageSignatureCache.createDefault();
        private final Map<UUID, SignedMessageValidator> peerValidators = new HashMap<>();
        private final Map<UUID, UUID> peerSessionIds = new HashMap<>();
        private final List<String> signedLines = new ArrayList<>();
        private int nextChatIndex;
        private final LayeredRegistryAccess<RegistryLayer> layers;
        private final RegistryAccess.Frozen registries;
        private final PalettedContainerFactory containers;
        private final Bridge bridge;
        private final Connection connection;
        private ClientGamePacketListener gameListener;

        private final Map<String, List<String>> receivedRegistries = new HashMap<>();
        private final Map<String, Integer> playPackets = new TreeMap<>();
        private Map<ResourceKey<? extends Registry<?>>, TagNetworkSerialization.NetworkPayload> receivedTags;
        private final Set<ChunkPos> spawnChunks = new HashSet<>();
        private final Set<ChunkPos> firstBatch = new HashSet<>();
        private final Set<ChunkPos> walkEntered = new HashSet<>();
        private final Set<ChunkPos> walkForgotten = new HashSet<>();
        // 官方 `respawn_radius` 会把新玩家散布到出生点附近，落点所在的区块
        // 由第一包 `player_position` 决定；下面这些几何量在收到那一包时按官方
        // `ChunkTrackingView.difference` 重算（检查本身一条不少）。
        // Vanilla `respawn_radius` scatters new players; the first
        // `player_position` packet determines the spawn chunk, and these
        // geometry sets are recomputed from it (no check is removed).
        private Set<ChunkPos> expectedSpawnChunks = chunksOf(SPAWN_CHUNK);
        private final Set<ChunkPos> expectedEntered = new HashSet<>();
        private final Set<ChunkPos> expectedForgotten = new HashSet<>();
        private ChunkPos spawnChunk = SPAWN_CHUNK;
        private ChunkPos walkTarget = WALK_TARGET;
        private int chunks;
        /** 现在所在的维度（登录包和重生包给的）。 / The current dimension (login and respawn packets). */
        net.minecraft.resources.ResourceKey<Level> dimension = Level.OVERWORLD;
        /** 收到的重生包个数和最后一个的 `dataToKeep`。 / Respawn packets received and the last `dataToKeep`. */
        int respawns;
        byte lastDataToKeep = -1;
        /** 收到的 `WIN_GAME` 个数和最后一个的参数。 / `WIN_GAME` events received and the last parameter. */
        int winGames;
        float winGameParam = -1.0F;
        boolean netherType;
        /** 重生包之后还没收完的 `sendLevelInfo` 事件 / 物品栏。 */
        boolean levelInfoAfterRespawn;
        boolean inventoryAfterRespawn;
        /** 最后一次重生包之后收到的区块。 / Chunks received since the last respawn packet. */
        final Set<ChunkPos> chunksSinceRespawn = new HashSet<>();
        private int batchTotal;
        private boolean firstChunkChecked;
        private boolean spawnCenterChecked;
        private boolean walked;
        private boolean walkCenterArrived;
        private boolean spawnAccepted;
        private boolean expectPullback;
        private int pullbacks;
        private int selfMotionPackets;
        // 已经发出、还没收到位置包的指令传送。
        //
        // Command teleports sent whose position packet has not arrived yet.
        private int expectedTeleports;
        // 发出 / 收到回执的 tick 栅栏个数。回执按发送顺序回来。
        //
        // Tick barriers sent and answered. Replies come back in send order.
        private int syncsSent;
        private int syncsAnswered;
        private boolean forgetBeforeCenter;
        private int keepAlives;
        private boolean latencyUpdated;
        private boolean compressionSeen;
        private boolean disconnected;
        private boolean requiredPackDisconnect;
        private String conduct;
        private int cameraId = -1;
        private int cacheRadius = -1;
        private final Set<ChunkPos> loadedChunks = new HashSet<>();
        private ClientboundTeleportEntityPacket entityTeleport;
        private ClientboundChangeDifficultyPacket difficulty;
        private int difficultyUpdates;
        private String joinedMotd;
        private CompoundTag queriedCow;
        private boolean ownDataChecked;
        private boolean inBundle;
        private boolean closed;
        // 收尾的 /stop 会正常关服断开这条连接，别把「连接被断开」记成失败。
        // The wrap-up /stop shuts the server down; a disconnect is expected, not a failure.
        private boolean shutdownExpected;
        private String disconnectReason = "";
        private int sequence;
        /** 客户端自己算出来的 serverId 哈希，服务端问 session server 时要用同一个。 */
        private String reportedDigest = "";
        /** 假 session server 说好要发的档案，服务端转过来的必须和它一致。 */
        private UUID expectedUuid;
        private String expectedSkin = "";
        private String expectedSignature = "";

        int entityId;
        Vec3 position = new Vec3(SPAWN_X, SPAWN_Y, SPAWN_Z);
        CommandDispatcher<Object> commands = new CommandDispatcher<>();
        ClientboundCommandSuggestionsPacket suggestions;
        GameType ownGameMode = GameType.CREATIVE;
        boolean canFly = true;
        private boolean commandTreeChecked;
        private boolean updateRecipesChecked;
        private boolean permissionEventChecked;
        private boolean abilitiesChecked;
        private boolean attributesChecked;
        /** `/xp` 对拍：客户端最后一次收到的经验三字段，以及累计收到过几包。 */
        private volatile float experienceProgress;
        private volatile int experienceLevel;
        private volatile int totalExperience;
        private volatile int experiencePackets;
        private boolean timeChecked;
        private boolean loadEventChecked;
        final Map<UUID, String> tab = new HashMap<>();
        final Map<UUID, Boolean> hats = new HashMap<>();
        final Map<Integer, Remote> remotes = new HashMap<>();
        /** `set_score` 的最新值，按目标、玩家名。经验准则对拍用。 */
        final Map<String, Map<String, Integer>> scores = new HashMap<>();
        final Map<Integer, Map<Integer, Object>> metadata = new HashMap<>();
        final Map<BlockPos, BlockState> blocks = new HashMap<>();
        private int debugSamples;
        private boolean debugChunk;
        private boolean debugHive;
        private boolean debugNeighbor;
        private boolean debugCow;
        final Map<BlockPos, BlockState> transientBlocks = new HashMap<>();
        final Map<BlockPos, BlockEntityType<?>> blockEntities = new HashMap<>();
        /** 方块实体数据里的 NBT，告示牌的文字在这里。 */
        final Map<BlockPos, CompoundTag> blockEntityTags = new HashMap<>();
        /** 收到过编辑界面的告示牌，值是玩家要编辑的那一面。 */
        final Map<BlockPos, SignTextSlot> signEditors = new HashMap<>();
        final Map<Integer, ItemStack> slots = new HashMap<>();
        /** 打开的菜单里的槽，和容器 0 的 `slots` 分开记。 */
        final Map<Integer, ItemStack> menuSlots = new HashMap<>();
        final Map<Integer, Integer> menuData = new HashMap<>();
        /** 活塞伸出、收回的动画事件，箱子开合的人数也走这个包。 */
        final List<ClientboundBlockEventPacket> blockEvents = new ArrayList<>();
        final List<Edit> edits = new ArrayList<>();
        /** 收到过的经验球生成包，按到达顺序。 / Experience orb spawns received, in arrival order. */
        final List<OrbAdd> orbAdds = new ArrayList<>();
        /** 放下又消失的方块。地面上的空气 `recordChunk` 不记，所以不能写成 `Edit`。 */
        final List<BlockPos> cleared = new ArrayList<>();
        final List<String> events = new ArrayList<>();
        /**
         * 盯着的几格：每次方块更新连同墙钟毫秒和最近的游戏刻按格记下来，等待失败时打出现场。
         *
         * Watched cells: each block update is logged per cell with the wall-clock millisecond and
         * the latest game time, printed as the scene when a wait fails.
         */
        final Set<BlockPos> watched = new HashSet<>();
        final List<Map.Entry<BlockPos, String>> watchLog = new ArrayList<>();
        /** 每个 `section_blocks_update` 里的格子，按包里的顺序。 */
        final List<List<BlockPos>> sectionUpdates = new ArrayList<>();
        final List<ClientboundLevelEventPacket> levelEvents = new ArrayList<>();
        final List<ClientboundLevelParticlesPacket> particles = new ArrayList<>();
        final List<ClientboundSoundPacket> sounds = new ArrayList<>();
        /** 挂在实体身上的音效（`sound_entity`）。 / Sounds attached to an entity. */
        final List<ClientboundSoundEntityPacket> entitySounds = new ArrayList<>();
        /** 收到的物品冷却包。 / Item cooldown packets received. */
        final List<ClientboundCooldownPacket> cooldowns = new ArrayList<>();
        /** 收到的本人挥手（`swing(hand, true)`）次数。 / Own swings received (`swing(hand, true)`). */
        int ownSwings;
        final List<ClientboundSystemChatPacket> systemMessages = new ArrayList<>();
        final List<String> chats = new ArrayList<>();
        final List<String> narrations = new ArrayList<>();
        int entityDataPackets;
        int heldSlot = -1;
        /** 最近一次捡起动画里的物品实体和玩家。 */
        int takenItem = -1;
        int takenPlayer = -1;
        int takenAmount;
        /**
         * 出现过的物品实体，按到达顺序。自然刷出的生物随时会掉东西，所以「最近一个」不一定是脚本丢的。
         *
         * Item entities in arrival order. Naturally spawned mobs drop things at any time, so the
         * latest one is not necessarily the one the script dropped.
         */
        final List<Integer> itemIds = new ArrayList<>();
        /** 最近一个时间包里的游戏刻数，服务端每 20 刻同步一次；还没收到时是 -1。 */
        long gameTime = -1;
        int lastCowId = -1;
        /** 这个客户端发了 `/summon` 之后牛该出现的位置；认出那头牛以后清掉。 */
        Vec3 summonSpot;
        /** 召唤出来的牛离开视野以后又被看到过。 */
        boolean cowSeenAgain;
        /** 这个客户端最近一次看到的生物死亡，写进经验球的说明里。 */
        String lastMobDeath = "none";
        /** 最近一次出现的文字展示实体和交互实体，以及各自收到过几次 `add_entity`。 */
        int lastTextDisplayId = -1;
        int textDisplayAdds;
        Map<Integer, Object> firstTextDisplayData;
        int lastInteractionId = -1;
        /** 收到过的标记 `add_entity`：官方从不发，应该一直是 0。 */
        int markerAdds;
        /** 最近一次出现的烟花火箭实体。 */
        int lastFireworkId = -1;
        int lastPotionId = -1;
        int lastPotionOwner = -1;
        /** 世界里自然刷出来的生物（牛以外的也算）。它们的属性和元数据包不算进玩家相关的检查。 */
        final Set<Integer> mobIds = new HashSet<>();
        int cowAdds;
        int cowAttributes;
        int cowData;
        int lastAck = -1;
        /** 最近一次 `CHANGE_GAME_MODE` 的参数。还没收到时是 NaN。 */
        // The latest `CHANGE_GAME_MODE` parameter. NaN until one arrives.
        float gameModeParam = Float.NaN;
        /** `game_rule_values` 里的短名和序列化后的值。 */
        final Map<String, String> gameRuleValues = new HashMap<>();
        boolean gameRuleValuesArrived;
        /** 世界边界的六个包。官方解码器解不开就不会走到对应的 handler。 */
        //
        // The six world-border packets. The official decoder never reaches a handler
        // if a packet fails to decode.
        ClientboundInitializeBorderPacket initializeBorder;
        final List<ClientboundSetBorderCenterPacket> borderCenters = new ArrayList<>();
        final List<ClientboundSetBorderSizePacket> borderSizes = new ArrayList<>();
        final List<ClientboundSetBorderLerpSizePacket> borderLerpSizes = new ArrayList<>();
        /**
         * 定位栏的路标包，官方解码器解开以后再用官方编码器编回字节读出来的内容（各个路标类是包私有的）。
         *
         * <p>Locator bar waypoint packets: decoded by the official decoder, then encoded again by the
         * official encoder and read back (the waypoint classes are package-private).
         */
        boolean bugReportLink;
        net.minecraft.core.Holder<net.minecraft.server.dialog.Dialog> dialog;
        final List<Waypoint> waypoints = new ArrayList<>();
        final List<ClientboundSetBorderWarningDelayPacket> borderWarningDelays = new ArrayList<>();
        final List<ClientboundSetBorderWarningDistancePacket> borderWarningDistances = new ArrayList<>();
        /** 收到的实体事件字节。物品损坏是 47 或 48。 */
        // Entity-event bytes. An item break is 47 or 48.
        final List<Byte> entityEvents = new ArrayList<>();
        /** 和 `entityEvents` 一一对应的实体 ID。测试世界会自然刷出生物，它们也发实体事件。 */
        // The entity id of each `entityEvents` entry. Naturally spawned mobs send entity events too.
        final List<Integer> entityEventSources = new ArrayList<>();
        int acks;
        int stats;
        /** 最近一次 `award_stats` 的内容。
         *
         * <p>The content of the latest `award_stats` packet.
         */
        Map<net.minecraft.stats.Stat<?>, Integer> lastStats = Map.of();
        int openContainerId = -1;
        /** 右键成书收到的 `open_book`。
         *
         * <p>The `open_book` packet from using a written book.
         */
        InteractionHand openBook;
        int openBooks;
        MenuType<?> openMenuType;
        /** 最后一次 `open_screen` 的标题。 */
        Component openMenuTitle;
        int menuStateId = -1;
        int lastContentState = -1;
        List<ItemStack> lastContent = List.of();

        Join(
                String host,
                int port,
                LayeredRegistryAccess<RegistryLayer> layers,
                String player,
                HumanoidArm arm,
                boolean walks) throws IOException {
            this(host, port, layers, player, arm, walks, null);
        }

        Join(
                String host,
                int port,
                LayeredRegistryAccess<RegistryLayer> layers,
                String player,
                HumanoidArm arm,
                boolean walks,
                String sessionUrl) throws IOException {
            this.host = host;
            this.port = port;
            this.layers = layers;
            this.player = player;
            this.offlineUuid = UUIDUtil.createOfflinePlayerUUID(player);
            this.uuid = offlineUuid;
            this.arm = arm;
            this.walks = walks;
            this.sessionUrl = sessionUrl;
            this.registries = layers.compositeAccess();
            this.containers = PalettedContainerFactory.create(registries);
            this.bridge = new Bridge(host, port);
            this.connection = bridge.connection;
            // expectedEntered / expectedForgotten 在收到 player_position 后按真实出生区块算。
            // expectedEntered / expectedForgotten are computed from the real
            // spawn chunk once player_position arrives.
        }

        /** 官方的跟踪范围，也就是服务端要发的全部区块。 */
        private static Set<ChunkPos> chunksOf(ChunkPos center) {
            Set<ChunkPos> positions = new HashSet<>();
            ChunkTrackingView.of(center, VIEW_DISTANCE).forEach(positions::add);
            return positions;
        }

        void start() {
            connection.initiateServerboundPlayConnection(host, port, listener(ClientLoginPacketListener.class, Map.of(
                    "handleLoginFinished", packet -> onLoginFinished((ClientboundLoginFinishedPacket) packet),
                    "handleCompression", packet -> onCompression((ClientboundLoginCompressionPacket) packet),
                    "handleHello", packet -> onHello((ClientboundHelloPacket) packet),
                    "handleDisconnect", packet -> onLoginRefused((ClientboundLoginDisconnectPacket) packet))));
            connection.send(new ServerboundHelloPacket(player, offlineUuid));
        }

        /** 这条连接要不要走正版验证。 */
        private boolean online() {
            return sessionUrl != null;
        }

        // 标记这条连接会因为收尾的 /stop 被正常断开，pump 不再把断开记成失败。
        // Mark this connection as expected to close from the wrap-up /stop so pump does not fail.
        void expectShutdown() {
            this.shutdownExpected = true;
            bridge.shutdownExpected = true;
        }

        /** 转发一轮字节。服务端主动断开或者官方解码器报错时，连接会在这里结束。 */
        void pump() throws IOException {
            if (closed) {
                return;
            }
            bridge.pump();
            if (bridge.channelClosed()) {
                closed = true;
                if (!shutdownExpected) {
                    DisconnectionDetails details = connection.getDisconnectionDetails();
                    String reason = details == null ? "none" : details.reason().getString();
                    System.out.println("PROBE connection of " + player + " closed: " + reason);
                    check("connection: " + player + " stayed connected (" + reason + ")", false);
                }
            }
        }

        void send(Packet<?> packet) throws IOException {
            connection.send(packet);
            bridge.flushOutbound();
        }

        /**
         * 能发 tick 栅栏：已经进了游戏、连接还开着、不是在等关服。
         *
         * Can send tick barriers: in play, still connected, and not waiting for the shutdown.
         */
        boolean canSync() {
            return spawnAccepted && !closed && !shutdownExpected;
        }

        int syncsSent() {
            return syncsSent;
        }

        int syncsAnswered() {
            return syncsAnswered;
        }

        /**
         * 上一个栅栏已经回来时再发一个。服务端在收包阶段按顺序处理这名玩家的包，
         * 所以回执到了说明之前发的包都处理过了；下一个栅栏一定落在后面的收包阶段里。
         *
         * Send another barrier once the previous one is back. The server handles this player's
         * packets in order in its inbound phase, so a reply means every earlier packet was
         * handled, and the next barrier always lands in a later inbound phase.
         */
        void syncIfIdle() throws IOException {
            if (syncsAnswered == syncsSent) {
                syncsSent += 1;
                send(new ServerboundCommandSuggestionPacket(SYNC_SUGGESTION_BASE + syncsSent, SYNC_SUGGESTION_TEXT));
            }
        }

        private void onSuggestions(ClientboundCommandSuggestionsPacket packet) {
            if (packet.id() >= SYNC_SUGGESTION_BASE) {
                syncsAnswered = packet.id() - SYNC_SUGGESTION_BASE;
                return;
            }
            suggestions = packet;
        }

        /** 收到的关于这名玩家的路标包，从第 {@code from} 个开始。 */
        // Waypoint packets about this player, from index {@code from} on.
        List<Waypoint> waypointsAbout(Join other, int from) {
            return waypoints.subList(Math.min(from, waypoints.size()), waypoints.size()).stream()
                    .filter(waypoint -> other.uuid.equals(waypoint.uuid()))
                    .toList();
        }

        /** 第 {@code from} 个之后收到过这种操作、这种类型的关于 {@code other} 的路标包。 */
        // Whether a waypoint packet of this operation and type about {@code other} arrived after {@code from}.
        boolean sawWaypoint(Join other, int from, int operation, int type) {
            return waypointsAbout(other, from).stream()
                    .anyMatch(waypoint -> waypoint.operation() == operation && waypoint.type() == type);
        }

        void moveTo(Vec3 target, boolean onGround) throws IOException {
            position = target;
            send(new ServerboundMovePlayerPacket.Pos(target, onGround, false));
            send(ServerboundClientTickEndPacket.INSTANCE);
        }

        int nextSequence() {
            sequence += 1;
            return sequence;
        }

        /** 官方的构造函数要一个 Entity，这里用官方解码器造这个包。 */
        Packet<?> playerCommand(ServerboundPlayerCommandPacket.Action action) {
            FriendlyByteBuf buffer = new FriendlyByteBuf(Unpooled.buffer());
            buffer.writeVarInt(entityId);
            buffer.writeVarInt(action.ordinal());
            buffer.writeVarInt(0);
            return ServerboundPlayerCommandPacket.STREAM_CODEC.decode(buffer);
        }

        Packet<?> clientInformation(int skinParts, HumanoidArm mainHand) {
            return new ServerboundClientInformationPacket(new ClientInformation(
                    "en_us",
                    VIEW_DISTANCE,
                    ChatVisiblity.FULL,
                    true,
                    skinParts,
                    mainHand,
                    false,
                    true,
                    ParticleStatus.ALL));
        }

        Remote remote(Join other) {
            Remote remote = remotes.get(other.entityId);
            if (remote == null) {
                throw new StepFailed(player + " does not see " + other.player);
            }
            return remote;
        }

        /** 这件事在收到的包里的位置，没发生时是最大值，这样“先于”的比较一定失败。 */
        int eventIndex(String event) {
            int index = events.indexOf(event);
            return index < 0 ? Integer.MAX_VALUE : index;
        }

        List<String> systemTexts() {
            return systemMessages.stream().map(message -> message.content().getString()).toList();
        }

        boolean spawnChunksDone() {
            return spawnChunks.equals(expectedSpawnChunks);
        }

        boolean walkDone() {
            return spawnChunksDone() && walkEntered.size() == expectedEntered.size();
        }

        /** 正版验证那一段只要走到进服：区块到齐，而且 tab 里是 session server 给的身份。 */
        boolean onlineJoinDone() {
            return spawnChunksDone() && tab.containsKey(uuid);
        }

        /** 区块全部到齐、走过一个区块、收到两个心跳和一次延迟广播之后就可以结束了。 */
        boolean longRunningDone() {
            return walkDone() && latencyUpdated && keepAlives >= KEEP_ALIVES_TO_ANSWER;
        }

        void finishChecks() {
            check("decode: every packet of " + player + " decoded without trailing bytes", !closed);
            check("play: server data carries the status MOTD", joinedMotd != null && (online() || joinedMotd.equals(statusMotd)));
            check("play: chunks arrived", spawnChunks.equals(expectedSpawnChunks));
            check("play: batch sizes add up to the chunk count", batchTotal == chunks);
            check("play: first batch is the three by three around the spawn", firstBatchIsAroundTheSpawn());
            check("play: tab list has the player", tab.containsKey(uuid));
            check("play: was not disconnected", !disconnected);
            check("compression: " + player + " received compressed frames", bridge.compressedFrames > 0);
            check("compression: " + player + " received raw frames below the threshold", bridge.rawFrames > 0);
            check("compression: " + player + " never compressed below the threshold",
                    bridge.belowThresholdFrames == 0);
            playPackets.keySet().forEach(name -> check("play: M2 sends " + name, M2_PACKETS.contains(name)));
            if (lastCowId != -1) {
                // 定位栏一段把人传到 600 格外再回来，牛一定会重新配对一次。
                // The locator bar section sends the player 600 blocks away and back, so the cow
                // is paired once more.
                check("cow: the summoner sees its cow again after going far away", cowSeenAgain);
            }
            if (walks) {
                check("walk: center moved first", walkCenterArrived && !forgetBeforeCenter);
                check("walk: forgotten chunks match the official difference", walkForgotten.equals(expectedForgotten));
                check("walk: new chunks match the official difference", walkEntered.equals(expectedEntered));
                check("play: stayed connected through a keep-alive", playPackets.containsKey("handleKeepAlive"));
                check("play: the answer to the first keep-alive was accepted", keepAlives >= KEEP_ALIVES_TO_ANSWER);
                check("play: latency reached the tab list", latencyUpdated);
            }
            if (disconnected) {
                System.out.println("PROBE disconnected: " + disconnectReason);
            }
            System.out.println("PROBE play packets of " + player + ": " + playPackets);
            System.out.println("PROBE chunks of " + player + ": " + spawnChunks.size() + " at the spawn, "
                    + walkForgotten.size() + " forgotten and " + walkEntered.size() + " new after walking");
        }

        void close() throws IOException {
            if (!closed) {
                closed = true;
                bridge.close();
            }
        }

        private boolean firstBatchIsAroundTheSpawn() {
            if (firstBatch.size() != FIRST_BATCH_CHUNKS) {
                return false;
            }
            return firstBatch.stream().allMatch(pos ->
                    Math.abs(pos.x() - spawnChunk.x()) <= 1 && Math.abs(pos.z() - spawnChunk.z()) <= 1);
        }

        /**
         * 官方 {@code ClientHandshakePacketListenerImpl.handleHello}：算哈希、发密钥包、切换加密。
         *
         * <p>真客户端这一步去问 Mojang 的 {@code joinServer}，这里把哈希报给假 session server，
         * 它拿这个哈希等服务端来问。密钥包写出去之后才切换加密，和官方的发送监听器一样。
         */
        private void onHello(ClientboundHelloPacket packet) {
            if (!online()) {
                check("login: an offline server does not ask for a key", false);
                return;
            }
            check("online: the server asks the client to authenticate", packet.shouldAuthenticate());
            check("online: the server id is empty like the official one", packet.getServerId().isEmpty());
            check("online: the challenge is four bytes", packet.getChallenge().length == 4);
            try {
                SecretKey secret = Crypt.generateSecretKey();
                PublicKey publicKey = packet.getPublicKey();
                reportedDigest =
                        new BigInteger(Crypt.digestData(packet.getServerId(), publicKey, secret)).toString(16);
                Cipher decrypt = Crypt.getCipher(Cipher.DECRYPT_MODE, secret);
                Cipher encrypt = Crypt.getCipher(Cipher.ENCRYPT_MODE, secret);
                ServerboundKeyPacket key = new ServerboundKeyPacket(secret, publicKey, packet.getChallenge());
                expectProfile(reportedDigest);
                connection.send(key, PacketSendListener.thenRun(
                        () -> connection.setEncryptionKey(decrypt, encrypt)));
            } catch (Exception error) {
                check("online: the client could answer the key request (" + error + ")", false);
            }
        }

        /** 把自己算出的哈希报给假 session server，拿回这次它要发的档案。 */
        private void expectProfile(String digest) throws IOException {
            String[] fields = httpGet(sessionUrl + "/probe/expect?username=" + player + "&hash=" + digest).split(" ");
            expectedUuid = UUID.fromString(fields[0]);
            expectedSkin = fields[1];
            expectedSignature = fields[2];
        }

        /** 服务端问 session server 的哈希，要和客户端自己算出来的一字不差。 */
        void checkDigestTheServerAsked() throws IOException {
            String asked = httpGet(sessionUrl + "/probe/asked");
            check("online: the server asked the session server about the client's digest",
                    !reportedDigest.isEmpty() && asked.equals(reportedDigest));
        }

        /** 皮肤要原样转发，签名也要带着，不然客户端不显示披风。 */
        private void checkSkin(String what, Collection<Property> textures) {
            check(what, textures.size() == 1
                    && textures.stream().allMatch(property -> property.value().equals(expectedSkin)
                            && expectedSignature.equals(property.signature())));
        }

        /** 和官方客户端一样：收到登录压缩包之后才把管线换成压缩帧。 */
        private void onCompression(ClientboundLoginCompressionPacket packet) {
            int threshold = packet.getCompressionThreshold();
            compressionSeen = true;
            check("login: " + player + " was told the official compression threshold",
                    threshold == COMPRESSION_THRESHOLD);
            bridge.enableCompression(threshold);
        }

        private void onLoginRefused(ClientboundLoginDisconnectPacket packet) {
            System.out.println("PROBE login refused: " + packet.reason().getString());
            check("login: accepted", false);
        }

        private void onLoginFinished(ClientboundLoginFinishedPacket packet) {
            var profile = packet.gameProfile();
            check("login: name is kept", profile.name().equals(player));
            if (online()) {
                check("online: the login profile uses the uuid from the session server",
                        profile.id().equals(expectedUuid));
                check("online: the login uuid is not the offline one", !profile.id().equals(offlineUuid));
                checkSkin("online: the login profile carries the signed skin",
                        profile.properties().get("textures"));
            } else {
                check("login: uuid uses the offline algorithm", profile.id().equals(offlineUuid));
                check("login: an offline profile has no skin", profile.properties().isEmpty());
            }
            uuid = profile.id();
            check("login: session id is present", packet.sessionId() != null);
            check("login: compression comes before the login success of " + player, compressionSeen);

            connection.setupInboundProtocol(ConfigurationProtocols.CLIENTBOUND, listener(
                    ClientConfigurationPacketListener.class, Map.of(
                            "handleServerLinks", value -> bugReportLink =
                                    ((net.minecraft.network.protocol.common.ClientboundServerLinksPacket) value)
                                            .links().stream().anyMatch(link -> link.type().left().orElse(null)
                                                    == net.minecraft.server.ServerLinks.KnownLinkType.BUG_REPORT
                                                    && link.link().equals("https://example.invalid/bugs")),
                            "handleCodeOfConduct", value -> {
                                conduct = ((ClientboundCodeOfConductPacket) value).codeOfConduct();
                                connection.send(ServerboundAcceptCodeOfConductPacket.INSTANCE);
                            },
                            "handleResourcePackPush", value -> {
                                if (System.getenv("BAMBOO_PROBE_PROPERTIES") != null) {
                                    check("configuration: the rules arrive before the required pack",
                                            "Play fair.\nRespect others.".equals(conduct));
                                }
                                var pack = (ClientboundResourcePackPushPacket) value;
                                if (DECLINING_PLAYER.equals(player)) {
                                    check("configuration: the configured required pack is offered",
                                            pack.required() && pack.url().equals("https://example.invalid/probe.zip")
                                            && pack.hash().equals("0123456789abcdef0123456789abcdef01234567"));
                                    connection.send(new ServerboundResourcePackPacket(pack.id(), ServerboundResourcePackPacket.Action.DECLINED));
                                } else {
                                    for (var action : List.of(ServerboundResourcePackPacket.Action.ACCEPTED,
                                            ServerboundResourcePackPacket.Action.DOWNLOADED,
                                            ServerboundResourcePackPacket.Action.SUCCESSFULLY_LOADED)) {
                                        connection.send(new ServerboundResourcePackPacket(pack.id(), action));
                                    }
                                }
                            },
                            "handleEnabledFeatures",
                            value -> onEnabledFeatures((ClientboundUpdateEnabledFeaturesPacket) value),
                            "handleSelectKnownPacks",
                            value -> onSelectKnownPacks((ClientboundSelectKnownPacks) value),
                            "handleRegistryData",
                            value -> onRegistryData((ClientboundRegistryDataPacket) value),
                            "handleUpdateTags",
                            value -> receivedTags = ((ClientboundUpdateTagsPacket) value).tags(),
                            "handleConfigurationFinished", value -> onConfigurationFinished(),
                            "handleDisconnect", value -> onDisconnected((ClientboundDisconnectPacket) value))));
            connection.send(ServerboundLoginAcknowledgedPacket.INSTANCE);
            connection.setupOutboundProtocol(ConfigurationProtocols.SERVERBOUND);
            connection.send(new ServerboundCustomPayloadPacket(new BrandPayload("vanilla")));
            // 默认值的视距是 2，这里要和真实客户端一样报告自己的渲染距离。
            connection.send(clientInformation(ALL_SKIN_PARTS, arm));
        }

        private void onEnabledFeatures(ClientboundUpdateEnabledFeaturesPacket packet) {
            check("configuration: vanilla feature is enabled",
                    packet.features().contains(Identifier.parse("minecraft:vanilla")));
        }

        private void onSelectKnownPacks(ClientboundSelectKnownPacks packet) {
            check("configuration: core pack is offered", !packet.knownPacks().isEmpty());
            connection.send(new net.minecraft.network.protocol.common.ServerboundCustomClickActionPacket(
                    Identifier.parse("probe:configured"), java.util.Optional.empty()));
            connection.send(new ServerboundSelectKnownPacks(packet.knownPacks()));
        }

        private void onRegistryData(ClientboundRegistryDataPacket packet) {
            check("configuration: registry entries carry no data",
                    packet.entries().stream().allMatch(entry -> entry.data().isEmpty()));
            receivedRegistries.put(
                    packet.registry().identifier().toString(),
                    packet.entries().stream().map(entry -> entry.id().toString()).toList());
        }

        private void onConfigurationFinished() {
            compareRegistries();
            compareTags();

            ProtocolInfo<ClientGamePacketListener> inbound =
                    GameProtocols.CLIENTBOUND_TEMPLATE.bind(RegistryFriendlyByteBuf.decorator(registries));
            gameListener = listener(ClientGamePacketListener.class, playHandlers());
            connection.setupInboundProtocol(inbound, gameListener);
            connection.send(ServerboundFinishConfigurationPacket.INSTANCE);
            connection.setupOutboundProtocol(GameProtocols.SERVERBOUND_TEMPLATE.bind(
                    RegistryFriendlyByteBuf.decorator(registries), new GameProtocols.Context() {
                        @Override
                        public boolean hasInfiniteMaterials() {
                            return true;
                        }

                        @Override
                        public boolean canUseCommandBlocks() {
                            return false;
                        }
                    }));
        }

        /** 注册表的顺序决定数字 ID，所以名字和顺序都必须和官方完全相同。 */
        private void compareRegistries() {
            RegistryAccess world = layers.getAccessFrom(RegistryLayer.WORLD);
            int expectedRegistries = 0;
            for (RegistryDataLoader.RegistryData<?> data : RegistryDataLoader.SYNCHRONIZED_REGISTRIES) {
                var registry = world.lookup(data.key());
                if (registry.isEmpty()) {
                    continue;
                }
                expectedRegistries += 1;
                List<String> expected = new ArrayList<>();
                registry.get().listElements().forEach(element -> expected.add(element.key().identifier().toString()));
                String name = data.key().identifier().toString();
                check("configuration: registries match the official order",
                        expected.equals(receivedRegistries.get(name)));
            }
            check("configuration: every synced registry arrived", receivedRegistries.size() == expectedRegistries);
        }

        private void compareTags() {
            var expected = TagNetworkSerialization.serializeTagsToNetwork(layers);
            check("configuration: tags arrived", receivedTags != null);
            check("configuration: tags cover the same registries",
                    receivedTags != null && expected.keySet().equals(receivedTags.keySet()));
            if (receivedTags == null) {
                return;
            }
            expected.forEach((registry, payload) -> {
                var received = receivedTags.get(registry);
                check("configuration: tags match the official contents",
                        received != null && payload.tags().equals(received.tags()));
            });
        }

        private Map<String, Consumer<Object>> playHandlers() {
            Map<String, Consumer<Object>> handlers = new HashMap<>();
            handlers.put("handleLogin", value -> onLogin((ClientboundLoginPacket) value));
            handlers.put("handleRespawn", value -> onRespawn((ClientboundRespawnPacket) value));
            handlers.put("handleCommands", value -> onCommands((ClientboundCommandsPacket) value));
            handlers.put("handleUpdateRecipes",
                    value -> onUpdateRecipes((net.minecraft.network.protocol.game.ClientboundUpdateRecipesPacket) value));
            handlers.put("handleEntityEvent", value -> onEntityEvent((ClientboundEntityEventPacket) value));
            handlers.put("handleCommandSuggestions", value -> onSuggestions((ClientboundCommandSuggestionsPacket) value));
            handlers.put("handlePlayerAbilities", value -> onAbilities((ClientboundPlayerAbilitiesPacket) value));
            handlers.put("handleMovePlayer", value -> onPosition((ClientboundPlayerPositionPacket) value));
            handlers.put("handlePlayerInfoUpdate", value -> onPlayerInfo((ClientboundPlayerInfoUpdatePacket) value));
            handlers.put("handlePlayerInfoRemove", value -> onPlayerInfoRemove((ClientboundPlayerInfoRemovePacket) value));
            handlers.put("handleTickingState", value -> tickState =
                    (net.minecraft.network.protocol.game.ClientboundTickingStatePacket) value);
            handlers.put("handleTickingStep", value -> tickSteps =
                    ((net.minecraft.network.protocol.game.ClientboundTickingStepPacket) value).tickSteps());
            handlers.put("handleSetTime", value -> onSetTime((ClientboundSetTimePacket) value));
            handlers.put("handleGameEvent", value -> onGameEvent((ClientboundGameEventPacket) value));
            handlers.put("handleGameRuleValues", value -> onGameRuleValues((ClientboundGameRuleValuesPacket) value));
            handlers.put("handleInitializeBorder",
                    value -> initializeBorder = (ClientboundInitializeBorderPacket) value);
            handlers.put("handleSetBorderCenter",
                    value -> borderCenters.add((ClientboundSetBorderCenterPacket) value));
            handlers.put("handleSetBorderSize",
                    value -> borderSizes.add((ClientboundSetBorderSizePacket) value));
            handlers.put("handleSetBorderLerpSize",
                    value -> borderLerpSizes.add((ClientboundSetBorderLerpSizePacket) value));
            handlers.put("handleShowDialog", value -> dialog =
                    ((net.minecraft.network.protocol.common.ClientboundShowDialogPacket) value).dialog());
            handlers.put("handleClearDialog", value -> dialog = null);
            handlers.put("handleWaypoint",
                    value -> waypoints.add(Waypoint.of((ClientboundTrackedWaypointPacket) value)));
            handlers.put("handleSetBorderWarningDelay",
                    value -> borderWarningDelays.add((ClientboundSetBorderWarningDelayPacket) value));
            handlers.put("handleSetBorderWarningDistance",
                    value -> borderWarningDistances.add((ClientboundSetBorderWarningDistancePacket) value));
            handlers.put("handleChangeDifficulty", value -> {
                difficulty = (ClientboundChangeDifficultyPacket) value;
                difficultyUpdates++;
            });
            handlers.put("handleSetCamera", value -> {
                // 这个包只提供按世界查实体的接口，重编码读出编号。
                // The accessor requires a level, so read the id through the packet codec.
                FriendlyByteBuf buf = new FriendlyByteBuf(Unpooled.buffer());
                try {
                    ClientboundSetCameraPacket.STREAM_CODEC.encode(buf, (ClientboundSetCameraPacket) value);
                    cameraId = buf.readVarInt();
                } finally {
                    buf.release();
                }
            });
            handlers.put("handleSetChunkCacheRadius", value -> cacheRadius =
                    ((ClientboundSetChunkCacheRadiusPacket) value).getRadius());
            handlers.put("handleTeleportEntity", value -> entityTeleport = (ClientboundTeleportEntityPacket) value);
            handlers.put("handleSetChunkCacheCenter",
                    value -> onChunkCenter((ClientboundSetChunkCacheCenterPacket) value));
            handlers.put("handleForgetLevelChunk",
                    value -> onForgetChunk((ClientboundForgetLevelChunkPacket) value));
            handlers.put("handleLevelChunkWithLight",
                    value -> onChunk((ClientboundLevelChunkWithLightPacket) value));
            handlers.put("handleLightUpdatePacket",
                    value -> onLightUpdate((ClientboundLightUpdatePacket) value));
            handlers.put("handleChunkBatchFinished",
                    value -> onBatchFinished((ClientboundChunkBatchFinishedPacket) value));
            handlers.put("handleSetEntityMotion", value -> {
                var packet = (ClientboundSetEntityMotionPacket) value;
                if (packet.id() == entityId) {
                    selfMotionPackets++;
                } else {
                    Remote remote = remotes.get(packet.id());
                    if (remote != null && remote.type == EntityTypes.PLAYER) {
                        PLAYER_MOVEMENT.put(remote.uuid, packet.movement());
                    }
                }
            });
            handlers.put("handleSetEntityData", value -> onEntityData((ClientboundSetEntityDataPacket) value));
            handlers.put("handleUpdateAttributes",
                    value -> onAttributes((ClientboundUpdateAttributesPacket) value));
            handlers.put("handleKeepAlive", value -> onKeepAlive((ClientboundKeepAlivePacket) value));
            handlers.put("handleDisconnect", value -> onDisconnected((ClientboundDisconnectPacket) value));
            handlers.put("handleBundlePacket", value -> onBundle((ClientboundBundlePacket) value));
            handlers.put("handleServerData", value -> joinedMotd = ((ClientboundServerDataPacket) value).motd().getString());
            handlers.put("handleTagQueryPacket", value -> {
                var reply = (ClientboundTagQueryPacket) value;
                if (reply.getTransactionId() == 731) {
                    queriedCow = reply.getTag();
                }
            });
            handlers.put("handleAddEntity", value -> onAddEntity((ClientboundAddEntityPacket) value));
            handlers.put("handleTakeItemEntity", value -> onTakeItem((ClientboundTakeItemEntityPacket) value));
            handlers.put("handleRemoveEntities", value -> onRemoveEntities((ClientboundRemoveEntitiesPacket) value));
            handlers.put("handleMoveEntity", value -> onMoveEntity((ClientboundMoveEntityPacket) value));
            handlers.put("handleEntityPositionSync",
                    value -> onPositionSync((ClientboundEntityPositionSyncPacket) value));
            handlers.put("handleRotateMob", value -> onRotateHead((ClientboundRotateHeadPacket) value));
            handlers.put("handleSwingAnimation", value -> onSwing((ClientboundSwingAnimationPacket) value));
            handlers.put("handleSetEquipment", value -> onEquipment((ClientboundSetEquipmentPacket) value));
            handlers.put("handleDebugSample", value -> {
                long[] sample = ((ClientboundDebugSamplePacket) value).sample();
                if (sample.length == 4 && sample[0] > 0 && sample[1] > 0 && sample[2] >= 0 && sample[3] >= 0) {
                    ++debugSamples;
                }
            });
            handlers.put("handleDebugChunkValue", value -> {
                var packet = (ClientboundDebugChunkValuePacket) value;
                if (packet.update().subscription() == DebugSubscriptions.RAIDS
                        && packet.chunkPos().contains(new BlockPos(43, -58, 41))
                        && packet.update().value().orElse(null) instanceof List<?>) {
                    debugChunk = true;
                }
            });
            handlers.put("handleDebugBlockValue", value -> {
                var packet = (ClientboundDebugBlockValuePacket) value;
                if (packet.blockPos().equals(new BlockPos(43, -58, 41))
                        && packet.update().value().orElse(null) instanceof DebugHiveInfo hive
                        && hive.occupantCount() == 0 && hive.honeyLevel() == 3) {
                    debugHive = true;
                }
            });
            handlers.put("handleDebugEvent", value -> {
                var event = ((ClientboundDebugEventPacket) value).event();
                if (event.subscription() == DebugSubscriptions.NEIGHBOR_UPDATES
                        && new BlockPos(43, -57, 41).equals(event.value())) {
                    debugNeighbor = true;
                }
            });
            handlers.put("handleDebugEntityValue", value -> {
                var packet = (ClientboundDebugEntityValuePacket) value;
                Remote remote = remotes.get(packet.entityId());
                if (remote != null && remote.type == EntityTypes.COW
                        && packet.update().value().orElse(null) instanceof DebugGoalInfo info
                        && !info.goals().isEmpty()) {
                    debugCow = true;
                }
            });
            handlers.put("handleAddTransientBlockPacket", value -> {
                ClientboundAddTransientBlockPacket block = (ClientboundAddTransientBlockPacket) value;
                events.add("transient " + block.getPos().toShortString() + " " + Block.getId(block.getBlockState()));
                if (block.getBlockState().equals(blocks.get(block.getPos()))) {
                    transientBlocks.put(block.getPos(), block.getBlockState());
                }
            });
            handlers.put("handleBlockUpdate", value -> onBlockUpdate((ClientboundBlockUpdatePacket) value));
            handlers.put("handleChunkBlocksUpdate",
                    value -> onSectionBlocksUpdate((ClientboundSectionBlocksUpdatePacket) value));
            handlers.put("handleBlockEntityData",
                    value -> onBlockEntityData((ClientboundBlockEntityDataPacket) value));
            handlers.put("handleOpenSignEditor",
                    value -> onOpenSignEditor((ClientboundOpenSignEditorPacket) value));
            handlers.put("handleBlockChangedAck", value -> onAck((ClientboundBlockChangedAckPacket) value));
            handlers.put("handleBlockEvent", value -> onBlockEvent((ClientboundBlockEventPacket) value));
            handlers.put("handleLevelEvent", value -> onLevelEvent((ClientboundLevelEventPacket) value));
            handlers.put("handleParticleEvent", value -> particles.add((ClientboundLevelParticlesPacket) value));
            handlers.put("handleSoundEvent", value -> onSound((ClientboundSoundPacket) value));
            handlers.put("handleSoundEntityEvent",
                    value -> entitySounds.add((ClientboundSoundEntityPacket) value));
            handlers.put("handleItemCooldown", value -> cooldowns.add((ClientboundCooldownPacket) value));
            handlers.put("handleOpenBook", value -> onOpenBook((ClientboundOpenBookPacket) value));
            handlers.put("handleOpenScreen", value -> onOpenScreen((ClientboundOpenScreenPacket) value));
            handlers.put("handleContainerContent",
                    value -> onContainerContent((ClientboundContainerSetContentPacket) value));
            handlers.put("handleContainerClose", value -> onContainerClose((ClientboundContainerClosePacket) value));
            handlers.put("handleContainerSetSlot", value -> onSetSlot((ClientboundContainerSetSlotPacket) value));
            handlers.put("handleContainerSetData", value -> {
                var packet = (ClientboundContainerSetDataPacket) value;
                if (packet.getContainerId() == openContainerId) {
                    menuData.put(packet.getId(), packet.getValue());
                }
            });
            handlers.put("handleSetHeldSlot", value -> heldSlot = ((ClientboundSetHeldSlotPacket) value).slot());
            handlers.put("handleSetExperience",
                    value -> onExperience((ClientboundSetExperiencePacket) value));
            // 官方 `ServerPlayer.doTick` 在进服这一刻补 `set_health`；解码器能解包就算通过。
            handlers.put("handleSetHealth",
                    value -> check("play: set_health decodes", value instanceof ClientboundSetHealthPacket));
            handlers.put("handleSystemChat", value -> onSystemChat((ClientboundSystemChatPacket) value));
            handlers.put("handleDisguisedChat", value -> onDisguisedChat((ClientboundDisguisedChatPacket) value));
            handlers.put("handlePlayerChat", value -> onPlayerChat((ClientboundPlayerChatPacket) value));
            handlers.put("handleAwardStats", value -> onAwardStats((ClientboundAwardStatsPacket) value));
            // 官方解码器解不开这些包就不会走到这里，收到包本身就算通过。
            // The official decoder never reaches these handlers if a packet fails to decode.
            handlers.put("handleAddObjective",
                    value -> check("scoreboard: set_objective decoded", value instanceof ClientboundSetObjectivePacket));
            handlers.put("handleSetScore", value -> onSetScore((ClientboundSetScorePacket) value));
            handlers.put("handleResetScore",
                    value -> check("scoreboard: reset_score decoded", value instanceof ClientboundResetScorePacket));
            handlers.put("handleSetDisplayObjective",
                    value -> check("scoreboard: set_display_objective decoded", value instanceof ClientboundSetDisplayObjectivePacket));
            handlers.put("handleSetPlayerTeamPacket",
                    value -> check("team: set_player_team decoded", value instanceof ClientboundSetPlayerTeamPacket));
            handlers.put("handleBossUpdate",
                    value -> check("bossbar: boss_event decoded", value instanceof ClientboundBossEventPacket));
            return handlers;
        }

        /** 官方客户端用收到的树解析。重定向要看最深一层有没有可执行节点。
         *
         * <p>Parse with the tree the client received. A redirect counts only when its deepest node executes.
         */
        boolean commandParses(String input) {
            try {
                ParseResults<Object> results = commands.parse(input, null);
                CommandContextBuilder<Object> context = results.getContext();
                while (context.getChild() != null) {
                    context = context.getChild();
                }
                return context.getCommand() != null && !results.getReader().canRead();
            } catch (RuntimeException error) {
                return false;
            }
        }

        private void onCommands(ClientboundCommandsPacket packet) {
            try {
                commands = new CommandDispatcher<>(packet.getRoot(
                        CommandBuildContext.simple(registries, FeatureFlags.VANILLA_SET), commandNodes()));
            } catch (RuntimeException error) {
                check("commands: the client accepted the command tree (" + error + ")", false);
                return;
            }
            if (!commandTreeChecked) {
                commandTreeChecked = true;
                check("commands: the client accepted the command tree", !commands.getRoot().getChildren().isEmpty());
                if (sessionUrl == null && "1".equals(System.getenv("BAMBOO_PROBE_WARP"))) {
                    checkWarpTree();
                }
            }
        }

        private void checkWarpTree() {
            CommandNode<Object> root = commands.getRoot().getChild("warp");
            CommandNode<Object> alias = commands.getRoot().getChild("warp:warp");
            boolean branches = root != null && alias != null && root.getCommand() == null
                    && alias.getCommand() == null && root.getChildren().size() == 2
                    && alias.getChildren().size() == 2;
            check("commands: warp and its namespaced alias have two non-executable branches",
                    branches && hasWarpBranch(root, "set", false) && hasWarpBranch(root, "go", true));
            check("commands: warp alias carries native argument and completion flags",
                    branches && hasWarpBranch(alias, "set", false) && hasWarpBranch(alias, "go", true));
        }

        private boolean hasWarpBranch(CommandNode<Object> root, String name, boolean custom) {
            var branch = root.getChild(name);
            return branch != null && branch.getCommand() == null && branch.getChildren().size() == 1
                    && branch.getChild("warp_name") instanceof ArgumentCommandNode<?, ?> argument
                    && argument.getCommand() != null && argument.getType() instanceof StringArgumentType text
                    && text.getType() == StringArgumentType.StringType.QUOTABLE_PHRASE
                    && (argument.getCustomSuggestions() != null) == custom;
        }

        /**
         * 进服后的 {@code update_recipes}：能被官方 codec 解开（走到这里就已经解开了），九个属性集都在，
         * 切石机表不空，而且石头能切出东西。
         *
         * <p>The join's {@code update_recipes}: it decoded with the official codec (reaching here
         * means it did), all nine property sets are present, the stonecutter list is not empty, and
         * stone can be cut.
         */
        private void onUpdateRecipes(net.minecraft.network.protocol.game.ClientboundUpdateRecipesPacket packet) {
            if (updateRecipesChecked) {
                return;
            }
            updateRecipesChecked = true;
            var stonecutter = packet.stonecutterRecipes().entries();
            check("recipes: update_recipes decoded with the official codec and has stonecutter recipes",
                    !stonecutter.isEmpty());
            check("recipes: update_recipes carries the nine property sets", packet.itemSets().size() == 9);
            check("recipes: the furnace input set accepts raw iron",
                    packet.itemSets()
                            .getOrDefault(net.minecraft.world.item.crafting.RecipePropertySet.FURNACE_INPUT,
                                    net.minecraft.world.item.crafting.RecipePropertySet.EMPTY)
                            .test(new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.RAW_IRON)));
            check("recipes: the stonecutter can cut stone",
                    stonecutter.stream().anyMatch(entry -> entry.input().test(
                            new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Items.STONE))));
        }

        private void onEntityEvent(ClientboundEntityEventPacket packet) {
            int entity = privateInt(packet, ClientboundEntityEventPacket.class, "entityId");
            entityEvents.add(packet.getEventId());
            entityEventSources.add(entity);
            if (packet.getEventId() == ENTITY_EVENT_DEATH && mobIds.contains(entity)) {
                Remote dead = remotes.get(entity);
                mobDeathsSeen += 1;
                lastMobDeath = (dead == null ? "a mob no longer tracked"
                        : BuiltInRegistries.ENTITY_TYPE.getKey(dead.type) + " at " + dead.position)
                        + " id " + entity + ", game time " + gameTime;
            }
            if (permissionEventChecked) {
                return;
            }
            permissionEventChecked = true;
            check("commands: the permission event names this player", entity == entityId);
            // 离线探针的工作目录里 ops.json 把 Kitten、Mochi、Latecomer 写成 4。
            // Visitor 和 Spectator 不在名单里。正版那台服务端没有这份名单。
            //
            // The offline probe's ops.json lists Kitten, Mochi and Latecomer at level 4.
            // Visitor and Spectator are absent. The online-mode server has no op list.
            if (online() || player.equals(VISITOR) || player.equals(SPECTATOR_PLAYER)
                    || player.equals(BORDER_PLAYER) || player.equals(GLIDER_PLAYER)) {
                check("commands: a player absent from ops.json is level 0", packet.getEventId() == 24);
            } else {
                check("commands: the permission event is owners", packet.getEventId() == 28);
            }
        }

        private void onLogin(ClientboundLoginPacket packet) {
            var spawn = packet.commonPlayerSpawnInfo();
            entityId = packet.playerId();
            PLAYER_MOVEMENT.remove(uuid);
            // 进服时 `PlayerList.placeNewPlayer` 也发一遍物品栏（容器 0），和换维度一样。
            // Joining, `PlayerList.placeNewPlayer` also sends the inventory (container 0), as a
            // dimension change does.
            inventoryAfterRespawn = true;
            check("play: login lists the overworld", packet.levels().contains(Level.OVERWORLD));
            // 三个维度一直存在：官方 `MinecraftServer.levelKeys()` 列全主世界、下界、末地。
            // All three dimensions always exist: vanilla `MinecraftServer.levelKeys()` lists them all.
            check("play: login lists the nether and the end", packet.levels().size() == 3
                    && packet.levels().contains(Level.NETHER) && packet.levels().contains(Level.END));
            check("play: dimension type is the overworld", spawn.dimensionType().is(BuiltinDimensionTypes.OVERWORLD));
            check("play: spawn dimension is the overworld", spawn.dimension().equals(Level.OVERWORLD));
            ownGameMode = spawn.gameType();
            if (player.equals(GLIDER_PLAYER)) {
                check("play: survival join game mode is survival", spawn.gameType() == GameType.SURVIVAL);
            } else {
                check("play: game mode is creative", spawn.gameType() == GameType.CREATIVE);
            }
            check("play: no previous game mode", spawn.previousGameType().isEmpty());
            check("play: world is flat", spawn.isFlat());
            check("play: sea level matches the flat preset", spawn.seaLevel() == -63);
            check("play: view distance", packet.chunkRadius() == VIEW_DISTANCE);
            check("play: simulation distance", packet.simulationDistance() == 10);
            if (online()) {
                check("online: the login packet says the server is in online mode", packet.onlineMode());
                check("online: the login packet enforces secure chat", packet.enforcesSecureChat());
            } else {
                check("play: offline mode", !packet.onlineMode());
            }
        }

        private void onAbilities(ClientboundPlayerAbilitiesPacket packet) {
            canFly = packet.canFly();
            // 进服第一包是创造，旁观者也是这份。后面的 `/gamemode` 会再发。
            //
            // The first packet is creative, including for a spectator. Later `/gamemode`
            // packets replace it.
            if (!abilitiesChecked) {
                abilitiesChecked = true;
                if (ownGameMode == GameType.SURVIVAL) {
                    check("play: survival join abilities",
                            !packet.canFly() && !packet.canInstabuild()
                                    && !packet.isInvulnerable() && !packet.isFlying());
                } else {
                    check("play: creative abilities",
                            packet.canFly() && packet.canInstabuild() && packet.isInvulnerable());
                }
            }
        }

        private void onSetScore(ClientboundSetScorePacket packet) {
            check("scoreboard: set_score decoded", true);
            scores
                    .computeIfAbsent(packet.objectiveName(), key -> new HashMap<>())
                    .put(packet.owner(), packet.score());
        }

        private void onExperience(ClientboundSetExperiencePacket packet) {
            experienceProgress = packet.getExperienceProgress();
            experienceLevel = packet.getExperienceLevel();
            totalExperience = packet.getTotalExperience();
            experiencePackets += 1;
        }

        /**
         * 官方 `ClientPacketListener.handleRespawn`：换到新维度，丢掉全部区块和实体。
         *
         * Vanilla `ClientPacketListener.handleRespawn`: switch to the new dimension and
         * drop every chunk and entity.
         */
        private void onRespawn(ClientboundRespawnPacket packet) {
            var spawn = packet.commonPlayerSpawnInfo();
            respawns += 1;
            dimension = spawn.dimension();
            netherType = spawn.dimensionType().is(BuiltinDimensionTypes.NETHER);
            lastDataToKeep = packet.dataToKeep();
            chunksSinceRespawn.clear();
            loadedChunks.clear();
            remotes.clear();
            // 客户端换维度时关掉打开的界面。
            // The client closes any open screen on a respawn.
            openContainerId = -1;
            levelInfoAfterRespawn = true;
            inventoryAfterRespawn = true;
        }

        private void onPosition(ClientboundPlayerPositionPacket packet) {
            var incoming = packet.change().position();
            var relatives = packet.relatives();
            // 相对轴上的值是差值，绝对轴上的值就是落点。
            //
            // A relative axis carries a delta. An absolute axis carries the destination.
            double x = relatives.contains(Relative.X) ? position.x + incoming.x : incoming.x;
            double y = relatives.contains(Relative.Y) ? position.y + incoming.y : incoming.y;
            double z = relatives.contains(Relative.Z) ? position.z + incoming.z : incoming.z;
            if (!spawnAccepted) {
                spawnAccepted = true;
                check("play: spawn is above the grass", incoming.y == SPAWN_Y);
                check("play: position is absolute", relatives.isEmpty());
                // 官方 `PlayerSpawnFinder.findSpawn`：缺省 respawn_radius=10，
                // 落点在出生点 ±10 格内且 x/z 都是「整数 + 0.5」。
                // Vanilla `PlayerSpawnFinder.findSpawn`: default radius 10,
                // landing within +-10 blocks, x/z both integer + 0.5.
                check("play: spawn x is within the respawn radius",
                        x >= SPAWN_X - RESPAWN_RADIUS && x <= SPAWN_X + RESPAWN_RADIUS);
                check("play: spawn z is within the respawn radius",
                        z >= SPAWN_Z - RESPAWN_RADIUS && z <= SPAWN_Z + RESPAWN_RADIUS);
                check("play: spawn x is centred on a block",
                        Math.abs(x - Math.floor(x) - 0.5) < 1.0e-9);
                check("play: spawn z is centred on a block",
                        Math.abs(z - Math.floor(z) - 0.5) < 1.0e-9);
                position = new Vec3(x, y, z);
                spawnChunk = new ChunkPos(net.minecraft.util.Mth.floor(x / 16.0),
                        net.minecraft.util.Mth.floor(z / 16.0));
                walkTarget = new ChunkPos(spawnChunk.x() + 1, spawnChunk.z());
                expectedSpawnChunks = chunksOf(spawnChunk);
                expectedEntered.clear();
                expectedForgotten.clear();
                ChunkTrackingView.difference(
                        ChunkTrackingView.of(spawnChunk, VIEW_DISTANCE),
                        ChunkTrackingView.of(walkTarget, VIEW_DISTANCE),
                        expectedEntered::add,
                        expectedForgotten::add);
                connection.send(new ServerboundAcceptTeleportationPacket(packet.id(), x, y, z, 0f, 0f));
                connection.send(new ServerboundPlayerLoadedPacket());
                return;
            }
            // 指令传送是探针自己要的，不算拉回。其余的位置包都必须是预期中的拉回。
            //
            // A command teleport was asked for by the probe and is not a pullback. Every other
            // position packet must be a pullback the probe expected.
            if (expectedTeleports > 0) {
                expectedTeleports -= 1;
            } else {
                pullbacks += 1;
                check("play: a later position packet is a correction the probe expected", expectPullback);
                expectPullback = false;
            }
            position = new Vec3(x, y, z);
            connection.send(new ServerboundAcceptTeleportationPacket(packet.id(), x, y, z, 0f, 0f));
        }

        private void onPlayerInfo(ClientboundPlayerInfoUpdatePacket packet) {
            // 不带 ADD_PLAYER 的包里 profile 是 null，这种包是周期性的延迟广播、帽子变化和模式变化。
            var actions = packet.actions();
            if (actions.equals(EnumSet.of(ClientboundPlayerInfoUpdatePacket.Action.UPDATE_GAME_MODE))) {
                packet.entries().forEach(entry -> {
                    if (entry.profileId().equals(uuid)) {
                        ownGameMode = entry.gameMode();
                    }
                });
                return;
            }
            if (actions.equals(EnumSet.of(ClientboundPlayerInfoUpdatePacket.Action.INITIALIZE_CHAT))) {
                rememberChatSessions(packet);
                return;
            }
            if (actions.equals(EnumSet.of(ClientboundPlayerInfoUpdatePacket.Action.UPDATE_HAT))) {
                packet.entries().forEach(entry -> hats.put(entry.profileId(), entry.showHat()));
                return;
            }
            if (actions.equals(EnumSet.of(ClientboundPlayerInfoUpdatePacket.Action.UPDATE_GAME_MODE))) {
                return;
            }
            if (!actions.contains(ClientboundPlayerInfoUpdatePacket.Action.ADD_PLAYER)) {
                onLatencyUpdate(packet);
                return;
            }
            check("play: tab update carries all eight actions",
                    actions.equals(EnumSet.allOf(ClientboundPlayerInfoUpdatePacket.Action.class)));
            for (var entry : packet.entries()) {
                String name = entry.profile().name();
                if (online()) {
                    if (name.equals(player)) {
                        check("online: the tab uuid comes from the session server",
                                entry.profileId().equals(expectedUuid));
                    } else {
                        check("online: another player's tab uuid is not the offline one",
                                !entry.profileId().equals(UUIDUtil.createOfflinePlayerUUID(name)));
                    }
                    checkSkin("online: the skin from the session server reached the tab list",
                            entry.profile().properties().get("textures"));
                } else {
                    check("play: tab uuid uses the offline algorithm",
                            entry.profileId().equals(UUIDUtil.createOfflinePlayerUUID(name)));
                    check("play: an offline tab entry has no skin", entry.profile().properties().isEmpty());
                }
                check("play: tab entry is listed", entry.listed());
                check("play: tab entry has the game mode",
                        entry.gameMode() == (name.equals(GLIDER_PLAYER) ? GameType.SURVIVAL : GameType.CREATIVE));
                check("play: tab entry has no chat session", entry.chatSession() == null);
                check("play: tab entry has no display name", entry.displayName() == null);
                check("play: tab entry shows the hat", entry.showHat());
                tab.put(entry.profileId(), name);
                hats.put(entry.profileId(), entry.showHat());
                events.add("tab+ " + name);
            }
        }

        private void onPlayerInfoRemove(ClientboundPlayerInfoRemovePacket packet) {
            for (UUID removed : packet.profileIds()) {
                check("tab: removed players were listed", tab.containsKey(removed));
                tab.remove(removed);
                events.add("tab- " + removed);
            }
        }

        private void onLatencyUpdate(ClientboundPlayerInfoUpdatePacket packet) {
            check("play: periodic tab update only carries the latency",
                    packet.actions().equals(EnumSet.of(ClientboundPlayerInfoUpdatePacket.Action.UPDATE_LATENCY)));
            check("play: periodic tab update names the player",
                    packet.entries().stream().anyMatch(entry -> entry.profileId().equals(uuid)));
            check("play: periodic tab update lists everyone online", packet.entries().size() == tab.size());
            check("play: latency is a non-negative millisecond count",
                    packet.entries().stream().allMatch(entry -> entry.latency() >= 0));
            latencyUpdated = true;
        }

        private void onSetTime(ClientboundSetTimePacket packet) {
            gameTime = packet.gameTime();
            // 登录只核对第一包。后面的 `/time` 会改主世界钟，也可能带上末地钟。
            //
            // Only the first packet is the login clock. Later `/time` changes it and may include the end clock.
            if (timeChecked) {
                return;
            }
            timeChecked = true;
            // 官方 `PlayerList.sendLevelInfo` 发的是全部时钟；新世界两份时钟都从 0 刻
            // 起、流速 1。周期同步（空时钟表）不会覆盖它们。
            //
            // Official `PlayerList.sendLevelInfo` sends every clock; a fresh world
            // starts both at tick 0 with rate 1. Periodic syncs (empty map) do not
            // overwrite them.
            check("play: both clocks are synced", packet.clockUpdates().size() == 2);
            packet.clockUpdates().forEach((clock, state) -> {
                check("play: clock is a known world clock",
                        clock.unwrapKey().map(key -> key.identifier().getPath().equals("overworld")
                                || key.identifier().getPath().equals("the_end")).orElse(false));
                // 官方新世界时钟从 0 刻起、流速 1；探针连进来时已经过去了几刻，
                // 所以这里只要求它还在第一个周期里，且总刻数不为正午的 6000。
                //
                // Official fresh clocks start at tick 0 with rate 1. The probe
                // connects several ticks later, so require only that the clock
                // is still in its first cycle and not the old noon special case.
                check("play: clock is in its first cycle", state.totalTicks() >= 0 && state.totalTicks() < 24_000);
                check("play: clock advances at the official rate", state.rate() == 1.0F);
            });
        }

        private void onGameRuleValues(ClientboundGameRuleValuesPacket packet) {
            gameRuleValues.clear();
            packet.values().forEach((key, value) -> gameRuleValues.put(key.identifier().getPath(), value));
            gameRuleValuesArrived = true;
        }

        private void onGameEvent(ClientboundGameEventPacket packet) {
            // 末地回程的片尾：`ServerPlayer.showEndCredits` 发 `WIN_GAME`，参数 0。
            // The credits on the way back from the end: `ServerPlayer.showEndCredits`
            // sends `WIN_GAME` with parameter 0.
            if (packet.getEvent() == ClientboundGameEventPacket.WIN_GAME) {
                winGames += 1;
                winGameParam = packet.getParam();
                return;
            }
            // 重生包之后照 `PlayerList.sendLevelInfo` 再来一轮下雨和开始加载区块的事件。
            // After a respawn packet `PlayerList.sendLevelInfo` sends the rain and
            // chunk loading events again.
            if (levelInfoAfterRespawn) {
                levelInfoAfterRespawn = packet.getEvent() != ClientboundGameEventPacket.LEVEL_CHUNKS_LOAD_START;
                return;
            }
            if (loadEventChecked) {
                if (packet.getEvent() != ClientboundGameEventPacket.CHANGE_GAME_MODE) {
                    FriendlyByteBuf event = new FriendlyByteBuf(Unpooled.buffer());
                    try {
                        ClientboundGameEventPacket.STREAM_CODEC.encode(event, packet);
                        System.err.println("Unexpected game event for " + player + ": id="
                                + event.readUnsignedByte() + " parameter=" + packet.getParam());
                    } finally {
                        event.release();
                    }
                }
                check("play: later game events are mode changes",
                        packet.getEvent() == ClientboundGameEventPacket.CHANGE_GAME_MODE);
                if (packet.getEvent() == ClientboundGameEventPacket.CHANGE_GAME_MODE) {
                    gameModeParam = packet.getParam();
                }
                return;
            }
            loadEventChecked = true;
            check("play: chunk loading event", packet.getEvent() == ClientboundGameEventPacket.LEVEL_CHUNKS_LOAD_START);
        }

        private void onChunkCenter(ClientboundSetChunkCacheCenterPacket packet) {
            if (walked) {
                walkCenterArrived |= packet.getX() == walkTarget.x() && packet.getZ() == walkTarget.z();
                return;
            }
            if (!spawnCenterChecked) {
                spawnCenterChecked = true;
                check("play: chunk center is the spawn chunk",
                        packet.getX() == spawnChunk.x() && packet.getZ() == spawnChunk.z());
            }
        }

        private void onForgetChunk(ClientboundForgetLevelChunkPacket packet) {
            loadedChunks.remove(packet.pos());
            if (walks && !walkDone()) {
                forgetBeforeCenter |= !walkCenterArrived;
                walkForgotten.add(packet.pos());
            }
        }

        private void onChunk(ClientboundLevelChunkWithLightPacket packet) {
            chunks += 1;
            ChunkPos pos = new ChunkPos(packet.x(), packet.z());
            chunksSinceRespawn.add(pos);
            loadedChunks.add(pos);
            // 别的维度的区块段数不一样（下界 16 段），这里的地层检查只按主世界写。
            // Other dimensions have other section counts (16 in the nether); the
            // ground checks here are written for the overworld.
            if (!dimension.equals(Level.OVERWORLD)) {
                return;
            }
            // 之后的走动也会带来新区块，开头的检查只看第一次。
            if (walked && !walkDone()) {
                walkEntered.add(pos);
            } else if (!spawnChunksDone()) {
                spawnChunks.add(pos);
            }
            if (firstBatch.size() < FIRST_BATCH_CHUNKS) {
                firstBatch.add(pos);
            }
            if (!firstChunkChecked) {
                firstChunkChecked = true;
                check("play: nearest chunk comes first",
                        packet.x() == spawnChunk.x() && packet.z() == spawnChunk.z());
                checkChunkContents(packet);
            }
            recordChunk(packet);
        }

        private void onEntityData(ClientboundSetEntityDataPacket packet) {
            // 只数非生物实体的元数据包：自然刷出的动物随时会发自己的元数据。
            // Count only non-mob entity data: naturally spawned animals send their own at any time.
            if (!mobIds.contains(packet.id())) {
                entityDataPackets += 1;
            }
            if (packet.id() == lastCowId) {
                cowData += 1;
            }
            var values = packet.packedItems();
            Map<Integer, Object> known = metadata.computeIfAbsent(packet.id(), id -> new HashMap<>());
            values.forEach(value -> known.put(value.id(), value.value()));
            if (packet.id() == lastTextDisplayId && firstTextDisplayData == null) {
                firstTextDisplayData = Map.copyOf(known);
            }
            if (packet.id() == entityId && !ownDataChecked) {
                ownDataChecked = true;
                check("play: own entity data has two values", values.size() == 2);
                check("play: main hand comes from the client information",
                        values.getFirst().id() == METADATA_MAIN_HAND && values.getFirst().value() == arm);
                check("play: skin parts come from the client information",
                        values.getLast().id() == METADATA_SKIN_PARTS
                                && values.getLast().value().equals((byte) ALL_SKIN_PARTS));
            }
            check("metadata: indices go up", isSorted(values));
            // 每一项都按官方这种实体的槽位表核对序列化器（原版客户端 `assignValue` 不对就断线）。
            // Check every item's serializer against the official slot table of the entity type
            // (the vanilla client's `assignValue` disconnects on a mismatch).
            EntityType<?> entityType = packet.id() == entityId
                    ? EntityTypes.PLAYER
                    : (remotes.containsKey(packet.id()) ? remotes.get(packet.id()).type : null);
            if (entityType != null) {
                // 官方表建不出来也算失败，免得检查悄悄失效。
                // A table that cannot be built fails too, so the check never goes quiet.
                EntityDataSerializer<?>[] schema = entityDataSchema(entityType);
                for (SynchedEntityData.DataValue<?> value : values) {
                    int slot = value.id();
                    if (entityType == EntityTypes.ITEM && slot == 8 && value.value() instanceof ItemStack stack) {
                        events.add("stack " + packet.id() + " " + stack.getCount());
                    }
                    boolean slotKnown = schema != null && slot >= 0 && slot < schema.length && schema[slot] != null;
                    check("metadata: every entity data item matches the official serializer for its entity type",
                            slotKnown && value.serializer().equals(schema[slot]),
                            () -> "entity=" + BuiltInRegistries.ENTITY_TYPE.getKey(entityType)
                                    + " id=" + packet.id()
                                    + " slot=" + slot
                                    + " gotSerializer=" + EntityDataSerializers.getSerializedId(value.serializer())
                                    + " expectedSerializer=" + (slotKnown
                                            ? EntityDataSerializers.getSerializedId(schema[slot]) : -1)
                                    + " value=" + value.value());
                }
            }
        }

        private static boolean isSorted(List<SynchedEntityData.DataValue<?>> values) {
            for (int index = 1; index < values.size(); index += 1) {
                if (values.get(index - 1).id() >= values.get(index).id()) {
                    return false;
                }
            }
            return true;
        }

        private void onAttributes(ClientboundUpdateAttributesPacket packet) {
            if (packet.getEntityId() == lastCowId) {
                cowAttributes += 1;
                check("cow: attributes carry the cow's movement speed",
                        packet.getValues().stream().anyMatch(snapshot ->
                                snapshot.attribute().unwrapKey().map(key -> key.identifier().getPath().equals("movement_speed")).orElse(false)));
                return;
            }
            if (mobIds.contains(packet.getEntityId()) || remotes.containsKey(packet.getEntityId())) {
                return;
            }
            check("play: attributes are only sent to the player itself", packet.getEntityId() == entityId);
            // 进服第一包是创造触及距离。`/gamemode` 之后还会再发。
            //
            // The first packet is the creative reach. `/gamemode` sends another one later.
            if (attributesChecked) {
                return;
            }
            attributesChecked = true;
            var names = packet.getValues().stream()
                    .map(snapshot -> snapshot.attribute().unwrapKey().orElseThrow().identifier().getPath())
                    .toList();
            check("play: creative reach attributes",
                    names.equals(List.of("block_interaction_range", "entity_interaction_range")));
            check("play: reach attributes have the creative bonus",
                    packet.getValues().stream().allMatch(snapshot -> snapshot.modifiers().size() == 1));
        }

        /** 把 bundle 里的包按顺序交给同一个监听器，和 ClientPacketListener.handleBundlePacket 一样。 */
        private void onBundle(ClientboundBundlePacket packet) {
            List<Packet<? super ClientGamePacketListener>> inner = new ArrayList<>();
            packet.subPackets().forEach(inner::add);
            check("bundle: bundles are not empty", !inner.isEmpty());
            if (inner.getFirst() instanceof ClientboundAddEntityPacket added) {
                if (added.getType() == EntityTypes.PLAYER) {
                    checkPairingBundle(inner);
                } else {
                    checkWorldEntityBundle(inner, added);
                }
            }
            inBundle = true;
            inner.forEach(subPacket -> subPacket.handle(gameListener));
            inBundle = false;
        }

        /** 配对包的顺序固定：add_entity、set_entity_data，手里有东西时才有 set_equipment。 */
        private void checkPairingBundle(List<Packet<? super ClientGamePacketListener>> inner) {
            var added = (ClientboundAddEntityPacket) inner.getFirst();
            boolean hasData = inner.size() > 1 && inner.get(1) instanceof ClientboundSetEntityDataPacket;
            check("bundle: metadata follows add_entity", hasData);
            if (!hasData) {
                return;
            }
            var data = (ClientboundSetEntityDataPacket) inner.get(1);
            check("bundle: metadata belongs to the new entity", data.id() == added.getId());
            Map<Integer, Object> values = new HashMap<>();
            data.packedItems().forEach(value -> values.put(value.id(), value.value()));
            check("bundle: metadata has the health", Float.valueOf(20.0f).equals(values.get(METADATA_HEALTH)));
            check("bundle: metadata has the skin parts",
                    Byte.valueOf((byte) ALL_SKIN_PARTS).equals(values.get(METADATA_SKIN_PARTS)));
            String name = tab.get(added.getUUID());
            if (PLAYER.equals(name)) {
                check("bundle: metadata has the left hand of " + PLAYER, values.get(METADATA_MAIN_HAND) == HumanoidArm.LEFT);
            }
            if (SECOND_PLAYER.equals(name)) {
                check("bundle: a right hand is the default and is left out", !values.containsKey(METADATA_MAIN_HAND));
            }
        }

        /**
         * 下落方块和点燃的 TNT 不是玩家：没有血量和皮肤，下落方块的 data 是方块状态。
         *
         * Falling blocks and primed TNT are not players: no health or skin. A falling block's
         * data is its block state.
         */
        private void checkWorldEntityBundle(List<Packet<? super ClientGamePacketListener>> inner, ClientboundAddEntityPacket added) {
            if (added.getType() == EntityTypes.FALLING_BLOCK) {
                check("bundle: a falling block carries its block state", added.getData() != 0);
                boolean hasData = inner.size() > 1 && inner.get(1) instanceof ClientboundSetEntityDataPacket;
                check("bundle: falling block metadata follows add_entity", hasData);
                if (hasData) {
                    var data = (ClientboundSetEntityDataPacket) inner.get(1);
                    check("bundle: falling block metadata names the entity", data.id() == added.getId());
                    check("bundle: falling block metadata has a start position",
                            data.packedItems().stream().anyMatch(item -> item.id() == 8));
                }
            }
            if (added.getType() == EntityTypes.TNT) {
                check("bundle: primed tnt data is zero", added.getData() == 0);
            }
            if (added.getType() == EntityTypes.ITEM) {
                check("bundle: an item carries no extra data", added.getData() == 0);
                boolean hasData = inner.size() > 1 && inner.get(1) instanceof ClientboundSetEntityDataPacket;
                check("bundle: item metadata follows add_entity", hasData);
                if (hasData) {
                    var data = (ClientboundSetEntityDataPacket) inner.get(1);
                    check("bundle: item metadata names the entity", data.id() == added.getId());
                    check("bundle: item metadata carries the stack",
                            data.packedItems().stream().anyMatch(entry -> entry.id() == 8 && entry.value() instanceof ItemStack stack && !stack.isEmpty()));
                }
            }
        }

        private void onAddEntity(ClientboundAddEntityPacket packet) {
            check("entity: add_entity is in a bundle", inBundle);
            check("entity: the client's own entity is never added", packet.getId() != entityId);
            boolean player = packet.getType() == EntityTypes.PLAYER;
            boolean falling = packet.getType() == EntityTypes.FALLING_BLOCK;
            boolean tnt = packet.getType() == EntityTypes.TNT;
            boolean item = packet.getType() == EntityTypes.ITEM;
            boolean cow = packet.getType() == EntityTypes.COW;
            boolean firework = packet.getType() == EntityTypes.FIREWORK_ROCKET;
            // `/summon` 出来的文字展示实体和交互实体。
            // The text display and interaction summoned by the probe.
            boolean decor = packet.getType() == EntityTypes.TEXT_DISPLAY
                    || packet.getType() == EntityTypes.INTERACTION
                    || packet.getType() == EntityTypes.LEASH_KNOT
                    || packet.getType() == EntityTypes.PAINTING;
            if (packet.getType() == EntityTypes.TEXT_DISPLAY) {
                lastTextDisplayId = packet.getId();
                firstTextDisplayData = null;
                textDisplayAdds += 1;
            }
            if (packet.getType() == EntityTypes.INTERACTION) {
                lastInteractionId = packet.getId();
            }
            if (packet.getType() == EntityTypes.MARKER) {
                markerAdds += 1;
            }
            boolean potion = packet.getType() == EntityTypes.SPLASH_POTION;
            // 经验球：玩家点燃的 TNT 炸死走到旁边的生物，官方把这次伤害算在玩家头上
            // （`Explosion.getDefaultDamageSource` 取 TNT 的主人，`LivingEntity.dropExperience`
            // 看 `lastHurtByPlayerMemoryTime`），生物掉经验。自然生成的动物和史莱姆走到哪里不固定，
            // 所以不是每次都有。收尾时另有一项：有经验球就一定有客户端见过生物死亡。
            // Experience orbs: when the TNT a player lit kills a mob that walked up to it, vanilla
            // blames the player (`Explosion.getDefaultDamageSource` takes the owner of the TNT,
            // `LivingEntity.dropExperience` reads `lastHurtByPlayerMemoryTime`) and the mob drops
            // experience. Where spawned animals and slimes walk is not fixed, so this happens in
            // some runs only. A wrap-up check requires a mob death seen by a client whenever an
            // orb was seen.
            boolean orb = packet.getType() == EntityTypes.EXPERIENCE_ORB;
            if (orb) {
                orbAdds.add(new OrbAdd(packet.getId(), new Vec3(packet.getX(), packet.getY(), packet.getZ())));
            }
            // 挖经验方块那一段的球是挖出来的，不是生物死了掉的。
            // Orbs of the mining section come from mined blocks, not from mob deaths.
            if (orb && !MINING_EXPERIENCE.equals(currentSection)) {
                experienceOrbsSeen += 1;
                System.out.println("PROBE note experience orb in section \"" + currentSection + "\": "
                        + describeAdd(packet) + ", last mob death this client saw: " + lastMobDeath);
            }
            // 末地：柱子顶上的末影水晶，龙的龙息弹和龙息云。
            // The end: crystals on the spikes, the dragon's fireballs and breath clouds.
            boolean end = packet.getType() == EntityTypes.END_CRYSTAL
                    || packet.getType() == EntityTypes.DRAGON_FIREBALL
                    || packet.getType() == EntityTypes.AREA_EFFECT_CLOUD;
            // 生成期和自然刷怪会带来各种动物和怪物，类别不是 MISC 的都算生物。
            // Generation-time and natural spawning bring all kinds of mobs: anything outside MISC.
            boolean mob = packet.getType().getCategory() != MobCategory.MISC;
            if (mob) {
                mobIds.add(packet.getId());
            }
            check("entity: only players, falling blocks, primed tnt, items, mobs, experience orbs, fireworks, splash potions, end entities and displays are added",
                    player || falling || tnt || item || mob || orb || firework || potion || end || decor,
                    () -> describeAdd(packet));
            if (firework) {
                lastFireworkId = packet.getId();
            }
            if (potion) {
                lastPotionId = packet.getId();
                lastPotionOwner = packet.getData();
            }
            if (cow) {
                cowAdds += 1;
                check("cow: add_entity has no payload data", packet.getData() == 0);
                // 生成包里的速度是 `ServerEntity.lastSentMovement`：实体进世界时记下当时的速度，
                // `sendChanges` 每发一次 `set_entity_motion` 就换成发出去的值。所以只有刚召唤出来、
                // 当场配对的那一次是零；站着的牛每刻有 -0.0784 的下落速度，第一个同步周期就发过了，
                // 之后再看到它（走远了回来、换维度回来），生成包带的是最近发过的速度，不会是零。
                // 自然生成、区块里读出来的牛什么时候进视野不固定，不查速度。
                // The spawn packet carries `ServerEntity.lastSentMovement`: the velocity when the
                // entity joined the world, replaced by whatever each `set_entity_motion` of
                // `sendChanges` carried. Only the pairing right at the summon is zero; a standing
                // cow falls at -0.0784 every tick, which the first sync cycle sends, so seeing it
                // again later (walking back, returning from another dimension) carries the
                // velocity last sent and never zero. Cows that spawned on their own or came with a
                // chunk enter the view at no fixed time; their velocity is not checked.
                Vec3 at = new Vec3(packet.getX(), packet.getY(), packet.getZ());
                Supplier<String> scene = () -> describeAdd(packet) + ", cow adds so far " + cowAdds;
                if (summonSpot != null && at.distanceToSqr(summonSpot) < 1.0E-6) {
                    summonSpot = null;
                    lastCowId = packet.getId();
                    cowData = 0;
                    cowAttributes = 0;
                    check("cow: add_entity starts with no movement", packet.getMovement().equals(Vec3.ZERO), scene);
                } else if (packet.getId() == lastCowId) {
                    cowSeenAgain = true;
                    check("cow: seen again, the summoned cow carries the velocity last sent",
                            !packet.getMovement().equals(Vec3.ZERO), scene);
                }
            }
            if (item) {
                itemIds.add(packet.getId());
            }
            if (player) {
                check("entity: add_entity comes after the tab entry", tab.containsKey(packet.getUUID()));
                Vec3 tracked = PLAYER_MOVEMENT.get(packet.getUUID());
                if (tracked == null) {
                    check("entity: no initial movement", packet.getMovement().equals(Vec3.ZERO),
                            () -> describeAdd(packet));
                } else {
                    check("entity: pairing carries the last tracked player movement", packet.getMovement().equals(tracked),
                            () -> describeAdd(packet) + ", last tracked movement " + tracked);
                }
                check("entity: data is zero", packet.getData() == 0);
            }
            remotes.put(packet.getId(), new Remote(packet));
            events.add("add " + packet.getId());
        }

        private String describeAdd(ClientboundAddEntityPacket packet) {
            return player + " got " + BuiltInRegistries.ENTITY_TYPE.getKey(packet.getType()) + " id " + packet.getId()
                    + " uuid " + packet.getUUID() + " at " + packet.getX() + " " + packet.getY() + " " + packet.getZ()
                    + " movement " + packet.getMovement() + " data " + packet.getData()
                    + ", own position " + position + ", game time " + gameTime;
        }

        private void onTakeItem(ClientboundTakeItemEntityPacket packet) {
            takenItem = packet.getItemId();
            takenPlayer = packet.getPlayerId();
            takenAmount = packet.getAmount();
            check("items: the pickup names a known item", remotes.containsKey(packet.getItemId()));
        }

        private void onRemoveEntities(ClientboundRemoveEntitiesPacket packet) {
            packet.entityIds().forEach((int id) -> {
                check("entity: removed entities were known", remotes.containsKey(id));
                remotes.remove(id);
                events.add("remove " + id);
            });
        }

        private Remote knownRemote(int id, String kind) {
            Remote remote = remotes.get(id);
            check("entity: " + kind + " only arrives for known entities", remote != null);
            return remote;
        }

        private void onMoveEntity(ClientboundMoveEntityPacket packet) {
            int id = privateInt(packet, ClientboundMoveEntityPacket.class, "entityId");
            Remote remote = knownRemote(id, "move_entity");
            if (remote == null) {
                return;
            }
            remote.moves += 1;
            if (packet.hasPosition()) {
                PositionPath path = packet.getPositionDelta().decode(remote.codec);
                remote.codec.setBase(path.endPosition());
                remote.position = path.endPosition();
            }
            if (packet.hasRotation()) {
                remote.yRot = packet.getYRot();
                remote.xRot = packet.getXRot();
            }
            remote.onGround = packet.isOnGround();
        }

        private void onPositionSync(ClientboundEntityPositionSyncPacket packet) {
            Remote remote = knownRemote(packet.id(), "entity_position_sync");
            if (remote == null) {
                return;
            }
            remote.syncs += 1;
            remote.position = packet.position().endPosition();
            remote.codec.setBase(remote.position);
            remote.yRot = packet.yRot();
            remote.xRot = packet.xRot();
            remote.onGround = packet.onGround();
        }

        private void onRotateHead(ClientboundRotateHeadPacket packet) {
            Remote remote = knownRemote(privateInt(packet, ClientboundRotateHeadPacket.class, "entityId"), "rotate_head");
            if (remote != null) {
                remote.yHeadRot = packet.getYHeadRot();
            }
        }

        private void onSwing(ClientboundSwingAnimationPacket packet) {
            // 结果是 `SUCCESS_SERVER` 的交互（拴绳拴猪、拴到栅栏上）官方 `swing(hand, true)`，
            // 本人也收到自己的挥手；客户端认得自己。
            // Interactions answering `SUCCESS_SERVER` (leashing a pig, tying it to a fence)
            // run `swing(hand, true)` in vanilla, so the player gets their own swing too; the
            // client knows itself.
            if (packet.entityId() == entityId) {
                ownSwings += 1;
                return;
            }
            Remote remote = knownRemote(packet.entityId(), "swing_animation");
            if (remote != null) {
                remote.swings.add(packet);
            }
        }

        private void onEquipment(ClientboundSetEquipmentPacket packet) {
            // 重生序列给本人发一包自己的装备（Bamboo 的 `player_respawn` 一直这样发），客户端
            // 认得自己，套到本地玩家身上。
            // The respawn sequence sends the player their own equipment (Bamboo's
            // `player_respawn` always has); the client knows itself and applies it
            // to the local player.
            if (packet.getEntity() == entityId) {
                return;
            }
            Remote remote = knownRemote(packet.getEntity(), "set_equipment");
            if (remote != null) {
                packet.getSlots().forEach(slot -> remote.equipment.put(slot.getFirst(), slot.getSecond()));
            }
        }

        private void onBlockUpdate(ClientboundBlockUpdatePacket packet) {
            recordBlock(packet.getPos(), packet.getBlockState());
        }

        /** 和官方客户端一样，用包自己的 `runUpdates` 把每一格交出来。 */
        private void onSectionBlocksUpdate(ClientboundSectionBlocksUpdatePacket packet) {
            List<BlockPos> positions = new ArrayList<>();
            packet.runUpdates((pos, state) -> {
                positions.add(pos.immutable());
                recordBlock(pos, state);
            });
            check("blocks: a section update carries more than one block", positions.size() > 1);
            sectionUpdates.add(positions);
        }

        /** 开始记这一格的变化。 / Start logging the changes of this cell. */
        void watch(BlockPos pos) {
            watched.add(pos.immutable());
        }

        private void recordBlock(BlockPos pos, BlockState state) {
            BlockPos immutable = pos.immutable();
            blocks.put(immutable, state);
            events.add("block " + immutable.toShortString() + " " + Block.getId(state));
            if (watched.contains(immutable)) {
                watchLog.add(Map.entry(immutable, String.format(java.util.Locale.ROOT, "%dms t%d %s %s",
                        System.currentTimeMillis() % 100_000, gameTime, immutable.toShortString(), state)));
            }
        }

        private void onBlockEntityData(ClientboundBlockEntityDataPacket packet) {
            // 有内容要发给客户端的方块实体：告示牌的文字，旗帜、头颅和陶罐从物品带来的组件。
            check("blocks: block entity data only comes from block entities we fill in",
                    packet.getType() == BlockEntityTypes.SIGN
                            || packet.getType() == BlockEntityTypes.HANGING_SIGN
                            || packet.getType() == BlockEntityTypes.BANNER
                            || packet.getType() == BlockEntityTypes.SKULL
                            || packet.getType() == BlockEntityTypes.DECORATED_POT
                            || packet.getType() == BlockEntityTypes.TEST_INSTANCE_BLOCK
                                    && packet.getTag().getCompoundOrEmpty("data").contains("status")
                            || packet.getType() == BlockEntityTypes.STRUCTURE_BLOCK
                                    && packet.getTag().contains("showboundingbox") && packet.getTag().contains("mode")
                            || packet.getType() == BlockEntityTypes.JIGSAW
                                    && packet.getTag().contains("joint") && packet.getTag().contains("final_state")
                            || packet.getType() == BlockEntityTypes.END_GATEWAY
                                    && packet.getTag() != null
                                    && packet.getTag().getLongOr("Age", -1L) >= 0);
            blockEntityTags.put(packet.getPos().immutable(), packet.getTag());
            events.add("data " + packet.getPos().toShortString());
        }

        private void onOpenSignEditor(ClientboundOpenSignEditorPacket packet) {
            signEditors.put(packet.pos().immutable(), packet.slot());
            events.add("editor " + packet.pos().toShortString());
        }

        private void onAck(ClientboundBlockChangedAckPacket packet) {
            check("blocks: acks go up", packet.sequence() > lastAck);
            lastAck = packet.sequence();
            acks += 1;
            events.add("ack " + packet.sequence());
        }

        private void onLevelEvent(ClientboundLevelEventPacket packet) {
            levelEvents.add(packet);
            events.add("event " + packet.getPos().toShortString());
        }

        private void onSound(ClientboundSoundPacket packet) {
            sounds.add(packet);
        }

        private void onBlockEvent(ClientboundBlockEventPacket packet) {
            blockEvents.add(packet);
            events.add("blockevent " + packet.getPos().toShortString());        }

        private void onSetSlot(ClientboundContainerSetSlotPacket packet) {
            if (packet.getContainerId() == 0) {
                slots.put(packet.getSlot(), packet.getItem());
                return;
            }
            check("container: slot changes belong to the open menu",
                    packet.getContainerId() == openContainerId);
            check("container: the state id goes up", packet.getStateId() > menuStateId);
            menuStateId = packet.getStateId();
            menuSlots.put((int) packet.getSlot(), packet.getItem());
        }

        private void onOpenBook(ClientboundOpenBookPacket packet) {
            openBook = packet.hand();
            openBooks++;
        }

        private void onOpenScreen(ClientboundOpenScreenPacket packet) {
            openContainerId = packet.getContainerId();
            openMenuType = packet.getType();
            openMenuTitle = packet.getTitle();
            menuSlots.clear();
            menuData.clear();
            menuStateId = -1;
            events.add("open " + openContainerId);
        }

        private void onContainerContent(ClientboundContainerSetContentPacket packet) {
            // 换维度时 `PlayerList.sendAllPlayerInfo` 发一遍物品栏（容器 0）。
            // Changing dimension, `PlayerList.sendAllPlayerInfo` sends the inventory (container 0).
            if (inventoryAfterRespawn && packet.containerId() == 0) {
                inventoryAfterRespawn = false;
                return;
            }
            check("container: content names the open menu", packet.containerId() == openContainerId);
            menuStateId = packet.stateId();
            lastContentState = packet.stateId();
            lastContent = packet.items();
            menuSlots.clear();
            for (int index = 0; index < packet.items().size(); index += 1) {
                menuSlots.put(index, packet.items().get(index));
            }
        }

        private void onContainerClose(ClientboundContainerClosePacket packet) {
            check("container: close names the open menu", packet.getContainerId() == openContainerId);
            events.add("close " + packet.getContainerId());
        }

        /** 一次菜单点击。客户端不预测：没有改过的槽，光标是空的。 */
        Packet<?> click(int slot, int button, ContainerInput input) {
            return new ServerboundContainerClickPacket(
                    openContainerId,
                    menuStateId,
                    (short) slot,
                    (byte) button,
                    input,
                    new Int2ObjectOpenHashMap<>(),
                    HashedStack.EMPTY);
        }

        private void onSystemChat(ClientboundSystemChatPacket packet) {
            systemMessages.add(packet);
            events.add("system " + packet.content().getString());
        }

        void installChatSession(String root) throws IOException {
            try {
                byte[] pkcs8 = Base64.getDecoder().decode(httpGet(root + "/probe/service-private"));
                KeyFactory factory = KeyFactory.getInstance("RSA");
                PrivateKey service = factory.generatePrivate(new PKCS8EncodedKeySpec(pkcs8));
                var crt = (java.security.interfaces.RSAPrivateCrtKey) service;
                PublicKey servicePublic = factory.generatePublic(
                        new java.security.spec.RSAPublicKeySpec(crt.getModulus(), crt.getPublicExponent()));
                serviceValidator = SignatureValidator.from(servicePublic, "SHA1withRSA");

                KeyPairGenerator generator = KeyPairGenerator.getInstance("RSA");
                generator.initialize(2048);
                var pair = generator.generateKeyPair();
                Instant expires = Instant.now().plus(Duration.ofDays(1));
                UUID sessionId = UUID.randomUUID();
                byte[] keyBytes = pair.getPublic().getEncoded();
                ByteBuffer buffer = ByteBuffer.allocate(24 + keyBytes.length).order(ByteOrder.BIG_ENDIAN);
                buffer.putLong(uuid.getMostSignificantBits());
                buffer.putLong(uuid.getLeastSignificantBits());
                buffer.putLong(expires.toEpochMilli());
                buffer.put(keyBytes);
                Signature signer = Signature.getInstance("SHA1withRSA");
                signer.initSign(service);
                signer.update(buffer.array());
                byte[] keySignature = signer.sign();
                var data = new ProfilePublicKey.Data(expires, pair.getPublic(), keySignature);
                send(new ServerboundChatSessionUpdatePacket(new RemoteChatSession.Data(sessionId, data)));
                chatEncoder = new SignedMessageChain(uuid, sessionId)
                        .encoder(Signer.from(pair.getPrivate(), "SHA256withRSA"));
            } catch (Exception error) {
                check("secure: " + player + " could install a chat session (" + error + ")", false);
            }
        }

        boolean hasPeerSession(UUID id) {
            return peerValidators.containsKey(id);
        }

        boolean verifiedSigned(String text) {
            return signedLines.stream().anyMatch(line -> line.contains(text));
        }

        int verifiedCount() {
            return signedLines.size();
        }

        /** 收到过的、键以 {@code prefix} 开头的系统消息。 / The system messages received whose key starts with {@code prefix}. */
        List<String> translationsStartingWith(String prefix) {
            List<String> keys = new ArrayList<>();
            for (ClientboundSystemChatPacket message : systemMessages) {
                if (message.content().getContents()
                        instanceof net.minecraft.network.chat.contents.TranslatableContents contents
                        && contents.getKey().startsWith(prefix)) {
                    keys.add(contents.getKey());
                }
            }
            return keys;
        }

        boolean sawTranslation(String key) {
            for (ClientboundSystemChatPacket message : systemMessages) {
                if (message.content().getContents()
                        instanceof net.minecraft.network.chat.contents.TranslatableContents contents
                        && contents.getKey().equals(key)) {
                    return true;
                }
            }
            return false;
        }

        void sendSignedChat(String text) throws IOException {
            sendSigned(text, null);
        }

        void sendSignedEmote(String action) throws IOException {
            sendSigned(action, "action");
        }

        void sendTamperedChat(String text) throws IOException {
            if (chatEncoder == null) {
                check("secure: " + player + " has a chat encoder", false);
                return;
            }
            Instant time = Instant.now();
            LastSeenMessages.Update update = emptyLastSeen();
            SignedMessageBody body = new SignedMessageBody(text, time, 7L, LastSeenMessages.EMPTY);
            MessageSignature signature = chatEncoder.pack(body);
            byte[] raw = signature.bytes().clone();
            raw[0] ^= 0x01;
            send(new ServerboundChatPacket(text, time, 7L, Optional.of(new MessageSignature(raw)), update));
        }

        private void sendSigned(String text, String argument) throws IOException {
            if (chatEncoder == null) {
                check("secure: " + player + " has a chat encoder", false);
                return;
            }
            Instant time = Instant.now();
            LastSeenMessages.Update update = emptyLastSeen();
            SignedMessageBody body = new SignedMessageBody(text, time, 7L, LastSeenMessages.EMPTY);
            MessageSignature signature = chatEncoder.pack(body);
            if (argument == null) {
                send(new ServerboundChatPacket(text, time, 7L, Optional.of(signature), update));
            } else {
                var entries = List.of(new ArgumentSignatures.Entry(argument, signature));
                send(new ServerboundChatCommandSignedPacket(
                        "me " + text, time, 7L, new ArgumentSignatures(entries), update));
            }
        }

        /** 离线客户端对带 `message` 参数的命令发签名包，但签名个数是 0。 */
        private static void sendLooseCommand(Join actor, String command) throws IOException {
            actor.send(new ServerboundChatCommandSignedPacket(
                    command,
                    Instant.now(),
                    0L,
                    new ArgumentSignatures(List.of()),
                    new LastSeenMessages.Update(0, new BitSet(), (byte) 1)));
        }

        private static LastSeenMessages.Update emptyLastSeen() {
            return new LastSeenMessages.Update(0, new BitSet(20), (byte) 1);
        }

        private void rememberChatSessions(ClientboundPlayerInfoUpdatePacket packet) {
            if (serviceValidator == null) {
                return;
            }
            for (var entry : packet.entries()) {
                RemoteChatSession.Data data = entry.chatSession();
                if (data == null) {
                    continue;
                }
                try {
                    String name = tab.getOrDefault(entry.profileId(), player);
                    RemoteChatSession session = data.validate(new GameProfile(entry.profileId(), name), serviceValidator);
                    peerSessionIds.put(entry.profileId(), session.sessionId());
                    peerValidators.put(
                            entry.profileId(),
                            session.createMessageValidator(ProfilePublicKey.EXPIRY_GRACE_PERIOD));
                } catch (Exception error) {
                    check("secure: " + player + " accepted a peer profile key (" + error + ")", false);
                }
            }
        }

        private void onPlayerChat(ClientboundPlayerChatPacket packet) {
            check("secure: player chat indexes are contiguous", packet.globalIndex() == nextChatIndex);
            nextChatIndex += 1;
            var body = packet.body().unpack(signatureCache);
            check("secure: last-seen signatures unpack", body.isPresent());
            if (body.isEmpty()) {
                return;
            }
            MessageSignature signature = packet.signature().orElse(null);
            if (signature == null) {
                Component content = packet.unsignedContent().orElseGet(() -> Component.literal(body.get().content()));
                chats.add(packet.chatType().decorate(content).getString());
                narrations.add(packet.chatType().decorateNarration(content).getString());
                String type = packet.chatType().chatType().unwrapKey().map(key -> key.identifier().getPath()).orElse("");
                if (type.equals("chat") || type.equals("say_command") || type.equals("emote_command")) {
                    check("chat: player chat has no target", packet.chatType().targetName().isEmpty());
                }
                return;
            }
            signatureCache.push(body.get(), signature);
            SignedMessageValidator validator = peerValidators.get(packet.sender());
            UUID sessionId = peerSessionIds.get(packet.sender());
            if (validator == null || sessionId == null) {
                check("secure: player chat has a session and a signature", false);
                return;
            }
            SignedMessageLink link = new SignedMessageLink(packet.index(), packet.sender(), sessionId);
            PlayerChatMessage message = new PlayerChatMessage(
                    link,
                    signature,
                    body.get(),
                    packet.unsignedContent().orElse(null),
                    packet.filterMask());
            PlayerChatMessage accepted = validator.updateAndValidate(message);
            check("secure: the official validator accepted the message", accepted != null);
            if (accepted != null) {
                signedLines.add(packet.chatType().decorate(accepted.decoratedContent()).getString());
            }
        }

        private void onDisguisedChat(ClientboundDisguisedChatPacket packet) {
            chats.add(packet.chatType().decorate(packet.message()).getString());
            narrations.add(packet.chatType().decorateNarration(packet.message()).getString());
            // `/msg` 带目标名字。普通聊天、`/say` 和 `/me` 没有。
            //
            // `/msg` carries a target name. Player chat, `/say`, and `/me` do not.
            String type = packet.chatType().chatType().unwrapKey().map(key -> key.identifier().getPath()).orElse("");
            if (type.equals("chat") || type.equals("say_command") || type.equals("emote_command")) {
                check("chat: player chat has no target", packet.chatType().targetName().isEmpty());
            }
        }

        private void onAwardStats(ClientboundAwardStatsPacket packet) {
            lastStats = new HashMap<>(packet.stats());
            stats += 1;
        }

        private LevelChunkSection[] decodeSections(ClientboundLevelChunkWithLightPacket packet) {
            FriendlyByteBuf buffer = packet.chunkData().getReadBuffer();
            LevelChunkSection[] sections = new LevelChunkSection[SECTIONS];
            for (int index = 0; index < SECTIONS; index += 1) {
                sections[index] = new LevelChunkSection(containers);
                sections[index].read(buffer);
            }
            check("chunk: all sections were consumed", buffer.readableBytes() == 0);
            checkChunkData(packet, sections);
            return sections;
        }

        /** 区块段头的计数和每种高度图都由官方代码从解出来的方块重算，再和收到的值比较。 */
        private void checkChunkData(ClientboundLevelChunkWithLightPacket packet, LevelChunkSection[] sections) {
            for (int index = 0; index < sections.length; index += 1) {
                int receivedBlocks = privateInt(sections[index], LevelChunkSection.class, "nonEmptyBlockCount");
                int receivedFluids = privateInt(sections[index], LevelChunkSection.class, "fluidCount");
                sections[index].recalcBlockCounts();
                check("chunk: section " + index + " block count",
                        receivedBlocks == privateInt(sections[index], LevelChunkSection.class, "nonEmptyBlockCount"));
                check("chunk: section " + index + " fluid count",
                        receivedFluids == privateInt(sections[index], LevelChunkSection.class, "fluidCount"));
            }

            ProtoChunk chunk = new ProtoChunk(
                    new ChunkPos(packet.x(), packet.z()),
                    UpgradeData.EMPTY,
                    sections,
                    new ProtoChunkTicks<>(),
                    new ProtoChunkTicks<>(),
                    LevelHeightAccessor.create(-64, SECTIONS * 16),
                    containers,
                    null);
            Heightmap.primeHeightmaps(chunk, ChunkStatus.FINAL_HEIGHTMAPS);

            Map<Heightmap.Types, long[]> received = packet.chunkData().getHeightmaps();
            for (Heightmap.Types type : Heightmap.Types.values()) {
                check("chunk: " + type + " is sent exactly when the client needs it",
                        type.sendToClient() == received.containsKey(type));
            }
            for (Map.Entry<Heightmap.Types, long[]> entry : received.entrySet()) {
                long[] expected = chunk.getOrCreateHeightmapUnprimed(entry.getKey()).getRawData();
                check("chunk: " + entry.getKey() + " heightmap",
                        Arrays.equals(entry.getValue(), expected));
            }
        }

        /** 记下这个区块里改过的位置和方块实体，后来的玩家要靠它们检查改动。 */
        private void recordChunk(ClientboundLevelChunkWithLightPacket packet) {
            LevelChunkSection ground = decodeSections(packet)[0];
            for (int z = 0; z < 16; z += 1) {
                for (int x = 0; x < 16; x += 1) {
                    for (int y = 0; y < 16; y += 1) {
                        BlockState state = ground.getBlockState(x, y, z);
                        boolean flat = state.is(Blocks.BEDROCK) || state.is(Blocks.DIRT)
                                || state.is(Blocks.GRASS_BLOCK) || state.isAir();
                        if (!flat || (state.isAir() && y < 4)) {
                            blocks.put(new BlockPos(packet.x() * 16 + x, y - 64, packet.z() * 16 + z), state);
                        }
                    }
                }
            }
            packet.chunkData().forEachBlockEntityTag(packet.x(), packet.z(), (pos, type, tag) -> {
                // 告示牌的文字和旗帜的图案都在 `getUpdateTag` 里。旗帜走 `saveWithoutMetadata`，
                // 哪怕没有图案也带一张空的组件表，所以它的标签一定不是空的。
                if (isSign(type)) {
                    check("chunk: signs carry their text", tag != null);
                } else if (type == BlockEntityTypes.BANNER) {
                    check("chunk: banners carry their update tag", tag != null);
                } else if (type == BlockEntityTypes.STRUCTURE_BLOCK) {
                    check("chunk: structure blocks carry their bounds", tag != null && tag.contains("showboundingbox") && tag.contains("sizeX"));
                } else if (type == BlockEntityTypes.JIGSAW) {
                    check("chunk: jigsaws carry their connector", tag != null && tag.contains("joint") && tag.contains("target"));
                } else if (type == BlockEntityTypes.END_GATEWAY) {
                    check("chunk: end gateways carry their age", tag != null && tag.getLongOr("Age", -1L) >= 0);
                } else if (type != BlockEntityTypes.SKULL && type != BlockEntityTypes.DECORATED_POT) {
                    check("chunk: block entities have no NBT", tag == null);
                }
                if (tag != null) {
                    blockEntityTags.put(pos.immutable(), tag);
                }
                blockEntities.put(pos.immutable(), type);
            });
        }

        private static boolean isSign(BlockEntityType<?> type) {
            return type == BlockEntityTypes.SIGN || type == BlockEntityTypes.HANGING_SIGN;
        }

        /** 用官方代码解码区块，再检查地层、高度图和光照。 */
        private void checkChunkContents(ClientboundLevelChunkWithLightPacket packet) {
            LevelChunkSection[] sections = decodeSections(packet);

            LevelChunkSection ground = sections[0];
            check("chunk: bedrock at the bottom", ground.getBlockState(3, 0, 5).is(Blocks.BEDROCK));
            check("chunk: dirt above the bedrock", ground.getBlockState(3, 1, 5).is(Blocks.DIRT)
                    && ground.getBlockState(3, 2, 5).is(Blocks.DIRT));
            check("chunk: grass on top", ground.getBlockState(3, 3, 5).is(Blocks.GRASS_BLOCK));
            check("chunk: air above the grass", ground.getBlockState(3, 4, 5).isAir());
            check("chunk: corners match the layers", ground.getBlockState(15, 3, 15).is(Blocks.GRASS_BLOCK));
            check("chunk: biome is plains", ground.getNoiseBiome(0, 0, 0).is(Biomes.PLAINS));
            boolean upperEmpty = true;
            for (int index = 1; index < SECTIONS; index += 1) {
                upperEmpty &= sections[index].hasOnlyAir();
            }
            check("chunk: upper sections are air", upperEmpty);

            Map<Heightmap.Types, long[]> heightmaps = packet.chunkData().getHeightmaps();
            check("chunk: heightmaps are the client ones", heightmaps.keySet().equals(Set.of(
                    Heightmap.Types.WORLD_SURFACE,
                    Heightmap.Types.MOTION_BLOCKING,
                    Heightmap.Types.MOTION_BLOCKING_NO_LEAVES)));
            long[] surface = heightmaps.get(Heightmap.Types.WORLD_SURFACE);
            if (surface != null) {
                SimpleBitStorage storage = new SimpleBitStorage(9, 256, surface);
                check("chunk: heightmap points above the grass", storage.get(0) == 4 && storage.get(255) == 4);
            }

            checkLightStructure("chunk", packet.lightData());
            // 后进来的玩家收到的第一个区块可能已经被别人改过了，光照也跟着变，只有原样的区块能对答案。
            if (isUntouchedFlat(sections)) {
                checkFlatLight(packet.lightData());
            }
        }

        /** 每一格都和超平坦的地层一样。 */
        private static boolean isUntouchedFlat(LevelChunkSection[] sections) {
            Block[] layers = {Blocks.BEDROCK, Blocks.DIRT, Blocks.DIRT, Blocks.GRASS_BLOCK};
            for (int y = 0; y < 16; y += 1) {
                for (int z = 0; z < 16; z += 1) {
                    for (int x = 0; x < 16; x += 1) {
                        BlockState state = sections[0].getBlockState(x, y, z);
                        if (y < layers.length ? !state.is(layers[y]) : !state.isAir()) {
                            return false;
                        }
                    }
                }
            }
            for (int index = 1; index < SECTIONS; index += 1) {
                if (!sections[index].hasOnlyAir()) {
                    return false;
                }
            }
            return true;
        }

        /**
         * 官方超平坦区块的光照：只存地面那段和它上下各一段。世界下面那段没写过，是空的；地面那段草方块以上是 15；
         * 再上面一段整段是 15，更高的段不存，客户端按 15 算。方块光三段都是空的。
         */
        private void checkFlatLight(ClientboundLightUpdatePacketData light) {
            flatLightChecked = true;
            check("chunk: sky light is stored around the ground only",
                    light.skyYMask().equals(bits(1, 2)) && light.emptySkyYMask().equals(bits(0)));
            check("chunk: block light is stored empty around the ground",
                    light.blockYMask().isEmpty() && light.emptyBlockYMask().equals(bits(0, 1, 2))
                            && light.blockUpdates().isEmpty());
            if (light.skyUpdates().size() != 2) {
                check("chunk: one sky light array per stored section", false);
                return;
            }
            DataLayer ground = new DataLayer(light.skyUpdates().get(0));
            DataLayer above = new DataLayer(light.skyUpdates().get(1));
            boolean groundLit = true;
            boolean aboveLit = true;
            for (int y = 0; y < 16; y += 1) {
                for (int z = 0; z < 16; z += 1) {
                    for (int x = 0; x < 16; x += 1) {
                        groundLit &= ground.get(x, y, z) == (y < 4 ? 0 : 15);
                        aboveLit &= above.get(x, y, z) == 15;
                    }
                }
            }
            check("chunk: sky light starts above the grass", groundLit);
            check("chunk: sky light is full above the ground section", aboveLit);
        }

        /** light_update 只带变了的段，形状和区块包里的光照一样。 */
        private void onLightUpdate(ClientboundLightUpdatePacket packet) {
            checkLightStructure("light", packet.lightData());
        }

        /** 两个掩码不重叠，有数据的段一段一个数组，都在 26 段里。 */
        private static void checkLightStructure(String scope, ClientboundLightUpdatePacketData light) {
            check(scope + ": light masks stay inside the light sections",
                    light.skyYMask().length() <= LIGHT_LAYERS && light.blockYMask().length() <= LIGHT_LAYERS
                            && light.emptySkyYMask().length() <= LIGHT_LAYERS
                            && light.emptyBlockYMask().length() <= LIGHT_LAYERS);
            check(scope + ": a light section is either stored or empty",
                    !light.skyYMask().intersects(light.emptySkyYMask())
                            && !light.blockYMask().intersects(light.emptyBlockYMask()));
            check(scope + ": one light array per stored section",
                    light.skyUpdates().size() == light.skyYMask().cardinality()
                            && light.blockUpdates().size() == light.blockYMask().cardinality());
        }

        private static BitSet bits(int... indexes) {
            BitSet set = new BitSet();
            for (int index : indexes) {
                set.set(index);
            }
            return set;
        }

        private void onBatchFinished(ClientboundChunkBatchFinishedPacket packet) {
            batchTotal += packet.batchSize();
            connection.send(new ServerboundChunkBatchReceivedPacket(20f));
            if (walks && !walked && spawnChunks.size() == expectedSpawnChunks.size()) {
                walked = true;
                // 一格 16 格超过“移动太快”的一包上限。先走 8 格，人已经进了目标区块。
                //
                // Sixteen blocks in one packet exceeds the moved-too-quickly limit.
                // Eight blocks already enters the target chunk.
                // 从真实落点往 +x 走 8 格，仍按超过一包上限前的官方路径进目标区块。
                // Walk 8 blocks along +x from the real landing position.
                double blockX = position.x + 8.0;
                position = new Vec3(blockX, position.y, position.z);
                connection.send(new ServerboundMovePlayerPacket.Pos(blockX, position.y, position.z, true, false));
                connection.send(ServerboundClientTickEndPacket.INSTANCE);
            }
        }

        private void onKeepAlive(ClientboundKeepAlivePacket packet) {
            connection.send(new ServerboundKeepAlivePacket(packet.getId()));
            keepAlives += 1;
        }

        private void onDisconnected(ClientboundDisconnectPacket packet) {
            disconnected = true;
            disconnectReason = packet.reason().getString();
            requiredPackDisconnect = packet.reason().getContents()
                    instanceof net.minecraft.network.chat.contents.TranslatableContents translation
                    && translation.getKey().equals("multiplayer.requiredTexturePrompt.disconnect");
        }

        /** 用动态代理实现监听器，只处理关心的方法，其余的包只做计数。 */
        @SuppressWarnings("unchecked")
        private <T> T listener(Class<T> type, Map<String, Consumer<Object>> handlers) {
            InvocationHandler invocation = (proxy, method, args) -> {
                if (method.getDeclaringClass() == Object.class) {
                    return method.getName().equals("toString")
                            ? "Probe listener"
                            : method.getName().equals("hashCode") ? System.identityHashCode(proxy) : proxy == args[0];
                }
                if (method.isDefault()) {
                    return InvocationHandler.invokeDefault(proxy, method, args);
                }
                switch (method.getName()) {
                    case "isAcceptingMessages":
                        return true;
                    case "onDisconnect":
                        return null;
                    default:
                        break;
                }
                if (type == ClientGamePacketListener.class) {
                    playPackets.merge(method.getName(), 1, Integer::sum);
                }
                Consumer<Object> handler = handlers.get(method.getName());
                if (handler != null) {
                    handler.accept(args[0]);
                }
                return null;
            };
            return (T) Proxy.newProxyInstance(type.getClassLoader(), new Class<?>[] {type}, invocation);
        }
    }

    /** 在内存里运行官方管线，并把它的字节通过真实的 TCP socket 收发。 */
    private static final class Bridge implements AutoCloseable {
        /** 官方管线上分帧之后、解压之前的位置，用来检查每个包的长度前缀。 */
        private static final String FRAME_PROBE = "frame_probe";

        final Connection connection = new Connection(PacketFlow.CLIENTBOUND);
        private final EmbeddedChannel channel;
        private final Socket socket;
        private final byte[] chunk = new byte[1 << 16];
        private int threshold;
        /** 解压前的帧里长度前缀不为零的个数，也就是真的压缩过的包。 */
        int compressedFrames;
        /** 解压前的帧里长度前缀为零的个数，小包就是原样发的。 */
        int rawFrames;
        /** 长度前缀不为零但小于阈值的帧。官方不会这样发，客户端也会拒绝。 */
        int belowThresholdFrames;
        // 收尾的 /stop 正常关服，socket 关闭不再记成失败。
        // The wrap-up /stop shuts the server down; a closing socket is not a failure.
        boolean shutdownExpected;

        Bridge(String host, int port) throws IOException {
            socket = new Socket(host, port);
            socket.setSoTimeout(READ_TIMEOUT_MILLIS);
            socket.setTcpNoDelay(true);
            channel = new EmbeddedChannel(new ChannelInitializer<Channel>() {
                @Override
                protected void initChannel(Channel created) {
                    ChannelPipeline pipeline = created.pipeline();
                    Connection.configureSerialization(pipeline, PacketFlow.CLIENTBOUND, false, null);
                    connection.configurePacketHandler(pipeline);
                }
            });
        }

        /** 官方管线关了这条连接。解码出错时走这条路。 */
        boolean channelClosed() {
            return !channel.isOpen();
        }

        /**
         * 和官方客户端收到登录压缩包之后做的一样，把管线切换到压缩帧。
         *
         * <p>切换完再把探针挂在解压前面：分帧之后、解压之前的帧体带着长度前缀，
         * 非零就说明服务端真的压了这一个包。
         */
        void enableCompression(int threshold) {
            this.threshold = threshold;
            connection.setupCompression(threshold, false);
            channel.pipeline().addBefore("decompress", FRAME_PROBE, new FrameProbe());
        }

        /** 看一眼还没解压的帧体，只读长度前缀，不动它的读指针。 */
        private final class FrameProbe extends ChannelInboundHandlerAdapter {
            @Override
            public void channelRead(ChannelHandlerContext context, Object message) {
                if (message instanceof ByteBuf frame && frame.isReadable()) {
                    int declared = VarInt.read(frame.duplicate());
                    if (declared == 0) {
                        rawFrames += 1;
                    } else {
                        compressedFrames += 1;
                        if (declared < threshold) {
                            belowThresholdFrames += 1;
                        }
                    }
                }
                context.fireChannelRead(message);
            }
        }

        /** 转发一轮：先发管线里排队的字节，再读一次 socket，读不到时最多等 READ_TIMEOUT_MILLIS。 */
        void pump() throws IOException {
            channel.runPendingTasks();
            flushOutbound();
            if (channelClosed()) {
                return;
            }
            try {
                int read = socket.getInputStream().read(chunk);
                if (read < 0) {
                    if (!shutdownExpected) {
                        check("connection: server kept the socket open", false);
                    }
                    connection.disconnect(Component.literal("the server closed the socket"));
                    return;
                }
                channel.writeInbound(Unpooled.copiedBuffer(chunk, 0, read));
            } catch (SocketTimeoutException ignored) {
                // 暂时没有数据可读。
            }
        }

        void pumpUntil(CountDownLatch finished, long timeoutMillis) throws IOException {
            long deadline = System.currentTimeMillis() + timeoutMillis;
            while (finished.getCount() > 0 && System.currentTimeMillis() < deadline && !channelClosed()) {
                pump();
            }
            flushOutbound();
            check("connection: finished before the deadline", finished.getCount() == 0);
        }

        void flushOutbound() throws IOException {
            ByteBuf outbound;
            while ((outbound = channel.readOutbound()) != null) {
                byte[] bytes = new byte[outbound.readableBytes()];
                outbound.readBytes(bytes);
                outbound.release();
                socket.getOutputStream().write(bytes);
            }
        }

        @Override
        public void close() throws IOException {
            socket.close();
            channel.finishAndReleaseAll();
        }
    }

    /**
     * 官方 26.3 各实体类型 `SynchedEntityData` 槽位序列化器表，用来逐项核对 `SetEntityData`。
     * 序列化器对不上时，原版客户端的 `SynchedEntityData.assignValue` 抛异常、断线。
     *
     * The official 26.3 `SynchedEntityData` serializer table of every entity type, used to
     * check every `SetEntityData` item. A mismatch makes the vanilla client's
     * `SynchedEntityData.assignValue` throw and disconnect.
     */
    private static final Map<EntityType<?>, EntityDataSerializer<?>[]> ENTITY_DATA_SCHEMAS = new HashMap<>();
    private static SchemaLevel schemaLevel;
    private static Field synchedItemsField;

    private static void initEntityDataSchema(RegistryAccess.Frozen registries) {
        try {
            synchedItemsField = SynchedEntityData.class.getDeclaredField("itemsById");
            synchedItemsField.setAccessible(true);
            schemaLevel = SchemaLevel.create(registries);
        } catch (Throwable error) {
            throw new IllegalStateException("failed to initialise official entity data schema", error);
        }
    }

    private static EntityDataSerializer<?>[] entityDataSchema(EntityType<?> type) {
        if (schemaLevel == null) {
            return null;
        }
        return ENTITY_DATA_SCHEMAS.computeIfAbsent(type, Probe::buildEntityDataSchema);
    }

    private static EntityDataSerializer<?>[] buildEntityDataSchema(EntityType<?> type) {
        try {
            net.minecraft.world.entity.Entity entity;
            if (type == EntityTypes.PLAYER) {
                entity = new net.minecraft.world.entity.player.Player(
                        schemaLevel, new GameProfile(UUID.randomUUID(), "Schema")) {
                    @Override
                    public GameType gameMode() {
                        return GameType.CREATIVE;
                    }
                };
            } else {
                entity = type.create(schemaLevel, net.minecraft.world.entity.EntitySpawnReason.LOAD);
            }
            if (entity == null) {
                return null;
            }
            SynchedEntityData.DataItem<?>[] items =
                    (SynchedEntityData.DataItem<?>[]) synchedItemsField.get(entity.getEntityData());
            EntityDataSerializer<?>[] serializers = new EntityDataSerializer<?>[items.length];
            for (int i = 0; i < items.length; i += 1) {
                if (items[i] != null) {
                    serializers[i] = items[i].getAccessor().serializer();
                }
            }
            return serializers;
        } catch (Throwable error) {
            System.out.println("PROBE note: could not build schema for "
                    + BuiltInRegistries.ENTITY_TYPE.getKey(type) + ": " + error);
            return null;
        }
    }

    /**
     * 只够 `EntityType.create` 建出各种实体的 `ServerLevel`：用 `Unsafe` 分配，不跑构造函数，
     * 只填实体构造时会读的字段；服务端也是分配出来的，只给世界数据、游戏规则和计分板。
     * 建出来的槽位表和 `EntityDataOracle.java`（完整的数据包资源）逐种相同。
     *
     * A `ServerLevel` just good enough for `EntityType.create` of every type: allocated
     * through `Unsafe` without running a constructor, with only the fields entity
     * constructors read; the server is allocated too and only answers world data, game
     * rules and the scoreboard. The tables it yields equal those of `EntityDataOracle.java`
     * (with the full data pack resources) for every type.
     */
    private static final class SchemaLevel extends net.minecraft.server.level.ServerLevel {
        private static final Unsafe UNSAFE = loadUnsafe();
        private net.minecraft.world.ticks.LevelTicks<Block> blockTicks;
        private net.minecraft.world.ticks.LevelTicks<net.minecraft.world.level.material.Fluid> fluidTicks;
        private net.minecraft.server.ServerScoreboard scoreboard;
        private net.minecraft.world.level.storage.LevelData levelData;

        private SchemaLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        /** 只回答世界数据和游戏规则的服务端。 / A server that only answers world data and game rules. */
        private static final class SchemaServer extends net.minecraft.server.dedicated.DedicatedServer {
            private net.minecraft.world.level.gamerules.GameRules rules;
            private net.minecraft.world.level.storage.WorldData worldData;

            private SchemaServer() {
                super(null, null, null, null, null, null, null, null, null, null);
            }

            @Override
            public net.minecraft.world.level.gamerules.GameRules getGameRules() {
                return rules;
            }

            @Override
            public net.minecraft.world.level.storage.WorldData getWorldData() {
                return worldData;
            }
        }

        static SchemaLevel create(RegistryAccess.Frozen registries) throws Exception {
            SchemaServer server = (SchemaServer) UNSAFE.allocateInstance(SchemaServer.class);
            server.rules = new net.minecraft.world.level.gamerules.GameRules(FeatureFlags.DEFAULT_FLAGS);
            server.worldData = new net.minecraft.world.level.storage.PrimaryLevelData(
                    new net.minecraft.world.level.LevelSettings("schema", GameType.CREATIVE,
                            net.minecraft.world.level.LevelSettings.DifficultySettings.DEFAULT, true,
                            net.minecraft.world.level.WorldDataConfiguration.DEFAULT),
                    net.minecraft.world.level.storage.PrimaryLevelData.SpecialWorldProperty.NONE,
                    com.mojang.serialization.Lifecycle.stable());
            SchemaLevel level = (SchemaLevel) UNSAFE.allocateInstance(SchemaLevel.class);
            level.blockTicks = new net.minecraft.world.ticks.LevelTicks<>(key -> true);
            level.fluidTicks = new net.minecraft.world.ticks.LevelTicks<>(key -> true);
            // 凋灵一类在构造时查队伍。 / Withers look up teams on creation.
            level.scoreboard = new net.minecraft.server.ServerScoreboard(server);
            // 村民构造时读游戏时间。 / Villagers read the game time on creation.
            level.levelData = server.worldData.overworldData();
            net.minecraft.server.level.ServerChunkCache chunkSource =
                    (net.minecraft.server.level.ServerChunkCache) UNSAFE.allocateInstance(
                            net.minecraft.server.level.ServerChunkCache.class);
            net.minecraft.server.level.ChunkMap chunkMap =
                    (net.minecraft.server.level.ChunkMap) UNSAFE.allocateInstance(
                            net.minecraft.server.level.ChunkMap.class);
            setField(net.minecraft.server.level.ChunkMap.class, chunkMap, "entityMap",
                    new Int2ObjectOpenHashMap<>());
            setField(net.minecraft.server.level.ServerChunkCache.class, chunkSource, "chunkMap", chunkMap);
            setField(Level.class, level, "neighborUpdater",
                    new net.minecraft.world.level.redstone.CollectingNeighborUpdater(level, 1_000_000));
            setField(Level.class, level, "random", net.minecraft.util.RandomSource.create(0L));
            setField(Level.class, level, "soundSeedGenerator",
                    net.minecraft.util.RandomSource.createThreadSafe());
            setField(Level.class, level, "dimensionTypeRegistration",
                    registries.lookupOrThrow(Registries.DIMENSION_TYPE)
                            .getOrThrow(BuiltinDimensionTypes.OVERWORLD));
            setField(Level.class, level, "dimension", Level.OVERWORLD);
            setField(Level.class, level, "registryAccess", registries);
            setField(Level.class, level, "palettedContainerFactory",
                    PalettedContainerFactory.create(registries));
            setField(Level.class, level, "damageSources",
                    new net.minecraft.world.damagesource.DamageSources(registries));
            setField(Level.class, level, "thread", Thread.currentThread());
            setField(net.minecraft.server.level.ServerLevel.class, level, "players", new ArrayList<>());
            setField(net.minecraft.server.level.ServerLevel.class, level, "server", server);
            setField(net.minecraft.server.level.ServerLevel.class, level, "chunkSource", chunkSource);
            setField(net.minecraft.server.level.ServerLevel.class, level, "environmentAttributes",
                    net.minecraft.world.attribute.EnvironmentAttributeSystem.builder()
                            .addStaticLayers(level).build());
            return level;
        }

        private static Unsafe loadUnsafe() {
            try {
                Field f = Unsafe.class.getDeclaredField("theUnsafe");
                f.setAccessible(true);
                return (Unsafe) f.get(null);
            } catch (ReflectiveOperationException error) {
                throw new IllegalStateException(error);
            }
        }

        private static void setField(Class<?> owner, Object target, String name, Object value)
                throws ReflectiveOperationException {
            Field f = owner.getDeclaredField(name);
            f.setAccessible(true);
            f.set(target, value);
        }

        @Override
        public int getSeaLevel() {
            return 63;
        }

        @Override
        public net.minecraft.server.ServerScoreboard getScoreboard() {
            return scoreboard;
        }

        @Override
        public net.minecraft.world.level.storage.LevelData getLevelData() {
            return levelData;
        }

        @Override
        public net.minecraft.world.Difficulty getDifficulty() {
            return net.minecraft.world.Difficulty.NORMAL;
        }

        @Override
        public BlockState getBlockState(BlockPos pos) {
            return Blocks.AIR.defaultBlockState();
        }

        @Override
        public net.minecraft.world.level.material.FluidState getFluidState(BlockPos pos) {
            return net.minecraft.world.level.material.Fluids.EMPTY.defaultFluidState();
        }

        @Override
        public net.minecraft.world.ticks.LevelTicks<Block> getBlockTicks() {
            return blockTicks;
        }

        @Override
        public net.minecraft.world.ticks.LevelTicks<net.minecraft.world.level.material.Fluid> getFluidTicks() {
            return fluidTicks;
        }
    }
}
