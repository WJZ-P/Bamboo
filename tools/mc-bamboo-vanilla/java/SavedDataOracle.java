// 用官方 codec 读 Bamboo 写出的 saved data（游戏规则、世界边界、世界时钟、袭击表、
// 超平坦和若干噪声 world_gen_settings.dat），报告解码结果；读不动就非 0 退出。
// 只加载官方类、不启动服务端、不接受 EULA。
//
// Decode Bamboo's saved-data files (game rules, world border, world clocks,
// raids, a flat and several noise world_gen_settings.dat) with the official
// codecs and report the result; exit non-zero when a file cannot be decoded.
// No server, no EULA.

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.mojang.serialization.DataResult;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import net.minecraft.ChatFormatting;
import net.minecraft.network.chat.CommonComponents;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.Style;
import net.minecraft.network.chat.numbers.BlankFormat;
import net.minecraft.network.chat.numbers.FixedFormat;
import net.minecraft.network.chat.numbers.StyledFormat;
import net.minecraft.world.scores.DisplaySlot;
import net.minecraft.world.scores.Objective;
import net.minecraft.world.scores.PlayerTeam;
import net.minecraft.world.scores.Score;
import net.minecraft.world.scores.Scoreboard;
import net.minecraft.world.scores.ScoreboardSaveData;
import net.minecraft.world.scores.Team;
import net.minecraft.world.scores.TeamColor;
import net.minecraft.world.scores.criteria.ObjectiveCriteria;
import net.minecraft.SharedConstants;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtAccounter;
import net.minecraft.nbt.NbtIo;
import net.minecraft.nbt.NbtOps;
import net.minecraft.nbt.Tag;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.RegistryOps;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.bossevents.CustomBossEvent;
import net.minecraft.server.bossevents.CustomBossEvents;
import net.minecraft.world.BossEvent;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.RegistryLayer;
import net.minecraft.world.level.timers.FunctionCallback;
import net.minecraft.world.level.timers.FunctionTagCallback;
import net.minecraft.world.level.timers.TimerQueue;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterLists;
import net.minecraft.world.clock.ClockState;
import net.minecraft.world.clock.PackedClockStates;
import net.minecraft.world.level.border.WorldBorder;
import net.minecraft.world.level.gamerules.GameRule;
import net.minecraft.world.level.gamerules.GameRuleMap;
import net.minecraft.world.level.saveddata.WanderingTraderData;
import net.minecraft.world.level.saveddata.WeatherData;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.flat.FlatLevelGeneratorSettings;
import net.minecraft.world.level.levelgen.FlatLevelSource;
import net.minecraft.world.entity.raid.Raids;

public final class SavedDataOracle {
    private static JsonObject result0;

    private SavedDataOracle() {
    }

    /** 和 LightOracle 一样，只加载世界层注册表，不构造 ServerLevel。 */
    private static RegistryAccess.Frozen loadRegistries(CloseableResourceManager resources) {
        LayeredRegistryAccess<RegistryLayer> initial = RegistryLayer.createRegistryAccess();
        List<Registry.PendingTags<?>> staticTags =
                TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
        RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
        List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
        RegistryAccess.Frozen world = RegistryDataLoader
                .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES,
                        java.util.concurrent.ForkJoinPool.commonPool())
                .join();
        staticTags.forEach(Registry.PendingTags::apply);
        return initial.replaceFrom(RegistryLayer.WORLD, world).compositeAccess();
    }

    public static void main(String[] args) {
        PrintStream log = System.err;
        try {
            if (args.length > 0 && args[0].equals("scheduled")) {
                runScheduled(args, log);
            } else if (args.length > 0 && args[0].equals("custom_boss_events")) {
                runBossEvents(args, log);
            } else if (args.length > 0 && args[0].equals("weather")) {
                runWeather(args, log);
            } else if (args.length > 0 && args[0].equals("random_sequences")) {
                runRandomSequences(args, log);
            } else if (args.length > 0 && args[0].equals("scoreboard")) {
                runScoreboard(args, log);
            } else if (args.length > 0 && args[0].equals("tickets")) {
                runTickets(args, log);
            } else {
                run(args, log);
            }
        } catch (Exception error) {
            error.printStackTrace(log);
            System.exit(1);
        }
        System.exit(0);
    }

    /**
     * 用官方 `CustomBossEvents.TYPE.codec()` 双向对拍 `custom_boss_events.dat`：解码 Bamboo 写出的
     * 文件再编码写到第二个路径，再用官方 `CustomBossEvent.Packed` 拼两根栏（一根全缺省）经同一个
     * codec 编码写到第三个路径。
     *
     * Round-trip `custom_boss_events.dat` through the official `CustomBossEvents.TYPE.codec()`:
     * decode Bamboo's file and write the re-encoded data to the second path, then build two bars
     * from official `CustomBossEvent.Packed` records (one all defaults) and write them through
     * the same codec to the third path.
     */
    private static void runBossEvents(String[] args, PrintStream log) throws Exception {
        if (args.length < 4) {
            throw new IllegalArgumentException(
                    "usage: SavedDataOracle custom_boss_events <bamboo file> <re-encoded out> <official out>");
        }
        System.setOut(log);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        com.mojang.serialization.Codec<CustomBossEvents> codec = CustomBossEvents.TYPE.codec();
        CompoundTag root = NbtIo.readCompressed(Path.of(args[1]), NbtAccounter.unlimitedHeap());
        Tag data = root.get("data");
        if (data == null) {
            throw new IllegalStateException("custom_boss_events.dat has no data tag");
        }
        CustomBossEvents parsed = codec.parse(NbtOps.INSTANCE, data).getOrThrow();
        CompoundTag again = new CompoundTag();
        again.put("data", codec.encodeStart(NbtOps.INSTANCE, parsed).getOrThrow());
        NbtIo.writeCompressed(again, Path.of(args[2]));
        Map<Identifier, CustomBossEvent.Packed> packed = new java.util.LinkedHashMap<>();
        packed.put(Identifier.parse("minecraft:plain"), new CustomBossEvent.Packed(
                Component.literal("Plain"), false, 0, 100, BossEvent.BossBarColor.WHITE,
                BossEvent.BossBarOverlay.PROGRESS, false, false, false, java.util.Set.of()));
        packed.put(Identifier.parse("pack:siege"), new CustomBossEvent.Packed(
                Component.literal("Siege").withStyle(ChatFormatting.RED), true, 7, 20,
                BossEvent.BossBarColor.GREEN, BossEvent.BossBarOverlay.NOTCHED_20, true, true, true,
                java.util.Set.of(java.util.UUID.fromString("01234567-89ab-cdef-fedc-ba9876543210"))));
        Tag map = com.mojang.serialization.Codec.unboundedMap(Identifier.CODEC, CustomBossEvent.Packed.CODEC)
                .encodeStart(NbtOps.INSTANCE, packed).getOrThrow();
        CustomBossEvents official = codec.parse(NbtOps.INSTANCE, map).getOrThrow();
        CompoundTag out = new CompoundTag();
        out.put("data", codec.encodeStart(NbtOps.INSTANCE, official).getOrThrow());
        NbtIo.writeCompressed(out, Path.of(args[3]));
    }

    /**
     * 用官方 `RandomSequences.TYPE.codec()` 双向对拍 `random_sequences.dat`：解码 Bamboo 写出的
     * 文件再编码写到第二个路径；按给出的世界种子从读回的序列里每个名字取一个 `nextLong`，写到
     * 第四个路径；再拼一份官方的序列（取过数、改过默认、单独重设过）写到第三个路径。
     *
     * Round-trip `random_sequences.dat` through the official `RandomSequences.TYPE.codec()`:
     * decode Bamboo's file and write the re-encoded data to the second path; draw one
     * `nextLong` per given name from the loaded sequences with the given world seed and write
     * them to the fourth path; then build an official set (drawn from, new defaults, one reset)
     * and write it to the third path.
     */
    private static void runRandomSequences(String[] args, PrintStream log) throws Exception {
        if (args.length < 6) {
            throw new IllegalArgumentException(
                    "usage: SavedDataOracle random_sequences <bamboo file> <re-encoded out> <official out> <draws out> <world seed> [names...]");
        }
        System.setOut(log);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var codec = net.minecraft.world.RandomSequences.TYPE.codec();
        long seed = Long.parseLong(args[5]);
        CompoundTag root = NbtIo.readCompressed(Path.of(args[1]), NbtAccounter.unlimitedHeap());
        Tag data = root.get("data");
        if (data == null) {
            throw new IllegalStateException("random_sequences.dat has no data tag");
        }
        net.minecraft.world.RandomSequences parsed = codec.parse(NbtOps.INSTANCE, data).getOrThrow();
        CompoundTag again = new CompoundTag();
        again.put("data", codec.encodeStart(NbtOps.INSTANCE, parsed).getOrThrow());
        NbtIo.writeCompressed(again, Path.of(args[2]));
        StringBuilder draws = new StringBuilder();
        for (int i = 6; i < args.length; i++) {
            draws.append(parsed.get(Identifier.parse(args[i]), seed).nextLong()).append('\n');
        }
        java.nio.file.Files.writeString(Path.of(args[4]), draws.toString());
        var official = new net.minecraft.world.RandomSequences();
        var roll = official.get(Identifier.parse("minecraft:roll"), seed);
        roll.nextLong();
        roll.nextInt(20);
        official.setSeedDefaults(-17, false, true);
        official.get(Identifier.parse("pack:deck"), seed).nextLong();
        official.reset(Identifier.parse("minecraft:plain"), seed, 0, false, false);
        CompoundTag out = new CompoundTag();
        out.put("data", codec.encodeStart(NbtOps.INSTANCE, official).getOrThrow());
        NbtIo.writeCompressed(out, Path.of(args[3]));
    }

    /**
     * 用官方 `WeatherData.CODEC` 双向对拍 `weather.dat`：解码 Bamboo 写出的文件再编码写到第二个路径，
     * 再编码一份官方构造的天气写到第三个路径。
     *
     * Round-trip `weather.dat` through the official `WeatherData.CODEC`: decode Bamboo's file
     * and write the re-encoded data to the second path, then write an officially built one to
     * the third path.
     */
    private static void runWeather(String[] args, PrintStream log) throws Exception {
        if (args.length < 4) {
            throw new IllegalArgumentException(
                    "usage: SavedDataOracle weather <bamboo weather.dat> <re-encoded out> <official out>");
        }
        System.setOut(log);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        CompoundTag root = NbtIo.readCompressed(Path.of(args[1]), NbtAccounter.unlimitedHeap());
        Tag data = root.get("data");
        if (data == null) {
            throw new IllegalStateException("weather.dat has no data tag");
        }
        WeatherData parsed = WeatherData.CODEC.parse(NbtOps.INSTANCE, data).getOrThrow();
        CompoundTag again = new CompoundTag();
        again.put("data", WeatherData.CODEC.encodeStart(NbtOps.INSTANCE, parsed).getOrThrow());
        NbtIo.writeCompressed(again, Path.of(args[2]));
        WeatherData official = new WeatherData(0, 4321, 99, true, true);
        CompoundTag out = new CompoundTag();
        out.put("data", WeatherData.CODEC.encodeStart(NbtOps.INSTANCE, official).getOrThrow());
        NbtIo.writeCompressed(out, Path.of(args[3]));
    }

    /**
     * 用官方 `ScoreboardSaveData.Packed.CODEC` 双向对拍 `scoreboard.dat`：解码 Bamboo 写出的文件再
     * 重新编码写到第二个路径（Bamboo 比较它和原文件），再用官方记录类型拼一份非缺省值的计分板
     * 编码写到第三个路径，交给 Bamboo 读回。
     *
     * Round-trip `scoreboard.dat` through the official `ScoreboardSaveData.Packed.CODEC`:
     * decode Bamboo's file and write the re-encoded data to the second path (Bamboo compares
     * it with its own), then build a board full of non-default values from the official
     * records and write it to the third path for Bamboo to read back.
     */
    private static void runScoreboard(String[] args, PrintStream log) throws Exception {
        if (args.length < 4) {
            throw new IllegalArgumentException(
                    "usage: SavedDataOracle scoreboard <bamboo scoreboard.dat> <re-encoded out> <official out>");
        }
        System.setOut(log);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();

        CompoundTag root = NbtIo.readCompressed(Path.of(args[1]), NbtAccounter.unlimitedHeap());
        Tag data = root.get("data");
        if (data == null) {
            throw new IllegalStateException("scoreboard.dat has no data tag");
        }
        ScoreboardSaveData.Packed parsed =
                ScoreboardSaveData.Packed.CODEC.parse(NbtOps.INSTANCE, data).getOrThrow();
        CompoundTag again = new CompoundTag();
        again.put("data", ScoreboardSaveData.Packed.CODEC.encodeStart(NbtOps.INSTANCE, parsed).getOrThrow());
        NbtIo.writeCompressed(again, Path.of(args[2]));

        ScoreboardSaveData.Packed official = new ScoreboardSaveData.Packed(
                List.of(
                        new Objective.Packed("kills", ObjectiveCriteria.DUMMY, Component.literal("Kills"),
                                ObjectiveCriteria.RenderType.INTEGER, false, Optional.empty()),
                        new Objective.Packed("hp", ObjectiveCriteria.HEALTH,
                                Component.literal("HP").withStyle(ChatFormatting.RED),
                                ObjectiveCriteria.RenderType.HEARTS, true,
                                Optional.of(new StyledFormat(Style.EMPTY.withColor(ChatFormatting.YELLOW).withBold(true))))),
                List.of(
                        new Scoreboard.PackedScore("Kitten", "kills",
                                new Score.Packed(5, true, Optional.of(Component.literal("K")),
                                        Optional.of(BlankFormat.INSTANCE))),
                        new Scoreboard.PackedScore("Mochi", "hp",
                                new Score.Packed(0, false, Optional.empty(),
                                        Optional.of(new FixedFormat(Component.literal("x")))))),
                Map.of(DisplaySlot.SIDEBAR, "kills", DisplaySlot.TEAM_RED, "hp"),
                List.of(new PlayerTeam.Packed("red", Optional.of(Component.literal("Red Team")),
                        Optional.of(TeamColor.RED), false, true, Component.literal("[R] "), CommonComponents.EMPTY,
                        Team.Visibility.NEVER, Team.Visibility.HIDE_FOR_OWN_TEAM, Team.CollisionRule.PUSH_OTHER_TEAMS,
                        List.of("Kitten", "Mochi"))));
        CompoundTag out = new CompoundTag();
        out.put("data", ScoreboardSaveData.Packed.CODEC.encodeStart(NbtOps.INSTANCE, official).getOrThrow());
        NbtIo.writeCompressed(out, Path.of(args[3]));
    }

    /**
     * 用官方 `TimerQueue.CODEC` 双向对拍 Bamboo 的 `scheduled_events.dat`：先解码
     * Bamboo 写出的文件并报告每个事件，再编码一份官方文件交给 Bamboo 读回。
     *
     * Round-trip Bamboo's `scheduled_events.dat` through the official
     * `TimerQueue.CODEC`: decode Bamboo's file and report every event, then
     * encode an official file for Bamboo to read back.
     */
    private static void runScheduled(String[] args, PrintStream log) throws Exception {
        if (args.length < 3) {
            throw new IllegalArgumentException(
                    "usage: SavedDataOracle scheduled <bamboo scheduled_events.dat> <official out .dat>");
        }
        // 官方日志默认写 stdout，抢在日志框架初始化之前换掉，否则会混进 JSON。
        // Vanilla logging goes to stdout by default; redirect it before init so it
        // does not mix into the JSON report.
        System.setOut(log);
        FileOutputStream stdout = new FileOutputStream(FileDescriptor.out);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();

        // 官方解码 Bamboo 写出的文件，再重新编码，把每个事件逐字段报告。
        // Decode Bamboo's file with the official codec, re-encode and report every
        // event field by field.
        CompoundTag root = NbtIo.readCompressed(Path.of(args[1]), NbtAccounter.unlimitedHeap());
        Tag data = root.get("data");
        if (data == null) {
            throw new IllegalStateException("scheduled_events.dat has no data tag");
        }
        TimerQueue<MinecraftServer> parsed = TimerQueue.CODEC.parse(NbtOps.INSTANCE, data).getOrThrow();
        Tag reencoded = TimerQueue.CODEC.encodeStart(NbtOps.INSTANCE, parsed).getOrThrow();
        JsonArray events = new JsonArray();
        for (Tag raw : ((CompoundTag) reencoded).getListOrEmpty("events")) {
            CompoundTag event = (CompoundTag) raw;
            CompoundTag callback = event.getCompoundOrEmpty("callback");
            JsonObject one = new JsonObject();
            one.addProperty("trigger_time", event.getLongOr("trigger_time", 0));
            one.addProperty("id", event.getStringOr("id", ""));
            one.addProperty("type", callback.getStringOr("type", ""));
            one.addProperty("callback_id", callback.getStringOr("id", ""));
            events.add(one);
        }

        // 官方构造一个队列并编码写出，交给 Bamboo 的 from_tag 读回再写回。
        // Build an official queue and write it out for Bamboo's from_tag/to_tag.
        TimerQueue<MinecraftServer> official = new TimerQueue<>();
        official.schedule("pack:alpha", 20L, new FunctionCallback(Identifier.parse("pack:alpha")));
        official.schedule("#pack:beta", 10L, new FunctionTagCallback(Identifier.parse("pack:beta")));
        official.schedule("pack:gamma", 20L, new FunctionCallback(Identifier.parse("pack:gamma")));
        Tag officialData = TimerQueue.CODEC.encodeStart(NbtOps.INSTANCE, official).getOrThrow();
        CompoundTag outRoot = new CompoundTag();
        outRoot.put("data", officialData);
        NbtIo.writeCompressed(outRoot, Path.of(args[2]));

        JsonObject result = new JsonObject();
        result.add("events", events);
        try (Writer out = new OutputStreamWriter(stdout, StandardCharsets.UTF_8)) {
            out.write(result.toString());
            out.flush();
        }
    }

    private static void writeTickets(Path path, net.minecraft.world.level.TicketStorage storage)
            throws Exception {
        CompoundTag root = new CompoundTag();
        root.put("data", net.minecraft.world.level.TicketStorage.CODEC.encodeStart(NbtOps.INSTANCE, storage).getOrThrow());
        NbtIo.writeCompressed(root, path);
    }

    /**
     * 用官方 `TicketStorage.CODEC` 双向对拍 `chunk_tickets.dat`：解码 Bamboo 写出的文件、重新编码，
     * 报告每张票（排好序）；再让官方 `TicketStorage.updateChunkForced` 强制几个区块、编码写出一份
     * 给 Bamboo 读，空的 `TicketStorage` 也编码一份。票在官方列表里按 fastutil 哈希表的顺序排，
     * 另比混合票表的列表顺序、关服停用和重新激活。
     *
     * Round-trip `chunk_tickets.dat` through the official `TicketStorage.CODEC`: decode and
     * re-encode Bamboo's file and report every ticket (sorted); then have the official
     * `TicketStorage.updateChunkForced` force a few chunks and encode a file for Bamboo to
     * read, plus an empty `TicketStorage`. Vanilla lists tickets in fastutil hash-map order,
     * also check order, shutdown and reactivation for a mixed table.
     */
    private static void runTickets(String[] args, PrintStream log) throws Exception {
        if (args.length < 3) {
            throw new IllegalArgumentException(
                    "usage: SavedDataOracle tickets <bamboo chunk_tickets.dat> <official out .dat>");
        }
        System.setOut(log);
        FileOutputStream stdout = new FileOutputStream(FileDescriptor.out);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();

        CompoundTag root = NbtIo.readCompressed(Path.of(args[1]), NbtAccounter.unlimitedHeap());
        Tag data = root.get("data");
        if (data == null) {
            throw new IllegalStateException("chunk_tickets.dat has no data tag");
        }
        var parsed = net.minecraft.world.level.TicketStorage.CODEC.parse(NbtOps.INSTANCE, data).getOrThrow();
        CompoundTag reencoded = (CompoundTag) net.minecraft.world.level.TicketStorage.CODEC
                .encodeStart(NbtOps.INSTANCE, parsed).getOrThrow();
        List<String> tickets = new ArrayList<>();
        for (Tag raw : reencoded.getListOrEmpty("tickets")) {
            CompoundTag ticket = (CompoundTag) raw;
            int[] pos = ticket.getIntArray("chunk_pos").orElse(new int[2]);
            tickets.add(pos[0] + "," + pos[1] + "," + ticket.getIntOr("level", -1) + ","
                    + ticket.getStringOr("type", ""));
        }
        java.util.Collections.sort(tickets);
        // 读回后激活，官方 `getForceLoadedChunks` 认出的强制区块。
        // After activation, the forced chunks official `getForceLoadedChunks` recognises.
        parsed.activateAllDeactivatedTickets();
        List<String> forced = new ArrayList<>();
        for (long packed : parsed.getForceLoadedChunks()) {
            var pos = net.minecraft.world.level.ChunkPos.unpack(packed);
            forced.add(pos.x() + "," + pos.z());
        }
        java.util.Collections.sort(forced);

        var official = new net.minecraft.world.level.TicketStorage();
        for (int[] pos : new int[][] {{0, 0}, {-1, 0}, {5, -9}, {-123456, 654321}, {5, -9}}) {
            official.updateChunkForced(new net.minecraft.world.level.ChunkPos(pos[0], pos[1]), true);
        }
        official.updateChunkForced(new net.minecraft.world.level.ChunkPos(-1, 0), false);
        CompoundTag outRoot = new CompoundTag();
        outRoot.put("data", net.minecraft.world.level.TicketStorage.CODEC
                .encodeStart(NbtOps.INSTANCE, official).getOrThrow());
        NbtIo.writeCompressed(outRoot, Path.of(args[2]));
        var mixed = new net.minecraft.world.level.TicketStorage();
        for (int i = 0; i < 44; i++)
            mixed.updateChunkForced(new net.minecraft.world.level.ChunkPos(i * 17, -i), true);
        for (int i = 1; i < 35; i++)
            mixed.updateChunkForced(new net.minecraft.world.level.ChunkPos(i * 17, -i), false);
        mixed.addTicket(new net.minecraft.server.level.Ticket(net.minecraft.server.level.TicketType.ENDER_PEARL, 31),
                new net.minecraft.world.level.ChunkPos(-5, 1));
        for (int i = 0; i < 18; i++) {
            var portal = new net.minecraft.server.level.Ticket(net.minecraft.server.level.TicketType.PORTAL, 30);
            for (int tick = 0; tick < 17; tick++) portal.decreaseTicksLeft();
            mixed.addTicket(portal, new net.minecraft.world.level.ChunkPos(-i, i * 7));
        }
        mixed.addTicket(new net.minecraft.server.level.Ticket(net.minecraft.server.level.TicketType.PORTAL, 31),
                new net.minecraft.world.level.ChunkPos(0, 0));
        String base = args[2].substring(0, args[2].lastIndexOf('.'));
        writeTickets(Path.of(base + ".active"), mixed);
        var codec = net.minecraft.world.level.TicketStorage.CODEC;
        var reloaded = codec.parse(NbtOps.INSTANCE, codec.encodeStart(NbtOps.INSTANCE, mixed).getOrThrow()).getOrThrow();
        reloaded.activateAllDeactivatedTickets();
        writeTickets(Path.of(base + ".reload"), reloaded);
        mixed.deactivateTicketsOnClosing();
        writeTickets(Path.of(base + ".closing"), mixed);
        Tag empty = net.minecraft.world.level.TicketStorage.CODEC
                .encodeStart(NbtOps.INSTANCE, new net.minecraft.world.level.TicketStorage()).getOrThrow();

        JsonObject result = new JsonObject();
        JsonArray ticketArray = new JsonArray();
        tickets.forEach(ticketArray::add);
        result.add("tickets", ticketArray);
        JsonArray forcedArray = new JsonArray();
        forced.forEach(forcedArray::add);
        result.add("forced", forcedArray);
        result.addProperty("empty", empty.toString());
        try (Writer out = new OutputStreamWriter(stdout, StandardCharsets.UTF_8)) {
            out.write(result.toString());
            out.flush();
        }
    }

    private static void run(String[] args, PrintStream log) throws Exception {
        // 官方日志默认写 stdout，抢在日志框架初始化之前换掉，否则会混进 JSON。
        System.setOut(log);
        FileOutputStream stdout = new FileOutputStream(FileDescriptor.out);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
        repository.reload();
        repository.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected())) {
        RegistryAccess.Frozen registries = loadRegistries(resources);
        RegistryOps<Tag> ops = RegistryOps.create(NbtOps.INSTANCE, registries);
        if (args.length < 6) {
            throw new IllegalArgumentException("usage: SavedDataOracle <game_rules.dat> <world_border.dat> <world_clocks.dat> <raids.dat> <flat_world_gen_settings.dat> <wandering_trader.dat> [noise_world_gen_settings.dat ...]");
        }

        CompoundTag genRoot = NbtIo.readCompressed(Path.of(args[4]), NbtAccounter.unlimitedHeap());
        Tag genData = genRoot.get("data");
        if (genData == null) {
            throw new IllegalStateException("world_gen_settings.dat has no data tag");
        }
        // 官方 codec 必须能解出这份文件；主世界生成器要是 minecraft:flat。
        WorldGenSettings settings = WorldGenSettings.CODEC.parse(ops, genData).getOrThrow();
        var stem = settings.dimensions().get(net.minecraft.world.level.dimension.LevelStem.OVERWORLD);
        if (stem.isEmpty() || !(stem.get().generator() instanceof FlatLevelSource flat)) {
            throw new IllegalStateException("overworld generator is not minecraft:flat");
        }
        JsonObject gen = new JsonObject();
        JsonArray layers = new JsonArray();
        for (var info : flat.settings().getLayersInfo()) {
            Identifier id = BuiltInRegistries.BLOCK.getKey(info.getBlockState().getBlock());
            JsonObject layer = new JsonObject();
            layer.addProperty("block", id.toString());
            layer.addProperty("height", info.getHeight());
            layers.add(layer);
        }
        gen.add("layers", layers);
        gen.addProperty("biome", registries.lookupOrThrow(Registries.BIOME)
                .getKey(flat.settings().getBiome().value()).toString());
        result0 = gen;

        // 额外传入的每份 world_gen_settings.dat 都必须是官方 WorldGenSettings.CODEC
        // 能解析的 minecraft:noise 生成器；把解析出的形状报告给 Rust 侧逐项核对。
        // Every extra world_gen_settings.dat must be a minecraft:noise generator that
        // the official WorldGenSettings.CODEC accepts; report its decoded shape.
        JsonArray noiseGens = new JsonArray();
        for (int i = 7; i < args.length; i++) {
            CompoundTag noiseRoot = NbtIo.readCompressed(Path.of(args[i]), NbtAccounter.unlimitedHeap());
            Tag noiseData = noiseRoot.get("data");
            if (noiseData == null) {
                throw new IllegalStateException("noise world_gen_settings.dat has no data tag");
            }
            WorldGenSettings parsed = WorldGenSettings.CODEC.parse(ops, noiseData).getOrThrow();
            var noiseStem = parsed.dimensions().get(net.minecraft.world.level.dimension.LevelStem.OVERWORLD);
            if (noiseStem.isEmpty()) {
                throw new IllegalStateException("world_gen_settings.dat has no overworld stem");
            }
            JsonObject ng = new JsonObject();
            if (noiseStem.get().generator() instanceof NoiseBasedChunkGenerator noise) {
                boolean overworldPreset = noise.getBiomeSource() instanceof MultiNoiseBiomeSource mn
                        && mn.stable(MultiNoiseBiomeSourceParameterLists.OVERWORLD);
                ng.addProperty("generator", "minecraft:noise");
                ng.addProperty("settings", noise.generatorSettings().unwrapKey()
                        .map(k -> k.identifier().toString()).orElse(""));
                ng.addProperty("biome_source", overworldPreset ? "minecraft:multi_noise" : "other");
                ng.addProperty("preset", overworldPreset ? "minecraft:overworld" : "other");
            } else if (noiseStem.get().generator() instanceof FlatLevelSource) {
                // Bamboo 自己编的超平坦世界：主世界只报类型，三个 LevelStem 在下面逐项报。
                ng.addProperty("generator", "minecraft:flat");
                ng.addProperty("settings", "");
                ng.addProperty("biome_source", "");
                ng.addProperty("preset", "");
            } else {
                throw new IllegalStateException("world_gen_settings.dat overworld is neither noise nor flat");
            }
            // 每个 LevelStem 照官方 codec 解出来的形状：维度类型键、生成器、噪声设置、群系源。
            // Each LevelStem as the official codec decodes it.
            JsonArray stems = new JsonArray();
            for (var entry : parsed.dimensions().dimensions().entrySet()) {
                JsonObject stemJson = new JsonObject();
                stemJson.addProperty("key", entry.getKey().identifier().toString());
                stemJson.addProperty("type", entry.getValue().type().unwrapKey()
                        .map(k -> k.identifier().toString()).orElse(""));
                var generator = entry.getValue().generator();
                String genType;
                String genSettings = "";
                String source = "";
                if (generator instanceof NoiseBasedChunkGenerator stemNoise) {
                    genType = "minecraft:noise";
                    genSettings = stemNoise.generatorSettings().unwrapKey()
                            .map(k -> k.identifier().toString()).orElse("");
                    var biomeSource = stemNoise.getBiomeSource();
                    if (biomeSource instanceof MultiNoiseBiomeSource multi) {
                        source = multi.stable(MultiNoiseBiomeSourceParameterLists.OVERWORLD)
                                ? "minecraft:multi_noise/minecraft:overworld"
                                : multi.stable(MultiNoiseBiomeSourceParameterLists.NETHER)
                                        ? "minecraft:multi_noise/minecraft:nether"
                                        : "minecraft:multi_noise/other";
                    } else if (biomeSource instanceof net.minecraft.world.level.biome.TheEndBiomeSource) {
                        source = "minecraft:the_end";
                    } else {
                        source = "other";
                    }
                } else if (generator instanceof FlatLevelSource) {
                    genType = "minecraft:flat";
                } else {
                    genType = "other";
                }
                stemJson.addProperty("generator", genType);
                stemJson.addProperty("settings", genSettings);
                stemJson.addProperty("biome_source", source);
                stems.add(stemJson);
            }
            ng.add("stems", stems);
            ng.addProperty("seed", parsed.options().seed());
            ng.addProperty("generate_structures", parsed.options().generateStructures());
            ng.addProperty("bonus_chest", parsed.options().generateBonusChest());
            noiseGens.add(ng);
        }

        // wandering_trader.dat：官方 `WanderingTraderData.CODEC` 的两个可选字段。
        CompoundTag traderRoot = NbtIo.readCompressed(Path.of(args[5]), NbtAccounter.unlimitedHeap());
        Tag traderData = traderRoot.get("data");
        if (traderData == null) {
            throw new IllegalStateException("wandering_trader.dat has no data tag");
        }
        WanderingTraderData trader = WanderingTraderData.CODEC.parse(ops, traderData).getOrThrow();
        JsonObject traderJson = new JsonObject();
        traderJson.addProperty("spawn_delay", trader.spawnDelay());
        traderJson.addProperty("spawn_chance", trader.spawnChance());

        // weather.dat：官方 `WeatherData.CODEC` 的五个必填字段。
        // weather.dat: the five required fields of the official `WeatherData.CODEC`.
        CompoundTag weatherRoot = NbtIo.readCompressed(Path.of(args[6]), NbtAccounter.unlimitedHeap());
        Tag weatherData = weatherRoot.get("data");
        if (weatherData == null) {
            throw new IllegalStateException("weather.dat has no data tag");
        }
        WeatherData weather = WeatherData.CODEC.parse(ops, weatherData).getOrThrow();
        JsonObject weatherJson = new JsonObject();
        weatherJson.addProperty("clear_weather_time", weather.getClearWeatherTime());
        weatherJson.addProperty("rain_time", weather.getRainTime());
        weatherJson.addProperty("thunder_time", weather.getThunderTime());
        weatherJson.addProperty("raining", weather.isRaining());
        weatherJson.addProperty("thundering", weather.isThundering());

        CompoundTag gameRulesRoot = NbtIo.readCompressed(Path.of(args[0]), NbtAccounter.unlimitedHeap());
        Tag gameRulesData = gameRulesRoot.get("data");
        if (gameRulesData == null) {
            throw new IllegalStateException("game_rules.dat has no data tag");
        }
        DataResult<GameRuleMap> parsedRules = GameRuleMap.CODEC.parse(NbtOps.INSTANCE, gameRulesData);
        GameRuleMap rules = parsedRules.getOrThrow();

        CompoundTag borderRoot = NbtIo.readCompressed(Path.of(args[1]), NbtAccounter.unlimitedHeap());
        Tag borderData = borderRoot.get("data");
        if (borderData == null) {
            throw new IllegalStateException("world_border.dat has no data tag");
        }
        DataResult<WorldBorder.Settings> parsedBorder = WorldBorder.Settings.CODEC.parse(NbtOps.INSTANCE, borderData);
        WorldBorder.Settings border = parsedBorder.getOrThrow();

        // world_clocks.dat：PackedClockStates.CODEC 是注册名 → ClockState 的 map。
        // 用 RegistryOps 才能把 minecraft:overworld / minecraft:the_end 解成 Holder，
        // 这正是 ServerClockManager.TYPE 的 codec 在读档时用的 ops。
        // world_clocks.dat: PackedClockStates.CODEC maps registry names to
        // ClockState. RegistryOps is needed to resolve the WorldClock holders.
        CompoundTag clocksRoot = NbtIo.readCompressed(Path.of(args[2]), NbtAccounter.unlimitedHeap());
        Tag clocksData = clocksRoot.get("data");
        if (clocksData == null) {
            throw new IllegalStateException("world_clocks.dat has no data tag");
        }
        DataResult<PackedClockStates> parsedClocks = PackedClockStates.CODEC.parse(ops, clocksData);
        PackedClockStates clocks = parsedClocks.getOrThrow();
        JsonArray clocksArray = new JsonArray();
        for (var entry : clocks.clocks().entrySet()) {
            Identifier id = entry.getKey().unwrapKey()
                    .map(k -> k.identifier())
                    .orElseThrow(() -> new IllegalStateException("world clock has no registry key"));
            ClockState state = entry.getValue();
            JsonObject clock = new JsonObject();
            clock.addProperty("name", id.toString());
            clock.addProperty("total_ticks", state.totalTicks());
            clock.addProperty("partial_tick", state.partialTick());
            clock.addProperty("rate", state.rate());
            clock.addProperty("paused", state.paused());
            clocksArray.add(clock);
        }

        // raids.dat：先让官方 `Raids.CODEC` 解一遍（坏状态名等会让 getOrThrow 抛错），
        // 再从同一份 data 标签逐字段报告，Rust 侧按写出的示例逐项断言。
        // raids.dat: the official `Raids.CODEC` must parse it first (a bad status
        // name makes getOrThrow throw); then report every field from the data tag.
        CompoundTag raidsRoot = NbtIo.readCompressed(Path.of(args[3]), NbtAccounter.unlimitedHeap());
        Tag raidsData = raidsRoot.get("data");
        if (raidsData == null) {
            throw new IllegalStateException("raids.dat has no data tag");
        }
        Raids.CODEC.parse(NbtOps.INSTANCE, raidsData).getOrThrow();
        JsonObject raids = new JsonObject();
        raids.addProperty("next_id", ((CompoundTag) raidsData).getIntOr("next_id", 0));
        raids.addProperty("tick", ((CompoundTag) raidsData).getIntOr("tick", 0));
        JsonArray raidEntries = new JsonArray();
        for (Tag raw : ((CompoundTag) raidsData).getListOrEmpty("raids")) {
            CompoundTag entry = (CompoundTag) raw;
            JsonObject one = new JsonObject();
            one.addProperty("id", entry.getIntOr("id", 0));
            one.addProperty("started", entry.getBooleanOr("started", false));
            one.addProperty("active", entry.getBooleanOr("active", false));
            one.addProperty("ticks_active", entry.getLongOr("ticks_active", 0));
            one.addProperty("raid_omen_level", entry.getIntOr("raid_omen_level", 0));
            one.addProperty("groups_spawned", entry.getIntOr("groups_spawned", 0));
            one.addProperty("cooldown_ticks", entry.getIntOr("cooldown_ticks", 0));
            one.addProperty("post_raid_ticks", entry.getIntOr("post_raid_ticks", 0));
            one.addProperty("total_health", entry.getFloatOr("total_health", 0));
            one.addProperty("group_count", entry.getIntOr("group_count", 0));
            one.addProperty("status", entry.getStringOr("status", ""));
            JsonArray center = new JsonArray();
            for (int coordinate : entry.getIntArray("center").orElse(new int[0])) {
                center.add(coordinate);
            }
            one.add("center", center);
            JsonArray heroes = new JsonArray();
            for (Tag hero : entry.getListOrEmpty("heroes_of_the_village")) {
                heroes.add(net.minecraft.core.UUIDUtil.uuidFromIntArray(
                        ((net.minecraft.nbt.IntArrayTag) hero).getAsIntArray()).toString());
            }
            one.add("heroes", heroes);
            raidEntries.add(one);
        }
        raids.add("entries", raidEntries);

        JsonObject result = new JsonObject();
        result.add("raids", raids);
        JsonArray rulesArray = new JsonArray();
        for (GameRule<?> rule : rules.keySet()) {
            Identifier id = BuiltInRegistries.GAME_RULE.getKey(rule);
            Object value = rules.get(rule);
            JsonObject entry = new JsonObject();
            entry.addProperty("name", id == null ? "" : id.toString());
            if (value instanceof Boolean b) {
                entry.addProperty("type", "bool");
                entry.addProperty("value", b);
            } else if (value instanceof Integer i) {
                entry.addProperty("type", "int");
                entry.addProperty("value", i);
            }
            rulesArray.add(entry);
        }
        result.add("game_rules", rulesArray);

        JsonObject b = new JsonObject();
        b.addProperty("center_x", border.centerX());
        b.addProperty("center_z", border.centerZ());
        b.addProperty("damage_per_block", border.damagePerBlock());
        b.addProperty("safe_zone", border.safeZone());
        b.addProperty("warning_blocks", border.warningBlocks());
        b.addProperty("warning_time", border.warningTime());
        b.addProperty("size", border.size());
        b.addProperty("lerp_time", border.lerpTime());
        b.addProperty("lerp_target", border.lerpTarget());
        result.add("world_border", b);
        result.add("world_clocks", clocksArray);
        result.add("world_gen_settings", result0);
        result.add("noise_generators", noiseGens);
        result.add("wandering_trader", traderJson);
        result.add("weather", weatherJson);

        try (Writer out = new OutputStreamWriter(stdout, StandardCharsets.UTF_8)) {
            out.write(result.toString());
            out.flush();
        }
        }
    }
}
