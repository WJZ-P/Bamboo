import com.google.gson.Gson;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.IdentityHashMap;
import java.util.LinkedHashMap;
import java.util.List;
import net.minecraft.SharedConstants;
import net.minecraft.commands.CommandSource;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.PlayerAdvancements;
import net.minecraft.server.ServerFunctionManager;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.server.players.PlayerList;
import net.minecraft.server.players.ServerOpList;
import net.minecraft.server.players.StoredUserList;
import net.minecraft.world.level.gamerules.GameRuleMap;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.validation.DirectoryValidator;
import net.minecraft.world.scores.ScoreHolder;

/**
 * 逐个选中参数里的包，在同一个假世界里按顺序跑一组命令；每条命令报告反馈和它写回的两个
 * 分数。命令里有按名字和内联写的谓词、战利品表，有函数，还有带函数奖励的进度。
 *
 * Select each pack named in the arguments in turn and run a list of commands in order in
 * one fake world, reporting each command's feedback and the two scores it stored. The
 * commands use predicates and loot tables by name and inline, functions, and an
 * advancement with a function reward.
 */
class PackCommandsOracle {
    public static void main(String[] args) throws Exception {
        var out = new PrintStream(new FileOutputStream(FileDescriptor.out), true, StandardCharsets.UTF_8);
        System.setOut(System.err);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var commands = new Gson().fromJson(args[1], String[].class);
        if (System.getenv("PACK_COMMANDS_DEBUG") != null) {
            ExecuteOracle.setStatic(SharedConstants.class, "IS_RUNNING_IN_IDE", true);
        }
        for (int i = 2; i < args.length; i++) {
            var repo = ServerPacksSource.createPackRepository(Path.of(args[0]), new DirectoryValidator(path -> false));
            repo.reload();
            var selection = List.of("vanilla", args[i]);
            repo.setSelected(selection);
            if (!List.copyOf(repo.getSelectedIds()).equals(selection)) throw new AssertionError(selection);
            var rows = new ArrayList<>();
            try (var resources = new MultiPackResourceManager(PackType.SERVER_DATA, repo.openAllSelected())) {
                var official = ExecuteOracle.Official.load(resources);
                // `/function` 和进度的函数奖励都经 `MinecraftServer.getFunctions()`。
                // `/function` and an advancement's function reward both go through
                // `MinecraftServer.getFunctions()`.
                ExecuteOracle.set(MinecraftServer.class, official.server, "functionManager",
                        new ServerFunctionManager(official.server, official.server.managers.getFunctionLibrary()));
                var scene = new ExecuteOracle.Scene(official, true);
                // 一份干净的 `PlayerAdvancements`，只填 `award` 会读写的字段；不读存档、不发包。
                // A clean `PlayerAdvancements` with just the fields `award` touches; it reads
                // no save and sends no packet.
                var state = ExecuteOracle.allocate(PlayerAdvancements.class);
                ExecuteOracle.set(PlayerAdvancements.class, state, "progress", new LinkedHashMap<>());
                ExecuteOracle.set(PlayerAdvancements.class, state, "visible", new HashSet<>());
                ExecuteOracle.set(PlayerAdvancements.class, state, "progressChanged", new HashSet<>());
                ExecuteOracle.set(PlayerAdvancements.class, state, "rootsToUpdate", new HashSet<>());
                ExecuteOracle.set(PlayerAdvancements.class, state, "activeTriggers", new IdentityHashMap<>());
                ExecuteOracle.set(PlayerAdvancements.class, state, "isFirstPacket", true);
                ExecuteOracle.set(PlayerAdvancements.class, state, "tree", official.server.getAdvancements().tree());
                ExecuteOracle.set(PlayerAdvancements.class, state, "player", scene.player);
                ExecuteOracle.set(ServerPlayer.class, scene.player, "advancements", state);
                // 完成进度的公告走玩家名单的广播，这里没有名单：直接改规则表把它关掉。
                // The completion announcement broadcasts through the player list, which does
                // not exist here: switch it off in the rule map directly.
                var rules = GameRules.class.getDeclaredField("rules");
                rules.setAccessible(true);
                ((GameRuleMap) rules.get(official.server.getGameRules())).set(GameRules.SHOW_ADVANCEMENT_MESSAGES, false);

                // 函数奖励的来源是 `ServerPlayer.createCommandSourceStack`，它要查管理员表：给一张空的。
                // A function reward's source is `ServerPlayer.createCommandSourceStack`, which
                // consults the operator list: give it an empty one.
                var ops = ExecuteOracle.allocate(ServerOpList.class);
                ExecuteOracle.set(StoredUserList.class, ops, "map", new HashMap<String, Object>());
                ExecuteOracle.set(PlayerList.class, official.server.getPlayerList(), "ops", ops);
                ExecuteOracle.set(PlayerList.class, official.server.getPlayerList(), "server", official.server);
                ExecuteOracle.set(ServerPlayer.class, scene.player, "commandSource", CommandSource.NULL);
                // 名单里只有这名玩家（Bamboo 的回放世界也只有它）：`@a`、`tellraw @a` 和
                // `execute as @a` 都能找到它。
                // The list holds just this player (as does Bamboo's replay world): `@a`,
                // `tellraw @a` and `execute as @a` all find it.
                ExecuteOracle.set(PlayerList.class, official.server.getPlayerList(), "players",
                        new ArrayList<ServerPlayer>(List.of(scene.player)));

                // 函数对拍的「过一刻」要 `tickRateManager` 和计划事件表；`/schedule` 也读后者。
                // The function oracle's tick needs `tickRateManager` and the scheduled event
                // queue; `/schedule` reads the latter too.
                ExecuteOracle.set(MinecraftServer.class, official.server, "tickRateManager",
                        new net.minecraft.server.ServerTickRateManager(official.server));
                ExecuteOracle.set(MinecraftServer.class, official.server, "scheduledEvents",
                        new net.minecraft.world.level.timers.TimerQueue<MinecraftServer>());
                // 函数阶段的来源 `createCommandSourceStack` 读 `effectiveRespawnData`：官方开服时
                // `updateEffectiveRespawnData` 从主世界数据抄过来。
                // The function phase's source `createCommandSourceStack` reads
                // `effectiveRespawnData`: vanilla's `updateEffectiveRespawnData` copies it from
                // the overworld data at start-up.
                ExecuteOracle.set(MinecraftServer.class, official.server, "effectiveRespawnData",
                        official.server.getWorldData().overworldData().getRespawnData());

                var owner = scene.source.withPermission(LevelBasedPermissionSet.OWNER);
                for (String command : commands) {
                    for (String holder : List.of("#success", "#result")) {
                        ExecuteOracle.perform(official, owner, "scoreboard players set " + holder + " result 19");
                    }
                    var feedback = new ArrayList<String>();
                    // 发给玩家的系统消息（函数里的 `tellraw` 等）也算反馈，和 Bamboo 的口径一样。
                    // System messages to players (a `tellraw` in a function and so on) count as
                    // feedback too, the same scope as Bamboo's.
                    ExecuteOracle.SilentListener.chat = feedback;
                    try {
                        if (command.equals("@tick")) {
                            // 官方 `tickChildren` 先 `functionManager.tick()`，再
                            // `ServerLevel.tickTime`：游戏时间加一、跑到期的计划事件。
                            // Vanilla `tickChildren` runs `functionManager.tick()` first, then
                            // `ServerLevel.tickTime`: game time plus one and the due events.
                            official.server.getFunctions().tick();
                            long time = ExecuteOracle.advanceGameTime(scene.level);
                            official.server.getScheduledEvents().tick(official.server, time);
                        } else {
                            ExecuteOracle.perform(official, owner.withSource(new ExecuteOracle.Recording(feedback)), command);
                        }
                    } finally {
                        ExecuteOracle.SilentListener.chat = null;
                    }
                    var observed = new ArrayList<Integer>();
                    for (String holder : List.of("#success", "#result")) {
                        ExecuteOracle.perform(official, owner,
                                "scoreboard players operation #read result = " + holder + " result");
                        observed.add(scene.board.getPlayerScoreInfo(ScoreHolder.forNameOnly("#read"),
                                scene.board.getObjective("result")).value());
                    }
                    rows.add(List.of(feedback, observed));
                }
            }
            out.println(new Gson().toJson(rows));
        }
    }
}
