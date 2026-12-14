import com.google.gson.GsonBuilder;
import java.io.Writer;
import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.contents.TranslatableContents;
import net.minecraft.resources.Identifier;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.level.ServerPlayerGameMode;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.inventory.InventoryMenu;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.level.GameType;

/**
 * `/give` 和 `/clear` 改完之后玩家身上和世界里的全部结果：背包 36 格加装备 7 格、2×2 合成格和
 * 结果格、光标、新生成的物品实体（数量、捡起延迟、年龄、指定的捡起者、位置和速度的原始位）、
 * 声音包字节、玩家随机源的下一个数。每题一个新场景。
 *
 * Everything `/give` and `/clear` leave behind on the player and in the level: the 36
 * inventory slots plus 7 equipment slots, the 2x2 craft grid and its result, the cursor, the
 * new item entities (count, pickup delay, age, pickup target, raw position and velocity
 * bits), the sound packet bytes and the next draw of the player's random source. A fresh
 * scene per case.
 */
final class GiveClearCases {
    /**
     * 每题是 `模式|准备|命令`。准备用 `;` 隔开：`full:物品` 把 36 格各放 64 个，`slot:N:物品:数量`
     * 写 `Inventory` 的第 N 格（0 到 42），`craft:N:物品:数量` 写合成格，`cursor:物品:数量` 写光标。
     * Rust 侧 `replay_give_clear` 解同一串文字。
     *
     * Each case is `mode|setup|command`. Setup parts are `;`-separated: `full:item` puts 64
     * in each of the 36 slots, `slot:N:item:count` writes `Inventory` slot N (0 to 42),
     * `craft:N:item:count` writes a craft slot and `cursor:item:count` the cursor. The Rust
     * side's `replay_give_clear` parses the same text.
     */
    static final String[] CASES = {
        "survival||give @s stone 10",
        "survival||give @s stone 200",
        "survival|full:dirt|give @s stone 100",
        "survival|full:dirt;slot:0:stone:10|give @s stone 100",
        "survival|full:dirt;slot:7:stone:1;slot:20:stone:60|give @s stone 70",
        "creative|full:dirt|give @s stone 100",
        "creative|full:dirt;slot:0:stone:10|give @s stone 100",
        "survival|full:dirt;slot:5:air:0|give @s diamond_sword 3",
        "survival|full:dirt|give @s diamond_sword[damage=5]",
        "creative|full:dirt|give @s diamond_sword[damage=5]",
        "survival|full:dirt|give @s ender_pearl 20",
        "survival||give @s stone 6401",
        "survival|slot:0:stone:10;cursor:stone:5|clear @s stone",
        "survival|slot:0:stone:10;cursor:stone:5|clear @s stone 12",
        "survival|slot:0:stone:10;cursor:stone:5|clear @s stone 0",
        "survival|cursor:stone:5|clear @s stone 0",
        "survival|cursor:stone:5|clear @s",
        "survival|cursor:dirt:5;slot:3:stone:7|clear @s stone",
        "survival|cursor:stone:5|clear @s dirt",
        "creative|slot:2:dirt:3;cursor:stone:5|clear @s",
        "survival|slot:0:stone:5;slot:40:stone:5;craft:1:stone:5;cursor:stone:5|clear @s stone 12",
        "survival|slot:0:stone:5;slot:39:stone:5;slot:36:stone:5;craft:0:stone:5;craft:3:stone:5;cursor:stone:5|clear @s stone 23",
        "survival|craft:0:oak_log:1;slot:1:stone:3|clear @s oak_log",
        "survival|craft:0:oak_log:2;cursor:oak_planks:4|clear @s oak_log 1",
        "survival|craft:2:oak_log:1;cursor:oak_log:9|clear @s stone",
    };

    static void run(Writer out, ExecuteOracle.Official official) throws Exception {
        var gson = new GsonBuilder().serializeNulls().create();
        for (String line : CASES) {
            out.write(gson.toJson(one(official, line)) + "\n");
        }
    }

    private static Map<String, Object> one(ExecuteOracle.Official official, String line) throws Exception {
        String[] parts = line.split("\\|", -1);
        boolean creative = parts[0].equals("creative");
        var scene = new ExecuteOracle.Scene(official, false,
                ExecuteOracle.allocate(ExecuteOracle.SlotLevel.class),
                ExecuteOracle.allocate(ExecuteOracle.FakeChunkCache.class), true);
        ServerPlayer player = scene.player;
        var menu = new InventoryMenu(player.getInventory(), true, player);
        ExecuteOracle.set(Player.class, player, "inventoryMenu", menu);
        ExecuteOracle.set(Player.class, player, "containerMenu", menu);
        var gameMode = ExecuteOracle.allocate(ServerPlayerGameMode.class);
        ExecuteOracle.set(ServerPlayerGameMode.class, gameMode, "gameModeForPlayer",
                creative ? GameType.CREATIVE : GameType.SURVIVAL);
        ExecuteOracle.set(ServerPlayer.class, player, "gameMode", gameMode);
        player.getAbilities().instabuild = creative;
        player.setYRot(30.0F);
        player.setXRot(-20.0F);
        var list = ExecuteOracle.allocate(net.minecraft.server.dedicated.DedicatedPlayerList.class);
        ExecuteOracle.set(net.minecraft.server.players.PlayerList.class, list, "players",
                new ArrayList<ServerPlayer>(List.of(player)));
        official.server.setPlayerList(list);
        for (String step : parts[1].split(";")) {
            if (step.isEmpty()) continue;
            String[] words = step.split(":");
            switch (words[0]) {
                case "full" -> {
                    for (int slot = 0; slot < 36; slot++) {
                        player.getInventory().setItem(slot, stack(words[1], 64));
                    }
                }
                case "slot" -> player.getInventory().setItem(Integer.parseInt(words[1]),
                        stack(words[2], Integer.parseInt(words[3])));
                case "craft" -> menu.getCraftSlots().setItem(Integer.parseInt(words[1]),
                        stack(words[2], Integer.parseInt(words[3])));
                case "cursor" -> menu.setCarried(stack(words[1], Integer.parseInt(words[2])));
                default -> throw new IllegalArgumentException(step);
            }
        }
        var level = (ExecuteOracle.FakeLevel) scene.level;
        level.measureSlots = true;
        level.itemPackets.setLength(0);
        var before = new ArrayList<>(scene.tracked);
        player.getRandom().setSeed(177L);
        List<String> feedback = new ArrayList<>();
        Integer[] result = {null};
        var source = scene.source.withSource(new Summary(feedback))
                .withCallback((ok, value) -> result[0] = ok ? value : null);
        official.commands.performCommand(official.commands.getDispatcher().parse(parts[2], source), parts[2]);

        var row = new TreeMap<String, Object>();
        row.put("type", "give_clear");
        row.put("line", line);
        row.put("result", result[0]);
        row.put("feedback", feedback);
        List<String> slots = new ArrayList<>();
        for (int slot = 0; slot < player.getInventory().getContainerSize(); slot++) {
            slots.add(text(player.getInventory().getItem(slot)));
        }
        row.put("inventory", slots);
        List<String> craft = new ArrayList<>();
        for (int slot = 0; slot < 4; slot++) {
            craft.add(text(menu.getCraftSlots().getItem(slot)));
        }
        row.put("craft", craft);
        row.put("craft_result", text(menu.getSlot(0).getItem()));
        row.put("cursor", text(player.containerMenu.getCarried()));
        List<Map<String, Object>> items = new ArrayList<>();
        for (var entity : scene.tracked) {
            if (before.contains(entity) || !(entity instanceof ItemEntity item)) continue;
            var one = new TreeMap<String, Object>();
            one.put("stack", text(item.getItem()));
            one.put("pickup_delay", intField(item, "pickupDelay"));
            one.put("age", intField(item, "age"));
            Object target = field(item, "target");
            one.put("target", target == null ? null : target.toString());
            one.put("thrower", field(item, "thrower") != null);
            one.put("position", List.of(bits(item.getX()), bits(item.getY()), bits(item.getZ())));
            var delta = item.getDeltaMovement();
            one.put("delta", List.of(bits(delta.x), bits(delta.y), bits(delta.z)));
            items.add(one);
        }
        row.put("items", items);
        List<String> sounds = new ArrayList<>();
        for (String packet : level.itemPackets.toString().split(";")) {
            if (packet.startsWith("sound:")) sounds.add(packet.substring("sound:".length()));
        }
        row.put("sounds", sounds);
        row.put("random", player.getRandom().nextInt());
        return row;
    }

    private static ItemStack stack(String name, int count) {
        if (name.equals("air")) return ItemStack.EMPTY;
        return new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.withDefaultNamespace(name)), count);
    }

    /** `minecraft:stone*64`，带耐久损耗的再加 `/损耗`，空堆是空串。 */
    private static String text(ItemStack stack) {
        if (stack.isEmpty()) return "";
        String text = BuiltInRegistries.ITEM.getKey(stack.getItem()) + "*" + stack.getCount();
        return stack.getDamageValue() == 0 ? text : text + "/" + stack.getDamageValue();
    }

    private static String bits(double value) {
        return Long.toHexString(Double.doubleToRawLongBits(value));
    }

    private static Object field(Object owner, String name) throws Exception {
        Field field = ItemEntity.class.getDeclaredField(name);
        field.setAccessible(true);
        return field.get(owner);
    }

    private static int intField(Object owner, String name) throws Exception {
        return (Integer) field(owner, name);
    }

    /** 反馈只留翻译键和数字参数，别的参数记成 `*`。 / Keep the key and numeric arguments only. */
    record Summary(List<String> lines) implements net.minecraft.commands.CommandSource {
        public void sendSystemMessage(Component message) {
            lines.add(summary(message));
        }

        public boolean acceptsFailure() {
            return true;
        }

        public boolean acceptsSuccess() {
            return true;
        }

        public boolean shouldInformAdmins() {
            return false;
        }

        private static String summary(Component message) {
            if (message.getContents() instanceof TranslatableContents translated) {
                List<String> args = new ArrayList<>();
                for (Object arg : translated.getArgs()) {
                    args.add(arg instanceof Number ? arg.toString() : "*");
                }
                return translated.getKey() + "(" + String.join(",", args) + ")";
            }
            for (Component sibling : message.getSiblings()) {
                String found = summary(sibling);
                if (!found.isEmpty()) return found;
            }
            return "";
        }
    }
}
