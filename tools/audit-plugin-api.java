import java.lang.classfile.Attributes;
import java.lang.classfile.ClassFile;
import java.lang.classfile.ClassModel;
import java.lang.reflect.AccessFlag;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.MessageDigest;
import java.util.HashSet;
import java.util.HexFormat;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.jar.JarFile;
import java.util.regex.Pattern;

/**
 * JDK 25: java tools/audit-plugin-api.java spigot-api.jar paper-api.jar
 * Read declaration metadata only. No API class is loaded and no server is started.
 * Run cargo doc --locked --no-deps -p bamboo-plugin first, from the repository root.
 */
class PluginApiAudit {
    private static final String EVENT = "org/bukkit/event/Event";
    private static final Set<String> TYPES = Set.of(
        "org/bukkit/World", "org/bukkit/entity/Player", "org/bukkit/entity/Entity",
        "org/bukkit/entity/LivingEntity", "org/bukkit/entity/Mob", "org/bukkit/entity/Zombie",
        "org/bukkit/inventory/EntityEquipment", "org/bukkit/inventory/meta/ItemMeta",
        "org/bukkit/attribute/AttributeInstance", "org/bukkit/plugin/ServicesManager",
        "com/destroystokyo/paper/entity/Pathfinder", "com/destroystokyo/paper/entity/ai/MobGoals"
    );

    static boolean isEvent(ClassModel type, Map<String, ClassModel> classes) {
        while (type != null && type.superclass().isPresent()) {
            String name = type.superclass().orElseThrow().asInternalName();
            if (name.equals(EVENT)) return true;
            type = classes.get(name);
        }
        return false;
    }

    static void javaApi(Path path) throws Exception {
        byte[] digest = MessageDigest.getInstance("SHA-256").digest(Files.readAllBytes(path));
        System.out.println(path + " sha256=" + HexFormat.of().formatHex(digest));
        Map<String, ClassModel> classes = new TreeMap<>();
        var parser = ClassFile.of();
        try (var jar = new JarFile(path.toFile())) {
            for (var file : jar.stream().filter(e -> e.getName().endsWith(".class")).toList()) {
                String name = file.getName();
                if (!name.startsWith("org/bukkit/") && !name.startsWith("org/spigotmc/")
                    && !name.startsWith("io/papermc/paper/") && !name.startsWith("com/destroystokyo/paper/")) continue;
                try (var input = jar.getInputStream(file)) {
                    var type = parser.parse(input.readAllBytes());
                    classes.put(type.thisClass().asInternalName(), type);
                }
            }
        }
        if (!classes.containsKey(EVENT)) throw new IllegalArgumentException("Missing Bukkit Event");
        int events = 0, signatures = 0, names = 0, bukkitNames = 0;
        for (var entry : classes.entrySet()) {
            var type = entry.getValue();
            var flags = type.flags();
            if (!flags.has(AccessFlag.PUBLIC) || flags.has(AccessFlag.SYNTHETIC)
                || flags.has(AccessFlag.ANNOTATION) || type.findAttribute(Attributes.deprecated()).isPresent()) continue;
            boolean event = isEvent(type, classes);
            if (event && !flags.has(AccessFlag.ABSTRACT)) events++;
            Set<String> methods = new java.util.TreeSet<>();
            for (var method : type.methods()) {
                var access = method.flags();
                String name = method.methodName().stringValue();
                if (!access.has(AccessFlag.PUBLIC) || access.has(AccessFlag.SYNTHETIC)
                    || access.has(AccessFlag.BRIDGE) || name.startsWith("<")
                    || method.findAttribute(Attributes.deprecated()).isPresent()) continue;
                if (flags.has(AccessFlag.ENUM) && (name.equals("valueOf") || name.equals("values"))) continue;
                if ((event || entry.getKey().equals(EVENT)) &&
                    (name.equals("getHandlers") || name.equals("getHandlerList"))) continue;
                signatures++;
                methods.add(name);
            }
            names += methods.size();
            if (entry.getKey().startsWith("org/bukkit/")) bukkitNames += methods.size();
            if (TYPES.contains(entry.getKey())) System.out.printf("  %s %d: %s%n",
                entry.getKey(), methods.size(), String.join(", ", methods));
        }
        System.out.printf("  signatures=%d names=%d (org.bukkit=%d) concrete-events=%d%n",
            signatures, names, bukkitNames, events);
    }

    static void bamboo() throws Exception {
        var root = Path.of("target/doc/bamboo_plugin");
        var section = Pattern.compile("<section id=\"(?:ty)?method\\.(\\w+)\"[^>]*>(.*?)</h4>", Pattern.DOTALL);
        int total = 0;
        try (var pages = Files.list(root)) {
            for (var page : pages.sorted().toList()) {
                String file = page.getFileName().toString();
                if (!file.matches("(struct|trait|enum)\\.\\w+\\.html")) continue;
                // Stop before generated trait implementations and skip external re-exports.
                String body = Files.readString(page).split("id=\"(?:trait|synthetic)-implementations\"", 2)[0];
                var matches = section.matcher(body);
                Set<String> names = new HashSet<>();
                while (matches.find()) {
                    if (matches.group(2).contains("/src/bamboo_plugin/")) names.add(matches.group(1));
                }
                if (!names.isEmpty()) System.out.printf("  %s %d%n", file, names.size());
                total += names.size();
            }
        }
        if (total == 0) throw new IllegalStateException("Check rustdoc HTML format");
        String abi = Files.readString(Path.of("crates/mc-bamboo-plugin-abi/src/contract.rs"));
        String table = abi.split("HostTable \\{", 2)[1].split("}", 2)[0];
        long functions = Pattern.compile(": Option<\\w+Fn>").matcher(table).results().count();
        long events = Pattern.compile("header: EventHeader,").matcher(abi).results().count();
        System.out.printf("Bamboo: SDK names=%d host-table=%d event-records=%d%n", total, functions, events);
    }

    public static void main(String[] args) throws Exception {
        if (args.length != 2) throw new IllegalArgumentException("Expected spigot-api.jar paper-api.jar");
        bamboo();
        for (String jar : args) javaApi(Path.of(jar));
    }
}
