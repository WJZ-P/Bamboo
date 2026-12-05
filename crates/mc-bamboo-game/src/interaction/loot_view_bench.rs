//! 物品堆变成战利品视角（装备、槽位、工具）的手工计时（`#[ignore]`，只在 `cfg(test)` 下编译）。
//!
//! 一份典型的玩家背包（41 格：附魔又磨损的工具和盔甲、改名物品、药水、附魔书、成组的
//! 方块和空格），逐格转成 `LootStack`，报每份背包的纳秒数。第一项是现在的做法（组件
//! 原样带着），后面几项是曾经考虑过的：整张表编码成 JSON、解类型化补丁、只抄字节。
//!
//! ```text
//! cargo test -p mc-bamboo-game --release --lib loot_view_conversion_cost -- --ignored --nocapture
//! ```
//!
//! Manual timing of turning item stacks into loot views (equipment, slots, tool)
//! (`#[ignore]`, `cfg(test)` only): a typical 41-slot player inventory converted slot by
//! slot, reporting nanoseconds per inventory.

use std::{hint::black_box, time::Instant};

use mc_bamboo_data::{items, registries::data_component_type as kinds};
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, PatchEntry},
    item::ItemStack,
    text::Component,
};

fn enchantment(name: &str) -> i32 {
    mc_bamboo_loot::enchantment_id(name).expect("附魔存在")
}

fn stack(item: i32, count: i32, components: Vec<(i32, ComponentValue)>) -> ItemStack {
    let mut patch = ComponentPatch::new();
    for (kind, value) in components {
        patch.put(kind, PatchEntry::Set(value));
    }
    let (added, removed) = patch.to_opaque();
    ItemStack {
        item,
        count,
        bundle_selected: None,
        added,
        removed,
    }
}

/// 41 格：快捷栏 9、背包 27、盔甲 4、副手 1。
fn inventory() -> Vec<ItemStack> {
    let worn = |item, damage, enchants: &[(&str, i32)]| {
        stack(
            item,
            1,
            vec![
                (kinds::DAMAGE, ComponentValue::Damage(damage)),
                (
                    kinds::ENCHANTMENTS,
                    ComponentValue::Enchantments(
                        enchants
                            .iter()
                            .map(|(name, level)| (enchantment(name), *level))
                            .collect(),
                    ),
                ),
                (kinds::REPAIR_COST, ComponentValue::RepairCost(3)),
            ],
        )
    };
    let mut out = vec![
        worn(
            items::DIAMOND_SWORD,
            20,
            &[("minecraft:sharpness", 5), ("minecraft:unbreaking", 3)],
        ),
        {
            let mut pickaxe = worn(
                items::DIAMOND_PICKAXE,
                100,
                &[("minecraft:efficiency", 5), ("minecraft:fortune", 3)],
            );
            let mut patch = pickaxe.patch();
            patch.put(
                kinds::CUSTOM_NAME,
                PatchEntry::Set(ComponentValue::CustomName(Component::text("Digger"))),
            );
            (pickaxe.added, pickaxe.removed) = patch.to_opaque();
            pickaxe
        },
        worn(items::BOW, 3, &[("minecraft:power", 5)]),
        ItemStack::new(items::COOKED_BEEF, 64),
        ItemStack::new(items::TORCH, 64),
        ItemStack::new(items::COBBLESTONE, 64),
        ItemStack::new(items::WATER_BUCKET, 1),
        stack(
            items::POTION,
            1,
            vec![(
                kinds::POTION_CONTENTS,
                ComponentValue::PotionContents {
                    potion: Some(21),
                    custom_color: None,
                    custom_effects: Vec::new(),
                    custom_name: None,
                },
            )],
        ),
        stack(
            items::SHIELD,
            1,
            vec![(kinds::BASE_COLOR, ComponentValue::BaseColor(14))],
        ),
    ];
    for index in 0..27 {
        out.push(match index {
            0..10 => ItemStack::new(items::COBBLESTONE, 64),
            10..15 => ItemStack::new(items::DIRT, 32),
            15..19 => ItemStack::new(items::IRON_INGOT, 16),
            19..22 => stack(
                items::ENCHANTED_BOOK,
                1,
                vec![(
                    kinds::STORED_ENCHANTMENTS,
                    ComponentValue::StoredEnchantments(vec![(
                        enchantment("minecraft:sharpness"),
                        4,
                    )]),
                )],
            ),
            _ => ItemStack::empty(),
        });
    }
    for item in [
        items::DIAMOND_HELMET,
        items::DIAMOND_CHESTPLATE,
        items::DIAMOND_LEGGINGS,
        items::DIAMOND_BOOTS,
    ] {
        out.push(worn(item, 50, &[("minecraft:protection", 4)]));
    }
    out.push(ItemStack::new(items::TOTEM_OF_UNDYING, 1));
    out
}

fn time(name: &str, stacks: &[ItemStack], convert: impl Fn(&ItemStack) -> usize) {
    const ROUNDS: u32 = 20_000;
    let run = || {
        let mut total = 0;
        for stack in stacks {
            total += convert(black_box(stack));
        }
        total
    };
    for _ in 0..ROUNDS / 10 {
        black_box(run());
    }
    let start = Instant::now();
    for _ in 0..ROUNDS {
        black_box(run());
    }
    let nanos = start.elapsed().as_nanos() / u128::from(ROUNDS);
    println!("{name:<40} {nanos:>8} ns / 41-slot inventory");
}

#[test]
#[ignore = "manual timing"]
fn loot_view_conversion_cost() {
    let stacks = inventory();
    time("opaque carry (game_stack_to_loot)", &stacks, |stack| {
        super::level::game_stack_to_loot(stack)
            .all_components()
            .len()
    });
    time("one component on demand", &stacks, |stack| {
        usize::from(
            mc_bamboo_loot::LootStack::from_game_stack(stack)
                .damage_value()
                .is_positive(),
        )
    });
    time("every component to JSON (from_item)", &stacks, |stack| {
        crate::loot_stacks::from_item(stack).components.len()
    });
    time("typed patch decode (ItemStack::patch)", &stacks, |stack| {
        stack.patch().entries().len()
    });
    time("opaque clone (ItemStack::clone)", &stacks, |stack| {
        stack.clone().added.len()
    });
}
