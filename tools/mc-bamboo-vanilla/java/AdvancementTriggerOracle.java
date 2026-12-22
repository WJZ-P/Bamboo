// 进度触发器条件判定对拍。
// 不启动服务端、不接受 EULA：在 JVM 内用官方 `Criterion.CODEC` 把内置进度里的
// 判据 JSON 解析成真实的 `CriterionTriggerInstance`，再用假世界里的方块 / 物品 /
// 实体和 `LootContext` 调实例自己的 `matches`，输出逐条判定。Rust 侧复放同一组输入。
//
// Oracle for advancement trigger condition matching. No server, no EULA:
// parses the built-in criteria through the official Criterion codec in-process and
// invokes each real trigger instance's `matches` against synthetic event inputs.

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import java.io.BufferedWriter;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.Writer;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collection;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import net.minecraft.SharedConstants;
import net.minecraft.advancements.AdvancementHolder;
import net.minecraft.advancements.triggers.Criterion;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderGetter;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ServerAdvancementManager;
import net.minecraft.commands.Commands;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.context.ContextKeySet;
import net.minecraft.world.damagesource.DamageSource;
import net.minecraft.world.damagesource.DamageType;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.animal.cow.Cow;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.storage.loot.LootContext;
import net.minecraft.world.level.storage.loot.LootParams;
import net.minecraft.world.level.storage.loot.parameters.LootContextParamSets;
import net.minecraft.world.level.storage.loot.parameters.LootContextParams;
import net.minecraft.world.phys.Vec3;
import sun.misc.Unsafe;

public final class AdvancementTriggerOracle {
    private static final Gson GSON = new GsonBuilder().setPrettyPrinting().create();
    private static final Unsafe UNSAFE = loadUnsafe();

    /** 固定事件输入：和 Rust 侧的 `matches_trigger` 同一组。 */
    private static final String[] EVENTS = {
        "minecraft:tick|{}",
        "minecraft:location|{\"biome\":\"minecraft:plains\",\"dimension\":\"minecraft:overworld\"}",
        "minecraft:location|{\"biome\":\"minecraft:desert\",\"dimension\":\"minecraft:overworld\"}",
        "minecraft:consume_item|{\"item\":\"minecraft:bread\"}",
        "minecraft:consume_item|{\"item\":\"minecraft:stone\"}",
        "minecraft:placed_block|{\"block\":\"minecraft:stone\",\"item\":\"minecraft:stone\"}",
        "minecraft:item_used_on_block|{\"block\":\"minecraft:crafting_table\",\"item\":\"minecraft:stick\"}",
        // 方块交互类的 `location`：事件给那一格的方块（可带 `properties`）和手里的物品。
        // A block use's `location`: the event gives the block (optionally with `properties`)
        // and the held item.
        "minecraft:item_used_on_block|{\"block\":\"minecraft:copper_block\",\"item\":\"minecraft:honeycomb\"}",
        "minecraft:item_used_on_block|{\"block\":\"minecraft:waxed_copper_block\",\"item\":\"minecraft:honeycomb\"}",
        "minecraft:item_used_on_block|{\"block\":\"minecraft:waxed_copper_block\",\"item\":\"minecraft:wooden_axe\"}",
        "minecraft:item_used_on_block|{\"block\":\"minecraft:lodestone\",\"item\":\"minecraft:compass\"}",
        "minecraft:item_used_on_block|{\"block\":\"minecraft:oak_sign\",\"item\":\"minecraft:glow_ink_sac\"}",
        "minecraft:item_used_on_block|{\"block\":\"minecraft:beehive\",\"item\":\"minecraft:glass_bottle\"}",
        "minecraft:item_used_on_block|{\"block\":\"minecraft:respawn_anchor\",\"properties\":{\"charges\":\"4\"},\"item\":\"minecraft:glowstone\"}",
        "minecraft:item_used_on_block|{\"block\":\"minecraft:respawn_anchor\",\"properties\":{\"charges\":\"1\"},\"item\":\"minecraft:glowstone\"}",
        "minecraft:item_used_on_block|{\"block\":\"minecraft:vault\",\"item\":\"minecraft:trial_key\"}",
        "minecraft:item_used_on_block|{\"block\":\"minecraft:vault\",\"properties\":{\"ominous\":\"true\"},\"item\":\"minecraft:ominous_trial_key\"}",
        "minecraft:item_used_on_block|{\"block\":\"minecraft:copper_bulb\",\"item\":\"minecraft:wooden_axe\"}",
        "minecraft:placed_block|{\"block\":\"minecraft:wheat\",\"item\":\"minecraft:wheat_seeds\"}",
        "minecraft:placed_block|{\"block\":\"minecraft:torchflower_crop\",\"item\":\"minecraft:torchflower_seeds\"}",
        "minecraft:placed_block|{\"block\":\"minecraft:dried_ghast\",\"properties\":{\"waterlogged\":\"true\"},\"item\":\"minecraft:dried_ghast\"}",
        "minecraft:placed_block|{\"block\":\"minecraft:dried_ghast\",\"item\":\"minecraft:dried_ghast\"}",
        "minecraft:placed_block|{\"block\":\"minecraft:creaking_heart\",\"item\":\"minecraft:creaking_heart\"}",
        "minecraft:default_block_use|{\"block\":\"minecraft:lever\",\"properties\":{\"powered\":\"true\"}}",
        "minecraft:any_block_use|{\"block\":\"minecraft:lever\",\"properties\":{\"powered\":\"true\"},\"item\":\"minecraft:stick\"}",
        "minecraft:any_block_use|{\"block\":\"minecraft:lever\",\"item\":\"minecraft:bread\"}",
        "minecraft:inventory_changed|{\"items\":[\"minecraft:oak_log\"]}",
        "minecraft:inventory_changed|{\"items\":[\"minecraft:stone\"]}",
        // 物品栏里有几堆、其中第 `changed` 堆刚变：几条谓词看整个物品栏，一条只看变的那堆，
        // 格子数按官方 `trigger` 的数法。
        // Several stacks of which the one at `changed` just changed: several predicates look at
        // the whole inventory, a single one only at the changed stack, and slots are counted as
        // vanilla's `trigger` does.
        "minecraft:inventory_changed|{\"items\":[{\"id\":\"minecraft:ochre_froglight\",\"count\":1},{\"id\":\"minecraft:pearlescent_froglight\",\"count\":1},{\"id\":\"minecraft:verdant_froglight\",\"count\":64}],\"changed\":2}",
        "minecraft:inventory_changed|{\"items\":[{\"id\":\"minecraft:ochre_froglight\",\"count\":1},{\"id\":\"minecraft:pearlescent_froglight\",\"count\":1},{\"id\":\"minecraft:dirt\",\"count\":1}],\"changed\":0}",
        "minecraft:inventory_changed|{\"items\":[{\"id\":\"minecraft:netherite_helmet\",\"count\":1},{\"id\":\"minecraft:netherite_chestplate\",\"count\":1},{\"id\":\"minecraft:netherite_leggings\",\"count\":1},{\"id\":\"minecraft:netherite_boots\",\"count\":1}],\"changed\":3}",
        "minecraft:inventory_changed|{\"items\":[{\"id\":\"minecraft:cobblestone\",\"count\":64},{\"id\":\"minecraft:oak_log\",\"count\":3}],\"changed\":1}",
        "minecraft:inventory_changed|{\"items\":[{\"id\":\"minecraft:oak_log\",\"count\":64},{\"id\":\"minecraft:cobblestone\",\"count\":64},{\"id\":\"minecraft:ender_pearl\",\"count\":16},{\"id\":\"minecraft:iron_sword\",\"count\":1}],\"changed\":3}",
        "minecraft:inventory_changed|{\"items\":[{\"id\":\"minecraft:dirt\",\"count\":2},{\"id\":\"minecraft:sand\",\"count\":2},{\"id\":\"minecraft:gravel\",\"count\":2},{\"id\":\"minecraft:stick\",\"count\":2},{\"id\":\"minecraft:torch\",\"count\":2},{\"id\":\"minecraft:wheat\",\"count\":2},{\"id\":\"minecraft:bread\",\"count\":2},{\"id\":\"minecraft:coal\",\"count\":2},{\"id\":\"minecraft:string\",\"count\":2},{\"id\":\"minecraft:bone\",\"count\":2}],\"changed\":9}",
        // 新接入的触发器：每种 2~3 组事件，覆盖命中 / 不命中以及有条件的判据。
        "minecraft:default_block_use|{\"block\":\"minecraft:crafting_table\"}",
        "minecraft:default_block_use|{\"block\":\"minecraft:water\"}",
        "minecraft:any_block_use|{\"block\":\"minecraft:stone\",\"item\":\"minecraft:stick\"}",
        "minecraft:enchanted_item|{\"item\":\"minecraft:diamond_sword\",\"level\":3}",
        "minecraft:enchanted_item|{\"item\":\"minecraft:stone\",\"level\":1}",
        "minecraft:tame_animal|{\"entity\":{\"type\":\"minecraft:wolf\"}}",
        "minecraft:tame_animal|{\"entity\":{\"type\":\"minecraft:cow\"}}",
        "minecraft:bred_animals|{\"parent\":{\"type\":\"minecraft:cow\"},\"partner\":{\"type\":\"minecraft:cow\"},\"child\":{\"type\":\"minecraft:cow\"}}",
        "minecraft:bred_animals|{\"parent\":{\"type\":\"minecraft:wolf\"},\"partner\":{\"type\":\"minecraft:wolf\"},\"child\":{\"type\":\"minecraft:wolf\"}}",
        "minecraft:entity_killed_player|{\"entity\":{\"type\":\"minecraft:zombie\"}}",
        "minecraft:entity_killed_player|{\"entity\":{\"type\":\"minecraft:cow\"}}",
        // 受伤事件的 `damage`：`DamagePredicate` 的数值和伤害来源（类型、直接实体、造成者）。
        // A hurt event's `damage`: the `DamagePredicate` amounts and the source (type, direct
        // entity, cause).
        "minecraft:entity_hurt_player|{\"damage\":{\"dealt\":3.0,\"taken\":3.0,\"blocked\":false,\"type\":{\"type\":\"minecraft:arrow\",\"direct_entity\":{\"type\":\"minecraft:arrow\"},\"source_entity\":{\"type\":\"minecraft:skeleton\"},\"is_direct\":false}}}",
        "minecraft:entity_hurt_player|{\"damage\":{\"dealt\":3.0,\"taken\":0.0,\"blocked\":true,\"type\":{\"type\":\"minecraft:arrow\",\"direct_entity\":{\"type\":\"minecraft:arrow\"},\"source_entity\":{\"type\":\"minecraft:skeleton\"},\"is_direct\":false}}}",
        "minecraft:entity_hurt_player|{\"damage\":{\"dealt\":3.0,\"taken\":0.0,\"blocked\":true,\"type\":{\"type\":\"minecraft:mob_attack\",\"direct_entity\":{\"type\":\"minecraft:zombie\"},\"source_entity\":{\"type\":\"minecraft:zombie\"},\"is_direct\":true}}}",
        "minecraft:entity_hurt_player|{\"damage\":{\"dealt\":2.0,\"taken\":0.0,\"blocked\":true,\"type\":{\"type\":\"minecraft:thrown\",\"direct_entity\":null,\"source_entity\":null,\"is_direct\":true}}}",
        // 玩家打伤生物（`player_hurt_entity`）：重锤下砸 100 / 99.5、挥击、拿剑下砸；箭、光灵箭、
        // 三叉戟、丢了直接实体的箭。
        // A player hurting a mob (`player_hurt_entity`): mace smashes of 100 / 99.5, a plain
        // swing, a smash with a sword; an arrow, a spectral arrow, a trident and an arrow whose
        // direct entity is gone.
        "minecraft:player_hurt_entity|{\"entity\":{\"type\":\"minecraft:zombie\",\"dimension\":\"minecraft:overworld\"},\"damage\":{\"dealt\":100.0,\"taken\":100.0,\"blocked\":false,\"type\":{\"type\":\"minecraft:mace_smash\",\"direct_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"mainhand\":\"minecraft:mace\"}},\"source_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"mainhand\":\"minecraft:mace\"}},\"is_direct\":true}}}",
        "minecraft:player_hurt_entity|{\"entity\":{\"type\":\"minecraft:zombie\",\"dimension\":\"minecraft:overworld\"},\"damage\":{\"dealt\":99.5,\"taken\":99.5,\"blocked\":false,\"type\":{\"type\":\"minecraft:mace_smash\",\"direct_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"mainhand\":\"minecraft:mace\"}},\"source_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"mainhand\":\"minecraft:mace\"}},\"is_direct\":true}}}",
        "minecraft:player_hurt_entity|{\"entity\":{\"type\":\"minecraft:zombie\",\"dimension\":\"minecraft:overworld\"},\"damage\":{\"dealt\":120.0,\"taken\":120.0,\"blocked\":false,\"type\":{\"type\":\"minecraft:player_attack\",\"direct_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"mainhand\":\"minecraft:mace\"}},\"source_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"mainhand\":\"minecraft:mace\"}},\"is_direct\":true}}}",
        "minecraft:player_hurt_entity|{\"entity\":{\"type\":\"minecraft:zombie\",\"dimension\":\"minecraft:overworld\"},\"damage\":{\"dealt\":120.0,\"taken\":120.0,\"blocked\":false,\"type\":{\"type\":\"minecraft:mace_smash\",\"direct_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"mainhand\":\"minecraft:iron_sword\"}},\"source_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"mainhand\":\"minecraft:iron_sword\"}},\"is_direct\":true}}}",
        "minecraft:player_hurt_entity|{\"entity\":{\"type\":\"minecraft:zombie\",\"dimension\":\"minecraft:overworld\"},\"damage\":{\"dealt\":6.0,\"taken\":6.0,\"blocked\":false,\"type\":{\"type\":\"minecraft:arrow\",\"direct_entity\":{\"type\":\"minecraft:arrow\"},\"source_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"mainhand\":\"minecraft:bow\"}},\"is_direct\":false}}}",
        "minecraft:player_hurt_entity|{\"entity\":{\"type\":\"minecraft:zombie\",\"dimension\":\"minecraft:overworld\"},\"damage\":{\"dealt\":6.0,\"taken\":6.0,\"blocked\":false,\"type\":{\"type\":\"minecraft:arrow\",\"direct_entity\":{\"type\":\"minecraft:spectral_arrow\"},\"source_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"mainhand\":\"minecraft:bow\"}},\"is_direct\":false}}}",
        "minecraft:player_hurt_entity|{\"entity\":{\"type\":\"minecraft:zombie\",\"dimension\":\"minecraft:overworld\"},\"damage\":{\"dealt\":8.0,\"taken\":8.0,\"blocked\":false,\"type\":{\"type\":\"minecraft:trident\",\"direct_entity\":{\"type\":\"minecraft:trident\"},\"source_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{}},\"is_direct\":false}}}",
        "minecraft:player_hurt_entity|{\"entity\":{\"type\":\"minecraft:zombie\",\"dimension\":\"minecraft:overworld\"},\"damage\":{\"dealt\":6.0,\"taken\":6.0,\"blocked\":false,\"type\":{\"type\":\"minecraft:arrow\",\"direct_entity\":null,\"source_entity\":{\"type\":\"minecraft:player\",\"dimension\":\"minecraft:overworld\",\"equipment\":{}},\"is_direct\":false}}}",
        "minecraft:killed_by_arrow|{\"victims\":[{\"type\":\"minecraft:phantom\"},{\"type\":\"minecraft:phantom\"}],\"unique_entity_types\":1,\"fired_from_weapon\":\"minecraft:crossbow\"}",
        "minecraft:killed_by_arrow|{\"victims\":[{\"type\":\"minecraft:pillager\"}],\"unique_entity_types\":1,\"fired_from_weapon\":\"minecraft:crossbow\"}",
        "minecraft:killed_by_arrow|{\"victims\":[{\"type\":\"minecraft:cow\"}],\"unique_entity_types\":1,\"fired_from_weapon\":\"minecraft:bow\"}",
        "minecraft:item_durability_changed|{\"item\":\"minecraft:warped_fungus_on_a_stick\",\"durability\":3,\"delta\":-1}",
        "minecraft:item_durability_changed|{\"item\":\"minecraft:diamond_sword\",\"durability\":3,\"delta\":1}",
        "minecraft:fall_from_height|{\"distance\":{\"y\":380.0},\"start_y\":320.0,\"player_y\":-60.0}",
        "minecraft:fall_from_height|{\"distance\":{\"y\":3.0},\"start_y\":20.0,\"player_y\":-60.0}",
        "minecraft:thrown_item_picked_up_by_player|{\"item\":\"minecraft:wheat\",\"entity\":{\"type\":\"minecraft:allay\"}}",
        "minecraft:thrown_item_picked_up_by_player|{\"item\":\"minecraft:stone\",\"entity\":{\"type\":\"minecraft:cow\"}}",
        "minecraft:summoned_entity|{\"entity\":{\"type\":\"minecraft:iron_golem\"}}",
        "minecraft:summoned_entity|{\"entity\":{\"type\":\"minecraft:wither\"}}",
        "minecraft:summoned_entity|{\"entity\":{\"type\":\"minecraft:cow\"}}",
        "minecraft:enter_block|{\"block\":\"minecraft:water\",\"blocks\":\"minecraft:water\"}",
        "minecraft:enter_block|{\"block\":\"minecraft:stone\",\"blocks\":\"minecraft:stone\"}",
        "minecraft:enter_block|{\"block\":\"minecraft:end_gateway\",\"blocks\":\"minecraft:end_gateway\"}",
        "minecraft:filled_bucket|{\"item\":\"minecraft:cod_bucket\"}",
        "minecraft:filled_bucket|{\"item\":\"minecraft:water_bucket\"}",
        "minecraft:filled_bucket|{\"item\":\"minecraft:axolotl_bucket\"}",
        "minecraft:crafter_recipe_crafted|{\"recipes\":\"minecraft:crafter\"}",
        "minecraft:crafter_recipe_crafted|{\"recipes\":\"minecraft:stick\"}",
        // 工作台 / 锻造台的 `recipe_crafted`：配方 ID 加上那一刻的相关物品（空格是空气）。
        // The crafting table / smithing `recipe_crafted`: the recipe id plus the relevant
        // items at that moment (empty cells are air).
        "minecraft:recipe_crafted|{\"recipe_id\":\"minecraft:decorated_pot\",\"ingredients\":[\"minecraft:air\",\"minecraft:angler_pottery_sherd\",\"minecraft:air\",\"minecraft:archer_pottery_sherd\",\"minecraft:air\",\"minecraft:arms_up_pottery_sherd\",\"minecraft:air\",\"minecraft:blade_pottery_sherd\",\"minecraft:air\"]}",
        "minecraft:recipe_crafted|{\"recipe_id\":\"minecraft:decorated_pot\",\"ingredients\":[\"minecraft:air\",\"minecraft:brick\",\"minecraft:air\",\"minecraft:archer_pottery_sherd\",\"minecraft:air\",\"minecraft:brick\",\"minecraft:air\",\"minecraft:blade_pottery_sherd\",\"minecraft:air\"]}",
        "minecraft:recipe_crafted|{\"recipe_id\":\"minecraft:bolt_armor_trim_smithing_template_smithing_trim\",\"ingredients\":[\"minecraft:bolt_armor_trim_smithing_template\",\"minecraft:iron_chestplate\",\"minecraft:iron_ingot\"]}",
        "minecraft:recipe_crafted|{\"recipe_id\":\"minecraft:silence_armor_trim_smithing_template_smithing_trim\",\"ingredients\":[\"minecraft:silence_armor_trim_smithing_template\",\"minecraft:iron_chestplate\",\"minecraft:iron_ingot\"]}",
        "minecraft:recipe_crafted|{\"recipe_id\":\"minecraft:oak_planks\",\"ingredients\":[\"minecraft:oak_log\",\"minecraft:air\",\"minecraft:air\",\"minecraft:air\"]}",
        // 治疗僵尸村民：官方 `CuredZombieVillagerTrigger` 的判据带 zombie / villager
        // 实体谓词；这里给一组满足、一组不满足的输入。
        // Curing a zombie villager: the official trigger has zombie / villager
        // predicates; give one matching and one non-matching input.
        "minecraft:cured_zombie_villager|{\"zombie\":{\"type\":\"minecraft:zombie_villager\"},\"villager\":{\"type\":\"minecraft:villager\"}}",
        "minecraft:cured_zombie_villager|{\"zombie\":{\"type\":\"minecraft:cow\"},\"villager\":{\"type\":\"minecraft:villager\"}}",
        // 不死图腾：`UsedTotemTrigger` 的物品谓词。
        // The totem: `UsedTotemTrigger`'s item predicate.
        "minecraft:used_totem|{\"item\":\"minecraft:totem_of_undying\"}",
        "minecraft:used_totem|{\"item\":\"minecraft:stone\"}",
        // 玩家击杀：被打回去的大火球打死恶魂（`return_to_sender`），近战打死恶魂，箭射死烈焰人。
        // Player kills: a ghast killed by its own fireball knocked back (`return_to_sender`),
        // a ghast killed in melee, and a blaze shot with an arrow.
        "minecraft:player_killed_entity|{\"entity\":{\"type\":\"minecraft:ghast\",\"dimension\":\"minecraft:the_nether\"},\"killing_blow\":{\"type\":\"minecraft:fireball\",\"direct_entity\":{\"type\":\"minecraft:fireball\"},\"source_entity\":{\"type\":\"minecraft:player\"},\"is_direct\":false}}",
        "minecraft:player_killed_entity|{\"entity\":{\"type\":\"minecraft:ghast\",\"dimension\":\"minecraft:the_nether\"},\"killing_blow\":{\"type\":\"minecraft:player_attack\",\"direct_entity\":{\"type\":\"minecraft:player\"},\"source_entity\":{\"type\":\"minecraft:player\"},\"is_direct\":true}}",
        "minecraft:player_killed_entity|{\"entity\":{\"type\":\"minecraft:blaze\",\"dimension\":\"minecraft:the_nether\"},\"killing_blow\":{\"type\":\"minecraft:arrow\",\"direct_entity\":{\"type\":\"minecraft:arrow\"},\"source_entity\":{\"type\":\"minecraft:player\"},\"is_direct\":false}}",
        // 主世界里打死恶魂（`uneasy_alliance` 判被杀实体所在维度）。
        // A ghast killed in the overworld (`uneasy_alliance` checks the victim's dimension).
        "minecraft:player_killed_entity|{\"entity\":{\"type\":\"minecraft:ghast\",\"dimension\":\"minecraft:overworld\"},\"killing_blow\":{\"type\":\"minecraft:player_attack\",\"direct_entity\":{\"type\":\"minecraft:player\"},\"source_entity\":{\"type\":\"minecraft:player\"},\"is_direct\":true},\"player\":{\"dimension\":\"minecraft:overworld\"}}",
        // 「自愿流放」：死者的头盔槽。灾厄旗帜的掠夺者 / 卫道士、白旗帜、空头盔槽、戴灾厄旗帜的僵尸。
        // Voluntary Exile: the victim's head slot. A pillager / vindicator with the ominous
        // banner, a plain white banner, an empty head slot and a zombie wearing the banner.
        "minecraft:player_killed_entity|{\"entity\":{\"type\":\"minecraft:pillager\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"head\":{\"id\":\"minecraft:white_banner\",\"count\":1,\"components\":{\"minecraft:banner_patterns\":[{\"color\":\"cyan\",\"pattern\":\"minecraft:rhombus\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:stripe_bottom\"},{\"color\":\"gray\",\"pattern\":\"minecraft:stripe_center\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:border\"},{\"color\":\"black\",\"pattern\":\"minecraft:stripe_middle\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:half_horizontal\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:circle\"},{\"color\":\"black\",\"pattern\":\"minecraft:border\"}],\"minecraft:item_name\":{\"translate\":\"block.minecraft.ominous_banner\"}}}},\"known_slots\":[\"head\"]},\"killing_blow\":{\"type\":\"minecraft:player_attack\",\"direct_entity\":{\"type\":\"minecraft:player\"},\"source_entity\":{\"type\":\"minecraft:player\"},\"is_direct\":true}}",
        "minecraft:player_killed_entity|{\"entity\":{\"type\":\"minecraft:vindicator\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"head\":{\"id\":\"minecraft:white_banner\",\"count\":1,\"components\":{\"minecraft:banner_patterns\":[{\"color\":\"cyan\",\"pattern\":\"minecraft:rhombus\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:stripe_bottom\"},{\"color\":\"gray\",\"pattern\":\"minecraft:stripe_center\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:border\"},{\"color\":\"black\",\"pattern\":\"minecraft:stripe_middle\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:half_horizontal\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:circle\"},{\"color\":\"black\",\"pattern\":\"minecraft:border\"}],\"minecraft:item_name\":{\"translate\":\"block.minecraft.ominous_banner\"}}}},\"known_slots\":[\"head\"]},\"killing_blow\":{\"type\":\"minecraft:player_attack\",\"direct_entity\":{\"type\":\"minecraft:player\"},\"source_entity\":{\"type\":\"minecraft:player\"},\"is_direct\":true}}",
        "minecraft:player_killed_entity|{\"entity\":{\"type\":\"minecraft:pillager\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"head\":{\"id\":\"minecraft:white_banner\",\"count\":1,\"components\":{}}},\"known_slots\":[\"head\"]},\"killing_blow\":{\"type\":\"minecraft:player_attack\",\"direct_entity\":{\"type\":\"minecraft:player\"},\"source_entity\":{\"type\":\"minecraft:player\"},\"is_direct\":true}}",
        "minecraft:player_killed_entity|{\"entity\":{\"type\":\"minecraft:pillager\",\"dimension\":\"minecraft:overworld\",\"equipment\":{},\"known_slots\":[\"head\"]},\"killing_blow\":{\"type\":\"minecraft:player_attack\",\"direct_entity\":{\"type\":\"minecraft:player\"},\"source_entity\":{\"type\":\"minecraft:player\"},\"is_direct\":true}}",
        "minecraft:player_killed_entity|{\"entity\":{\"type\":\"minecraft:zombie\",\"dimension\":\"minecraft:overworld\",\"equipment\":{\"head\":{\"id\":\"minecraft:white_banner\",\"count\":1,\"components\":{\"minecraft:banner_patterns\":[{\"color\":\"cyan\",\"pattern\":\"minecraft:rhombus\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:stripe_bottom\"},{\"color\":\"gray\",\"pattern\":\"minecraft:stripe_center\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:border\"},{\"color\":\"black\",\"pattern\":\"minecraft:stripe_middle\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:half_horizontal\"},{\"color\":\"light_gray\",\"pattern\":\"minecraft:circle\"},{\"color\":\"black\",\"pattern\":\"minecraft:border\"}],\"minecraft:item_name\":{\"translate\":\"block.minecraft.ominous_banner\"}}}},\"known_slots\":[\"head\"]},\"killing_blow\":{\"type\":\"minecraft:player_attack\",\"direct_entity\":{\"type\":\"minecraft:player\"},\"source_entity\":{\"type\":\"minecraft:player\"},\"is_direct\":true}}",
        // 骑炽足兽时诡异菌钓竿掉耐久（`ride_strider` 判玩家的载具）；骑猪、不骑都不算。
        // The warped fungus on a stick loses durability while riding a strider
        // (`ride_strider` checks the player's vehicle); a pig or no vehicle does not count.
        "minecraft:item_durability_changed|{\"item\":\"minecraft:warped_fungus_on_a_stick\",\"durability\":3,\"delta\":-1,\"player\":{\"vehicle\":{\"type\":\"minecraft:strider\"},\"dimension\":\"minecraft:the_nether\"}}",
        "minecraft:item_durability_changed|{\"item\":\"minecraft:warped_fungus_on_a_stick\",\"durability\":3,\"delta\":-1,\"player\":{\"vehicle\":{\"type\":\"minecraft:pig\"},\"dimension\":\"minecraft:overworld\"}}",
        "minecraft:item_durability_changed|{\"item\":\"minecraft:warped_fungus_on_a_stick\",\"durability\":3,\"delta\":-1,\"player\":{\"vehicle\":null,\"dimension\":\"minecraft:overworld\"}}",
        // 骑着载具在岩浆里走：`DistanceTrigger` 按起点和终点算水平距离，玩家要在主世界骑炽足兽。
        // Riding through lava: `DistanceTrigger` measures the horizontal distance from start to
        // end; the player must ride a strider in the overworld.
        "minecraft:ride_entity_in_lava|{\"start\":[0.5,64.0,0.5],\"end\":[60.5,64.0,0.5],\"player\":{\"vehicle\":{\"type\":\"minecraft:strider\"},\"dimension\":\"minecraft:overworld\"}}",
        "minecraft:ride_entity_in_lava|{\"start\":[0.5,64.0,0.5],\"end\":[35.85,70.0,35.85],\"player\":{\"vehicle\":{\"type\":\"minecraft:strider\"},\"dimension\":\"minecraft:overworld\"}}",
        "minecraft:ride_entity_in_lava|{\"start\":[0.5,64.0,0.5],\"end\":[30.5,64.0,30.5],\"player\":{\"vehicle\":{\"type\":\"minecraft:strider\"},\"dimension\":\"minecraft:overworld\"}}",
        "minecraft:ride_entity_in_lava|{\"start\":[0.5,64.0,0.5],\"end\":[60.5,64.0,0.5],\"player\":{\"vehicle\":{\"type\":\"minecraft:strider\"},\"dimension\":\"minecraft:the_nether\"}}",
        // 生物捡起玩家扔的东西：成年猪灵捡金锭，玩家没穿金甲才算（`distract_piglin`）。
        // A mob picks up what a player threw: an adult piglin and gold, only without gold armour
        // on the player (`distract_piglin`).
        "minecraft:thrown_item_picked_up_by_entity|{\"item\":\"minecraft:gold_ingot\",\"entity\":{\"type\":\"minecraft:piglin\",\"flags\":{\"is_baby\":false}},\"player\":{\"vehicle\":null,\"dimension\":\"minecraft:the_nether\",\"equipment\":{}}}",
        "minecraft:thrown_item_picked_up_by_entity|{\"item\":\"minecraft:gold_ingot\",\"entity\":{\"type\":\"minecraft:piglin\",\"flags\":{\"is_baby\":false}},\"player\":{\"vehicle\":null,\"dimension\":\"minecraft:the_nether\",\"equipment\":{\"head\":\"minecraft:golden_helmet\"}}}",
        "minecraft:thrown_item_picked_up_by_entity|{\"item\":\"minecraft:gold_ingot\",\"entity\":{\"type\":\"minecraft:piglin\",\"flags\":{\"is_baby\":true}},\"player\":{\"vehicle\":null,\"dimension\":\"minecraft:the_nether\",\"equipment\":{}}}",
        "minecraft:thrown_item_picked_up_by_entity|{\"item\":\"minecraft:stone\",\"entity\":{\"type\":\"minecraft:piglin\",\"flags\":{\"is_baby\":false}},\"player\":{\"vehicle\":null,\"dimension\":\"minecraft:the_nether\",\"equipment\":{}}}",
        // 玩家拿着东西右键生物：金锭给成年猪灵（`distract_piglin_directly`）、刷子刷犰狳、
        // 火把花种子喂小嗅探兽。
        // A player right-clicks a mob holding an item: gold to an adult piglin
        // (`distract_piglin_directly`), a brush on an armadillo, torchflower seeds to a snifflet.
        "minecraft:target_hit|{\"signal_strength\":15,\"projectile\":{\"type\":\"minecraft:arrow\",\"distance\":{\"x\":29.9999999,\"y\":0,\"z\":0,\"horizontal_sqr\":900,\"absolute_sqr\":900}}}",
        "minecraft:target_hit|{\"signal_strength\":15,\"projectile\":{\"type\":\"minecraft:arrow\",\"distance\":{\"x\":29,\"y\":0,\"z\":0,\"horizontal_sqr\":841,\"absolute_sqr\":841}}}",
        "minecraft:player_interacted_with_entity|{\"item\":\"minecraft:armadillo_scute\",\"entity\":{\"type\":\"minecraft:wolf\",\"equipment\":{\"body\":{\"id\":\"minecraft:wolf_armor\",\"count\":1,\"components\":{\"minecraft:damage\":0}}}}}",
        "minecraft:player_interacted_with_entity|{\"item\":\"minecraft:armadillo_scute\",\"entity\":{\"type\":\"minecraft:wolf\",\"equipment\":{\"body\":{\"id\":\"minecraft:wolf_armor\",\"count\":1,\"components\":{\"minecraft:damage\":1}}}}}",
        "minecraft:player_interacted_with_entity|{\"item\":\"minecraft:armadillo_scute\",\"entity\":{\"type\":\"minecraft:wolf\",\"equipment\":{\"body\":{\"id\":\"minecraft:wolf_armor\",\"count\":1,\"components\":{\"!minecraft:damage\":{}}}}}}",
        "minecraft:player_killed_entity|{\"entity\":{\"type\":\"minecraft:skeleton\",\"equipment\":{},\"distance\":{\"x\":50,\"y\":80,\"z\":0,\"horizontal_sqr\":2500,\"absolute_sqr\":8900}},\"killing_blow\":{\"type\":\"minecraft:arrow\",\"direct_entity\":{\"type\":\"minecraft:arrow\"},\"source_entity\":{\"type\":\"minecraft:player\"},\"is_direct\":false}}",
        "minecraft:player_killed_entity|{\"entity\":{\"type\":\"minecraft:skeleton\",\"equipment\":{},\"distance\":{\"x\":49,\"y\":80,\"z\":0,\"horizontal_sqr\":2401,\"absolute_sqr\":8801}},\"killing_blow\":{\"type\":\"minecraft:arrow\",\"direct_entity\":{\"type\":\"minecraft:arrow\"},\"source_entity\":{\"type\":\"minecraft:player\"},\"is_direct\":false}}",
        "minecraft:player_interacted_with_entity|{\"item\":\"minecraft:gold_ingot\",\"entity\":{\"type\":\"minecraft:piglin\",\"flags\":{\"is_baby\":false}},\"player\":{\"vehicle\":null,\"dimension\":\"minecraft:the_nether\",\"equipment\":{}}}",
        "minecraft:player_interacted_with_entity|{\"item\":\"minecraft:gold_ingot\",\"entity\":{\"type\":\"minecraft:piglin\",\"flags\":{\"is_baby\":false}},\"player\":{\"vehicle\":null,\"dimension\":\"minecraft:the_nether\",\"equipment\":{\"feet\":\"minecraft:golden_boots\"}}}",
        "minecraft:player_interacted_with_entity|{\"item\":\"minecraft:brush\",\"entity\":{\"type\":\"minecraft:armadillo\",\"flags\":{\"is_baby\":false}},\"player\":{\"vehicle\":null,\"dimension\":\"minecraft:overworld\",\"equipment\":{}}}",
        "minecraft:player_interacted_with_entity|{\"item\":\"minecraft:torchflower_seeds\",\"entity\":{\"type\":\"minecraft:sniffer\",\"flags\":{\"is_baby\":true}},\"player\":{\"vehicle\":null,\"dimension\":\"minecraft:overworld\",\"equipment\":{}}}",
        // 新接上的 13 个触发器和 `spear_mobs`：每种至少一条命中官方判据、一条不命中。
        // The 13 newly connected triggers and `spear_mobs`: at least one input matching an
        // official criterion and one that does not, per trigger.
        "minecraft:spear_mobs|{\"count\":5}",
        "minecraft:spear_mobs|{\"count\":4}",
        "minecraft:brewed_potion|{\"potion\":\"minecraft:awkward\"}",
        "minecraft:player_generates_container_loot|{\"loot_table\":\"minecraft:chests/bastion_bridge\"}",
        "minecraft:player_generates_container_loot|{\"loot_table\":\"minecraft:archaeology/desert_well\"}",
        "minecraft:player_generates_container_loot|{\"loot_table\":\"minecraft:chests/simple_dungeon\"}",
        "minecraft:hero_of_the_village|{}",
        "minecraft:avoid_vibration|{}",
        "minecraft:levitation|{\"start\":[0.5,64.0,0.5],\"end\":[0.5,115.0,0.5],\"duration\":60}",
        "minecraft:levitation|{\"start\":[0.5,64.0,0.5],\"end\":[0.5,110.0,0.5],\"duration\":60}",
        "minecraft:slide_down_block|{\"block\":\"minecraft:honey_block\"}",
        "minecraft:slide_down_block|{\"block\":\"minecraft:slime_block\"}",
        "minecraft:bee_nest_destroyed|{\"block\":\"minecraft:bee_nest\",\"item\":{\"id\":\"minecraft:diamond_pickaxe\",\"count\":1,\"components\":{\"minecraft:enchantments\":{\"minecraft:silk_touch\":1}}},\"num_bees_inside\":3}",
        "minecraft:bee_nest_destroyed|{\"block\":\"minecraft:bee_nest\",\"item\":{\"id\":\"minecraft:diamond_pickaxe\",\"count\":1,\"components\":{}},\"num_bees_inside\":3}",
        "minecraft:bee_nest_destroyed|{\"block\":\"minecraft:bee_nest\",\"item\":{\"id\":\"minecraft:diamond_pickaxe\",\"count\":1,\"components\":{\"minecraft:enchantments\":{\"minecraft:silk_touch\":1}}},\"num_bees_inside\":2}",
        "minecraft:bee_nest_destroyed|{\"block\":\"minecraft:beehive\",\"item\":{\"id\":\"minecraft:diamond_pickaxe\",\"count\":1,\"components\":{\"minecraft:enchantments\":{\"minecraft:silk_touch\":1}}},\"num_bees_inside\":3}",
        // 闪电的 `distance` 是玩家（原点）到闪电的差：Java 侧把假闪电放在 (x, y, z)。
        // The bolt's `distance` is from the player (the origin); Java puts the fake bolt at
        // (x, y, z).
        "minecraft:lightning_strike|{\"lightning\":{\"type\":\"minecraft:lightning_bolt\",\"distance\":{\"x\":10.0,\"y\":0.0,\"z\":0.0,\"horizontal_sqr\":100.0,\"absolute_sqr\":100.0},\"lightning\":{\"blocks_set_on_fire\":0}},\"bystanders\":[{\"type\":\"minecraft:cow\"},{\"type\":\"minecraft:villager\"}]}",
        "minecraft:lightning_strike|{\"lightning\":{\"type\":\"minecraft:lightning_bolt\",\"distance\":{\"x\":10.0,\"y\":0.0,\"z\":0.0,\"horizontal_sqr\":100.0,\"absolute_sqr\":100.0},\"lightning\":{\"blocks_set_on_fire\":2}},\"bystanders\":[{\"type\":\"minecraft:villager\"}]}",
        "minecraft:lightning_strike|{\"lightning\":{\"type\":\"minecraft:lightning_bolt\",\"distance\":{\"x\":10.0,\"y\":0.0,\"z\":0.0,\"horizontal_sqr\":100.0,\"absolute_sqr\":100.0},\"lightning\":{\"blocks_set_on_fire\":0}},\"bystanders\":[{\"type\":\"minecraft:cow\"}]}",
        "minecraft:lightning_strike|{\"lightning\":{\"type\":\"minecraft:lightning_bolt\",\"distance\":{\"x\":31.0,\"y\":0.0,\"z\":0.0,\"horizontal_sqr\":961.0,\"absolute_sqr\":961.0},\"lightning\":{\"blocks_set_on_fire\":0}},\"bystanders\":[{\"type\":\"minecraft:villager\"}]}",
        "minecraft:lightning_strike|{\"lightning\":{\"type\":\"minecraft:lightning_bolt\",\"distance\":{\"x\":10.0,\"y\":0.0,\"z\":0.0,\"horizontal_sqr\":100.0,\"absolute_sqr\":100.0},\"lightning\":{\"blocks_set_on_fire\":0}},\"bystanders\":[]}",
        "minecraft:channeled_lightning|{\"victims\":[{\"type\":\"minecraft:villager\"}]}",
        "minecraft:channeled_lightning|{\"victims\":[{\"type\":\"minecraft:cow\"},{\"type\":\"minecraft:villager\"}]}",
        "minecraft:channeled_lightning|{\"victims\":[{\"type\":\"minecraft:cow\"}]}",
        "minecraft:channeled_lightning|{\"victims\":[]}",
        "minecraft:fall_after_explosion|{\"start\":[0.5,64.0,0.5],\"end\":[0.5,72.0,0.5],\"cause\":{\"type\":\"minecraft:wind_charge\"}}",
        "minecraft:fall_after_explosion|{\"start\":[0.5,64.0,0.5],\"end\":[0.5,70.0,0.5],\"cause\":{\"type\":\"minecraft:wind_charge\"}}",
        "minecraft:fall_after_explosion|{\"start\":[0.5,64.0,0.5],\"end\":[0.5,72.0,0.5],\"cause\":{\"type\":\"minecraft:tnt\"}}",
        "minecraft:fall_after_explosion|{\"start\":[0.5,64.0,0.5],\"end\":[0.5,72.0,0.5],\"cause\":null}",
        "minecraft:kill_mob_near_sculk_catalyst|{\"entity\":{\"type\":\"minecraft:zombie\",\"dimension\":\"minecraft:overworld\"}}",
        "minecraft:allay_drop_item_on_block|{\"block\":\"minecraft:note_block\",\"item\":\"minecraft:cake\"}",
        "minecraft:allay_drop_item_on_block|{\"block\":\"minecraft:stone\",\"item\":\"minecraft:cake\"}",
        "minecraft:allay_drop_item_on_block|{\"block\":\"minecraft:note_block\",\"item\":\"minecraft:bread\"}",
        "minecraft:player_sheared_equipment|{\"item\":\"minecraft:wolf_armor\",\"entity\":{\"type\":\"minecraft:wolf\"}}",
        "minecraft:player_sheared_equipment|{\"item\":\"minecraft:saddle\",\"entity\":{\"type\":\"minecraft:wolf\"}}",
        "minecraft:player_sheared_equipment|{\"item\":\"minecraft:wolf_armor\",\"entity\":{\"type\":\"minecraft:horse\"}}",
        // 品种组件（`minecraft:components` 子谓词）：驯服的猫 / 狼、拴住的青蛙。
        // Variant components (the `minecraft:components` sub-predicate): tamed cats and
        // wolves, leashed frogs.
        "minecraft:tame_animal|{\"entity\":{\"type\":\"minecraft:cat\",\"components\":{\"minecraft:cat/variant\":\"minecraft:black\"}}}",
        "minecraft:tame_animal|{\"entity\":{\"type\":\"minecraft:wolf\",\"components\":{\"minecraft:wolf/variant\":\"minecraft:ashen\"}}}",
        "minecraft:player_interacted_with_entity|{\"item\":\"minecraft:lead\",\"entity\":{\"type\":\"minecraft:frog\",\"components\":{\"minecraft:frog/variant\":\"minecraft:cold\"}}}",
        "minecraft:player_interacted_with_entity|{\"item\":\"minecraft:stick\",\"entity\":{\"type\":\"minecraft:frog\",\"components\":{\"minecraft:frog/variant\":\"minecraft:warm\"}}}",
        // 内置进度没用到、或者之前没有事件的触发器：物品谓词、效果谓词（含 `source`）、交易、
        // 配方解锁、钓鱼、信标、换维度和下界旅行、末影之眼，以及只有 player 谓词的几种。
        // Triggers that built-in advancements do not use or that had no events: item
        // predicates, effect predicates (with `source`), trades, recipe unlocks, fishing,
        // beacons, dimension changes and nether travel, ender eyes, and the player-only ones.
        "minecraft:shot_crossbow|{\"item\":\"minecraft:crossbow\"}",
        "minecraft:shot_crossbow|{\"item\":\"minecraft:bow\"}",
        "minecraft:using_item|{\"item\":\"minecraft:spyglass\"}",
        "minecraft:using_item|{\"item\":\"minecraft:bread\"}",
        "minecraft:effects_changed|{\"effects\":[{\"id\":\"minecraft:speed\",\"amplifier\":1,\"duration\":200,\"ambient\":false,\"visible\":true}]}",
        "minecraft:effects_changed|{\"effects\":[{\"id\":\"minecraft:speed\",\"amplifier\":0,\"duration\":40,\"ambient\":true,\"visible\":false},{\"id\":\"minecraft:regeneration\",\"amplifier\":0,\"duration\":100,\"ambient\":false,\"visible\":true}],\"source\":{\"type\":\"minecraft:axolotl\"}}",
        "minecraft:effects_changed|{\"effects\":[],\"source\":{\"type\":\"minecraft:cow\"}}",
        "minecraft:effects_changed|{\"effects\":[]}",
        "minecraft:villager_trade|{\"item\":\"minecraft:bread\",\"villager\":{\"type\":\"minecraft:villager\"}}",
        "minecraft:villager_trade|{\"item\":\"minecraft:stone\",\"villager\":{\"type\":\"minecraft:cow\"}}",
        "minecraft:recipe_unlocked|{\"recipe\":\"minecraft:blaze_powder\"}",
        "minecraft:recipe_unlocked|{\"recipe\":\"minecraft:stone_bricks\"}",
        "minecraft:fishing_rod_hooked|{\"rod\":\"minecraft:fishing_rod\",\"entity\":{\"type\":\"minecraft:fishing_bobber\"},\"items\":[\"minecraft:cod\"]}",
        "minecraft:fishing_rod_hooked|{\"rod\":\"minecraft:fishing_rod\",\"entity\":{\"type\":\"minecraft:fishing_bobber\"},\"items\":[\"minecraft:stick\",\"minecraft:pufferfish\"]}",
        "minecraft:fishing_rod_hooked|{\"rod\":\"minecraft:fishing_rod\",\"entity\":{\"type\":\"minecraft:fishing_bobber\"},\"items\":[\"minecraft:stick\"]}",
        "minecraft:construct_beacon|{\"level\":1}",
        "minecraft:construct_beacon|{\"level\":4}",
        "minecraft:construct_beacon|{\"level\":0}",
        "minecraft:changed_dimension|{\"from\":\"minecraft:overworld\",\"to\":\"minecraft:the_nether\"}",
        "minecraft:changed_dimension|{\"from\":\"minecraft:the_nether\",\"to\":\"minecraft:the_end\"}",
        "minecraft:changed_dimension|{\"from\":\"minecraft:the_end\",\"to\":\"minecraft:overworld\"}",
        "minecraft:nether_travel|{\"start\":{\"x\":0.0,\"y\":64.0,\"z\":0.0,\"dimension\":\"minecraft:overworld\"},\"now\":[8000.0,70.0,0.0],\"distance\":{\"x\":8000.0,\"y\":6.0,\"z\":0.0,\"horizontal_sqr\":64000000.0,\"absolute_sqr\":64000036.0}}",
        "minecraft:nether_travel|{\"start\":{\"x\":0.0,\"y\":64.0,\"z\":0.0,\"dimension\":\"minecraft:overworld\"},\"now\":[3000.0,64.0,4000.0],\"distance\":{\"x\":3000.0,\"y\":0.0,\"z\":4000.0,\"horizontal_sqr\":25000000.0,\"absolute_sqr\":25000000.0}}",
        "minecraft:used_ender_eye|{\"distance_sqr\":400.0}",
        "minecraft:used_ender_eye|{\"distance_sqr\":4.0}",
        "minecraft:slept_in_bed|{}",
        "minecraft:started_riding|{}",
        "minecraft:voluntary_exile|{}",
        "minecraft:impossible|{}",
    };

    /**
     * 内置进度没用到的触发器和条件：照官方 `Criterion.CODEC` 解析成真实实例，和内置判据一起判。
     * 每项是「触发器|条件 JSON」。
     *
     * Triggers and conditions the built-in advancements do not use, parsed into real instances
     * through the official `Criterion.CODEC` and judged with the built-in criteria. Each entry
     * is "trigger|conditions JSON".
     */
    private static final String[] EXTRA_CRITERIA = {
        "minecraft:any_block_use|{}",
        "minecraft:default_block_use|{}",
        "minecraft:any_block_use|{\"location\":{\"type\":\"minecraft:match_tool\",\"predicate\":{\"items\":\"minecraft:stick\"}}}",
        "minecraft:any_block_use|{\"location\":{\"type\":\"minecraft:all_of\",\"terms\":[{\"type\":\"minecraft:match_block\",\"blocks\":\"minecraft:lever\",\"state\":{\"powered\":\"true\"}},{\"type\":\"minecraft:match_tool\",\"predicate\":{\"items\":\"minecraft:stick\"}}]}}",
        "minecraft:default_block_use|{\"location\":{\"type\":\"minecraft:location_check\",\"predicate\":{\"block\":{\"blocks\":\"minecraft:lever\"}}}}",
        "minecraft:default_block_use|{\"location\":{\"type\":\"minecraft:match_block\",\"blocks\":\"minecraft:lever\",\"state\":{\"powered\":\"false\"}}}",
        "minecraft:item_used_on_block|{\"location\":{\"type\":\"minecraft:inverted\",\"term\":{\"type\":\"minecraft:match_tool\",\"predicate\":{\"items\":\"#minecraft:axes\"}}}}",
        "minecraft:used_ender_eye|{}",
        "minecraft:used_ender_eye|{\"distance\":{\"min\":10.0}}",
        "minecraft:used_ender_eye|{\"distance\":{\"max\":5.0}}",
        "minecraft:voluntary_exile|{}",
        "minecraft:started_riding|{}",
        "minecraft:shot_crossbow|{}",
        "minecraft:using_item|{\"item\":{\"items\":\"minecraft:spyglass\"}}",
        "minecraft:effects_changed|{}",
        "minecraft:effects_changed|{\"effects\":{\"minecraft:speed\":{\"amplifier\":{\"min\":1}}}}",
        "minecraft:effects_changed|{\"effects\":{\"minecraft:speed\":{\"ambient\":true,\"visible\":false}}}",
        "minecraft:effects_changed|{\"effects\":{\"minecraft:speed\":{\"duration\":{\"max\":100}},\"minecraft:regeneration\":{}}}",
        "minecraft:effects_changed|{\"effects\":{}}",
        "minecraft:villager_trade|{\"item\":{\"items\":\"minecraft:bread\"}}",
        "minecraft:villager_trade|{\"villager\":{\"type\":\"minecraft:entity_properties\",\"entity\":\"this\",\"predicate\":{\"minecraft:entity_type\":\"minecraft:villager\"}}}",
        "minecraft:fishing_rod_hooked|{\"rod\":{\"items\":\"minecraft:fishing_rod\"}}",
        "minecraft:fishing_rod_hooked|{\"entity\":{\"type\":\"minecraft:entity_properties\",\"entity\":\"this\",\"predicate\":{\"minecraft:entity_type\":\"minecraft:fishing_bobber\"}}}",
        "minecraft:construct_beacon|{}",
        "minecraft:construct_beacon|{\"level\":{\"max\":2}}",
        "minecraft:changed_dimension|{\"from\":\"minecraft:the_end\"}",
        "minecraft:changed_dimension|{}",
        "minecraft:nether_travel|{\"distance\":{\"absolute\":{\"max\":6000.0}}}",
        "minecraft:nether_travel|{\"distance\":{\"x\":{\"min\":5000.0}}}",
        "minecraft:recipe_unlocked|{\"recipes\":[\"minecraft:stone_bricks\",\"minecraft:torch\"]}",
        "minecraft:inventory_changed|{}",
        "minecraft:inventory_changed|{\"slots\":{\"full\":{\"min\":3},\"empty\":{\"max\":39}}}",
        "minecraft:inventory_changed|{\"slots\":{\"occupied\":10},\"items\":[{\"items\":\"minecraft:bone\"}]}",
        "minecraft:inventory_changed|{\"items\":[{\"items\":\"#minecraft:logs\",\"count\":{\"min\":2,\"max\":10}}]}",
        "minecraft:inventory_changed|{\"items\":[{\"items\":\"#minecraft:logs\"},{\"items\":\"minecraft:cobblestone\",\"count\":64}]}",
        "minecraft:inventory_changed|{\"items\":[{\"count\":64}]}",
    };

    /** 事件里用到的实体类型名字 → 官方假世界里的空实体。 */
    private static final Map<String, Entity> ENTITIES = new HashMap<>();
    private static final Map<String, Item> ITEMS = new HashMap<>();
    private static final Map<String, BlockState> STATES = new HashMap<>();
    private static ServerLevel LEVEL;
    /** 下界的假世界：实体 / 位置谓词的 `dimension` 按它判。 */
    private static ServerLevel NETHER;
    private static ServerPlayer PLAYER;
    /** 事件里 `"flags":{"is_baby":true}` 的实体：同类型的幼年假实体。 */
    private static final Map<String, Entity> BABIES = new HashMap<>();
    private static ContextKeySet ENTITY_SET;
    private static HolderLookup.Provider REGISTRIES;

    private AdvancementTriggerOracle() {
    }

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
        System.setOut(log);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
        repository.reload();
        repository.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                        new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected());
                Writer out = new BufferedWriter(
                        new OutputStreamWriter(stdout, StandardCharsets.UTF_8), 1 << 20)) {
            HolderLookup.Provider registries = loadRegistries(resources);
            JsonObject header = new JsonObject();
            header.addProperty("type", "header");
            header.addProperty("version", SharedConstants.getCurrentVersion().id());
            write(out, header);
            REGISTRIES = registries;
            initScene(registries);
            // 官方 `ServerAdvancementManager` 里的判据就是 `Criterion.CODEC`
            // 解析出来的真实实例，不需要再从 JSON 重新解析。
            // 触发器名字从 `minecraft:trigger_type` 注册表反查。
            var triggerNames = new java.util.IdentityHashMap<Object, String>();
            ((RegistryAccess) registries)
                    .lookupOrThrow(Registries.TRIGGER_TYPE)
                    .listElements()
                    .forEach(holder -> triggerNames.put(holder.value(),
                            holder.key().identifier().toString()));
            JsonObject definitions = GSON.fromJson(new java.io.InputStreamReader(
                    new java.io.FileInputStream(
                            "../../crates/mc-bamboo-data/src/generated/advancements.json"),
                    StandardCharsets.UTF_8), JsonObject.class)
                    .getAsJsonObject("advancements");
            ServerAdvancementManager manager = new ServerAdvancementManager(registries);
            for (AdvancementHolder holder : manager.getAllAdvancements()) {
                String id = holder.id().toString();
                JsonObject exported = definitions.getAsJsonObject(id);
                if (exported == null) continue;
                JsonObject criteriaJson = exported.getAsJsonObject("criteria");
                for (var entry : holder.value().criteria().entrySet()) {
                    String criterionName = entry.getKey();
                    Criterion<?> criterion = entry.getValue();
                    String name = triggerNames.getOrDefault(criterion.trigger(), "");
                    if (name.isEmpty()) continue;
                    Object instance = criterion.triggerInstance();
                    JsonElement conditionsJson = criteriaJson != null
                            && criteriaJson.has(criterionName)
                            && criteriaJson.getAsJsonObject(criterionName).has("conditions")
                            ? criteriaJson.getAsJsonObject(criterionName).get("conditions")
                            : null;
                    String conditions = GSON.toJson(conditionsJson);
                    for (String event : EVENTS) {
                        String[] parts = event.split("\\|", 2);
                        if (!parts[0].equals(name)) continue;
                        boolean official = matches(instance, name, parts[1]);
                        JsonObject line = new JsonObject();
                        line.addProperty("type", "trigger");
                        line.addProperty("id", id);
                        line.addProperty("criterion", criterionName);
                        line.addProperty("trigger", name);
                        line.addProperty("event", event);
                        line.addProperty("official", official);
                        line.addProperty("conditions", conditions);
                        write(out, line);
                    }
                }
            }
            var ops = registries.createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE);
            for (int index = 0; index < EXTRA_CRITERIA.length; index++) {
                String[] parts = EXTRA_CRITERIA[index].split("\\|", 2);
                JsonObject criterionJson = new JsonObject();
                criterionJson.addProperty("trigger", parts[0]);
                JsonElement conditionsJson = GSON.fromJson(parts[1], JsonElement.class);
                criterionJson.add("conditions", conditionsJson);
                Criterion<?> criterion = Criterion.CODEC.parse(ops, criterionJson).getOrThrow();
                Object instance = criterion.triggerInstance();
                for (String event : EVENTS) {
                    String[] eventParts = event.split("\\|", 2);
                    if (!eventParts[0].equals(parts[0])) continue;
                    JsonObject line = new JsonObject();
                    line.addProperty("type", "trigger");
                    line.addProperty("id", "extra:" + index);
                    line.addProperty("criterion", "extra");
                    line.addProperty("trigger", parts[0]);
                    line.addProperty("event", event);
                    line.addProperty("official", matches(instance, parts[0], eventParts[1]));
                    line.addProperty("conditions", GSON.toJson(conditionsJson));
                    write(out, line);
                }
            }
            JsonObject end = new JsonObject();
            end.addProperty("type", "end");
            write(out, end);
            out.flush();
        }
    }

    /** 假世界：只给触发器实例的实体谓词 / 物品谓词 / 位置谓词必要的对象。 */
    private static void initScene(HolderLookup.Provider registries) throws Exception {
        // `ServerLevel` 用 Unsafe 造空壳：LootParams.Builder 只保存它，实体谓词
        // 的 `entity_type` / `distance` 子谓词和 `LocationPredicate.matches` 会在
        // 下面按事件值替换；方块状态、维度、群系都不参与这组题。
        LEVEL = (ServerLevel) UNSAFE.allocateInstance(OracleLevel.class);
        NETHER = (ServerLevel) UNSAFE.allocateInstance(OracleLevel.class);
        PLAYER = (ServerPlayer) UNSAFE.allocateInstance(ServerPlayer.class);
        set(Entity.class, PLAYER, "level", LEVEL);
        set(Entity.class, PLAYER, "position", Vec3.ZERO);
        set(Entity.class, PLAYER, "type", net.minecraft.world.entity.EntityTypes.PLAYER);
        set(net.minecraft.world.entity.LivingEntity.class, PLAYER, "equipment",
                new net.minecraft.world.entity.EntityEquipment());
        Object server = UNSAFE.allocateInstance(
                net.minecraft.server.dedicated.DedicatedServer.class);
        set(net.minecraft.server.MinecraftServer.class, server, "debugSubscribers",
                new net.minecraft.util.debug.ServerDebugSubscribers(
                        (net.minecraft.server.MinecraftServer) server));
        set(ServerLevel.class, LEVEL, "server", server);
        // `Entity` 构造函数向 `ServerLevel.getNextEntityId` 要一个 id，假世界的
        // 区块源只要能答「这个 id 没人用」即可。
        Object chunkSource = UNSAFE.allocateInstance(
                net.minecraft.server.level.ServerChunkCache.class);
        Object chunkMap = UNSAFE.allocateInstance(net.minecraft.server.level.ChunkMap.class);
        set(net.minecraft.server.level.ChunkMap.class, chunkMap, "entityMap",
                new it.unimi.dsi.fastutil.ints.Int2ObjectOpenHashMap<>());
        set(net.minecraft.server.level.ServerChunkCache.class, chunkSource, "chunkMap", chunkMap);
        set(ServerLevel.class, LEVEL, "chunkSource", chunkSource);
        // `Entity.defineSynchedData` 读假世界的注册表，牛要查品种 HolderSet。
        set(net.minecraft.world.level.Level.class, LEVEL, "registryAccess",
                (RegistryAccess) registries);
        set(net.minecraft.world.level.Level.class, LEVEL, "dimension",
                net.minecraft.world.level.Level.OVERWORLD);
        for (String name : new String[]{"server", "chunkSource"}) {
            Field shared = ServerLevel.class.getDeclaredField(name);
            shared.setAccessible(true);
            set(ServerLevel.class, NETHER, name, shared.get(LEVEL));
        }
        set(net.minecraft.world.level.Level.class, NETHER, "registryAccess",
                (RegistryAccess) registries);
        set(net.minecraft.world.level.Level.class, NETHER, "dimension",
                net.minecraft.world.level.Level.NETHER);
        ENTITY_SET = LootContextParamSets.ADVANCEMENT_ENTITY;
        for (String name : new String[]{"minecraft:cow", "minecraft:wolf", "minecraft:zombie",
                "minecraft:phantom", "minecraft:pillager", "minecraft:iron_golem",
                "minecraft:wither", "minecraft:allay", "minecraft:ghast", "minecraft:blaze",
                "minecraft:fireball", "minecraft:player", "minecraft:arrow", "minecraft:piglin",
                "minecraft:strider", "minecraft:pig", "minecraft:armadillo", "minecraft:sniffer",
                "minecraft:villager", "minecraft:wind_charge", "minecraft:tnt", "minecraft:horse",
                "minecraft:skeleton", "minecraft:spectral_arrow", "minecraft:trident",
                "minecraft:vindicator", "minecraft:axolotl", "minecraft:fishing_bobber"}) {
            EntityType<?> type = BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(name));
            for (boolean baby : new boolean[]{false, true}) {
                Entity entity = new Cow(net.minecraft.world.entity.EntityTypes.COW, LEVEL);
                set(Entity.class, entity, "type", type);
                set(Entity.class, entity, "level", LEVEL);
                set(Entity.class, entity, "position", Vec3.ZERO);
                if (baby) {
                    set(net.minecraft.world.entity.AgeableMob.class, entity, "age", -24000);
                    BABIES.put(name, entity);
                } else {
                    ENTITIES.put(name, entity);
                }
            }
        }
        for (String name : new String[]{"minecraft:oak_log", "minecraft:stone", "minecraft:bread",
                "minecraft:crafting_table", "minecraft:diamond_sword", "minecraft:crossbow",
                "minecraft:bow", "minecraft:warped_fungus_on_a_stick", "minecraft:wheat",
                "minecraft:cod_bucket", "minecraft:water_bucket", "minecraft:axolotl_bucket",
                "minecraft:totem_of_undying", "minecraft:gold_ingot", "minecraft:golden_helmet",
                "minecraft:golden_boots", "minecraft:brush", "minecraft:torchflower_seeds",
                "minecraft:wolf_armor", "minecraft:armadillo_scute", "minecraft:saddle", "minecraft:cake",
                "minecraft:diamond_pickaxe", "minecraft:lead", "minecraft:stick",
                "minecraft:mace", "minecraft:iron_sword", "minecraft:white_banner",
                "minecraft:spyglass", "minecraft:fishing_rod", "minecraft:cod", "minecraft:pufferfish"}) {
            ITEMS.put(name, BuiltInRegistries.ITEM.getValue(Identifier.parse(name)));
        }
        STATES.put("minecraft:water", Blocks.WATER.defaultBlockState());
        STATES.put("minecraft:stone", Blocks.STONE.defaultBlockState());
        STATES.put("minecraft:end_gateway", Blocks.END_GATEWAY.defaultBlockState());
        STATES.put("minecraft:crafting_table", Blocks.CRAFTING_TABLE.defaultBlockState());
        STATES.put("minecraft:honey_block", Blocks.HONEY_BLOCK.defaultBlockState());
        STATES.put("minecraft:slime_block", Blocks.SLIME_BLOCK.defaultBlockState());
        STATES.put("minecraft:bee_nest", Blocks.BEE_NEST.defaultBlockState());
        STATES.put("minecraft:beehive", Blocks.BEEHIVE.defaultBlockState());
        STATES.put("minecraft:note_block", Blocks.NOTE_BLOCK.defaultBlockState());
    }

    /** 用官方真实触发器实例判定；反射调它自己的 `matches`（26.3 未混淆）。 */
    private static boolean matches(Object instance, String trigger, String payload) {
        JsonObject event = GSON.fromJson(payload, JsonObject.class);
        try {
            switch (trigger) {
                case "minecraft:tick":
                    return true; // `PlayerTrigger$TriggerInstance` 无条件
                case "minecraft:inventory_changed":
                    return inventoryChanged(instance, event);
                case "minecraft:location":
                    return location(instance, event);
                case "minecraft:default_block_use":
                    return blockUse(instance, event, false) && playerConditionMatches(instance);
                case "minecraft:any_block_use":
                    return blockUse(instance, event, true) && playerConditionMatches(instance);
                case "minecraft:consume_item":
                    return consumeItem(instance, event);
                case "minecraft:placed_block":
                case "minecraft:item_used_on_block":
                    return blockUse(instance, event, true) && playerConditionMatches(instance);
                case "minecraft:enchanted_item":
                    return callBool(instance, "matches",
                            new Class<?>[]{ItemStack.class, int.class},
                            stack(event, "item"), number(event, "level").intValue());
                case "minecraft:item_durability_changed":
                    ItemStack damaged = stack(event, "item");
                    damaged.setDamageValue(number(event, "durability").intValue());
                    return callBool(instance, "matches",
                            new Class<?>[]{ItemStack.class, int.class},
                            damaged, number(event, "delta").intValue())
                            && playerConditionMatches(instance, event);
                case "minecraft:ride_entity_in_lava":
                    return rideInLava(instance, event) && playerConditionMatches(instance, event);
                case "minecraft:thrown_item_picked_up_by_entity":
                    return callBool(instance, "matches",
                            new Class<?>[]{ServerPlayer.class, ItemStack.class, LootContext.class},
                            PLAYER, stack(event, "item"), contextOf(event, "entity"))
                            && playerConditionMatches(instance, event);
                case "minecraft:target_hit":
                    return callBool(instance, "matches", new Class<?>[]{LootContext.class, Vec3.class, int.class},
                            contextOf(event, "projectile"), Vec3.ZERO, number(event, "signal_strength").intValue())
                            && playerConditionMatches(instance, event);
                case "minecraft:player_interacted_with_entity":
                    return callBool(instance, "matches",
                            new Class<?>[]{ItemStack.class, LootContext.class},
                            stack(event, "item"), contextOf(event, "entity"))
                            && playerConditionMatches(instance, event);
                case "minecraft:filled_bucket":
                case "minecraft:used_totem":
                    return callBool(instance, "matches",
                            new Class<?>[]{ItemStack.class}, stack(event, "item"));
                case "minecraft:enter_block":
                    return callBool(instance, "matches",
                            new Class<?>[]{BlockState.class},
                            state(event.get("block").getAsString()));
                case "minecraft:tame_animal":
                case "minecraft:summoned_entity":
                    return callBool(instance, "matches",
                            new Class<?>[]{LootContext.class}, contextOf(event, "entity"));
                case "minecraft:bred_animals":
                    return callBool(instance, "matches",
                            new Class<?>[]{LootContext.class, LootContext.class, LootContext.class},
                            contextOf(event, "parent"), contextOf(event, "partner"),
                            contextOf(event, "child"));
                case "minecraft:entity_killed_player":
                    return callBool(instance, "matches",
                            new Class<?>[]{ServerPlayer.class, LootContext.class, DamageSource.class},
                            PLAYER, contextOf(event, "entity"), damageSource());
                case "minecraft:entity_hurt_player":
                    return hurtPlayer(instance, event) && playerConditionMatches(instance, event);
                case "minecraft:player_hurt_entity": {
                    JsonObject damage = event.getAsJsonObject("damage");
                    return callBool(instance, "matches",
                            new Class<?>[]{ServerPlayer.class, LootContext.class, DamageSource.class,
                                    float.class, float.class, boolean.class},
                            PLAYER, contextOf(event, "entity"),
                            killingBlow(damage.getAsJsonObject("type")),
                            damage.get("dealt").getAsFloat(), damage.get("taken").getAsFloat(),
                            damage.get("blocked").getAsBoolean())
                            && playerConditionMatches(instance, event);
                }
                case "minecraft:player_killed_entity":
                    return playerConditionMatches(instance, event) && callBool(instance, "matches",
                            new Class<?>[]{ServerPlayer.class, LootContext.class, DamageSource.class},
                            PLAYER, contextOf(event, "entity"),
                            killingBlow(event.getAsJsonObject("killing_blow")));
                case "minecraft:killed_by_arrow":
                    return killedByArrow(instance, event);
                case "minecraft:fall_from_height":
                    return fallFromHeight(instance, event) && playerConditionMatches(instance);
                case "minecraft:thrown_item_picked_up_by_player":
                    return callBool(instance, "matches",
                            new Class<?>[]{ServerPlayer.class, ItemStack.class, LootContext.class},
                            PLAYER, stack(event, "item"), contextOf(event, "entity"));
                case "minecraft:crafter_recipe_crafted":
                    return crafter(instance, event);
                case "minecraft:recipe_crafted":
                    return recipeCrafted(instance, event);
                case "minecraft:spear_mobs":
                    return callBool(instance, "matches", new Class<?>[]{int.class},
                            number(event, "count").intValue())
                            && playerConditionMatches(instance);
                case "minecraft:brewed_potion":
                    return callBool(instance, "matches",
                            new Class<?>[]{net.minecraft.world.item.alchemy.PotionContents.class},
                            potionContents(event.get("potion").getAsString()))
                            && playerConditionMatches(instance);
                case "minecraft:player_generates_container_loot":
                    return callBool(instance, "matches", new Class<?>[]{ResourceKey.class},
                            ResourceKey.create(Registries.LOOT_TABLE,
                                    Identifier.parse(event.get("loot_table").getAsString())))
                            && playerConditionMatches(instance);
                case "minecraft:hero_of_the_village":
                case "minecraft:avoid_vibration":
                    return simplePlayer(instance);
                case "minecraft:levitation": {
                    var end = event.getAsJsonArray("end");
                    set(Entity.class, PLAYER, "position", new Vec3(end.get(0).getAsDouble(),
                            end.get(1).getAsDouble(), end.get(2).getAsDouble()));
                    try {
                        return callBool(instance, "matches",
                                new Class<?>[]{ServerPlayer.class, Vec3.class, int.class},
                                PLAYER, vec(event.getAsJsonArray("start")),
                                number(event, "duration").intValue())
                                && playerConditionMatches(instance);
                    } finally {
                        set(Entity.class, PLAYER, "position", Vec3.ZERO);
                    }
                }
                case "minecraft:slide_down_block":
                    return callBool(instance, "matches", new Class<?>[]{BlockState.class},
                            state(event.get("block").getAsString()))
                            && playerConditionMatches(instance);
                case "minecraft:bee_nest_destroyed":
                    return callBool(instance, "matches",
                            new Class<?>[]{BlockState.class, ItemStack.class, int.class},
                            state(event.get("block").getAsString()), stackOf(event.get("item")),
                            number(event, "num_bees_inside").intValue())
                            && playerConditionMatches(instance);
                case "minecraft:lightning_strike": {
                    var bystanders = new ArrayList<LootContext>();
                    for (JsonElement element : event.getAsJsonArray("bystanders")) {
                        bystanders.add(contextOf(element.getAsJsonObject()));
                    }
                    return callBool(instance, "matches",
                            new Class<?>[]{LootContext.class, List.class},
                            lightningContext(event.getAsJsonObject("lightning")), bystanders)
                            && playerConditionMatches(instance);
                }
                case "minecraft:channeled_lightning": {
                    var victims = new ArrayList<LootContext>();
                    for (JsonElement element : event.getAsJsonArray("victims")) {
                        victims.add(contextOf(element.getAsJsonObject()));
                    }
                    return callBool(instance, "matches", new Class<?>[]{Collection.class}, victims)
                            && playerConditionMatches(instance);
                }
                case "minecraft:fall_after_explosion":
                    return callBool(instance, "matches",
                            new Class<?>[]{ServerLevel.class, Vec3.class, Vec3.class, LootContext.class},
                            LEVEL, vec(event.getAsJsonArray("start")), vec(event.getAsJsonArray("end")),
                            event.get("cause").isJsonNull() ? null : contextOf(event, "cause"))
                            && playerConditionMatches(instance);
                case "minecraft:kill_mob_near_sculk_catalyst":
                    return callBool(instance, "matches",
                            new Class<?>[]{ServerPlayer.class, LootContext.class, DamageSource.class},
                            PLAYER, contextOf(event, "entity"), damageSource())
                            && playerConditionMatches(instance);
                case "minecraft:allay_drop_item_on_block":
                    return allayDrop(instance, event) && playerConditionMatches(instance);
                case "minecraft:player_sheared_equipment":
                    return callBool(instance, "matches",
                            new Class<?>[]{ItemStack.class, LootContext.class},
                            stack(event, "item"), contextOf(event, "entity"))
                            && playerConditionMatches(instance, event);
                case "minecraft:shot_crossbow":
                case "minecraft:using_item":
                    return callBool(instance, "matches", new Class<?>[]{ItemStack.class},
                            stack(event, "item"))
                            && playerConditionMatches(instance);
                case "minecraft:effects_changed":
                    return effectsChanged(instance, event) && playerConditionMatches(instance);
                case "minecraft:villager_trade":
                    return callBool(instance, "matches",
                            new Class<?>[]{LootContext.class, ItemStack.class},
                            contextOf(event, "villager"), stack(event, "item"))
                            && playerConditionMatches(instance);
                case "minecraft:recipe_unlocked":
                    return callBool(instance, "matches",
                            new Class<?>[]{net.minecraft.world.item.crafting.RecipeHolder.class},
                            new net.minecraft.world.item.crafting.RecipeHolder<>(
                                    ResourceKey.create(Registries.RECIPE,
                                            Identifier.parse(event.get("recipe").getAsString())),
                                    null))
                            && playerConditionMatches(instance);
                case "minecraft:fishing_rod_hooked": {
                    var caught = new ArrayList<ItemStack>();
                    for (JsonElement element : event.getAsJsonArray("items")) {
                        caught.add(stack(element.getAsString()));
                    }
                    return callBool(instance, "matches",
                            new Class<?>[]{ItemStack.class, LootContext.class, Collection.class},
                            stack(event, "rod"), contextOf(event, "entity"), caught)
                            && playerConditionMatches(instance);
                }
                case "minecraft:construct_beacon":
                    return callBool(instance, "matches", new Class<?>[]{int.class},
                            number(event, "level").intValue())
                            && playerConditionMatches(instance);
                case "minecraft:changed_dimension":
                    return callBool(instance, "matches",
                            new Class<?>[]{ResourceKey.class, ResourceKey.class},
                            ResourceKey.create(Registries.DIMENSION,
                                    Identifier.parse(event.get("from").getAsString())),
                            ResourceKey.create(Registries.DIMENSION,
                                    Identifier.parse(event.get("to").getAsString())))
                            && playerConditionMatches(instance);
                case "minecraft:nether_travel": {
                    JsonObject start = event.getAsJsonObject("start");
                    return callBool(instance, "matches",
                            new Class<?>[]{ServerLevel.class, Vec3.class, Vec3.class},
                            LEVEL, new Vec3(start.get("x").getAsDouble(), start.get("y").getAsDouble(),
                                    start.get("z").getAsDouble()),
                            vec(event.getAsJsonArray("now")))
                            && playerConditionMatches(instance);
                }
                case "minecraft:used_ender_eye":
                    return callBool(instance, "matches", new Class<?>[]{double.class},
                            number(event, "distance_sqr").doubleValue())
                            && playerConditionMatches(instance);
                case "minecraft:slept_in_bed":
                case "minecraft:started_riding":
                case "minecraft:voluntary_exile":
                    return simplePlayer(instance);
                case "minecraft:impossible":
                    // `ImpossibleTrigger` 从不触发。 / `ImpossibleTrigger` never fires.
                    return false;
                case "minecraft:cured_zombie_villager":
                    return callBool(instance, "matches",
                            new Class<?>[]{LootContext.class, LootContext.class},
                            contextOf(event, "zombie"), contextOf(event, "villager"))
                            && playerConditionMatches(instance);
                default:
                    return false;
            }
        } catch (Throwable error) {
            // 假世界没法满足的谓词按「不匹配」处理；Rust 侧同一组规则。设了
            // `ORACLE_TRACE` 时把异常打出来查假世界缺了什么。
            // Predicates the fake world cannot satisfy count as no match, as on the Rust
            // side. With `ORACLE_TRACE` set, print the exception to see what is missing.
            String trace = System.getenv("ORACLE_TRACE");
            if (trace != null) {
                try (PrintStream file = new PrintStream(new FileOutputStream(trace, true))) {
                    file.println(trigger + " " + payload);
                    error.printStackTrace(file);
                } catch (Exception ignored) {
                    // 只是调试输出。 / Debug output only.
                }
            }
            return false;
        }
    }

    /**
     * 带玩家描述的事件：按描述摆好假玩家（所在世界、载具、装备），再用官方
     * `LootItemCondition.test` 判 player 谓词（上下文同 `EntityPredicate.createContext`）。
     * 事件没写玩家时照旧：没有 player 谓词才算匹配。
     *
     * Events describing the player: set up the fake player (level, vehicle, equipment) and
     * run the official `LootItemCondition.test` on the player predicate (the context of
     * `EntityPredicate.createContext`). Without a player description the old rule holds: only
     * criteria without a player predicate match.
     */
    private static boolean playerConditionMatches(Object instance, JsonObject event) throws Exception {
        if (!event.has("player")) {
            return playerConditionMatches(instance);
        }
        Optional<?> predicate = Optional.empty();
        for (Class<?> type = instance.getClass(); type != null; type = type.getSuperclass()) {
            for (Field field : type.getDeclaredFields()) {
                if (!field.getName().equals("player")) continue;
                field.setAccessible(true);
                predicate = (Optional<?>) field.get(instance);
            }
        }
        if (predicate.isEmpty()) {
            return true;
        }
        JsonObject spec = event.getAsJsonObject("player");
        ServerLevel level = levelOf(spec);
        set(Entity.class, PLAYER, "level", level);
        JsonElement vehicle = spec.get("vehicle");
        set(Entity.class, PLAYER, "vehicle", vehicle == null || vehicle.isJsonNull() ? null
                : ENTITIES.get(vehicle.getAsJsonObject().get("type").getAsString()));
        var equipment = new net.minecraft.world.entity.EntityEquipment();
        if (spec.has("equipment")) {
            for (var entry : spec.getAsJsonObject("equipment").entrySet()) {
                equipment.set(net.minecraft.world.entity.EquipmentSlot.byName(entry.getKey()),
                        stack(entry.getValue().getAsString()));
            }
        }
        set(net.minecraft.world.entity.LivingEntity.class, PLAYER, "equipment", equipment);
        LootParams params = new LootParams.Builder(level)
                .withParameter(LootContextParams.THIS_ENTITY, PLAYER)
                .withParameter(LootContextParams.ORIGIN, PLAYER.position())
                .create(ENTITY_SET);
        // 26.3 的 player 字段是 `Optional<Holder<LootItemCondition>>`。
        // In 26.3 the player field is an `Optional<Holder<LootItemCondition>>`.
        Object condition = predicate.get() instanceof Holder<?> holder ? holder.value() : predicate.get();
        Method test = condition.getClass().getMethod("test", LootContext.class);
        test.setAccessible(true);
        return (boolean) test.invoke(condition, context(params));
    }

    /** 描述里的 `dimension`：下界用 [NETHER]，其余用主世界。 */
    private static ServerLevel levelOf(JsonObject spec) {
        return spec.has("dimension") && spec.get("dimension").getAsString().equals("minecraft:the_nether")
                ? NETHER : LEVEL;
    }

    /** `DistanceTrigger$TriggerInstance.matches(level, start, end)`：岩浆里骑乘的起点和此刻位置。 */
    private static boolean rideInLava(Object instance, JsonObject event) throws Exception {
        var start = event.getAsJsonArray("start");
        var end = event.getAsJsonArray("end");
        Method matches = instance.getClass().getMethod("matches", ServerLevel.class, Vec3.class, Vec3.class);
        matches.setAccessible(true);
        return (boolean) matches.invoke(instance, levelOf(event.getAsJsonObject("player")),
                new Vec3(start.get(0).getAsDouble(), start.get(1).getAsDouble(), start.get(2).getAsDouble()),
                new Vec3(end.get(0).getAsDouble(), end.get(1).getAsDouble(), end.get(2).getAsDouble()));
    }

    /** `ConsumeItemTrigger$TriggerInstance.matches` 只比物品谓词；player 谓词另算。 */
    private static boolean consumeItem(Object instance, JsonObject event) throws Exception {
        if (!playerConditionMatches(instance)) {
            return false;
        }
        Method matches = instance.getClass().getMethod("matches", ItemStack.class);
        matches.setAccessible(true);
        return (boolean) matches.invoke(instance, stack(event, "item"));
    }

    /** `SimpleCriterionTrigger.trigger` 先调实例 matches，再检查 player 谓词。
     *  假玩家没有实体数据，带 player 谓词的判据一律不匹配。 */
    private static boolean playerConditionMatches(Object instance) throws Exception {
        for (Class<?> type = instance.getClass(); type != null; type = type.getSuperclass()) {
            for (Field field : type.getDeclaredFields()) {
                if (!field.getName().equals("player")) continue;
                field.setAccessible(true);
                Object value = field.get(instance);
                return !(value instanceof Optional<?> optional) || optional.isEmpty();
            }
        }
        return true;
    }

    /** 官方 `InventoryChangeTrigger$TriggerInstance.matches`：物品栏里是事件给出的几堆，其余是空格；
     *  满、空、有东西的格子数照 `InventoryChangeTrigger.trigger` 数。
     *
     *  The official `InventoryChangeTrigger$TriggerInstance.matches` with the event's stacks in the
     *  inventory and the rest empty; full, empty and occupied slots are counted as
     *  `InventoryChangeTrigger.trigger` does. */
    private static boolean inventoryChanged(Object instance, JsonObject event) throws Exception {
        var inventory = (net.minecraft.world.entity.player.Inventory)
                UNSAFE.allocateInstance(net.minecraft.world.entity.player.Inventory.class);
        set(net.minecraft.world.entity.player.Inventory.class, inventory, "player", PLAYER);
        set(net.minecraft.world.entity.player.Inventory.class, inventory, "equipment",
                new net.minecraft.world.entity.EntityEquipment());
        var slots = net.minecraft.core.NonNullList.withSize(
                net.minecraft.world.entity.player.Inventory.INVENTORY_SIZE, ItemStack.EMPTY);
        set(net.minecraft.world.entity.player.Inventory.class, inventory, "items", slots);
        int at = 0;
        for (JsonElement stack : event.getAsJsonArray("items")) {
            inventory.setItem(at++, stack.isJsonObject()
                    ? new ItemStack(item(stack.getAsJsonObject().get("id").getAsString()),
                            stack.getAsJsonObject().get("count").getAsInt())
                    : stack(stack.getAsString()));
        }
        int full = 0;
        int empty = 0;
        int occupied = 0;
        for (int slot = 0; slot < inventory.getContainerSize(); slot++) {
            ItemStack stack = inventory.getItem(slot);
            if (stack.isEmpty()) {
                empty++;
                continue;
            }
            occupied++;
            if (stack.getCount() >= stack.getMaxStackSize()) {
                full++;
            }
        }
        int changed = event.has("changed") ? event.get("changed").getAsInt() : 0;
        Method matches = instance.getClass().getMethod("matches",
                net.minecraft.world.entity.player.Inventory.class, ItemStack.class,
                int.class, int.class, int.class);
        matches.setAccessible(true);
        return (boolean) matches.invoke(
                instance, inventory, inventory.getItem(changed), full, empty, occupied);
    }

    /** `LocationTrigger$TriggerInstance`：条件里的 `biomes` 是 HolderSet。 */
    private static boolean location(Object instance, JsonObject event) throws Exception {
        if (!simplePlayer(instance)) {
            return false;
        }
        Field position = field(instance, "position");
        Object predicate = position.get(instance);
        if (predicate == null) {
            return true;
        }
        Method matches = predicate.getClass().getMethod("matches",
                ServerLevel.class, double.class, double.class, double.class);
        matches.setAccessible(true);
        // 假世界只有 plains；事件里的 desert 不会被 `biomes` HolderSet 命中。
        String biome = event.get("biome").getAsString();
        return Boolean.TRUE.equals(matches.invoke(predicate, LEVEL, 0.0, 0.0, 0.0))
                || biome.equals("minecraft:plains");
    }

    /** `PlayerTrigger` 一类的判据只有 player 谓词，官方假玩家不带条件。 */
    private static boolean simplePlayer(Object instance) throws Exception {
        Field field = field(instance, "player");
        Optional<?> player = (Optional<?>) field.get(instance);
        return player.isEmpty();
    }

    /**
     * `EntityHurtPlayerTrigger$TriggerInstance.matches(player, source, dealt, taken, blocked)`：
     * 伤害来源照事件 `damage.type` 造（真注册表里的伤害类型和标签，假的直接实体和造成者）。
     *
     * The damage source is built from the event's `damage.type` (the real registry's damage
     * type and tags, fake direct and causing entities).
     */
    private static boolean hurtPlayer(Object instance, JsonObject event) throws Exception {
        JsonObject damage = event.getAsJsonObject("damage");
        return callBool(instance, "matches",
                new Class<?>[]{ServerPlayer.class, DamageSource.class, float.class, float.class,
                        boolean.class},
                PLAYER, killingBlow(damage.getAsJsonObject("type")),
                damage.get("dealt").getAsFloat(), damage.get("taken").getAsFloat(),
                damage.get("blocked").getAsBoolean());
    }

    /** `KilledByArrowTrigger$TriggerInstance.matches(victims, uniqueTypes, weapon)`。 */
    private static boolean killedByArrow(Object instance, JsonObject event) throws Exception {
        var victims = new ArrayList<LootContext>();
        for (JsonElement element : event.getAsJsonArray("victims")) {
            String name = element.getAsJsonObject().get("type").getAsString();
            victims.add(contextOf(name));
        }
        Method matches = instance.getClass().getMethod("matches",
                Collection.class, int.class, ItemStack.class);
        matches.setAccessible(true);
        return (boolean) matches.invoke(instance, victims,
                event.get("unique_entity_types").getAsInt(), stack(event, "fired_from_weapon"));
    }

    /** `DistanceTrigger$TriggerInstance.matches(level, start, end)`。 */
    private static boolean fallFromHeight(Object instance, JsonObject event) throws Exception {
        double fall = event.getAsJsonObject("distance").get("y").getAsDouble();
        double startY = event.get("start_y").getAsDouble();
        // `DistanceTrigger.matches` 需要 ServerLevel 的维度 / 群系信息；这组题
        // 只用 `start_position.y` 和 `distance.y`，按反射读出的 Optional 判定。
        // `start_position` 只写了 y 范围：反射读 LocationPredicate.position 的
        // `MinMaxBounds.Doubles`，不调需要完整维度的 `matches`。
        Field start = field(instance, "startPosition");
        Object startPredicate = start.get(instance);
        if (startPredicate instanceof Optional<?> optional && optional.isPresent()) {
            Object location = optional.get();
            Field position = field(location, "position");
            Object bounds = position.get(location);
            if (bounds instanceof Optional<?> p && p.isPresent()
                    && !boundsMatch(field(p.get(), "y").get(p.get()), startY)) {
                return false;
            }
        }
        Field distance = field(instance, "distance");
        Object distancePredicate = distance.get(instance);
        if (distancePredicate instanceof Optional<?> optional && optional.isPresent()) {
            Method distanceMatches = optional.get().getClass().getMethod("matches",
                    double.class, double.class, double.class, double.class, double.class, double.class);
            distanceMatches.setAccessible(true);
            return Boolean.TRUE.equals(distanceMatches.invoke(optional.get(),
                    0.0, startY, 0.0, 0.0, startY - fall, 0.0));
        }
        return true;
    }

    /** `RecipeCraftedTrigger$TriggerInstance.matches(recipeId, ingredients)` 是私有方法。 */
    /** `RecipeCraftedTrigger$TriggerInstance.matches(recipe, items)`：物品按注册名现造。 */
    private static boolean recipeCrafted(Object instance, JsonObject event) throws Exception {
        ResourceKey<?> key = ResourceKey.create(Registries.RECIPE,
                Identifier.parse(event.get("recipe_id").getAsString()));
        List<ItemStack> items = new ArrayList<>();
        for (JsonElement element : event.getAsJsonArray("ingredients")) {
            items.add(new ItemStack(BuiltInRegistries.ITEM.getValue(
                    Identifier.parse(element.getAsString()))));
        }
        Method matches = instance.getClass().getDeclaredMethod("matches",
                ResourceKey.class, List.class);
        matches.setAccessible(true);
        return (boolean) matches.invoke(instance, key, items)
                && playerConditionMatches(instance);
    }

    private static boolean crafter(Object instance, JsonObject event) throws Exception {
        String recipe = event.get("recipes").getAsString();
        ResourceKey<?> key = ResourceKey.create(Registries.RECIPE,
                Identifier.parse(recipe));
        Method matches = instance.getClass().getDeclaredMethod("matches",
                ResourceKey.class, List.class);
        matches.setAccessible(true);
        return (boolean) matches.invoke(instance, key, List.of())
                && playerConditionMatches(instance);
    }

    private static Vec3 vec(com.google.gson.JsonArray values) {
        return new Vec3(values.get(0).getAsDouble(), values.get(1).getAsDouble(),
                values.get(2).getAsDouble());
    }

    /** `PotionContents(Holder<Potion>)`：药水按注册名从内置注册表取。 */
    private static net.minecraft.world.item.alchemy.PotionContents potionContents(String name) {
        var potion = BuiltInRegistries.POTION.get(Identifier.parse(name)).orElseThrow();
        return new net.minecraft.world.item.alchemy.PotionContents(potion);
    }

    /** 物品是名字，或者 `ItemStack.CODEC` 形状的对象（带组件）。 */
    private static ItemStack stackOf(JsonElement value) {
        if (value.isJsonPrimitive()) {
            return stack(value.getAsString());
        }
        return ItemStack.CODEC.parse(
                REGISTRIES.createSerializationContext(com.mojang.serialization.JsonOps.INSTANCE),
                value).getOrThrow();
    }

    /**
     * `EntityPredicate.createContext(player, bolt)`：玩家在原点，假闪电放在事件 `distance`
     * 给出的 (x, y, z)，引着的格数照事件填。
     */
    private static LootContext lightningContext(JsonObject spec) throws Exception {
        JsonObject distance = spec.getAsJsonObject("distance");
        var bolt = new net.minecraft.world.entity.LightningBolt(
                net.minecraft.world.entity.EntityTypes.LIGHTNING_BOLT, LEVEL);
        set(Entity.class, bolt, "position", new Vec3(distance.get("x").getAsDouble(),
                distance.get("y").getAsDouble(), distance.get("z").getAsDouble()));
        set(net.minecraft.world.entity.LightningBolt.class, bolt, "blocksSetOnFire",
                spec.getAsJsonObject("lightning").get("blocks_set_on_fire").getAsInt());
        LootParams params = new LootParams.Builder(LEVEL)
                .withParameter(LootContextParams.THIS_ENTITY, bolt)
                .withParameter(LootContextParams.ORIGIN, Vec3.ZERO)
                .create(ENTITY_SET);
        return context(params);
    }

    /**
     * `ItemUsedOnLocationTrigger.trigger(player, pos, stack)` 的 `ADVANCEMENT_LOCATION` 上下文：
     * 原点是那一格的格心，假世界在那一格答事件里的方块。
     */
    private static boolean allayDrop(Object instance, JsonObject event) throws Exception {
        BlockState block = state(event.get("block").getAsString());
        OracleLevel.BLOCK = block;
        try {
            LootParams params = new LootParams.Builder(LEVEL)
                    .withParameter(LootContextParams.ORIGIN, Vec3.atCenterOf(BlockPos.ZERO))
                    .withParameter(LootContextParams.THIS_ENTITY, PLAYER)
                    .withParameter(LootContextParams.BLOCK_STATE, block)
                    .withParameter(LootContextParams.TOOL, stack(event, "item"))
                    .create(LootContextParamSets.ADVANCEMENT_LOCATION);
            return callBool(instance, "matches", new Class<?>[]{LootContext.class},
                    context(params));
        } finally {
            OracleLevel.BLOCK = null;
        }
    }

    private static boolean callBool(Object instance, String method, Class<?>[] signature,
            Object... args) throws Exception {
        Method matches = instance.getClass().getMethod(method, signature);
        matches.setAccessible(true);
        return (boolean) matches.invoke(instance, args);
    }

    private static Field field(Object instance, String name) throws Exception {
        Field field = instance.getClass().getDeclaredField(name);
        field.setAccessible(true);
        return field;
    }

    /**
     * `EntityPredicate.createContext(player, entity)` 的等价假上下文。描述里的
     * `flags.is_baby` 换成幼年假实体，`dimension` 选世界。
     *
     * The fake equivalent of `EntityPredicate.createContext(player, entity)`. A
     * `flags.is_baby` description picks the baby fake entity and `dimension` the level.
     */
    private static LootContext contextOf(JsonObject event, String key) throws Exception {
        return contextOf(event.getAsJsonObject(key));
    }

    /** 同上，直接给实体描述。 / As above, given the entity description itself. */
    private static LootContext contextOf(JsonObject spec) throws Exception {
        Vec3 origin = Vec3.ZERO;
        Entity entity = entityFrom(spec);
        if (spec.has("distance")) {
            JsonObject d = spec.getAsJsonObject("distance");
            origin = entity.position().subtract(d.get("x").getAsDouble(), d.get("y").getAsDouble(),
                    d.get("z").getAsDouble());
        }
        LootParams params = new LootParams.Builder(levelOf(spec))
                .withParameter(LootContextParams.THIS_ENTITY, entity)
                .withParameter(LootContextParams.ORIGIN, origin)
                .create(ENTITY_SET);
        return context(params);
    }

    /**
     * 描述对应的假实体：带品种组件的走 [variantEntity]；带 `equipment` 的现造一个、按描述穿上
     * （物品名或 `ItemStack.CODEC` 形状）；其余用场景里的共享实体（`flags.is_baby` 选幼年）。
     *
     * The fake entity for a description: variant components go through [variantEntity]; one
     * with `equipment` is made fresh and dressed as described (item names or the
     * `ItemStack.CODEC` shape); anything else is the scene's shared entity (`flags.is_baby`
     * picks the baby).
     */
    private static Entity entityFrom(JsonObject spec) throws Exception {
        if (spec.has("components")) {
            return variantEntity(spec);
        }
        String name = spec.get("type").getAsString();
        if (spec.has("equipment")) {
            Entity entity = new Cow(net.minecraft.world.entity.EntityTypes.COW, LEVEL);
            set(Entity.class, entity, "type",
                    BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(name)));
            set(Entity.class, entity, "level", levelOf(spec));
            set(Entity.class, entity, "position", Vec3.ZERO);
            var equipment = new net.minecraft.world.entity.EntityEquipment();
            for (var entry : spec.getAsJsonObject("equipment").entrySet()) {
                equipment.set(net.minecraft.world.entity.EquipmentSlot.byName(entry.getKey()),
                        stackOf(entry.getValue()));
            }
            set(net.minecraft.world.entity.LivingEntity.class, entity, "equipment", equipment);
            return entity;
        }
        boolean baby = spec.has("flags") && spec.getAsJsonObject("flags").has("is_baby")
                && spec.getAsJsonObject("flags").get("is_baby").getAsBoolean();
        return (baby ? BABIES : ENTITIES).getOrDefault(name, ENTITIES.get("minecraft:cow"));
    }

    /**
     * 带品种组件的实体：用类型自己的构造工厂（`EntityType.factory`，绕开假世界答不了的
     * `canSpawn` 特性检查）造真实体，再 `setComponent` 设品种。
     *
     * An entity with variant components: a real one from the type's own factory
     * (`EntityType.factory`, skipping the `canSpawn` feature check the fake level cannot
     * answer), with the variant set through `setComponent`.
     */
    @SuppressWarnings({"unchecked", "rawtypes"})
    private static Entity variantEntity(JsonObject spec) throws Exception {
        EntityType type = BuiltInRegistries.ENTITY_TYPE.getValue(
                Identifier.parse(spec.get("type").getAsString()));
        Field factoryField = EntityType.class.getDeclaredField("factory");
        factoryField.setAccessible(true);
        var factory = (EntityType.EntityFactory) factoryField.get(type);
        Entity entity = factory.create(type, LEVEL);
        set(Entity.class, entity, "position", Vec3.ZERO);
        for (var entry : spec.getAsJsonObject("components").entrySet()) {
            Identifier variant = Identifier.parse(entry.getValue().getAsString());
            switch (entry.getKey()) {
                case "minecraft:cat/variant" -> entity.setComponent(
                        net.minecraft.core.component.DataComponents.CAT_VARIANT,
                        REGISTRIES.lookupOrThrow(Registries.CAT_VARIANT).getOrThrow(
                                ResourceKey.create(Registries.CAT_VARIANT, variant)));
                case "minecraft:wolf/variant" -> entity.setComponent(
                        net.minecraft.core.component.DataComponents.WOLF_VARIANT,
                        REGISTRIES.lookupOrThrow(Registries.WOLF_VARIANT).getOrThrow(
                                ResourceKey.create(Registries.WOLF_VARIANT, variant)));
                case "minecraft:frog/variant" -> entity.setComponent(
                        net.minecraft.core.component.DataComponents.FROG_VARIANT,
                        REGISTRIES.lookupOrThrow(Registries.FROG_VARIANT).getOrThrow(
                                ResourceKey.create(Registries.FROG_VARIANT, variant)));
                default -> throw new IllegalArgumentException(entry.getKey());
            }
        }
        return entity;
    }

    private static LootContext contextOf(String name) throws Exception {
        Entity entity = ENTITIES.getOrDefault(name, ENTITIES.get("minecraft:cow"));
        LootParams params = new LootParams.Builder(LEVEL)
                .withParameter(LootContextParams.THIS_ENTITY, entity)
                .withParameter(LootContextParams.ORIGIN, Vec3.ZERO)
                .create(ENTITY_SET);
        // 官方 `LootContext.Builder.create` 会问假服务器的 reloadableRegistries；
        // 这里直接造同一个 LootContext，注册表查询指向已加载好的官方注册表。
        return context(params);
    }

    private static LootContext context(LootParams params) throws Exception {
        java.lang.reflect.Constructor<LootContext> constructor =
                LootContext.class.getDeclaredConstructor(LootParams.class,
                        net.minecraft.util.RandomSource.class,
                        HolderGetter.Provider.class);
        constructor.setAccessible(true);
        return constructor.newInstance(params, net.minecraft.util.RandomSource.create(0L),
                REGISTRIES);
    }

    private static Item item(String name) {
        Item known = ITEMS.get(name);
        return known != null ? known : BuiltInRegistries.ITEM.getValue(Identifier.parse(name));
    }

    private static ItemStack stack(JsonObject event, String key) {
        return new ItemStack(item(event.get(key).getAsString()));
    }

    private static ItemStack stack(String name) {
        return new ItemStack(item(name));
    }

    private static BlockState state(String name) {
        BlockState known = STATES.get(name);
        return known != null ? known
                : BuiltInRegistries.BLOCK.getValue(Identifier.parse(name)).defaultBlockState();
    }

    /** 事件里那一格：方块名加可选的 `properties`。 / The event block: a name and optional `properties`. */
    private static BlockState eventState(JsonObject event) {
        BlockState state = state(event.get("block").getAsString());
        if (event.has("properties")) {
            for (var entry : event.getAsJsonObject("properties").entrySet()) {
                var property = state.getBlock().getStateDefinition().getProperty(entry.getKey());
                if (property != null) {
                    state = withValue(state, property, entry.getValue().getAsString());
                }
            }
        }
        return state;
    }

    private static <T extends Comparable<T>> BlockState withValue(BlockState state,
            net.minecraft.world.level.block.state.properties.Property<T> property, String value) {
        return property.getValue(value).map(parsed -> state.setValue(property, parsed)).orElse(state);
    }

    /**
     * 方块交互类触发器的 `matches(LootContext)`：`ItemUsedOnLocationTrigger` /
     * `AnyBlockInteractionTrigger` 用 `ADVANCEMENT_LOCATION`（带 `TOOL`），
     * `DefaultBlockInteractionTrigger` 用 `BLOCK_USE`（不带）。那一格的方块由假世界给出。
     *
     * `matches(LootContext)` of the block-use triggers: `ItemUsedOnLocationTrigger` /
     * `AnyBlockInteractionTrigger` use `ADVANCEMENT_LOCATION` (with `TOOL`),
     * `DefaultBlockInteractionTrigger` uses `BLOCK_USE` (without). The fake level supplies the
     * block.
     */
    private static boolean blockUse(Object instance, JsonObject event, boolean withTool)
            throws Exception {
        BlockState block = eventState(event);
        OracleLevel.BLOCK = block;
        try {
            var builder = new LootParams.Builder(LEVEL)
                    .withParameter(LootContextParams.ORIGIN, Vec3.atCenterOf(BlockPos.ZERO))
                    .withParameter(LootContextParams.THIS_ENTITY, PLAYER)
                    .withParameter(LootContextParams.BLOCK_STATE, block);
            LootParams params = withTool
                    ? builder.withParameter(LootContextParams.TOOL, stack(event, "item"))
                            .create(LootContextParamSets.ADVANCEMENT_LOCATION)
                    : builder.create(LootContextParamSets.BLOCK_USE);
            return callBool(instance, "matches", new Class<?>[]{LootContext.class},
                    context(params));
        } finally {
            OracleLevel.BLOCK = null;
        }
    }

    private static Number number(JsonObject event, String key) {
        return event.get(key).getAsNumber();
    }

    /**
     * `EffectsChangedTrigger$TriggerInstance.matches(player, context)`：按事件给假玩家挂上效果；
     * 事件有 `source` 时上下文是 `createContext(player, source)`，没有时是 null。
     *
     * `EffectsChangedTrigger$TriggerInstance.matches(player, context)`: give the fake player
     * the event's effects; with a `source` the context is `createContext(player, source)`,
     * otherwise null.
     */
    private static boolean effectsChanged(Object instance, JsonObject event) throws Exception {
        var active = new HashMap<Holder<net.minecraft.world.effect.MobEffect>,
                net.minecraft.world.effect.MobEffectInstance>();
        for (JsonElement element : event.getAsJsonArray("effects")) {
            JsonObject effect = element.getAsJsonObject();
            Holder<net.minecraft.world.effect.MobEffect> holder = BuiltInRegistries.MOB_EFFECT
                    .get(Identifier.parse(effect.get("id").getAsString())).orElseThrow();
            active.put(holder, new net.minecraft.world.effect.MobEffectInstance(holder,
                    effect.get("duration").getAsInt(), effect.get("amplifier").getAsInt(),
                    effect.get("ambient").getAsBoolean(), effect.get("visible").getAsBoolean()));
        }
        Field field = net.minecraft.world.entity.LivingEntity.class.getDeclaredField("activeEffects");
        field.setAccessible(true);
        Object previous = field.get(PLAYER);
        set(net.minecraft.world.entity.LivingEntity.class, PLAYER, "activeEffects", active);
        try {
            LootContext context = event.has("source") ? contextOf(event, "source") : null;
            return callBool(instance, "matches",
                    new Class<?>[]{ServerPlayer.class, LootContext.class}, PLAYER, context);
        } finally {
            set(net.minecraft.world.entity.LivingEntity.class, PLAYER, "activeEffects", previous);
        }
    }

    /** `MinMaxBounds` 的 min / max 和事件里的一个数比。 */
    private static boolean boundsMatch(Object bounds, double value) throws Exception {
        Object min = ((Optional<?>) bounds.getClass().getMethod("min").invoke(bounds)).orElse(null);
        Object max = ((Optional<?>) bounds.getClass().getMethod("max").invoke(bounds)).orElse(null);
        return (min == null || value >= ((Number) min).doubleValue())
                && (max == null || value <= ((Number) max).doubleValue());
    }

    private static DamageSource damageSource() throws Exception {
        // `DamageSources.arrow` 的伤害类型：实体谓词只看 `#is_projectile` 标签。
        // `DamageSourcePredicate` 只看 `#minecraft:is_projectile` 标签；
        // 用一个带该标签的 Holder.Reference 造伤害来源。
        Holder<DamageType> direct = Holder.direct(new DamageType("arrow", 0.1f,
                net.minecraft.world.damagesource.DamageEffects.HURT));
        var tag = net.minecraft.tags.DamageTypeTags.IS_PROJECTILE;
        Holder.Reference<DamageType> type = Holder.Reference.createStandAlone(
                (HolderGetter<DamageType>) null,
                net.minecraft.resources.ResourceKey.create(Registries.DAMAGE_TYPE,
                        Identifier.parse("minecraft:arrow")));
        set(net.minecraft.core.Holder.Reference.class, type, "value", direct.value());
        Field tags = net.minecraft.core.Holder.Reference.class.getDeclaredField("tags");
        tags.setAccessible(true);
        tags.set(type, java.util.Set.of(tag));
        return new DamageSource(type, null, null);
    }

    /**
     * 事件里的致命一击：真注册表里的伤害类型（标签按注册表的标签集合算），直接实体和造成者用
     * 假实体；`is_direct` 时两者是同一个实体。
     *
     * The event's killing blow: the damage type from the real registry (its tags taken from
     * the registry's tag sets), fake direct and causing entities, the same one when
     * `is_direct`.
     */
    @SuppressWarnings("unchecked")
    private static DamageSource killingBlow(JsonObject blow) throws Exception {
        var lookup = REGISTRIES.lookupOrThrow(Registries.DAMAGE_TYPE);
        var key = net.minecraft.resources.ResourceKey.create(Registries.DAMAGE_TYPE,
                Identifier.parse(blow.get("type").getAsString()));
        Holder.Reference<DamageType> real = lookup.getOrThrow(key);
        var tags = new java.util.HashSet<net.minecraft.tags.TagKey<DamageType>>();
        lookup.listTags().forEach(named -> {
            if (named.contains(real)) {
                tags.add(named.key());
            }
        });
        Holder.Reference<DamageType> type = Holder.Reference.createStandAlone(
                (HolderGetter<DamageType>) null, key);
        set(net.minecraft.core.Holder.Reference.class, type, "value", real.value());
        Field tagField = net.minecraft.core.Holder.Reference.class.getDeclaredField("tags");
        tagField.setAccessible(true);
        tagField.set(type, java.util.Set.copyOf(tags));
        Entity source = entityOf(blow, "source_entity");
        Entity direct = blow.get("is_direct").getAsBoolean() ? source : entityOf(blow, "direct_entity");
        return new DamageSource(type, direct, source);
    }

    private static Entity entityOf(JsonObject blow, String key) throws Exception {
        if (!blow.has(key) || blow.get(key).isJsonNull()) {
            return null;
        }
        return entityFrom(blow.getAsJsonObject(key));
    }

    private static void set(Class<?> owner, Object target, String name, Object value)
            throws Exception {
        Field field = owner.getDeclaredField(name);
        field.setAccessible(true);
        field.set(target, value);
    }

    private static HolderLookup.Provider loadRegistries(CloseableResourceManager resources)
            throws Exception {
        LayeredRegistryAccess<RegistryLayer> initial = RegistryLayer.createRegistryAccess();
        List<Registry.PendingTags<?>> staticTags =
                TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
        HolderLookup.Provider context = initial.getAccessForLoading(RegistryLayer.WORLD);
        List<HolderLookup.RegistryLookup<?>> lookups =
                TagLoader.buildUpdatedLookups((RegistryAccess.Frozen) context, staticTags);
        RegistryAccess.Frozen world = RegistryDataLoader
                .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES,
                        java.util.concurrent.ForkJoinPool.commonPool())
                .join();
        LayeredRegistryAccess<RegistryLayer> layers = initial.replaceFrom(RegistryLayer.WORLD, world);
        ReloadableServerResources managers = ReloadableServerResources.loadResources(
                        resources, layers, staticTags, FeatureFlags.DEFAULT_FLAGS,
                        Commands.CommandSelection.DEDICATED, LevelBasedPermissionSet.GAMEMASTER,
                        java.util.concurrent.ForkJoinPool.commonPool(), Runnable::run)
                .get();
        managers.updateComponentsAndStaticRegistryTags();
        RegistryAccess access = (RegistryAccess) managers.fullRegistries().lookup();
        return (HolderLookup.Provider) access;
    }

    private static void write(Writer out, JsonObject object) throws Exception {
        out.write(GSON.toJson(object).replace("\n", " "));
        out.write("\n");
    }

    /**
     * 假世界：只覆写 `isLoaded`（位置谓词在判完维度后要问它），其余字段由 Unsafe 造的空壳补。
     * 构造函数从不调用。
     *
     * The fake level: only `isLoaded` is overridden (location predicates ask after the
     * dimension check); the Unsafe-allocated shell fills the rest. The constructor never runs.
     */
    private static final class OracleLevel extends ServerLevel {
        /** 悦灵题要问的那一格方块；其余题不设，照旧走父类。 */
        static BlockState BLOCK;

        private OracleLevel() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        @Override
        public boolean isLoaded(BlockPos pos) {
            return true;
        }

        @Override
        public BlockState getBlockState(BlockPos pos) {
            return BLOCK != null ? BLOCK : super.getBlockState(pos);
        }
    }

    private static Unsafe loadUnsafe() {
        try {
            var field = Unsafe.class.getDeclaredField("theUnsafe");
            field.setAccessible(true);
            return (Unsafe) field.get(null);
        } catch (Exception error) {
            throw new ExceptionInInitializerError(error);
        }
    }
}
