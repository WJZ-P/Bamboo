import com.google.gson.Gson;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.LinkedHashMap;
import java.util.List;
import net.minecraft.SharedConstants;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.world.level.validation.DirectoryValidator;

/** 读取新一代服务端注册表冻结后的标签。 Read server tags from the newly frozen registries. */
class PackRegistryOracle {
    public static void main(String[] args) throws Exception {
        var out = new PrintStream(new FileOutputStream(FileDescriptor.out), true, StandardCharsets.UTF_8);
        System.setOut(System.err);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var repo = ServerPacksSource.createPackRepository(Path.of(args[0]), new DirectoryValidator(path -> false));
        repo.reload();
        var selection = List.of("vanilla", args[1]);
        repo.setSelected(selection);
        if (!List.copyOf(repo.getSelectedIds()).equals(selection)) throw new AssertionError(selection);
        try (var resources = new MultiPackResourceManager(PackType.SERVER_DATA, repo.openAllSelected())) {
            ExecuteOracle.Official world;
            try {
                world = ExecuteOracle.Official.load(resources);
            } catch (Exception error) {
                Throwable cause = error;
                while (cause.getCause() != null) cause = cause.getCause();
                System.err.println("registry load failed: " + cause);
                out.println("null");
                return;
            }
            var bindings = new LinkedHashMap<String, List<String>>();
            for (int i = 2; i < args.length; i++) {
                var key = ResourceKey.createRegistryKey(Identifier.withDefaultNamespace(args[i]));
                var registry = world.registries.lookupOrThrow(key);
                registry.getTags().filter(set -> set.key().location().getNamespace().equals("test"))
                    .forEach(set -> bindings.put(key.identifier().getPath() + "/" + set.key().location(),
                            set.stream().map(holder -> holder.unwrapKey().orElseThrow().identifier().toString()).toList()));
            }
            out.println(new Gson().toJson(bindings));
        }
    }
}
