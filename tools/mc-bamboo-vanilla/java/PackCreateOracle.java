import com.google.gson.Gson;
import com.mojang.brigadier.exceptions.CommandSyntaxException;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.PrintStream;
import java.lang.reflect.InvocationTargetException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import net.minecraft.SharedConstants;
import net.minecraft.commands.CommandSource;
import net.minecraft.commands.CommandSourceStack;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.contents.TranslatableContents;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.world.scores.ScoreHolder;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.commands.DataPackCommand;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.level.storage.LevelResource;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.validation.DirectoryValidator;

/** 对照建包的结果和发现前后的仓库状态。 Compare creation outcomes and subsequent discovery. */
class PackCreateOracle {
    public static void main(String[] args) throws Exception {
        var out = new PrintStream(new FileOutputStream(FileDescriptor.out), true, StandardCharsets.UTF_8);
        System.setOut(System.err);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        try (var storage = LevelStorageSource.createDefault(Path.of(args[0])).createAccess("world")) {
            var folder = storage.getLevelPath(LevelResource.DATAPACK_DIR);
            var repo = ServerPacksSource.createPackRepository(folder, new DirectoryValidator(path -> false));
            repo.reload();
            var initial = List.of("vanilla", args[1]);
            repo.setSelected(initial);
            if (!List.copyOf(repo.getSelectedIds()).equals(initial)) throw new AssertionError(initial);

            var server = ExecuteOracle.allocate(DedicatedServer.class);
            ExecuteOracle.set(MinecraftServer.class, server, "storageSource", storage);
            var source = ExecuteOracle.allocate(CommandSourceStack.class);
            ExecuteOracle.set(CommandSourceStack.class, source, "server", server);
            ExecuteOracle.set(CommandSourceStack.class, source, "source", CommandSource.NULL);
            var create = DataPackCommand.class.getDeclaredMethod("createPack", CommandSourceStack.class,
                    String.class, Component.class);
            create.setAccessible(true);
            var outcomes = new ArrayList<String>();
            for (String name : Arrays.copyOfRange(args, 3, args.length)) {
                try {
                    int result = (int) create.invoke(null, source, name, Component.literal("Test\u2028包"));
                    if (result != 1) throw new AssertionError(result);
                    outcomes.add("created");
                } catch (InvocationTargetException err) {
                    if (!(err.getCause() instanceof CommandSyntaxException syntax)) throw err;
                    var text = (Component) syntax.getRawMessage();
                    outcomes.add(((TranslatableContents) text.getContents()).getKey());
                }
            }

            var target = "file/new_pack";
            var discovery = new ArrayList<Boolean>();
            discovery.add(repo.getPack(target) != null);
            repo.reload();
            discovery.add(repo.getPack(target) != null);
            discovery.add(repo.getSelectedIds().contains(target));
            repo.setSelected(List.of("vanilla", args[1], target));
            var selected = List.copyOf(repo.getSelectedIds());
            var rows = new ArrayList<>();
            try (var resources = new MultiPackResourceManager(PackType.SERVER_DATA, repo.openAllSelected())) {
                var official = ExecuteOracle.Official.load(resources);
                ExecuteOracle.set(MinecraftServer.class, official.server, "storageSource", storage);
                var scene = new ExecuteOracle.Scene(official, false);
                var owner = scene.source.withPermission(LevelBasedPermissionSet.OWNER);
                for (String command : new Gson().fromJson(args[2], String[].class)) {
                    for (String holder : List.of("#success", "#result")) {
                        ExecuteOracle.perform(official, owner, "scoreboard players set " + holder + " result 19");
                    }
                    var feedback = new ArrayList<String>();
                    ExecuteOracle.perform(official, owner.withSource(new ExecuteOracle.Recording(feedback)), command);
                    var observed = new ArrayList<Integer>();
                    for (String holder : List.of("#success", "#result")) {
                        ExecuteOracle.perform(official, owner, "scoreboard players operation #read result = " + holder + " result");
                        observed.add(scene.board.getPlayerScoreInfo(ScoreHolder.forNameOnly("#read"),
                                scene.board.getObjective("result")).value());
                    }
                    rows.add(List.of(feedback, observed));
                }
            }
            out.println(new Gson().toJson(List.of(outcomes, discovery, selected, rows)));
        }
    }
}
