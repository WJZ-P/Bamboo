// 管理名单文件对拍：按同一份操作脚本，用官方 `UserBanList` / `IpBanList` / `ServerOpList` /
// `UserWhiteList` 在临时目录里加删条目（每次改动官方都会 `save()`），最后写出四份文件；
// 再用新建的官方名单读 Bamboo 写出的四份文件、原样存一遍。两组文件交回 Rust 逐字节比较。
// 只加载官方类、不启动服务端、不接受 EULA。
//
// Admin list file comparison: follow one operation script with the official `UserBanList` /
// `IpBanList` / `ServerOpList` / `UserWhiteList` in a scratch directory (vanilla `save()`s on
// every change) and write the four files; then load Bamboo's four files into fresh official
// lists and save them back. Rust compares both sets byte for byte. No server, no EULA.

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Date;
import java.util.TimeZone;
import java.util.UUID;
import net.minecraft.server.notifications.EmptyNotificationService;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.server.permissions.PermissionLevel;
import net.minecraft.server.players.BanListEntry;
import net.minecraft.server.players.IpBanList;
import net.minecraft.server.players.IpBanListEntry;
import net.minecraft.server.players.NameAndId;
import net.minecraft.server.players.ServerOpList;
import net.minecraft.server.players.ServerOpListEntry;
import net.minecraft.server.players.UserBanList;
import net.minecraft.server.players.UserBanListEntry;
import net.minecraft.server.players.UserWhiteList;
import net.minecraft.server.players.UserWhiteListEntry;

public final class AdminListsOracle {
    private AdminListsOracle() {}

    /** 四份名单，文件都放在同一个目录。 / The four lists, all files in one directory. */
    private record Lists(UserBanList bans, IpBanList ipBans, ServerOpList ops, UserWhiteList whitelist) {
        static Lists in(Path dir) {
            var notifications = new EmptyNotificationService();
            return new Lists(
                    new UserBanList(dir.resolve("banned-players.json").toFile(), notifications),
                    new IpBanList(dir.resolve("banned-ips.json").toFile(), notifications),
                    new ServerOpList(dir.resolve("ops.json").toFile(), notifications),
                    new UserWhiteList(dir.resolve("whitelist.json").toFile(), notifications));
        }

        void load() throws Exception {
            bans.load();
            ipBans.load();
            ops.load();
            whitelist.load();
        }

        void save() throws Exception {
            bans.save();
            ipBans.save();
            ops.save();
            whitelist.save();
        }
    }

    public static void main(String[] args) {
        // `BanListEntry.DATE_FORMAT` 在类初始化时取默认时区；脚本里的日期都是 +0000。
        // `BanListEntry.DATE_FORMAT` takes the default zone at class init; the script's dates
        // are all +0000.
        TimeZone.setDefault(TimeZone.getTimeZone("UTC"));
        try {
            if (args.length < 4) {
                throw new IllegalArgumentException(
                        "usage: AdminListsOracle <script> <official out dir> <bamboo dir> <reloaded out dir>");
            }
            Path official = Path.of(args[1]);
            Files.createDirectories(official);
            Lists lists = Lists.in(official);
            for (String line : Files.readAllLines(Path.of(args[0]), StandardCharsets.UTF_8)) {
                if (!line.isEmpty()) {
                    apply(lists, line.split("\t", -1));
                }
            }
            lists.save();

            Path reloaded = Path.of(args[3]);
            Files.createDirectories(reloaded);
            for (String name : new String[] {"banned-players.json", "banned-ips.json", "ops.json", "whitelist.json"}) {
                Files.copy(Path.of(args[2]).resolve(name), reloaded.resolve(name),
                        java.nio.file.StandardCopyOption.REPLACE_EXISTING);
            }
            Lists fresh = Lists.in(reloaded);
            fresh.load();
            fresh.save();
        } catch (Exception error) {
            error.printStackTrace(System.err);
            System.exit(1);
        }
        System.exit(0);
    }

    private static void apply(Lists lists, String[] fields) throws Exception {
        switch (fields[0]) {
            case "ban" -> lists.bans.add(new UserBanListEntry(
                    player(fields[1], fields[2]), date(fields[3]), fields[4], expires(fields[5]), reason(fields[6])));
            case "pardon" -> lists.bans.remove(player(fields[1], ""));
            case "banip" -> lists.ipBans.add(new IpBanListEntry(
                    fields[1], date(fields[2]), fields[3], expires(fields[4]), reason(fields[5])));
            case "pardonip" -> lists.ipBans.remove(fields[1]);
            case "op" -> lists.ops.add(new ServerOpListEntry(
                    player(fields[1], fields[2]),
                    LevelBasedPermissionSet.forLevel(PermissionLevel.byId(Integer.parseInt(fields[3]))),
                    Boolean.parseBoolean(fields[4])));
            case "deop" -> lists.ops.remove(player(fields[1], ""));
            case "whitelist" -> lists.whitelist.add(new UserWhiteListEntry(player(fields[1], fields[2])));
            case "unwhitelist" -> lists.whitelist.remove(player(fields[1], ""));
            case "reloadwhitelist" -> lists.whitelist.load();
            default -> throw new IllegalArgumentException("unknown step " + fields[0]);
        }
    }

    private static NameAndId player(String uuid, String name) {
        return new NameAndId(UUID.fromString(uuid), name);
    }

    private static Date date(String text) throws Exception {
        return BanListEntry.DATE_FORMAT.parse(text);
    }

    private static Date expires(String text) throws Exception {
        return text.equals("forever") ? null : date(text);
    }

    private static String reason(String text) {
        return text.equals("-") ? null : text;
    }
}
