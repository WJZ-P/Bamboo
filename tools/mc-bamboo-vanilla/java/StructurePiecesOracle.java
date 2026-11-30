import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.TreeMap;
import java.util.stream.Collectors;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.IntArrayTag;
import net.minecraft.nbt.ListTag;
import net.minecraft.nbt.Tag;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.util.Mth;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.block.Rotation;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.structure.BoundingBox;
import net.minecraft.world.level.levelgen.structure.StructurePiece;
import net.minecraft.world.level.levelgen.structure.pieces.StructurePieceSerializationContext;
import net.minecraft.world.level.levelgen.structure.pieces.StructurePiecesBuilder;
import net.minecraft.world.level.levelgen.structure.structures.MineshaftPieces;
import net.minecraft.world.level.levelgen.structure.structures.MineshaftStructure;
import net.minecraft.world.level.levelgen.structure.structures.OceanMonumentPieces;
import net.minecraft.world.level.levelgen.structure.structures.StrongholdPieces;
import net.minecraft.world.level.levelgen.structure.structures.WoodlandMansionPieces;
import net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplateManager;
import net.minecraft.world.level.storage.LevelStorageSource;

/**
 * 用官方 26.3 的结构件类直接对拍多件式结构的「结构件列表」布局
 * （当前覆盖废弃矿井、要塞、海底神殿三种）。
 *
 * <p>不启动服务端、不读存档、不接受 EULA、不加载 worldgen 注册表：只需要
 * {@code Bootstrap.bootStrap()} 让 {@code BuiltInRegistries.STRUCTURE_PIECE} 就绪。
 * 每条查询自己用 {@code setLargeFeatureSeed(seed, cx, cz)} 播一个 WorldgenRandom，
 * 再照各 {@code Structure.findGenerationPoint} / {@code generatePieces} 的编排
 * 调用官方结构件类，最后用 {@code createTag} 把每个结构件按统一格式 dump 出来。
 * 两边的随机源、结构件类型、包围盒、朝向、genDepth 和子类参数逐项比较。
 *
 * <p>queries.txt 每行 "{@code kind seed cx cz arg}"，kind 见下，arg 是喂给布局的
 * 外部输入（恶地的 surfaceHeight；其余为 0）。输出每个查询一段：{@code Q} 头带
 * 结构件数，随后若干 {@code P} 行。
 *
 * <p>Compare the piece-list layout of code-built multi-piece structures (currently
 * mineshaft, stronghold, ocean monument) against vanilla 26.3, calling the official
 * piece classes directly. No server,
 * save, EULA or worldgen registry load; only {@code Bootstrap.bootStrap()}. Each
 * query seeds its own WorldgenRandom via {@code setLargeFeatureSeed} and mirrors
 * the {@code findGenerationPoint} / {@code generatePieces} orchestration. Pieces
 * are dumped via {@code createTag} in one canonical format.
 *
 * <p>Usage: StructurePiecesOracle &lt;queries.txt&gt;
 */
public final class StructurePiecesOracle {
    private static final int SEA_LEVEL = 63;
    private static final int MIN_Y = -64;
    // 和 Rust 侧一致的重试安全上限；正常种子远在此之前命中传送门房间。
    // Retry safety cap matching the Rust side; normal seeds hit the portal room well before it.
    private static final int MAX_TRIES = 128;

    // createTag 里由基类写的四个键，不进 extras。
    // Four base keys written by StructurePiece.createTag; excluded from extras.
    private static final java.util.Set<String> BASE_KEYS =
            java.util.Set.of("id", "BB", "O", "GD");

    private static final StructurePieceSerializationContext CTX =
            new StructurePieceSerializationContext(null, null, null);

    // 林地府邸的 WoodlandMansionPiece 需要一个 StructureTemplateManager 来算包围盒。
    // 官方服务端就是从 vanilla pack 的 data/minecraft/structure/**.nbt 加载模板，这里用
    // 同一套 ServerPacksSource + MultiPackResourceManager 构造，模板尺寸与导出 blob 一致。
    // WoodlandMansionPiece needs a StructureTemplateManager for its bounding box. Vanilla
    // loads templates from the vanilla pack's data/minecraft/structure/**.nbt; we build the
    // same manager so template sizes match the exported blob.
    private static StructureTemplateManager templateManager;

    private static StructureTemplateManager templateManager() {
        if (templateManager == null) {
            try {
                PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
                repository.reload();
                repository.setSelected(List.of("vanilla"));
                MultiPackResourceManager resources =
                        new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected());
                Path temp = Files.createTempDirectory("bamboo-mansion");
                LevelStorageSource.LevelStorageAccess storage =
                        LevelStorageSource.createDefault(temp).createAccess("mansion");
                templateManager = new StructureTemplateManager(
                        resources, storage, DataFixers.getDataFixer(), BuiltInRegistries.BLOCK);
            } catch (Exception e) {
                throw new IllegalStateException("cannot build StructureTemplateManager", e);
            }
        }
        return templateManager;
    }

    public static void main(String[] args) throws Exception {
        if (args.length != 1) {
            throw new IllegalArgumentException("usage: StructurePiecesOracle <queries.txt>");
        }
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();

        StringBuilder out = new StringBuilder();
        for (String line : Files.readAllLines(Path.of(args[0]), StandardCharsets.UTF_8)) {
            if (line.isBlank()) {
                continue;
            }
            String[] p = line.trim().split("\\s+");
            String kind = p[0];
            long seed = Long.parseLong(p[1]);
            int cx = Integer.parseInt(p[2]);
            int cz = Integer.parseInt(p[3]);
            int arg = Integer.parseInt(p[4]);
            List<String> pieces = switch (kind) {
                case "mineshaft_normal" -> mineshaft(seed, cx, cz, false, arg);
                case "mineshaft_mesa" -> mineshaft(seed, cx, cz, true, arg);
                case "stronghold" -> stronghold(seed, cx, cz);
                case "ocean_monument" -> oceanMonument(seed, cx, cz);
                case "woodland_mansion" -> woodlandMansion(seed, cx, cz, arg);
                case "nether_fortress" -> netherFortress(seed, cx, cz);
                case "end_city" -> endCity(seed, cx, cz, arg);
                default -> throw new IllegalArgumentException("unknown kind " + kind);
            };
            out.append("Q ").append(kind).append(' ').append(seed).append(' ').append(cx)
                    .append(' ').append(cz).append(' ').append(arg).append(' ')
                    .append(pieces.size()).append('\n');
            for (String piece : pieces) {
                out.append(piece).append('\n');
            }
        }
        System.out.print(out);
    }

    /** MineshaftStructure.findGenerationPoint + generatePiecesAndAdjust 的编排。 */
    private static List<String> mineshaft(long seed, int cx, int cz, boolean mesa, int surfaceHeight) {
        WorldgenRandom random = new WorldgenRandom(new LegacyRandomSource(0L));
        random.setLargeFeatureSeed(seed, cx, cz);
        random.nextDouble();
        ChunkPos chunkPos = new ChunkPos(cx, cz);
        MineshaftStructure.Type type = mesa ? MineshaftStructure.Type.MESA : MineshaftStructure.Type.NORMAL;
        StructurePiecesBuilder builder = new StructurePiecesBuilder();
        MineshaftPieces.MineShaftRoom room = new MineshaftPieces.MineShaftRoom(
                0, random, chunkPos.getBlockX(2), chunkPos.getBlockZ(2), type);
        builder.addPiece(room);
        room.addChildren(room, builder, random);

        if (mesa) {
            BlockPos center = builder.getBoundingBox().getCenter();
            int targetY = surfaceHeight <= SEA_LEVEL
                    ? SEA_LEVEL : Mth.randomBetweenInclusive(random, SEA_LEVEL, surfaceHeight);
            builder.offsetPiecesVertically(targetY - center.getY());
        } else {
            builder.moveBelowSeaLevel(SEA_LEVEL, MIN_Y, random, 10);
        }

        return builder.build().pieces().stream().map(StructurePiecesOracle::dump).collect(Collectors.toList());
    }

    /** StrongholdStructure.generatePieces 的重试循环编排（全用公开成员复刻）。 */
    private static List<String> stronghold(long seed, int cx, int cz) {
        WorldgenRandom random = new WorldgenRandom(new LegacyRandomSource(0L));
        ChunkPos chunkPos = new ChunkPos(cx, cz);
        StructurePiecesBuilder builder = new StructurePiecesBuilder();
        int tries = 0;
        StrongholdPieces.StartPiece startRoom;
        while (true) {
            builder.clear();
            random.setLargeFeatureSeed(seed + tries++, cx, cz);
            StrongholdPieces.resetPieces();
            startRoom = new StrongholdPieces.StartPiece(
                    random, chunkPos.getBlockX(2), chunkPos.getBlockZ(2));
            builder.addPiece(startRoom);
            startRoom.addChildren(startRoom, builder, random);
            List<StructurePiece> pending = startRoom.pendingChildren;
            while (!pending.isEmpty()) {
                int pos = random.nextInt(pending.size());
                StructurePiece piece = pending.remove(pos);
                piece.addChildren(startRoom, builder, random);
            }
            builder.moveBelowSeaLevel(SEA_LEVEL, MIN_Y, random, 10);
            if (!builder.isEmpty() && startRoom.portalRoomPiece != null) {
                break;
            }
            if (tries >= MAX_TRIES) {
                break;
            }
        }
        return builder.build().pieces().stream().map(StructurePiecesOracle::dump).collect(Collectors.toList());
    }

    /** OceanMonumentStructure.createTopPiece + MonumentBuilding；childPieces 走反射列出。 */
    private static List<String> oceanMonument(long seed, int cx, int cz) {
        WorldgenRandom random = new WorldgenRandom(new LegacyRandomSource(0L));
        random.setLargeFeatureSeed(seed, cx, cz);
        int west = cx * 16 - 29;
        int north = cz * 16 - 29;
        Direction orientation = Direction.Plane.HORIZONTAL.getRandomDirection(random);
        OceanMonumentPieces.MonumentBuilding building =
                new OceanMonumentPieces.MonumentBuilding(random, west, north, orientation);
        StructurePiecesBuilder builder = new StructurePiecesBuilder();
        builder.addPiece(building);
        List<String> out = new ArrayList<>();
        for (StructurePiece p : builder.build().pieces()) {
            out.add(dump(p));
        }
        try {
            Field field = OceanMonumentPieces.MonumentBuilding.class.getDeclaredField("childPieces");
            field.setAccessible(true);
            for (Object child : (List<?>) field.get(building)) {
                out.add(dump((StructurePiece) child));
            }
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException("cannot read MonumentBuilding.childPieces", e);
        }
        return out;
    }

    /** WoodlandMansionStructure.findGenerationPoint + generatePieces 的编排。
     * rotation 由 Rotation.getRandom(context.random()) 取数；startPos 的 X/Z 取自
     * chunkPos.getBlockX/Z(7)，Y 由外部喂入（terrain 的 getLowestYIn5by5Box）。 */
    private static List<String> woodlandMansion(long seed, int cx, int cz, int startY) {
        WorldgenRandom random = new WorldgenRandom(new LegacyRandomSource(0L));
        random.setLargeFeatureSeed(seed, cx, cz);
        Rotation rotation = Rotation.getRandom(random);
        ChunkPos chunkPos = new ChunkPos(cx, cz);
        BlockPos startPos = new BlockPos(chunkPos.getBlockX(7), startY, chunkPos.getBlockZ(7));
        List<WoodlandMansionPieces.WoodlandMansionPiece> pieces = new ArrayList<>();
        WoodlandMansionPieces.generateMansion(templateManager(), startPos, rotation, pieces, random);
        return pieces.stream().map(StructurePiecesOracle::dump).collect(Collectors.toList());
    }

    /**
     * 只带随机源和区块坐标的 `GenerationContext`：要塞 / 末地城的 `generatePieces`
     * 只读这两项（`random()`、`chunkPos()`），其余字段给 null。随机源照官方
     * `makeRandom`：`WorldgenRandom(LegacyRandomSource(0))` 加 `setLargeFeatureSeed`。
     *
     * <p>A `GenerationContext` carrying only the random source and chunk: the fortress /
     * end city `generatePieces` read just `random()` and `chunkPos()`.
     */
    private static net.minecraft.world.level.levelgen.structure.Structure.GenerationContext
            layoutContext(long seed, int cx, int cz) {
        WorldgenRandom random = new WorldgenRandom(new LegacyRandomSource(0L));
        random.setLargeFeatureSeed(seed, cx, cz);
        return new net.minecraft.world.level.levelgen.structure.Structure.GenerationContext(
                null, null, null, null, null, null, templateManager(), random, seed,
                new ChunkPos(cx, cz), null, holder -> true);
    }

    /** `NetherFortressStructure.generatePieces`（私有静态方法，反射调用官方原样编排）。 */
    private static List<String> netherFortress(long seed, int cx, int cz) {
        var context = layoutContext(seed, cx, cz);
        StructurePiecesBuilder builder = new StructurePiecesBuilder();
        try {
            java.lang.reflect.Method method =
                    net.minecraft.world.level.levelgen.structure.structures.NetherFortressStructure.class
                            .getDeclaredMethod("generatePieces", StructurePiecesBuilder.class,
                                    net.minecraft.world.level.levelgen.structure.Structure.GenerationContext.class);
            method.setAccessible(true);
            method.invoke(null, builder, context);
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException("cannot run NetherFortressStructure.generatePieces", e);
        }
        return builder.build().pieces().stream().map(StructurePiecesOracle::dump).collect(Collectors.toList());
    }

    /**
     * `EndCityStructure.findGenerationPoint` 的取数顺序（先 `Rotation.getRandom`）加
     * `EndCityPieces.startHouseTower`；起点高度由地形喂入。
     *
     * <p>The `EndCityStructure.findGenerationPoint` draw order (`Rotation.getRandom` first)
     * plus `EndCityPieces.startHouseTower`; the start height is fed in.
     */
    private static List<String> endCity(long seed, int cx, int cz, int startY) {
        WorldgenRandom random = new WorldgenRandom(new LegacyRandomSource(0L));
        random.setLargeFeatureSeed(seed, cx, cz);
        Rotation rotation = Rotation.getRandom(random);
        ChunkPos chunkPos = new ChunkPos(cx, cz);
        BlockPos start = new BlockPos(chunkPos.getBlockX(7), startY, chunkPos.getBlockZ(7));
        List<StructurePiece> pieces = new ArrayList<>();
        net.minecraft.world.level.levelgen.structure.structures.EndCityPieces.startHouseTower(
                templateManager(), start, rotation, pieces, random);
        return pieces.stream().map(StructurePiecesOracle::dump).collect(Collectors.toList());
    }

    /** 把一个结构件按统一格式 dump 成一行。 */
    private static String dump(StructurePiece piece) {
        String id = BuiltInRegistries.STRUCTURE_PIECE.getKey(piece.getType()).toString();
        BoundingBox bb = piece.getBoundingBox();
        Direction orientation = piece.getOrientation();
        int o = orientation == null ? -1 : orientation.get2DDataValue();
        int gd = piece.getGenDepth();
        int rot = piece.getRotation() == null ? -1 : piece.getRotation().ordinal();
        int mirror = piece.getMirror() == null ? -1 : piece.getMirror().ordinal();

        CompoundTag tag = piece.createTag(CTX);
        TreeMap<String, String> extras = new TreeMap<>();
        for (var entry : tag.entrySet()) {
            String key = entry.getKey();
            if (!BASE_KEYS.contains(key)) {
                extras.put(key, value(entry.getValue()));
            }
        }
        String extraToken = extras.isEmpty() ? "-"
                : extras.entrySet().stream()
                        .map(e -> e.getKey() + "=" + e.getValue())
                        .collect(Collectors.joining(","));

        return "P " + id + " " + bb.minX() + " " + bb.minY() + " " + bb.minZ() + " "
                + bb.maxX() + " " + bb.maxY() + " " + bb.maxZ() + " " + o + " " + gd + " "
                + rot + " " + mirror + " " + extraToken;
    }

    /** createTag 里 extras 的值统一成便于 Rust 复现的标准串。类型前缀保证 Byte/Int 不被压平。 */
    private static String value(Tag tag) {
        if (tag instanceof IntArrayTag array) {
            return joinInts(array.getAsIntArray());
        }
        if (tag instanceof ListTag list) {
            StringBuilder sb = new StringBuilder();
            for (Tag element : list) {
                if (!sb.isEmpty()) {
                    sb.append('/');
                }
                sb.append(value(element));
            }
            return sb.toString();
        }
        Optional<Number> number = tag.asNumber();
        if (number.isPresent()) {
            // NBT 数字类型必须显式带上：官方 putBoolean → Byte、putInt → Int、
            // Direction.LEGACY_ID_CODEC_2D → Byte，压平成十进制会让类型写错也发现不了。
            // Numbers carry their NBT type: putBoolean → Byte, putInt → Int,
            // Direction.LEGACY_ID_CODEC_2D → Byte. Flattening to decimal hides type bugs.
            return tagTypeName(tag) + ":" + number.get().longValue();
        }
        Optional<String> string = tag.asString();
        if (string.isPresent()) {
            return string.get();
        }
        return "?";
    }

    private static String tagTypeName(Tag tag) {
        return switch (tag.getId()) {
            case 1 -> "B";
            case 2 -> "S";
            case 3 -> "I";
            case 4 -> "L";
            case 5 -> "F";
            case 6 -> "D";
            default -> "?";
        };
    }

    private static String joinInts(int[] ints) {
        StringBuilder sb = new StringBuilder();
        for (int value : ints) {
            if (!sb.isEmpty()) {
                sb.append('_');
            }
            sb.append(value);
        }
        return sb.toString();
    }
}
