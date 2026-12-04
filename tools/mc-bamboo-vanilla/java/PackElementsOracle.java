import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.List;
import net.minecraft.SharedConstants;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.world.level.validation.DirectoryValidator;

/**
 * 逐个选中参数里的包，报告候选是被接受还是作废；接受时列出六张可重载的战利品族注册表和
 * 函数库里 `test` 命名空间的名字。
 *
 * Select each pack named in the arguments in turn and report whether the candidate is
 * accepted or voided; for an accepted one, list the names of the `test` namespace in the
 * six reloadable loot family registries and in the function library.
 */
class PackElementsOracle {
    private static final String[] REGISTRIES = {
        "loot_table", "predicate", "item_modifier", "context_int_provider", "context_float_provider", "slot_source"
    };

    public static void main(String[] args) throws Exception {
        var out = new PrintStream(new FileOutputStream(FileDescriptor.out), true, StandardCharsets.UTF_8);
        System.setOut(System.err);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        for (int i = 1; i < args.length; i++) {
            var repo = ServerPacksSource.createPackRepository(Path.of(args[0]), new DirectoryValidator(path -> false));
            repo.reload();
            var selection = List.of("vanilla", args[i]);
            repo.setSelected(selection);
            if (!List.copyOf(repo.getSelectedIds()).equals(selection)) throw new AssertionError(selection);
            var line = new JsonObject();
            line.addProperty("pack", args[i]);
            try (var resources = new MultiPackResourceManager(PackType.SERVER_DATA, repo.openAllSelected())) {
                ExecuteOracle.Official world;
                try {
                    world = ExecuteOracle.Official.load(resources);
                } catch (Exception error) {
                    Throwable cause = error;
                    while (cause.getCause() != null) cause = cause.getCause();
                    line.addProperty("rejected", String.valueOf(cause));
                    out.println(line);
                    continue;
                }
                var elements = new JsonObject();
                for (String name : REGISTRIES) {
                    var key = ResourceKey.createRegistryKey(Identifier.withDefaultNamespace(name));
                    var names = new JsonArray();
                    world.registries.lookupOrThrow(key).keySet().stream()
                            .filter(id -> id.getNamespace().equals("test"))
                            .map(Identifier::toString)
                            .sorted()
                            .forEach(names::add);
                    elements.add(name, names);
                }
                line.add("elements", elements);
                var functions = new JsonArray();
                world.server.managers.getFunctionLibrary().getFunctions().keySet().stream()
                        .filter(id -> id.getNamespace().equals("test"))
                        .map(Identifier::toString)
                        .sorted()
                        .forEach(functions::add);
                line.add("functions", functions);
            }
            out.println(line);
        }
    }
}
