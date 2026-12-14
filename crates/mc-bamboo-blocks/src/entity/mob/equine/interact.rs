//! 马科的右键交互：`Entity.interact` 的剪刀卸装、`Horse.mobInteract` /
//! `AbstractChestedHorse.mobInteract` → `AbstractHorse.mobInteract`，喂食的
//! `handleEating`，以及箱子、鞍和身体护甲的装备。潜行右键驯服的坐骑和骑乘都在结果里
//! 记标记，由游戏层落地。
//!
//! Equine right-click: equipment shearing from `Entity.interact`,
//! `Horse.mobInteract` / `AbstractChestedHorse.mobInteract` →
//! `AbstractHorse.mobInteract`, feeding through `handleEating`, and equipping
//! chests, saddles and body armor. Sneak-opening the inventory and mounting set
//! flags in the outcome for the game layer to apply.

use mc_bamboo_data::{items, registries::data_component_type as kinds, tags::item_tags};
use mc_bamboo_protocol::{
    components::{ComponentValue, cursor::Holder, defaults, value::Equippable},
    item::ItemStack,
    packet::play::EquipmentSlot,
};

use super::{Mob, MobType, chest_size, life};
use crate::{
    InteractionResult,
    entity::{
        Entity,
        mob::{
            MobEvent,
            equipment::GUARANTEED_DROP_CHANCE,
            interact::{MobInteractRequest, MobInteraction, age_up},
            living,
        },
    },
    state::item_is_tagged,
};

/// `isTamed()`：`Camel.isTamed` 恒真（`CamelHusk` 继承），其余读驯服标志。
///
/// `isTamed()`: always true for `Camel` (and `CamelHusk`), the tame flag otherwise.
fn tame(mob: &Mob) -> bool {
    mob.mob_type.is_camel() || mob.equine.as_ref().is_some_and(|state| state.tame)
}

fn chested(mob: &Mob) -> bool {
    mob.equine.as_ref().is_some_and(|state| state.chested)
}

fn success(shrink: bool, req: &MobInteractRequest) -> MobInteraction {
    MobInteraction {
        result: InteractionResult::Success,
        shrink_held: shrink && !req.creative,
        replacement: None,
        ..MobInteraction::pass()
    }
}

/// `Horse.mobInteract` 和 `AbstractChestedHorse.mobInteract`（两者只差箱子那一支），
/// 以及 `ZombieHorse` / `SkeletonHorse` 的覆写。
/// 没人骑（Bamboo 还没有骑乘）、不是潜行开物品栏、也不是幼崽拿金蒲公英时：
/// 拿着食物就喂，没驯服就发脾气，箱子马没箱子时装箱子；其余交给 `AbstractHorse`。
///
/// `Horse.mobInteract` and `AbstractChestedHorse.mobInteract`, which differ only
/// by the chest branch, plus the `ZombieHorse` / `SkeletonHorse` overrides: feed, get angry
/// when untamed, or fit a chest; everything else falls through to
/// `AbstractHorse.mobInteract`.
pub(in crate::entity::mob) fn interact(
    me: &mut Entity,
    mob: &mut Mob,
    req: &MobInteractRequest,
    level_next_float: &mut dyn FnMut() -> f32,
) -> MobInteraction {
    if !living::is_alive(me, mob) {
        return MobInteraction::pass();
    }
    // `Mob.interact` 先走 `Entity.interact` 的剪刀卸装，再走 `mobInteract`。
    // `Mob.interact` runs `Entity.interact` equipment shearing before `mobInteract`.
    if req.held.item == items::SHEARS
        && me.passengers.is_empty()
        && !req.sneaking
        && let Some(outcome) = attempt_to_shear_equipment(me, mob, req)
    {
        return outcome;
    }
    let outcome = mob_interact(me, mob, req, level_next_float);
    if outcome.result.consumes_action() || req.held.is_empty() {
        return outcome;
    }
    // `Player.interactOn`：生物自己放过时，再让手里的物品 `interactLivingEntity`。
    // 马的 `canUseSlot` 恒真，所以幼马也能这样被套上鞍。
    // `Player.interactOn`: when the mob passes, the held stack gets
    // `interactLivingEntity`; `Horse.canUseSlot` is always true, so foals take saddles.
    if let Some(equippable) = equippable(&req.held)
        && equippable.equip_on_interact
        && equip_on_target(me, mob, &equippable, &req.held)
    {
        return MobInteraction {
            game_events: equipped_events(me, &req.held),
            ..success(true, req)
        };
    }
    outcome
}

/// `Mob.attemptToShearEquipment`：按 `EquipmentSlot.VALUES` 顺序找第一件 `can_be_sheared`
/// 的装备（无绑定诅咒或创造模式），清槽、播卸装声、按 `PASSENGER` 附着点均值掉落并扣剪刀耐久。
///
/// `Mob.attemptToShearEquipment`: walk `EquipmentSlot.VALUES` for the first
/// shearable item (without binding curse unless creative), clear the slot, play
/// its shearing sound, drop at the average `PASSENGER` attachment and hurt the shears.
pub(in crate::entity::mob) fn attempt_to_shear_equipment(
    me: &mut Entity,
    mob: &mut Mob,
    req: &MobInteractRequest,
) -> Option<MobInteraction> {
    for slot in crate::entity::mob::equipment::SLOTS {
        let stack = mob.equipment.get(slot);
        if stack.is_empty() {
            continue;
        }
        let Some(eq) = equippable(stack) else {
            continue;
        };
        if !eq.can_be_sheared {
            continue;
        }
        if !req.creative && crate::enchantment::item::prevents_armor_change(stack) {
            continue;
        }
        let dropped = stack.clone();
        mob.equipment.set(slot, ItemStack::empty());
        if let Some(sound) = sound_name(&eq.shearing_sound) {
            living::play_sound(me, mob, sound, 1.0, 1.0);
        }
        // `Mob.shearItem`：`setItemSlot(EMPTY)` 的 `onEquipItem` 发 `UNEQUIP`（首刻没有），
        // 再 `gameEvent(SHEAR, player)`，都在自己的位置。
        // `Mob.shearItem`: `onEquipItem` of `setItemSlot(EMPTY)` sends `UNEQUIP` (none on the
        // first tick), then `gameEvent(SHEAR, player)`, both at this mob.
        let mut game_events = Vec::with_capacity(2);
        if let Some(event) = living::equip_event_kind(me, &dropped, &ItemStack::empty()) {
            game_events.push((event, false));
        }
        game_events.push((crate::game_event::GameEvent::Shear, true));
        return Some(MobInteraction {
            result: InteractionResult::Success,
            damage_held: !req.creative,
            drop_stack: Some(dropped),
            drop_offset: super::shear_drop_offset(mob.mob_type, mob.is_baby()),
            sheared_equipment: true,
            game_events,
            ..MobInteraction::pass()
        });
    }
    None
}

fn mob_interact(
    me: &mut Entity,
    mob: &mut Mob,
    req: &MobInteractRequest,
    level_next_float: &mut dyn FnMut() -> f32,
) -> MobInteraction {
    if mob.mob_type.is_camel() {
        return camel_interact(me, mob, req, level_next_float);
    }
    // `SkeletonHorse.mobInteract`：没驯服的在上层就 `PASS` 了，驯服的直接交给
    // `AbstractHorse.mobInteract`，没有喂食、发脾气和箱子这几支。
    // `SkeletonHorse.mobInteract`: untamed ones already passed one level up, tamed ones go
    // straight to `AbstractHorse.mobInteract`, without the feeding, anger and chest branches.
    if mob.mob_type == MobType::SkeletonHorse {
        return abstract_horse_interact(me, mob, req, level_next_float);
    }
    // `ZombieHorse.mobInteract` 和 `Horse` 一样喂食、发脾气，但不看金蒲公英（小僵尸马拿着它
    // 也发脾气），也没有箱子那一支。
    // `ZombieHorse.mobInteract` feeds and gets angry like `Horse` but ignores the golden
    // dandelion (a zombie foal gets angry at it too) and has no chest branch.
    let zombie = mob.mob_type == MobType::ZombieHorse;
    let open_inventory = !mob.is_baby() && tame(mob) && req.sneaking;
    let baby_dandelion = !zombie && mob.is_baby() && req.holding(items::GOLDEN_DANDELION);
    if me.passengers.is_empty() && !open_inventory && !baby_dandelion && !req.held.is_empty() {
        if is_food(mob.mob_type, &req.held) {
            return fed_food(me, mob, req);
        }
        if !tame(mob) {
            life::make_mad(me, mob);
            return success(false, req);
        }
        if !zombie
            && mob.mob_type != MobType::Horse
            && !chested(mob)
            && req.held.item == items::CHEST
        {
            equip_chest(me, mob);
            return success(true, req);
        }
    }
    abstract_horse_interact(me, mob, req, level_next_float)
}

/// `AbstractHorse.mobInteract`：有人骑或幼崽交给 `Animal.mobInteract`（不是食物再到
/// `AgeableMob.mobInteract` 的金蒲公英锁年龄）；
/// 驯服后潜行开物品栏；手里的东西先试 `interactLivingEntity`（鞍），再试身体护甲；最后 `doPlayerRide`。
///
/// `AbstractHorse.mobInteract`: ridden mounts and babies go to `Animal.mobInteract` (and
/// on to `AgeableMob.mobInteract`'s golden dandelion age lock when it is no food);
/// sneaking opens the inventory once tamed; the held stack tries
/// `interactLivingEntity` (saddles) and then body armor; finally `doPlayerRide`.
/// `Camel.mobInteract`（尸壳骆驼继承它）：成年骆驼潜行右键开物品栏（`Camel` 覆写的
/// `openCustomInventoryScreen` 什么都不看，谁骑着都能开）；手上物品自己的交互（可装备的物品
/// 装上去）；喂食；不满两人、不是幼崽就骑上去，返回 `CONSUME`；幼崽且任一只手拿着金蒲公英
/// 交给 `AbstractHorse.mobInteract`；其余 `FAIL`。
///
/// `Camel.mobInteract` (camel husks inherit it): a sneaking adult click opens the inventory
/// (the `Camel` override of `openCustomInventoryScreen` checks nothing, whoever rides it); the
/// held item's own interaction (equippable items are put on); feeding; with fewer than two
/// passengers an adult is ridden, returning `CONSUME`; a baby while either hand holds a golden
/// dandelion goes to `AbstractHorse.mobInteract`; anything else is `FAIL`.
fn camel_interact(
    me: &mut Entity,
    mob: &mut Mob,
    req: &MobInteractRequest,
    level_next_float: &mut dyn FnMut() -> f32,
) -> MobInteraction {
    if req.sneaking && !mob.is_baby() {
        // `Camel.openCustomInventoryScreen` 直接 `openHorseInventory`，不走
        // `AbstractHorse` 那条「没人骑或者骑的就是这名玩家」的判断。
        // `Camel.openCustomInventoryScreen` calls `openHorseInventory` outright, skipping
        // `AbstractHorse`'s "not ridden, or ridden by this player" check.
        return MobInteraction {
            open_inventory: true,
            ..success(false, req)
        };
    }
    if !req.held.is_empty()
        && let Some(equippable) = equippable(&req.held)
        && equippable.equip_on_interact
        && equip_on_target(me, mob, &equippable, &req.held)
    {
        return MobInteraction {
            game_events: equipped_events(me, &req.held),
            ..success(true, req)
        };
    }
    if is_food(mob.mob_type, &req.held) {
        return fed_food(me, mob, req);
    }
    if me.passengers.len() < 2 && !mob.is_baby() {
        do_player_ride(mob);
        return MobInteraction {
            result: InteractionResult::Consume,
            ride: true,
            ..MobInteraction::pass()
        };
    }
    if mob.is_baby() && req.holding(items::GOLDEN_DANDELION) {
        return abstract_horse_interact(me, mob, req, level_next_float);
    }
    MobInteraction {
        result: InteractionResult::Fail,
        ..MobInteraction::pass()
    }
}

fn abstract_horse_interact(
    me: &mut Entity,
    mob: &mut Mob,
    req: &MobInteractRequest,
    level_next_float: &mut dyn FnMut() -> f32,
) -> MobInteraction {
    if !me.passengers.is_empty() || mob.is_baby() {
        // `Animal.mobInteract` 不是食物时自己就落到 `AgeableMob.mobInteract` 的金蒲公英。
        // `Animal.mobInteract` falls through to `AgeableMob.mobInteract`'s golden dandelion
        // by itself when the item is no food.
        return crate::entity::mob::interact::animal_interact(me, mob, req, level_next_float);
    }
    if tame(mob) && req.sneaking {
        // `openCustomInventoryScreen`：驯服了就开坐骑物品栏，由调用方去开菜单。
        // `openCustomInventoryScreen`: tamed mounts open their inventory; the caller opens the menu.
        return MobInteraction {
            open_inventory: super::inventory::can_open(mob, me.passengers.is_empty()),
            ..success(false, req)
        };
    }
    if !req.held.is_empty()
        && let Some(equippable) = equippable(&req.held)
    {
        if equippable.equip_on_interact && equip_on_target(me, mob, &equippable, &req.held) {
            return MobInteraction {
                game_events: equipped_events(me, &req.held),
                ..success(true, req)
            };
        }
        if slot_of(&equippable) == Some(EquipmentSlot::Body)
            && can_equip(mob, &equippable)
            && !wearing(mob, EquipmentSlot::Body)
        {
            equip(me, mob, EquipmentSlot::Body, &equippable, &req.held);
            return MobInteraction {
                game_events: equipped_events(me, &req.held),
                ..success(true, req)
            };
        }
    }
    do_player_ride(mob);
    MobInteraction {
        ride: true,
        ..success(false, req)
    }
}

/// `doPlayerRide`：停止吃草、清掉扬蹄，然后 `player.startRiding(this)`。
/// 最后一步要改玩家和载具两边，由游戏层按 `ride` 标记落地。
///
/// `doPlayerRide`: stop grazing, clear rearing, then `startRiding`; the last step
/// touches both sides, so the game layer applies it from the `ride` flag.
fn do_player_ride(mob: &mut Mob) {
    if let Some(state) = &mut mob.equine {
        state.eating = false;
        state.standing = false;
        state.stand_counter = 0;
    }
}

/// `isFood`：马、驴、骡看 `horse_food`，羊驼看 `llama_food`，骆驼看 `camel_food`
/// （仙人掌，`Camel.isFood`）。
///
/// `isFood`: `horse_food` for horses, donkeys and mules, `llama_food` for llamas,
/// `camel_food` (cactus) for camels per `Camel.isFood`.
fn is_food(kind: MobType, stack: &ItemStack) -> bool {
    let tag = match kind {
        MobType::Llama | MobType::TraderLlama => item_tags::LLAMA_FOOD,
        MobType::Camel => item_tags::CAMEL_FOOD,
        MobType::CamelHusk => item_tags::CAMEL_HUSK_FOOD,
        _ => item_tags::HORSE_FOOD,
    };
    item_is_tagged(stack.item, tag)
}

/// `AbstractHorse.fedFood`：吃下去就扣一个、`SUCCESS_SERVER`，否则服务端 `PASS`。
///
/// `fedFood`: consume one and return `SUCCESS_SERVER`, otherwise `PASS` on the server.
fn fed_food(me: &mut Entity, mob: &mut Mob, req: &MobInteractRequest) -> MobInteraction {
    if !handle_eating(me, mob, req) {
        return MobInteraction::pass();
    }
    MobInteraction {
        result: InteractionResult::SuccessServer,
        shrink_held: !req.creative,
        replacement: None,
        // `AbstractHorse.handleEating` 吃了就 `gameEvent(EAT)`（来源是自己）；羊驼的覆写不发。
        // `AbstractHorse.handleEating` emits `gameEvent(EAT)` from this mob once it eats;
        // the llama override does not.
        game_events: if mob.mob_type.is_llama() {
            Vec::new()
        } else {
            vec![(crate::game_event::GameEvent::Eat, false)]
        },
        ..MobInteraction::pass()
    }
}

/// 一种食物的效果：回血、长大秒数、脾气，以及能不能让驯服的成年个体发情。
///
/// One food's effect: heal, growth seconds, temper and whether it starts love.
struct Food {
    heal: f32,
    age_up: i32,
    temper: i32,
    love: bool,
}

const fn food(heal: f32, age_up: i32, temper: i32, love: bool) -> Option<Food> {
    Some(Food {
        heal,
        age_up,
        temper,
        love,
    })
}

/// `AbstractHorse.handleEating` 和 `Llama.handleEating` 的物品表。
///
/// The item tables of `AbstractHorse.handleEating` and `Llama.handleEating`.
fn food_of(kind: MobType, item: i32) -> Option<Food> {
    if kind.is_llama() {
        return match item {
            items::WHEAT => food(2.0, 10, 3, false),
            items::HAY_BLOCK => food(10.0, 90, 6, true),
            _ => None,
        };
    }
    // `Camel.handleEating`：回 2 血、驯服的成年个体发情、幼崽长大 10 秒，不加脾气。
    // `Camel.handleEating`: heal 2, tamed adults fall in love, babies grow 10 seconds, no temper.
    if kind == MobType::Camel {
        return item_is_tagged(item, item_tags::CAMEL_FOOD).then_some(Food {
            heal: 2.0,
            age_up: 10,
            temper: 0,
            love: true,
        });
    }
    // `CamelHusk.canFallInLove` 恒假。 / `CamelHusk.canFallInLove` is always false.
    if kind == MobType::CamelHusk {
        return item_is_tagged(item, item_tags::CAMEL_HUSK_FOOD).then_some(Food {
            heal: 2.0,
            age_up: 10,
            temper: 0,
            love: false,
        });
    }
    match item {
        items::WHEAT => food(2.0, 20, 3, false),
        items::SUGAR => food(1.0, 30, 3, false),
        items::HAY_BLOCK => food(20.0, 180, 0, false),
        items::APPLE | items::CARROT => food(3.0, 60, 3, false),
        items::RED_MUSHROOM => food(3.0, 0, 3, false),
        items::GOLDEN_CARROT => food(4.0, 60, 5, true),
        items::GOLDEN_APPLE | items::ENCHANTED_GOLDEN_APPLE => food(10.0, 240, 10, true),
        _ => None,
    }
}

/// `handleEating`：先看发情，再回血、长大（服务端也照取三次粒子坐标）、加脾气；
/// 吃了就出声。马还会张嘴（`eating()`），羊驼只出声。
///
/// `handleEating`: love first, then heal, grow (the three particle coordinates
/// are drawn on the server too) and temper; eating plays a sound. Horses also
/// open their mouth (`eating()`), llamas only play the sound.
fn handle_eating(me: &mut Entity, mob: &mut Mob, req: &MobInteractRequest) -> bool {
    let Some(food) = food_of(mob.mob_type, req.held.item) else {
        return false;
    };
    let tame = tame(mob);
    let mut used = food.love && tame && mob.age == 0 && mob.in_love <= 0;
    if used && super::super::interact::refuses_love(me, mob, req) {
        used = false;
    }
    if used {
        // `Animal.setInLove`：600 刻、记住玩家、广播爱心事件 18。
        // `Animal.setInLove`: 600 ticks, remember the player, broadcast event 18.
        mob.in_love = 600;
        mob.love_cause = Some(req.player_uuid);
        mob.events.push(MobEvent::Hearts);
    }
    if mob.health
        < mob
            .attributes
            .value(mc_bamboo_data::registries::attribute::MAX_HEALTH) as f32
        && food.heal > 0.0
    {
        life::heal(mob, food.heal);
        used = true;
    }
    if mob.is_baby() && food.age_up > 0 && !mob.age_locked {
        for _ in 0..3 {
            me.random.next_double();
        }
        age_up(me, mob, food.age_up, false);
        used = true;
    }
    let max_temper = max_temper(mob.mob_type);
    if let Some(state) = &mut mob.equine
        && food.temper > 0
        && (used || !tame)
        && state.temper < max_temper
    {
        // `modifyTemper`：夹到 `[0, getMaxTemper()]`。
        // `modifyTemper` clamps to `[0, getMaxTemper()]`.
        state.temper = state
            .temper
            .saturating_add(food.temper)
            .clamp(0, max_temper);
        used = true;
    }
    if used {
        eat_sound(me, mob);
    }
    used
}

/// `getMaxTemper`：马、驴、骡 100，羊驼 30。
///
/// `getMaxTemper`: 100 for horses, donkeys and mules, 30 for llamas.
pub(super) const fn max_temper(kind: MobType) -> i32 {
    if kind.is_llama() { 30 } else { 100 }
}

/// `AbstractHorse.eating`（张嘴再出声）或 `Llama.handleEating` 末尾（只出声）。
/// 静音时官方不取音高。
///
/// `AbstractHorse.eating` (open the mouth, then the sound) or the end of
/// `Llama.handleEating` (sound only). Silent mobs draw no pitch.
fn eat_sound(me: &mut Entity, mob: &mut Mob) {
    if !mob.mob_type.is_llama() && !mob.mob_type.is_camel() {
        life::open_mouth(mob);
    }
    if mob.silent {
        return;
    }
    let sound = life::voice(mob, life::Voice::Eat);
    // `getEatingSound` 是 null 时不出声，也不取音高。
    // A null `getEatingSound` plays nothing and draws no pitch.
    if sound.is_empty() {
        return;
    }
    let pitch = 1.0 + (me.random.next_float() - me.random.next_float()) * 0.2;
    living::play_sound(me, mob, sound, 1.0, pitch);
}

/// `AbstractChestedHorse.equipChest`：装上箱子、出声（先取音高）、建好空物品栏。
///
/// `equipChest`: fit the chest, play the sound (pitch drawn first), build the inventory.
fn equip_chest(me: &mut Entity, mob: &mut Mob) {
    let kind = mob.mob_type;
    fit_chest(mob);
    let sound = match kind {
        MobType::Donkey => "minecraft:entity.donkey.chest",
        MobType::Mule => "minecraft:entity.mule.chest",
        _ => "minecraft:entity.llama.chest",
    };
    let pitch = (me.random.next_float() - me.random.next_float()) * 0.2 + 1.0;
    living::play_sound(me, mob, sound, 1.0, pitch);
}

/// `setChest(true)` + `createInventory()`：之前没有箱子，物品栏是一排空格。
///
/// `setChest(true)` plus `createInventory()`: there was no chest, so the slots start empty.
fn fit_chest(mob: &mut Mob) {
    let kind = mob.mob_type;
    let state = mob.equine.as_mut().expect("chested equine state");
    state.chested = true;
    state.chest_items = vec![ItemStack::empty(); chest_size(kind, state.strength)];
}

/// 发射器的箱子行为对一只生物：活着、是驴 / 骡 / 羊驼 / 行商羊驼（`AbstractChestedHorse`）、
/// 没有箱子、已经驯服，就照 `getSlot(499).set(CHEST)` 装上箱子。不出声（只有玩家装的
/// `equipChest` 放装箱声）。
///
/// The dispenser chest behaviour on one mob: a living, tamed `AbstractChestedHorse`
/// (donkey, mule, llama, trader llama) without a chest takes one through
/// `getSlot(499).set(CHEST)`. No sound plays; only the player's `equipChest` does.
pub(crate) fn dispense_chest(mob: &mut Mob) -> bool {
    let chested_kind = matches!(
        mob.mob_type,
        MobType::Donkey | MobType::Mule | MobType::Llama | MobType::TraderLlama
    );
    if !chested_kind || mob.health <= 0.0 || chested(mob) || !tame(mob) {
        return false;
    }
    fit_chest(mob);
    true
}

pub(in crate::entity::mob) fn equippable(stack: &ItemStack) -> Option<Equippable> {
    match defaults::resolve(stack.item, &stack.patch(), kinds::EQUIPPABLE) {
        Some(ComponentValue::Equippable(value)) => Some(value.clone()),
        _ => None,
    }
}

/// 组件里的槽位 ID（`EquipmentSlot.id`）：6 是身体，7 是鞍；马科只用这两个。
///
/// The component slot id: 6 is body and 7 is saddle, the only two equines use.
pub(super) fn slot_of(equippable: &Equippable) -> Option<EquipmentSlot> {
    match equippable.slot {
        6 => Some(EquipmentSlot::Body),
        7 => Some(EquipmentSlot::Saddle),
        _ => None,
    }
}

fn wearing(mob: &Mob, slot: EquipmentSlot) -> bool {
    !mob.equipment.get(slot).is_empty()
}

/// `LivingEntity.isEquippableInSlot` 对马科的身体和鞍两格：先 `canUseSlot`，再看允许的实体类型。
///
/// `isEquippableInSlot` for the body and saddle slots: `canUseSlot`, then the
/// allowed entity types.
pub(super) fn can_equip(mob: &Mob, equippable: &Equippable) -> bool {
    slot_of(equippable).is_some_and(|slot| can_use_slot(mob, slot))
        && crate::dispense::equippable_allows(
            equippable.allowed_entities.as_ref(),
            mob.mob_type.entity_type(),
        )
}

/// `canUseSlot`：马和羊驼覆写成恒真；驴和骡用 `AbstractHorse` 的版本，鞍位要活着、
/// 成年、驯服，其余格子恒真。
///
/// `canUseSlot`: always true for horses and llamas; donkeys and mules need an
/// alive, adult, tamed mount for the saddle slot only.
pub(super) fn can_use_slot(mob: &Mob, slot: EquipmentSlot) -> bool {
    if crate::entity::mob::nautilus::is_nautilus(mob.mob_type) {
        return crate::entity::mob::nautilus::can_use_slot(mob, slot);
    }
    if mob.mob_type == MobType::Horse || mob.mob_type.is_llama() || slot != EquipmentSlot::Saddle {
        return true;
    }
    !mob.is_dead_or_dying() && !mob.is_baby() && tame(mob)
}

/// `Equippable.equipOnTarget`：能穿、那一格空着、活着才穿上一个，掉落改成必掉。
///
/// `Equippable.equipOnTarget`: equip one if allowed, the slot is free and the
/// mount is alive, and make the slot a guaranteed drop.
pub(in crate::entity::mob) fn equip_on_target(
    me: &mut Entity,
    mob: &mut Mob,
    equippable: &Equippable,
    held: &ItemStack,
) -> bool {
    let Some(slot) = slot_of(equippable) else {
        return false;
    };
    if !can_equip(mob, equippable) || wearing(mob, slot) || !living::is_alive(me, mob) {
        return false;
    }
    equip(me, mob, slot, equippable, held);
    true
}

/// 往空格子里穿上 `held` 的那次 `onEquipItem` 的游戏事件（可装备：`EQUIP`），交给交互结果
/// 以生物为源发出；首刻不发。
///
/// The game event of the `onEquipItem` that puts `held` into an empty slot (equippable:
/// `EQUIP`), handed to the interaction outcome with the mob as the source; none on the
/// first tick.
pub(in crate::entity::mob) fn equipped_events(
    me: &Entity,
    held: &ItemStack,
) -> Vec<(crate::game_event::GameEvent, bool)> {
    living::equip_event_kind(me, &ItemStack::empty(), held)
        .map(|event| vec![(event, false)])
        .unwrap_or_default()
}

/// `setItemSlot` + `setGuaranteedDrop`。`onEquipItem` 的装备音效用生物随机源取
/// `nextLong` 当种子；鞍位的声音被 `AbstractHorse.getEquipSound` 换成 `HORSE_SADDLE`。
///
/// `setItemSlot` plus `setGuaranteedDrop`. The `onEquipItem` sound draws a
/// `nextLong` seed from the mob random; the saddle slot plays `HORSE_SADDLE`.
fn equip(
    me: &mut Entity,
    mob: &mut Mob,
    slot: EquipmentSlot,
    equippable: &Equippable,
    held: &ItemStack,
) {
    let mut one = held.clone();
    one.count = 1;
    mob.equipment.set(slot, one);
    mob.equipment.set_drop_chance(slot, GUARANTEED_DROP_CHANCE);
    play_equip_sound(me, mob, slot, equippable);
}

/// `LivingEntity.onEquipItem`：新旧不是同一物品同一组件、新物品的可装备组件正好指向
/// 这一格、生物不静音时，出装备声并取 `nextLong` 当种子；返回要发的 `EQUIP` / `UNEQUIP`
/// （首刻没有，见 [`living::equip_event_kind`]），由调用方带着世界发出。
///
/// `LivingEntity.onEquipItem`: when the stacks differ, the new stack's equippable
/// component names this slot and the mob is not silent, play the equip sound with
/// a `nextLong` seed; returns the `EQUIP` / `UNEQUIP` to emit (none on the first tick, see
/// [`living::equip_event_kind`]) for the caller to post with the world.
pub(super) fn on_equip_item(
    me: &mut Entity,
    mob: &mut Mob,
    slot: EquipmentSlot,
    old: &ItemStack,
    new: &ItemStack,
) -> Option<crate::game_event::GameEvent> {
    if old.is_same_item_same_components(new) {
        return None;
    }
    if let Some(equippable) = equippable(new)
        && slot_of(&equippable) == Some(slot)
    {
        play_equip_sound(me, mob, slot, &equippable);
    }
    living::equip_event_kind(me, old, new)
}

/// `onEquipItem` 的发声部分；鞍位的声音被 `AbstractHorse.getEquipSound` 换成 `HORSE_SADDLE`。
///
/// The sound half of `onEquipItem`; `AbstractHorse.getEquipSound` swaps in
/// `HORSE_SADDLE` for the saddle slot.
fn play_equip_sound(me: &mut Entity, mob: &mut Mob, slot: EquipmentSlot, equippable: &Equippable) {
    if mob.silent {
        return;
    }
    let sound = if crate::entity::mob::nautilus::is_nautilus(mob.mob_type)
        && slot == EquipmentSlot::Saddle
    {
        Some(crate::entity::mob::nautilus::saddle_equip_sound(
            me.in_water,
        ))
    } else if slot == EquipmentSlot::Saddle {
        Some(match mob.mob_type {
            MobType::Camel => "minecraft:entity.camel.saddle",
            MobType::CamelHusk => "minecraft:entity.camel_husk.saddle",
            _ => "minecraft:entity.horse.saddle",
        })
    } else {
        equip_sound(equippable)
    };
    let _seed = me.random.next_long();
    if let Some(sound) = sound {
        living::play_sound(me, mob, sound, 1.0, 1.0);
    }
}

fn equip_sound(equippable: &Equippable) -> Option<&'static str> {
    sound_name(&equippable.equip_sound)
}

pub(super) fn sound_name(
    sound: &Holder<mc_bamboo_protocol::components::value::SoundEvent>,
) -> Option<&'static str> {
    match sound {
        Holder::Id(id) => usize::try_from(*id)
            .ok()
            .and_then(|id| mc_bamboo_data::sounds::SOUND_EVENTS.get(id))
            .map(|sound| sound.name),
        Holder::Inline(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{Hand, Vec3};

    use super::*;

    fn req(held: ItemStack, sneaking: bool) -> MobInteractRequest {
        MobInteractRequest {
            player_uid: 99,
            player_uuid: [9; 16],
            hand: Hand::Main,
            held,
            other_item: mc_bamboo_data::items::AIR,
            creative: false,
            position: Vec3::new(0.5, 64.0, 0.5),
            player_height: 1.8,
            sneaking,
            difficulty: 2,
            hit_pos: None,
            spectator: false,
        }
    }

    /// 有人骑着的马科：别人潜行右键不开物品栏、空手不上马、拿马铠不穿、拿食物走 `Animal.mobInteract`。
    ///
    /// A ridden equine ignores sneak-open, empty-hand riding and body armor from
    /// another player, and routes food through `Animal.mobInteract`.
    #[test]
    fn a_ridden_equine_routes_through_animal_interact() {
        let mut entity = Entity::by_mob_type(MobType::Horse, Vec3::new(0.5, 64.0, 0.5));
        entity
            .with_mob(|me, mob| {
                let state = mob.equine.as_mut().expect("horse state");
                state.tame = true;
                me.passengers.push(7);

                let sneak = interact(me, mob, &req(ItemStack::empty(), true), &mut || 0.0);
                assert_eq!(sneak.result, InteractionResult::Pass);
                assert!(!sneak.open_inventory);

                let armor = interact(
                    me,
                    mob,
                    &req(ItemStack::new(items::IRON_HORSE_ARMOR, 1), false),
                    &mut || 0.0,
                );
                assert_eq!(armor.result, InteractionResult::Pass);
                assert!(mob.equipment.get(EquipmentSlot::Body).is_empty());

                let empty = interact(me, mob, &req(ItemStack::empty(), false), &mut || 0.0);
                assert_eq!(empty.result, InteractionResult::Pass);
                assert!(!empty.ride);

                let wheat = interact(
                    me,
                    mob,
                    &req(ItemStack::new(items::WHEAT, 1), false),
                    &mut || 0.0,
                );
                assert_eq!(wheat.result, InteractionResult::SuccessServer);
                assert_eq!(mob.in_love, 600);
            })
            .expect("horse row");
    }

    /// 官方 `Camel.mobInteract`：骆驼不用驯服，空手右键在不满两人时就让人骑上去（`CONSUME`），
    /// 满两人以后 `FAIL`；潜行右键开物品栏，`Camel.openCustomInventoryScreen` 不看谁在骑。
    ///
    /// Vanilla `Camel.mobInteract`: camels need no taming; an empty-hand click rides while there
    /// are fewer than two passengers (`CONSUME`) and fails once two sit on it; a sneaking click
    /// opens the inventory, and `Camel.openCustomInventoryScreen` ignores who rides it.
    #[test]
    fn camels_take_two_riders() {
        let mut entity = Entity::by_mob_type(MobType::Camel, Vec3::new(0.5, 64.0, 0.5));
        entity
            .with_mob(|me, mob| {
                let first = interact(me, mob, &req(ItemStack::empty(), false), &mut || 0.0);
                assert_eq!(first.result, InteractionResult::Consume);
                assert!(first.ride);

                me.passengers.push(7);
                let second = interact(me, mob, &req(ItemStack::empty(), false), &mut || 0.0);
                assert_eq!(second.result, InteractionResult::Consume);
                assert!(second.ride);

                let sneak = interact(me, mob, &req(ItemStack::empty(), true), &mut || 0.0);
                assert_eq!(sneak.result, InteractionResult::Success);
                assert!(sneak.open_inventory, "ridden by someone else");

                me.passengers.push(99);
                let own = interact(me, mob, &req(ItemStack::empty(), true), &mut || 0.0);
                assert!(own.open_inventory, "the rider opens it");

                let full = interact(me, mob, &req(ItemStack::empty(), false), &mut || 0.0);
                assert_eq!(full.result, InteractionResult::Fail);
                assert!(!full.ride);
            })
            .expect("camel row");
    }

    /// 小马：`LivingEntity.isHolding` 两只手都看。主手小麦、副手金蒲公英时走
    /// `Animal.mobInteract` 长大，不是马自己的 `fedFood`（不发 `EAT`）；主手金蒲公英走
    /// `AgeableMob.mobInteract` 锁住年龄，粒子计时走完之前再点不起作用。
    ///
    /// A foal: `LivingEntity.isHolding` checks both hands. Wheat in the main hand with a
    /// golden dandelion in the off hand goes through `Animal.mobInteract` and ages up, not the
    /// horse's own `fedFood` (no `EAT`); a golden dandelion in the main hand goes through
    /// `AgeableMob.mobInteract` and locks the age, and another click does nothing until the
    /// particle timer runs out.
    #[test]
    fn a_foal_checks_both_hands_for_the_golden_dandelion() {
        let mut entity = Entity::by_mob_type(MobType::Horse, Vec3::new(0.5, 64.0, 0.5));
        entity
            .with_mob(|me, mob| {
                mob.age = -24000;
                let mut wheat = req(ItemStack::new(items::WHEAT, 1), false);
                wheat.other_item = items::GOLDEN_DANDELION;
                let fed = interact(me, mob, &wheat, &mut || 0.0);
                assert_eq!(fed.result, InteractionResult::Success);
                assert!(fed.game_events.is_empty(), "{:?}", fed.game_events);
                assert!(mob.age > -24000);
                assert!(!mob.age_locked);

                let dandelion = req(ItemStack::new(items::GOLDEN_DANDELION, 1), false);
                let locked = interact(me, mob, &dandelion, &mut || 0.0);
                assert_eq!(locked.result, InteractionResult::Success);
                assert!(locked.shrink_held);
                assert!(mob.age_locked);
                assert_eq!(mob.age, -24000);

                let again = interact(me, mob, &dandelion, &mut || 0.0);
                assert!(!again.result.consumes_action());
                assert!(mob.age_locked);
            })
            .expect("horse row");
    }

    /// `ZombieHorse.mobInteract` 不看金蒲公英：没驯服的小僵尸马拿着它也发脾气，年龄不锁；
    /// 驯服的僵尸马没有箱子那一支，拿箱子右键就是骑上去。
    ///
    /// `ZombieHorse.mobInteract` ignores the golden dandelion: an untamed zombie foal gets
    /// angry at it and its age stays unlocked; a tamed zombie horse has no chest branch, so a
    /// click with a chest rides it.
    #[test]
    fn zombie_horses_ignore_golden_dandelions_and_chests() {
        let mut foal = Entity::by_mob_type(MobType::ZombieHorse, Vec3::new(0.5, 64.0, 0.5));
        foal.with_mob(|me, mob| {
            mob.age = -24000;
            let dandelion = req(ItemStack::new(items::GOLDEN_DANDELION, 1), false);
            let mad = interact(me, mob, &dandelion, &mut || 0.0);
            assert_eq!(mad.result, InteractionResult::Success);
            assert!(!mad.shrink_held);
            assert!(!mob.age_locked);
            assert!(mob.equine.as_ref().is_some_and(|state| state.standing));
        })
        .expect("zombie horse row");
        let mut tamed = Entity::by_mob_type(MobType::ZombieHorse, Vec3::new(0.5, 64.0, 0.5));
        tamed
            .with_mob(|me, mob| {
                mob.equine.get_or_insert_default().tame = true;
                let chest = req(ItemStack::new(items::CHEST, 1), false);
                let ride = interact(me, mob, &chest, &mut || 0.0);
                assert!(ride.ride);
                assert!(!chested(mob));
            })
            .expect("zombie horse row");
    }

    /// 剪刀按槽位顺序先卸马铠再卸鞍，掉在附着点并扣耐久；羊驼卸地毯；潜行、被骑或
    /// 生存模式下的绑定诅咒不卸。
    ///
    /// Shears remove body armor before the saddle in slot order, drop at the
    /// passenger attachment and spend durability; llamas drop their carpet;
    /// sneaking, a rider, or survival binding curse prevents shearing.
    #[test]
    fn shears_remove_equine_equipment_in_slot_order() {
        let shears = ItemStack::new(items::SHEARS, 1);
        let armor = ItemStack::new(items::IRON_HORSE_ARMOR, 1);
        let saddle = ItemStack::new(items::SADDLE, 1);
        let mut horse = Entity::by_mob_type(MobType::Horse, Vec3::new(0.5, 64.0, 0.5));
        horse
            .with_mob(|me, mob| {
                mob.equine.as_mut().expect("horse").tame = true;
                mob.equipment.set(EquipmentSlot::Body, armor.clone());
                mob.equipment.set(EquipmentSlot::Saddle, saddle.clone());

                // 潜行时不开卸装，走驯服坐骑开物品栏。
                // Sneaking skips shearing and opens the mount inventory instead.
                let sneak = interact(me, mob, &req(shears.clone(), true), &mut || 0.0);
                assert!(sneak.open_inventory);
                assert!(sneak.drop_stack.is_none());
                assert_eq!(mob.equipment.get(EquipmentSlot::Body), &armor);

                // 第一次剪下马铠，鞍还在。
                // First shear removes the horse armor; the saddle stays on.
                let first = interact(me, mob, &req(shears.clone(), false), &mut || 0.0);
                assert_eq!(first.result, InteractionResult::Success);
                assert!(first.damage_held);
                assert!(!first.shrink_held);
                assert_eq!(first.drop_stack, Some(armor.clone()));
                assert!((first.drop_offset.y - 1.443_75).abs() < 1.0e-6);
                assert!(mob.equipment.get(EquipmentSlot::Body).is_empty());
                assert_eq!(mob.equipment.get(EquipmentSlot::Saddle), &saddle);
                assert!(mob.events.iter().any(|event| matches!(
                    event,
                    MobEvent::Sound {
                        sound: "minecraft:item.horse_armor.unequip",
                        volume,
                        pitch,
                        ..
                    } if (*volume - 1.0).abs() < 1.0e-6 && (*pitch - 1.0).abs() < 1.0e-6
                )));
                mob.events.clear();

                // 第二次剪下鞍。
                // Second shear removes the saddle.
                let second = interact(me, mob, &req(shears.clone(), false), &mut || 0.0);
                assert_eq!(second.result, InteractionResult::Success);
                assert!(second.damage_held);
                assert_eq!(second.drop_stack, Some(saddle.clone()));
                assert!(mob.equipment.get(EquipmentSlot::Saddle).is_empty());
                assert!(mob.events.iter().any(|event| matches!(
                    event,
                    MobEvent::Sound {
                        sound: "minecraft:item.saddle.unequip",
                        ..
                    }
                )));

                // 绑定诅咒：生存模式不能剪，创造模式可以且不扣耐久。
                // Binding curse blocks survival shearing, while creative removes it without durability cost.
                let binding_id = mc_bamboo_data::registries::SYNCED_REGISTRIES
                    .iter()
                    .find(|registry| registry.name == "minecraft:enchantment")
                    .and_then(|registry| {
                        registry
                            .entries
                            .iter()
                            .position(|name| *name == "minecraft:binding_curse")
                    })
                    .expect("binding_curse id") as i32;
                let mut cursed = saddle.clone();
                let mut patch = mc_bamboo_protocol::components::ComponentPatch::new();
                patch.put(
                    kinds::ENCHANTMENTS,
                    mc_bamboo_protocol::components::PatchEntry::Set(ComponentValue::Enchantments(
                        vec![(binding_id, 1)],
                    )),
                );
                (cursed.added, cursed.removed) = patch.to_opaque();
                mob.equipment.set(EquipmentSlot::Saddle, cursed.clone());
                let blocked = interact(me, mob, &req(shears.clone(), false), &mut || 0.0);
                assert!(blocked.drop_stack.is_none());
                assert_eq!(mob.equipment.get(EquipmentSlot::Saddle), &cursed);
                let mut creative_req = req(shears.clone(), false);
                creative_req.creative = true;
                let removed = interact(me, mob, &creative_req, &mut || 0.0);
                assert_eq!(removed.result, InteractionResult::Success);
                assert!(!removed.damage_held);
                assert_eq!(removed.drop_stack, Some(cursed));
                assert!(mob.equipment.get(EquipmentSlot::Saddle).is_empty());

                // 被骑着时不能剪。
                // A ridden horse cannot be sheared.
                mob.equipment.set(EquipmentSlot::Saddle, saddle.clone());
                me.passengers.push(7);
                let ridden = interact(me, mob, &req(shears.clone(), false), &mut || 0.0);
                assert_eq!(ridden.result, InteractionResult::Pass);
                assert_eq!(mob.equipment.get(EquipmentSlot::Saddle), &saddle);
            })
            .expect("horse row");

        // 羊驼剪地毯：掉落偏移含向后的 -0.3。
        // Shearing a llama carpet uses the llama's (1.37, -0.3) attachment offset.
        let carpet = ItemStack::new(items::WHITE_CARPET, 1);
        let mut llama = Entity::by_mob_type(MobType::Llama, Vec3::new(0.5, 64.0, 0.5));
        llama
            .with_mob(|me, mob| {
                mob.equipment.set(EquipmentSlot::Body, carpet.clone());
                let sheared = interact(me, mob, &req(shears.clone(), false), &mut || 0.0);
                assert_eq!(sheared.result, InteractionResult::Success);
                assert!(sheared.damage_held);
                assert_eq!(sheared.drop_stack, Some(carpet.clone()));
                assert!((sheared.drop_offset.y - 1.37).abs() < 1.0e-6);
                assert!((sheared.drop_offset.z + 0.3).abs() < 1.0e-6);
                assert!(mob.equipment.get(EquipmentSlot::Body).is_empty());
            })
            .expect("llama row");
    }
}
