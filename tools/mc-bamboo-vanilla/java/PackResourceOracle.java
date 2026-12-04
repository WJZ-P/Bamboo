import com.google.gson.Gson;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.List;
import java.util.TreeMap;
import net.minecraft.SharedConstants;
import net.minecraft.resources.Identifier;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.server.packs.resources.Resource;
import net.minecraft.world.level.validation.DirectoryValidator;

/** 输出同次选包的普通资源赢家和标签的完整栈。 Emit winners and tag stacks from one selection. */
class PackResourceOracle {
    private static final Gson JSON = new Gson();
    private static final PrintStream OUT = new PrintStream(
            new FileOutputStream(FileDescriptor.out), true, StandardCharsets.UTF_8);

    public static void main(String[] args) throws Exception {
        System.setOut(System.err);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var repository = ServerPacksSource.createPackRepository(
                Path.of(args[0]), new DirectoryValidator(path -> false));
        var selection = Arrays.asList(args).subList(1, args.length);
        repository.reload();
        repository.setSelected(selection);
        if (!List.copyOf(repository.getSelectedIds()).equals(selection)) {
            throw new IllegalStateException("selection: " + repository.getSelectedIds());
        }
        try (var manager = new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected())) {
            for (String directory : List.of("recipe", "advancement", "loot_table", "predicate",
                    "item_modifier", "context_int_provider", "context_float_provider", "slot_source")) {
                var winners = manager.listResources(directory, id -> id.getPath().endsWith(".json"));
                for (var entry : new TreeMap<>(winners).entrySet()) {
                    emit(entry.getKey(), entry.getValue());
                }
            }
            var stacks = manager.listResourceStacks("tags", id -> id.getPath().endsWith(".json"));
            for (var entry : new TreeMap<>(stacks).entrySet()) {
                for (var resource : entry.getValue()) {
                    emit(entry.getKey(), resource);
                }
            }
        }
    }

    private static void emit(Identifier key, Resource resource) throws Exception {
        try (var reader = resource.openAsReader()) {
            OUT.println(JSON.toJson(List.of(key.toString(), resource.sourcePackId(),
                    String.join("", reader.lines().map(String::trim).toList()))));
        }
    }
}
