import com.google.gson.JsonElement;
import com.google.gson.JsonParser;
import com.mojang.serialization.DynamicOps;
import com.mojang.serialization.JsonOps;
import java.io.BufferedWriter;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.SharedConstants;
import net.minecraft.advancements.predicates.ItemPredicate;
import net.minecraft.commands.Commands;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.nbt.NbtOps;
import net.minecraft.nbt.Tag;
import net.minecraft.nbt.TagParser;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.item.ItemStack;

/**
 * 用官方 {@code ItemPredicate} 给物品谓词（容器锁、战利品表的物品条件）出题。
 *
 * 题目是「物品堆 × 谓词」的全组合：物品堆写成 {@code ItemStack.CODEC} 的 SNBT，谓词写成
 * {@code ItemPredicate.CODEC} 的 JSON，覆盖 {@code DataComponentPredicates} 注册表里的全部
 * 15 种子谓词、精确组件表和 {@code AnyValue}。每题输出：
 *
 * - {@code stack}：官方把物品堆重新编成的存档 SNBT；
 * - {@code json}：手写的谓词 JSON 原文；
 * - {@code nbt}：官方把谓词按 {@code NbtOps} 重新编出来的 SNBT（容器锁存的就是这个形式）；
 * - {@code matches}：{@code ItemPredicate.test(ItemStack)} 的答案。
 *
 * Asks the official {@code ItemPredicate} about item predicates (container locks and the
 * item conditions of loot tables). The cases are the full product of stacks and
 * predicates: stacks are SNBT for {@code ItemStack.CODEC}, predicates are JSON for
 * {@code ItemPredicate.CODEC}, covering all 15 sub-predicates of the
 * {@code DataComponentPredicates} registry, the exact component map and {@code AnyValue}.
 * Each line carries the stack re-encoded as archive SNBT, the hand-written predicate JSON,
 * the predicate re-encoded through {@code NbtOps} (the form a container lock stores) and
 * the answer of {@code ItemPredicate.test(ItemStack)}.
 */
public final class ItemPredicateOracle {
    private static final int OUTPUT_BUFFER = 1 << 16;

    /** 物品堆，{@code ItemStack.CODEC} 的 SNBT。 */
    private static final String[] STACKS = {
        "{id:\"minecraft:stone\",count:1}",
        "{id:\"minecraft:stone\",count:64,components:{\"minecraft:custom_name\":\"Rock\"}}",
        "{id:\"minecraft:diamond_sword\",count:1}",
        "{id:\"minecraft:diamond_sword\",count:1,components:{\"minecraft:attribute_modifiers\":[{type:\"minecraft:scale\",id:\"test:big\",amount:0.5d,operation:\"add_multiplied_base\",slot:\"any\"}]}}",
        "{id:\"minecraft:iron_chestplate\",count:1,components:{\"minecraft:trim\":{material:\"minecraft:gold\",pattern:\"minecraft:coast\"}}}",
        "{id:\"minecraft:iron_chestplate\",count:1}",
        "{id:\"minecraft:music_disc_cat\",count:1}",
        "{id:\"minecraft:stick\",count:3,components:{\"minecraft:jukebox_playable\":\"minecraft:pigstep\"}}",
        "{id:\"minecraft:potion\",count:1,components:{\"minecraft:potion_contents\":{potion:\"minecraft:strong_swiftness\"}}}",
        "{id:\"minecraft:potion\",count:1,components:{\"minecraft:potion_contents\":{potion:\"minecraft:night_vision\",custom_effects:[{id:\"minecraft:slowness\",amplifier:2b,duration:100,ambient:1b,show_particles:0b}]}}}",
        "{id:\"minecraft:potion\",count:1}",
        "{id:\"minecraft:shulker_box\",count:1,components:{\"minecraft:container\":[{slot:0,item:{id:\"minecraft:apple\",count:5}},{slot:3,item:{id:\"minecraft:diamond_sword\",count:1,components:{\"minecraft:damage\":10}}}]}}",
        "{id:\"minecraft:shulker_box\",count:1}",
        "{id:\"minecraft:bundle\",count:1,components:{\"minecraft:bundle_contents\":[{id:\"minecraft:apple\",count:2},{id:\"minecraft:stick\",count:7}]}}",
        "{id:\"minecraft:firework_star\",count:1,components:{\"minecraft:firework_explosion\":{shape:\"star\",colors:[I;255],has_trail:1b}}}",
        "{id:\"minecraft:firework_rocket\",count:2,components:{\"minecraft:fireworks\":{flight_duration:2b,explosions:[{shape:\"burst\",has_twinkle:1b},{shape:\"small_ball\"}]}}}",
        "{id:\"minecraft:writable_book\",count:1,components:{\"minecraft:writable_book_content\":{pages:[\"one\",{raw:\"two\",filtered:\"2\"}]}}}",
        "{id:\"minecraft:written_book\",count:1,components:{\"minecraft:written_book_content\":{title:\"T\",author:\"A\",generation:1,pages:[\"hi\",{text:\"red\",color:\"red\"}],resolved:1b}}}",
        "{id:\"minecraft:enchanted_book\",count:1,components:{\"minecraft:stored_enchantments\":{\"minecraft:sharpness\":3}}}",
        "{id:\"minecraft:diamond_pickaxe\",count:1,components:{\"minecraft:damage\":100,\"minecraft:enchantments\":{\"minecraft:efficiency\":5,\"minecraft:unbreaking\":1},\"minecraft:custom_data\":{a:1,b:{c:\"x\"},l:[1,2,3]}}}",
        "{id:\"minecraft:stick\",count:1,components:{\"minecraft:villager/variant\":\"minecraft:desert\"}}",
        "{id:\"minecraft:tripwire_hook\",count:2,components:{\"minecraft:custom_data\":{key:1b}}}",
    };

    /** 谓词，{@code ItemPredicate.CODEC} 的 JSON。 */
    private static final String[] PREDICATES = {
        "{}",
        "{\"items\":\"minecraft:stone\"}",
        "{\"items\":\"#minecraft:swords\"}",
        "{\"items\":[\"minecraft:stick\",\"minecraft:potion\"],\"count\":{\"min\":2}}",
        "{\"count\":1}",
        "{\"components\":{\"minecraft:damage\":100}}",
        "{\"components\":{\"minecraft:damage\":0}}",
        "{\"components\":{\"minecraft:jukebox_playable\":\"minecraft:cat\"}}",
        "{\"components\":{\"minecraft:max_stack_size\":64}}",
        "{\"components\":{\"minecraft:custom_name\":\"Rock\"}}",
        "{\"predicates\":{\"minecraft:custom_name\":{}}}",
        "{\"predicates\":{\"minecraft:max_damage\":{}}}",
        "{\"predicates\":{\"minecraft:damage\":{}}}",
        "{\"predicates\":{\"minecraft:damage\":{\"damage\":{\"min\":50}}}}",
        "{\"predicates\":{\"minecraft:damage\":{\"durability\":{\"max\":1500}}}}",
        "{\"predicates\":{\"minecraft:damage\":{\"damage\":0}}}",
        "{\"predicates\":{\"minecraft:enchantments\":[]}}",
        "{\"predicates\":{\"minecraft:enchantments\":[{}]}}",
        "{\"predicates\":{\"minecraft:enchantments\":[{\"enchantments\":\"minecraft:efficiency\",\"levels\":{\"min\":5}}]}}",
        "{\"predicates\":{\"minecraft:enchantments\":[{\"enchantments\":\"minecraft:efficiency\",\"levels\":{\"max\":4}}]}}",
        "{\"predicates\":{\"minecraft:enchantments\":[{\"levels\":1}]}}",
        "{\"predicates\":{\"minecraft:enchantments\":[{\"enchantments\":[\"minecraft:silk_touch\",\"minecraft:unbreaking\"]},{\"enchantments\":\"minecraft:efficiency\"}]}}",
        "{\"predicates\":{\"minecraft:stored_enchantments\":[{\"enchantments\":\"minecraft:sharpness\"}]}}",
        "{\"predicates\":{\"minecraft:stored_enchantments\":[{\"levels\":{\"min\":4}}]}}",
        "{\"predicates\":{\"minecraft:potion_contents\":{}}}",
        "{\"predicates\":{\"minecraft:potion_contents\":{\"potions\":\"minecraft:strong_swiftness\"}}}",
        "{\"predicates\":{\"minecraft:potion_contents\":{\"potions\":[\"minecraft:night_vision\",\"minecraft:swiftness\"]}}}",
        "{\"predicates\":{\"minecraft:potion_contents\":{\"effects\":{\"contains\":[{\"minecraft:speed\":{\"amplifier\":1}}]}}}}",
        "{\"predicates\":{\"minecraft:potion_contents\":{\"effects\":{\"contains\":[{\"minecraft:speed\":{\"amplifier\":0}}]}}}}",
        "{\"predicates\":{\"minecraft:potion_contents\":{\"effects\":{\"contains\":[{\"minecraft:slowness\":{\"ambient\":true,\"visible\":false}},{\"minecraft:night_vision\":{}}]}}}}",
        "{\"predicates\":{\"minecraft:potion_contents\":{\"effects\":{\"contains\":[{\"minecraft:slowness\":{\"visible\":true}}]}}}}",
        "{\"predicates\":{\"minecraft:potion_contents\":{\"effects\":{\"size\":2}}}}",
        "{\"predicates\":{\"minecraft:potion_contents\":{\"effects\":{\"size\":0}}}}",
        "{\"predicates\":{\"minecraft:potion_contents\":{\"effects\":{\"count\":[{\"test\":{\"minecraft:speed\":{},\"minecraft:slowness\":{\"duration\":{\"max\":100}}},\"count\":1}]}}}}",
        "{\"predicates\":{\"minecraft:custom_data\":\"{a:1}\"}}",
        "{\"predicates\":{\"minecraft:custom_data\":\"{a:1b}\"}}",
        "{\"predicates\":{\"minecraft:custom_data\":\"{l:[2]}\"}}",
        "{\"predicates\":{\"minecraft:custom_data\":\"{l:[2,4]}\"}}",
        "{\"predicates\":{\"minecraft:custom_data\":\"{l:[]}\"}}",
        "{\"predicates\":{\"minecraft:custom_data\":\"{}\"}}",
        "{\"predicates\":{\"minecraft:custom_data\":\"{b:{c:\\\"x\\\"}}\"}}",
        "{\"predicates\":{\"minecraft:container\":{}}}",
        "{\"predicates\":{\"minecraft:container\":{\"items\":{\"contains\":[{\"items\":\"minecraft:apple\"}]}}}}",
        "{\"predicates\":{\"minecraft:container\":{\"items\":{\"contains\":[{\"items\":\"minecraft:apple\",\"count\":{\"min\":6}}]}}}}",
        "{\"predicates\":{\"minecraft:container\":{\"items\":{\"contains\":[{\"items\":\"minecraft:apple\"},{\"items\":\"#minecraft:swords\"}]}}}}",
        "{\"predicates\":{\"minecraft:container\":{\"items\":{\"size\":2}}}}",
        "{\"predicates\":{\"minecraft:container\":{\"items\":{\"size\":0}}}}",
        "{\"predicates\":{\"minecraft:container\":{\"items\":{\"count\":[{\"test\":{\"predicates\":{\"minecraft:damage\":{\"damage\":10}}},\"count\":{\"min\":1}}]}}}}",
        "{\"predicates\":{\"minecraft:container\":{\"items\":{\"contains\":[{\"components\":{\"minecraft:damage\":10}}]}}}}",
        "{\"predicates\":{\"minecraft:bundle_contents\":{}}}",
        "{\"predicates\":{\"minecraft:bundle_contents\":{\"items\":{\"contains\":[{\"items\":\"minecraft:stick\"},{\"items\":\"minecraft:apple\"}]}}}}",
        "{\"predicates\":{\"minecraft:bundle_contents\":{\"items\":{\"contains\":[{\"items\":\"minecraft:stone\"}]}}}}",
        "{\"predicates\":{\"minecraft:bundle_contents\":{\"items\":{\"size\":{\"max\":1}}}}}",
        "{\"predicates\":{\"minecraft:bundle_contents\":{\"items\":{\"count\":[{\"test\":{\"count\":{\"min\":3}},\"count\":1},{\"test\":{},\"count\":2}]}}}}",
        "{\"predicates\":{\"minecraft:firework_explosion\":{}}}",
        "{\"predicates\":{\"minecraft:firework_explosion\":{\"shape\":\"star\"}}}",
        "{\"predicates\":{\"minecraft:firework_explosion\":{\"shape\":\"burst\"}}}",
        "{\"predicates\":{\"minecraft:firework_explosion\":{\"has_trail\":true,\"has_twinkle\":false}}}",
        "{\"predicates\":{\"minecraft:firework_explosion\":{\"has_twinkle\":true}}}",
        "{\"predicates\":{\"minecraft:fireworks\":{}}}",
        "{\"predicates\":{\"minecraft:fireworks\":{\"flight_duration\":2}}}",
        "{\"predicates\":{\"minecraft:fireworks\":{\"explosions\":{\"contains\":[{\"shape\":\"burst\",\"has_twinkle\":true}]}}}}",
        "{\"predicates\":{\"minecraft:fireworks\":{\"explosions\":{\"contains\":[{\"shape\":\"small_ball\",\"has_twinkle\":true}]}}}}",
        "{\"predicates\":{\"minecraft:fireworks\":{\"explosions\":{\"size\":2},\"flight_duration\":{\"max\":1}}}}",
        "{\"predicates\":{\"minecraft:writable_book_content\":{}}}",
        "{\"predicates\":{\"minecraft:writable_book_content\":{\"pages\":{\"contains\":[\"two\"]}}}}",
        "{\"predicates\":{\"minecraft:writable_book_content\":{\"pages\":{\"contains\":[\"2\"]}}}}",
        "{\"predicates\":{\"minecraft:writable_book_content\":{\"pages\":{\"size\":2}}}}",
        "{\"predicates\":{\"minecraft:written_book_content\":{}}}",
        "{\"predicates\":{\"minecraft:written_book_content\":{\"author\":\"A\"}}}",
        "{\"predicates\":{\"minecraft:written_book_content\":{\"title\":\"T\",\"generation\":1,\"resolved\":true}}}",
        "{\"predicates\":{\"minecraft:written_book_content\":{\"title\":\"X\"}}}",
        "{\"predicates\":{\"minecraft:written_book_content\":{\"resolved\":false}}}",
        "{\"predicates\":{\"minecraft:written_book_content\":{\"pages\":{\"contains\":[\"hi\"]}}}}",
        "{\"predicates\":{\"minecraft:written_book_content\":{\"pages\":{\"contains\":[{\"text\":\"hi\"}]}}}}",
        "{\"predicates\":{\"minecraft:written_book_content\":{\"pages\":{\"contains\":[{\"text\":\"red\",\"color\":\"red\"}]}}}}",
        "{\"predicates\":{\"minecraft:written_book_content\":{\"pages\":{\"contains\":[\"red\"]}}}}",
        "{\"predicates\":{\"minecraft:attribute_modifiers\":{}}}",
        "{\"predicates\":{\"minecraft:attribute_modifiers\":{\"modifiers\":{\"contains\":[{\"attribute\":\"minecraft:attack_damage\"}]}}}}",
        "{\"predicates\":{\"minecraft:attribute_modifiers\":{\"modifiers\":{\"contains\":[{\"id\":\"minecraft:base_attack_damage\",\"amount\":{\"min\":6.5},\"operation\":\"add_value\",\"slot\":\"mainhand\"}]}}}}",
        "{\"predicates\":{\"minecraft:attribute_modifiers\":{\"modifiers\":{\"contains\":[{\"id\":\"base_attack_damage\",\"amount\":{\"min\":7.5}}]}}}}",
        "{\"predicates\":{\"minecraft:attribute_modifiers\":{\"modifiers\":{\"contains\":[{\"slot\":\"hand\"}]}}}}",
        "{\"predicates\":{\"minecraft:attribute_modifiers\":{\"modifiers\":{\"contains\":[{\"slot\":\"armor\"}]}}}}",
        "{\"predicates\":{\"minecraft:attribute_modifiers\":{\"modifiers\":{\"contains\":[{\"id\":\"test:big\",\"amount\":0.5,\"operation\":\"add_multiplied_base\",\"slot\":\"any\"}]}}}}",
        "{\"predicates\":{\"minecraft:attribute_modifiers\":{\"modifiers\":{\"contains\":[{\"attribute\":[\"minecraft:scale\",\"minecraft:armor\"],\"operation\":\"add_value\"}]}}}}",
        "{\"predicates\":{\"minecraft:attribute_modifiers\":{\"modifiers\":{\"size\":2}}}}",
        "{\"predicates\":{\"minecraft:attribute_modifiers\":{\"modifiers\":{\"size\":0}}}}",
        "{\"predicates\":{\"minecraft:trim\":{}}}",
        "{\"predicates\":{\"minecraft:trim\":{\"material\":\"minecraft:gold\"}}}",
        "{\"predicates\":{\"minecraft:trim\":{\"material\":[\"minecraft:iron\",\"minecraft:gold\"],\"pattern\":\"minecraft:coast\"}}}",
        "{\"predicates\":{\"minecraft:trim\":{\"pattern\":\"minecraft:wild\"}}}",
        "{\"predicates\":{\"minecraft:jukebox_playable\":{}}}",
        "{\"predicates\":{\"minecraft:jukebox_playable\":{\"song\":\"minecraft:cat\"}}}",
        "{\"predicates\":{\"minecraft:jukebox_playable\":{\"song\":[\"minecraft:pigstep\",\"minecraft:13\"]}}}",
        "{\"predicates\":{\"minecraft:villager/variant\":\"minecraft:desert\"}}",
        "{\"predicates\":{\"minecraft:villager/variant\":[\"minecraft:plains\",\"minecraft:desert\"]}}",
        "{\"predicates\":{\"minecraft:villager/variant\":\"minecraft:snow\"}}",
        "{\"items\":\"minecraft:tripwire_hook\",\"count\":{\"min\":2},\"predicates\":{\"minecraft:custom_data\":\"{key:1b}\"}}",
    };

    public static void main(String[] args) {
        PrintStream log = System.err;
        try {
            run(log);
        } catch (Exception error) {
            error.printStackTrace(log);
            System.exit(1);
        }
        System.exit(0);
    }

    private static void run(PrintStream log) throws Exception {
        FileOutputStream stdout = new FileOutputStream(FileDescriptor.out);
        // 官方日志默认写 stdout，要抢在日志框架初始化之前换掉。
        // Vanilla logs to stdout by default; swap it before the logger starts.
        System.setOut(log);

        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
        repository.reload();
        repository.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                        new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected());
                Writer out = new BufferedWriter(new OutputStreamWriter(stdout, StandardCharsets.UTF_8), OUTPUT_BUFFER)) {
            RegistryAccess registries = loadRegistries(resources);
            writeCases(registries, out, log);
        }
    }

    /** 和 PredicateOracle 一样走一遍完整加载，注册表才带标签。Same full load as PredicateOracle. */
    private static RegistryAccess loadRegistries(CloseableResourceManager resources) throws Exception {
        LayeredRegistryAccess<RegistryLayer> initial = RegistryLayer.createRegistryAccess();
        List<Registry.PendingTags<?>> staticTags =
                TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
        RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
        List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
        RegistryAccess.Frozen world = RegistryDataLoader
                .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                .join();
        LayeredRegistryAccess<RegistryLayer> layers = initial.replaceFrom(RegistryLayer.WORLD, world);
        ReloadableServerResources managers = ReloadableServerResources
                .loadResources(
                        resources,
                        layers,
                        staticTags,
                        FeatureFlags.DEFAULT_FLAGS,
                        Commands.CommandSelection.DEDICATED,
                        LevelBasedPermissionSet.GAMEMASTER,
                        ForkJoinPool.commonPool(),
                        Runnable::run)
                .get();
        managers.updateComponentsAndStaticRegistryTags();
        return (RegistryAccess) managers.fullRegistries().lookup();
    }

    private static void writeCases(RegistryAccess registries, Writer out, PrintStream log) throws Exception {
        DynamicOps<Tag> nbtOps = registries.createSerializationContext(NbtOps.INSTANCE);
        DynamicOps<JsonElement> jsonOps = registries.createSerializationContext(JsonOps.INSTANCE);
        ItemStack[] stacks = new ItemStack[STACKS.length];
        String[] stackText = new String[STACKS.length];
        for (int index = 0; index < STACKS.length; index++) {
            stacks[index] = ItemStack.CODEC.parse(nbtOps, TagParser.parseCompoundFully(STACKS[index])).getOrThrow();
            stackText[index] = ItemStack.CODEC.encodeStart(nbtOps, stacks[index]).getOrThrow().toString();
        }
        int cases = 0;
        int matches = 0;
        for (String json : PREDICATES) {
            ItemPredicate predicate = ItemPredicate.CODEC.parse(jsonOps, JsonParser.parseString(json)).getOrThrow();
            String nbt = ItemPredicate.CODEC.encodeStart(nbtOps, predicate).getOrThrow().toString();
            for (int index = 0; index < stacks.length; index++) {
                boolean answer = predicate.test(stacks[index]);
                out.write("{\"type\":\"case\",\"index\":" + cases
                        + ",\"stack\":" + quote(stackText[index])
                        + ",\"json\":" + quote(json)
                        + ",\"nbt\":" + quote(nbt)
                        + ",\"matches\":" + answer + "}\n");
                cases++;
                if (answer) {
                    matches++;
                }
            }
        }
        out.write("{\"type\":\"end\",\"cases\":" + cases + ",\"matches\":" + matches + "}\n");
        out.flush();
        log.println("wrote " + cases + " item predicate cases, " + matches + " matches");
    }

    private static String quote(String text) {
        StringBuilder result = new StringBuilder(text.length() + 2);
        result.append('"');
        for (int index = 0; index < text.length(); index++) {
            char c = text.charAt(index);
            switch (c) {
                case '"' -> result.append("\\\"");
                case '\\' -> result.append("\\\\");
                case '\n' -> result.append("\\n");
                case '\r' -> result.append("\\r");
                case '\t' -> result.append("\\t");
                default -> {
                    if (c < 0x20 || c > 0x7e) {
                        result.append(String.format("\\u%04x", (int) c));
                    } else {
                        result.append(c);
                    }
                }
            }
        }
        result.append('"');
        return result.toString();
    }
}
