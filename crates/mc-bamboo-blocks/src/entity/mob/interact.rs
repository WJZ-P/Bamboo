//! 牛的右键交互：官方 `AbstractCow.mobInteract` → `Animal.mobInteract` 和
//! `AgeableMob.mobInteract`，以及 `AgeableMob.ageUp`。
//!
//! 只改生物自己的状态；玩家物品栏怎么改由调用方按 [`MobInteraction`] 落地。
//! 这样游戏路径和逐刻对拍走的是同一个函数。
//!
//! Cow right-click interactions: vanilla `AbstractCow.mobInteract` through
//! `Animal.mobInteract` and `AgeableMob.mobInteract`, plus `AgeableMob.ageUp`.
//! Only the mob changes here; the caller applies [`MobInteraction`] to the
//! player's inventory. The live path and the oracle share this function.

use mc_bamboo_core::{Hand, Vec3};
use mc_bamboo_data::{items, tags::item_tags};
use mc_bamboo_protocol::item::ItemStack;

use super::{Mob, MobEvent, MobType, chicken, living, mooshroom, pig, sheep};
use crate::entity::Entity;
use crate::world::World;
use crate::{InteractionResult, state::item_is_tagged};

/// 一次右键交互的输入。
#[derive(Debug, Clone, PartialEq)]
pub struct MobInteractRequest {
    pub player_uid: i32,
    /// `EntityReference.of(player)` 存的是玩家 UUID，存档里的 `LoveCause`。
    pub player_uuid: [u8; 16],
    pub hand: Hand,
    /// 玩家手里那一堆（用之前已经复制好）。
    pub held: ItemStack,
    /// 另一只手里的物品：`LivingEntity.isHolding` 两只手都看（主手先看）。
    ///
    /// The item in the other hand: `LivingEntity.isHolding` checks both hands (main first).
    pub other_item: i32,
    /// 创造模式不扣物品；`ItemUtils.createFilledResult` 也看这个。
    pub creative: bool,
    /// 玩家位置，`Player.playSound` 用它当音源坐标。
    pub position: Vec3,
    /// 玩家碰撞盒高（`getBbHeight()`，成年玩家恒 1.8），拴绳算距离用。
    ///
    /// The player's box height (`getBbHeight()`, always 1.8 for adults), used by
    /// the leash distance check.
    pub player_height: f32,
    /// `isSecondaryUseActive()`：交互包里的 `usingSecondaryAction`（潜行）。
    ///
    /// `isSecondaryUseActive()`: the packet's `usingSecondaryAction` (sneaking).
    pub sneaking: bool,
    /// `Level.getDifficulty().getId()`：治疗时力量效果的等级。
    ///
    /// `Level.getDifficulty().getId()`: the strength amplifier of a cure.
    pub difficulty: i32,
    /// `Entity.interact` 的点击位置（`INTERACT_AT` 的目标点）；盔甲架按高度选槽位。
    /// 没有点击位置时按缺省值处理，别的生物不读。
    ///
    /// The click position of `Entity.interact` (`INTERACT_AT` target); the armour
    /// stand uses its height to pick a slot. Absent for interactions that carry
    /// no target point, and unused by other mobs.
    pub hit_pos: Option<Vec3>,
    /// `Player.isSpectator()`：`ArmorStand.interact` 对旁观者直接返回 `SUCCESS`。
    ///
    /// `Player.isSpectator()`: `ArmorStand.interact` returns `SUCCESS` at once.
    pub spectator: bool,
}

impl MobInteractRequest {
    /// `LivingEntity.isHolding(item)`：这只手或另一只手拿着它。
    ///
    /// `LivingEntity.isHolding(item)`: this hand or the other one holds it.
    pub fn holding(&self, item: i32) -> bool {
        self.held.item == item || self.other_item == item
    }
}

/// 交互的后果，交给调用方改物品栏和发挥手动画。
#[derive(Debug, Clone, PartialEq)]
pub struct MobInteraction {
    pub result: InteractionResult,
    /// 生存模式从手里拿走一个（小麦、空桶）；创造模式不扣。
    pub shrink_held: bool,
    /// `ItemStack.shrink`：不看创造模式也扣一个（狼铠用鳞甲修复）。
    ///
    /// `ItemStack.shrink`: spend one even in creative mode (wolf armour repair).
    pub shrink_even_creative: bool,
    /// `ItemUtils.createFilledResult` 交回来的奶桶。背包满时调用方丢在地上。
    pub replacement: Option<ItemStack>,
    /// 马科 `openCustomInventoryScreen`：调用方给这名玩家打开坐骑物品栏。
    ///
    /// Equine `openCustomInventoryScreen`: the caller opens the mount inventory
    /// for this player.
    pub open_inventory: bool,
    /// `Sheep.shear`：调用方按剪羊毛战利品表掉落，并给剪刀扣 1 点耐久；对犰狳是
    /// `brushOffScute`，按刷子战利品表掉落并扣 16 点耐久。
    ///
    /// `Sheep.shear`: the caller drops the shearing loot and spends one durability point;
    /// for armadillos it is `brushOffScute`, dropping the brush loot and spending 16.
    pub shear: bool,
    /// `AbstractHorse.doPlayerRide`：调用方把这名玩家放到这只生物身上，再从玩家发
    /// `ENTITY_INTERACT`（`World::interact_mob` 这时不发，官方的 `ENTITY_MOUNT` 在它前面）。
    ///
    /// `AbstractHorse.doPlayerRide`: the caller puts this player on the mob and then emits
    /// `ENTITY_INTERACT` from the player (`World::interact_mob` leaves it out here, since
    /// vanilla's `ENTITY_MOUNT` precedes it).
    pub ride: bool,
    /// `ItemStack.hurtAndBreak(1, player, slot)`：调用方给手里的物品扣 1 点耐久（打火石点苦力怕）。
    ///
    /// `ItemStack.hurtAndBreak(1, player, slot)`: the caller spends one durability point on
    /// the held item (flint and steel on a creeper).
    pub damage_held: bool,
    /// `Bucketable.bucketMobPickup`：调用方把这只生物从世界里拿掉。
    ///
    /// `Bucketable.bucketMobPickup`: the caller discards the mob.
    pub discard: bool,
    /// `ItemUtils.createFilledResult` 的 `limitCreativeStackSize`。哞菇炖菜和鱼桶拾起传假：
    /// 创造模式也消耗手里的水桶。
    ///
    /// `limitCreativeStackSize` of `ItemUtils.createFilledResult`: false for mooshroom stew
    /// and for bucketing a fish, so creative mode consumes the bucket too.
    pub limit_creative: bool,
    /// `spawnAtLocation`：熊猫换手里那份竹子或剪下马具时丢下的物品。
    ///
    /// `spawnAtLocation`: a stack dropped on interaction (e.g. a panda swapping
    /// bamboo or shearing worn equipment off a mount).
    pub drop_stack: Option<ItemStack>,
    /// `spawnAtLocation` 的相对偏移（默认脚下；剪下装备用 `PASSENGER` 附着点均值）。
    ///
    /// Offset added to the mob's position for `drop_stack` (zero by default;
    /// sheared equipment uses the average `PASSENGER` attachment point).
    pub drop_offset: mc_bamboo_core::Vec3,
    /// `Mob.shearItem` / `SulfurCube.mobInteract`：剪刀剪下了 `drop_stack` 那件装备，
    /// 调用方给玩家触发 `PLAYER_SHEARED_EQUIPMENT`。
    ///
    /// `Mob.shearItem` / `SulfurCube.mobInteract`: shears took off the `drop_stack`
    /// equipment; the caller fires `PLAYER_SHEARED_EQUIPMENT` for the player.
    pub sheared_equipment: bool,
    /// `TamableAnimal.tame` / `AbstractHorse.tameWithName`：这次交互驯服了这只动物。
    /// 调用方按玩家进度触发器把事件发给这名玩家。
    ///
    /// `TamableAnimal.tame` / `AbstractHorse.tameWithName` succeeded during this
    /// interaction; the caller credits the player's advancement trigger.
    pub tamed: bool,
    /// `Bucketable.bucketMobPickup`：这次交互拿到了一只生物桶。
    ///
    /// `Bucketable.bucketMobPickup` handed back a full mob bucket.
    pub filled_bucket: bool,
    /// 交互里对自己造成的伤害（鹦鹉吃曲奇）：调用方在实体放回世界后按玩家攻击结算。
    ///
    /// Damage the interaction deals to the mob itself (a parrot eating a cookie): the
    /// caller resolves it as a player attack once the mob is back in the world.
    pub self_hurt: Option<f32>,
    /// `Allay.duplicateAllay()`：调用方在同一位置生成第二只悦灵。
    pub duplicate_allay: bool,
    /// `Level.broadcastEntityEvent`：调用方发出的实体事件编号。
    pub entity_event: Option<u8>,
    /// `Allay.mobInteract` 空手取回物品时把背包里剩下的全部扔出来。
    pub thrown_stacks: Vec<ItemStack>,
    /// `level.levelEvent(this, event, pos, data)`：调用方发世界事件包让客户端播粒子
    /// （铜傀儡打蜡 3003 / 去蜡 3004 / 刮锈 3005）。
    ///
    /// World events emitted by `levelEvent`: the caller sends the packet so clients
    /// play particles (copper golem waxing 3003 / unwaxing 3004 / scraping 3005).
    pub level_events: Vec<(i32, mc_bamboo_core::BlockPos, i32)>,
    /// 交互发出的游戏事件：`(事件, 来源是不是交互玩家)`；为假时来源是这只生物自身。
    ///
    /// Game events emitted by this interaction: `(event, source_is_player)`; when false
    /// the source entity is the mob itself.
    pub game_events: Vec<(crate::game_event::GameEvent, bool)>,
}

impl MobInteraction {
    /// `PASS`：什么都没发生。
    pub const fn pass() -> Self {
        Self {
            result: InteractionResult::Pass,
            shrink_held: false,
            shrink_even_creative: false,
            replacement: None,
            open_inventory: false,
            shear: false,
            ride: false,
            damage_held: false,
            discard: false,
            limit_creative: true,
            drop_stack: None,
            drop_offset: mc_bamboo_core::Vec3::new(0.0, 0.0, 0.0),
            sheared_equipment: false,
            tamed: false,
            filled_bucket: false,
            self_hurt: None,
            duplicate_allay: false,
            entity_event: None,
            thrown_stacks: Vec::new(),
            level_events: Vec::new(),
            game_events: Vec::new(),
        }
    }
}

/// 命名牌优先于拴绳和物种交互。盔甲架与假人不是 Mob，无需设置持久化。`veto` 是世界方块
/// 事件（Paper 的 `PlayerNameEntityEvent`）：拒绝时名字不改、命名牌不扣，按 `PASS` 接着走
/// 后面的交互。
///
/// Name tags precede leash and species interactions. Only mobs need persistence. `veto` is
/// the world block event: a refusal keeps the name and the tag and passes on to the later
/// interactions.
pub(crate) fn name_tag(
    mob: &mut Mob,
    req: &MobInteractRequest,
    veto: impl FnOnce(&mc_bamboo_nbt::Tag) -> bool,
) -> Option<MobInteraction> {
    if req.spectator || req.held.is_empty() {
        return None;
    }
    let name = crate::entity::hanging::stack_custom_name(&req.held)?;
    if veto(&name) {
        return None;
    }
    mob.custom_name = Some(name);
    if !matches!(mob.mob_type, MobType::ArmorStand | MobType::Mannequin) {
        mob.persistence_required = true;
    }
    mob.needs_sync = true;
    Some(MobInteraction {
        result: InteractionResult::Success,
        shrink_held: !req.creative,
        ..MobInteraction::pass()
    })
}

/// `Animal.isFood`：各种动物认的食物。
///
/// `Animal.isFood` per species.
pub(super) fn is_food(kind: MobType, item: i32) -> bool {
    match kind {
        MobType::Cow | MobType::Mooshroom => item_is_tagged(item, item_tags::COW_FOOD),
        MobType::Pig => item_is_tagged(item, mc_bamboo_data::tags::item_tags::PIG_FOOD),
        MobType::Sheep => sheep::is_food(item),
        MobType::Chicken => chicken::is_food(item),
        MobType::Llama | MobType::TraderLlama => {
            item_is_tagged(item, mc_bamboo_data::tags::item_tags::LLAMA_FOOD)
        }
        // `Camel.isFood` 认 `#camel_food`（仙人掌），不走马科的 `horse_food`。
        // `Camel.isFood` uses `#camel_food` (cactus), not the equine `horse_food`.
        MobType::Camel => item_is_tagged(item, item_tags::CAMEL_FOOD),
        MobType::CamelHusk => item_is_tagged(item, item_tags::CAMEL_HUSK_FOOD),
        kind if kind.is_equine() => {
            item_is_tagged(item, mc_bamboo_data::tags::item_tags::HORSE_FOOD)
        }
        MobType::Panda => super::panda::is_food(item),
        _ => kind.food_tag().is_some_and(|tag| item_is_tagged(item, tag)),
    }
}

/// `AbstractCow.mobInteract`：`BUCKET` + 成年 → 挤奶；狼走 `Wolf.mobInteract`；
/// 马科走 `equine::interact`；否则交给 `Animal.mobInteract`。`now` 是岛时钟
/// （狼要看还在不在生气），`thundering` 给熊猫的害怕判定用。
///
/// `AbstractCow.mobInteract`, `Wolf.mobInteract`, `equine::interact`, or
/// `Animal.mobInteract`. `now` is the island clock, read by the wolf's anger check;
/// `thundering` feeds the panda's scared check.
pub fn interact(
    me: &mut Entity,
    mob: &mut Mob,
    req: &MobInteractRequest,
    now: i64,
    thundering: bool,
    level_next_float: &mut dyn FnMut() -> f32,
) -> MobInteraction {
    // `ArmorStand.interact`：装备交互不走 `mobInteract`。
    // `ArmorStand.interact`: equipment interaction is not a `mobInteract`.
    if mob.mob_type == MobType::ArmorStand {
        return super::armor_stand::interact(me, mob, req);
    }
    // `Mob.interact` / `Entity.interact`：剪刀卸装备先于任何 `mobInteract`。
    // `Wolf.canShearEquipment` 只认主人，和猪剪鞍走同一个 `attemptToShearEquipment`。
    // `Mob.interact` runs `attemptToShearEquipment` before `mobInteract`; the wolf
    // override accepts only the owner, like the pig's saddle shearing.
    if mob.mob_type == MobType::Wolf
        && req.held.item == items::SHEARS
        && living::is_alive(me, mob)
        && me.passengers.is_empty()
        && !req.sneaking
        && mob.tame.is_owned_by(Some(req.player_uuid))
        && let Some(outcome) = super::equine::interact::attempt_to_shear_equipment(me, mob, req)
    {
        return outcome;
    }
    // `ZombieVillager.mobInteract` 不是 `Animal`：金苹果 + 虚弱才转化。
    // `ZombieVillager.mobInteract` is not `Animal`: golden apple + weakness cures.
    if mob.mob_type == MobType::ZombieVillager
        && let Some(outcome) =
            super::zombie_villager::interact(mob, req, req.difficulty, &mut me.random)
    {
        return outcome;
    }
    // `SkeletonHorse.mobInteract`：没驯服时连父类都不走。
    // `SkeletonHorse.mobInteract`: untamed skeleton horses return PASS.
    if mob.mob_type == MobType::SkeletonHorse
        && !mob.equine.as_ref().is_some_and(|state| state.tame)
    {
        return MobInteraction::pass();
    }
    if mob.mob_type == MobType::Panda
        && let Some(outcome) =
            super::panda::interact(me, mob, req, super::panda::is_scared(mob, thundering))
    {
        return outcome;
    }
    // `AbstractFish.mobInteract`：先试 `Bucketable.bucketMobPickup`，成功就换桶并丢弃
    // 这只生物；失败才走 `super.mobInteract`（对鱼是 `PASS`）。
    // `AbstractFish.mobInteract`: try `Bucketable.bucketMobPickup` first, then fall
    // back to `super.mobInteract` (which is `PASS` for fish).
    if req.held.item == items::WATER_BUCKET
        && let Some(outcome) = super::bucketable::pickup(me, mob, req.held.item)
    {
        return outcome;
    }
    if mob.mob_type == MobType::Tadpole {
        // 蝌蚪不是 `Animal`：自己的两支都不中就是 `Mob.mobInteract` 的 `PASS`。
        // Tadpoles are not `Animal`s: when neither of their own branches applies the
        // result is the `PASS` of `Mob.mobInteract`.
        return super::tadpole::interact(me, mob, req).unwrap_or_else(MobInteraction::pass);
    }
    if mob.mob_type == super::MobType::Wolf {
        return super::wolf::interact(me, mob, req, now, level_next_float);
    }
    if mob.mob_type == MobType::Cat {
        return super::cat::interact(me, mob, req, level_next_float);
    }
    if mob.mob_type == MobType::Parrot {
        return super::parrot::interact(me, mob, req, level_next_float);
    }
    if mob.mob_type == MobType::Allay
        && let Some(outcome) = super::allay::interact(me, mob, req)
    {
        return outcome;
    }
    // `Piglin.mobInteract`：拿金锭换东西；不收就是 `PASS`。
    // `Piglin.mobInteract`: barter with a gold ingot; otherwise `PASS`.
    if super::piglin::is_piglin(mob.mob_type) {
        return super::piglin_ai::interact(me, mob, req).unwrap_or_else(MobInteraction::pass);
    }
    if mob.mob_type == MobType::Armadillo
        && let Some(outcome) = super::armadillo::interact(me, mob, req)
    {
        return outcome;
    }
    if mob.mob_type == MobType::Goat
        && let Some(outcome) = super::goat::interact(mob, req)
    {
        return outcome;
    }
    // `SulfurCube.mobInteract`：幼年喂食、点燃、剪切和吞方块四支；桶装在
    // `bucketable` 那一层单独处理，这里不重复。
    if mob.mob_type == MobType::SulfurCube
        && let Some(outcome) = super::sulfur_cube::interact(me, mob, req)
    {
        return outcome;
    }
    if mob.mob_type.is_equine() {
        return super::equine::interact(me, mob, req, level_next_float);
    }
    if super::nautilus::is_nautilus(mob.mob_type) {
        return super::nautilus::interact(me, mob, req, level_next_float);
    }
    // `Dolphin.mobInteract`：手里是 `#fishes` 时放吃鱼声，幼崽加速长大、成年记下
    // `gotFish`，并消费一个鱼。这是它自己的 `mobInteract`，不走 `Animal.mobInteract`。
    // `Dolphin.mobInteract`: a `#fishes` item plays the eat sound, ages a baby up or
    // sets `gotFish`, and consumes one fish. This is its own `mobInteract`, not
    // `Animal.mobInteract`.
    if mob.mob_type == MobType::Dolphin
        && !req.held.is_empty()
        && item_is_tagged(req.held.item, mc_bamboo_data::tags::item_tags::FISHES)
    {
        living::play_sound(me, mob, "minecraft:entity.dolphin.eat", 1.0, 1.0);
        super::dolphin::feed(me, mob);
        return MobInteraction {
            result: InteractionResult::Success,
            shrink_held: !req.creative,
            replacement: None,
            ..MobInteraction::pass()
        };
    }
    if mob.mob_type == MobType::Mooshroom
        && let Some(outcome) = mooshroom::interact(me, mob, req)
    {
        return outcome;
    }
    if mob.mob_type == MobType::Ocelot
        && let Some(outcome) = super::ocelot::interact(me, mob, req)
    {
        return outcome;
    }
    if matches!(mob.mob_type, MobType::Cow | MobType::Mooshroom)
        && req.held.item == items::BUCKET
        && !mob.is_baby()
    {
        // `Player.playSound(COW_MILK, 1, 1)`：音源是玩家，位置取交互发生处。
        mob.events.push(MobEvent::MilkSound {
            position: req.position,
        });
        return MobInteraction {
            result: InteractionResult::Success,
            shrink_held: !req.creative,
            replacement: Some(ItemStack::new(items::MILK_BUCKET, 1)),
            ..MobInteraction::pass()
        };
    }
    if mob.mob_type == MobType::Creeper {
        return super::creeper::interact(me, mob, req);
    }
    if mob.mob_type == MobType::IronGolem {
        return super::iron_golem::interact(me, mob, req);
    }
    if mob.mob_type == MobType::SnowGolem {
        return super::snow_golem::interact(mob, req);
    }
    if mob.mob_type == MobType::CopperGolem {
        return super::copper_golem::interact(me, mob, req);
    }
    if mob.mob_type == MobType::Sniffer {
        // `Sniffer.mobInteract`：先走 `Animal.mobInteract`，吃的是 `#sniffer_food` 且
        // 真的消费了，就再放一次吃食声。
        // `Sniffer.mobInteract`: the `Animal.mobInteract` path first, then a second
        // eating sound when the food is `#sniffer_food` and was actually consumed.
        let is_food = !req.held.is_empty() && is_food(mob.mob_type, req.held.item);
        let outcome = animal_interact(me, mob, req, level_next_float);
        if outcome.result.consumes_action() && is_food {
            sniffer_eat_sound(me, mob, level_next_float);
        }
        return outcome;
    }
    if mob.mob_type == MobType::HappyGhast {
        return super::happy_ghast::interact(me, mob, req, level_next_float);
    }
    animal_interact(me, mob, req, level_next_float)
}

/// `Entity.interact` 的拴绳分支，在 `mobInteract` 之前跑。返回 `Some` 表示这次交互
/// 被拴绳处理掉了，调用方直接用它落地（不再走喂食 / 挤奶那些分支）。
///
/// The leash branches of `Entity.interact`, before `mobInteract`. `Some` means the
/// interaction was handled here and the caller applies it directly.
pub fn leash_interact(
    world: &mut World,
    me: &mut Entity,
    mob: &mut dyn super::leash::Leashable,
    req: &MobInteractRequest,
) -> Option<MobInteraction> {
    let now = world.game_time();
    let alive = !me.removed && mob.mob().is_none_or(|m| m.health > 0.0);
    let hostile = mob.mob().is_some_and(|m| m.mob_type.sound_is_hostile());
    // 分支 1：潜行 + 可拴 + 活着 + 非幼崽 → 把玩家牵着的生物转到自己身上。
    if req.sneaking
        && mob.mob().is_none_or(|m| {
            super::leash::can_be_leashed(
                m,
                crate::entity::boat::is_mob_controlled(
                    world.level().entities_table(),
                    &me.passengers,
                ),
                now,
            )
        })
        && alive
        && mob.mob().is_none_or(|m| !m.is_baby())
    {
        let own_uuid = me.uuid;
        // `leashableInArea(this, l -> l.getLeashHolder() == player)`：以自己碰撞盒的中心为中心。
        // Centred on the middle of this entity's box.
        let transfers = super::leash::leashed_in_area(
            world.level(),
            me.bounding_box().center(),
            req.player_uid,
        );
        let mut tied = false;
        let mut refused = false;
        for uid in transfers {
            if world.watches(crate::block_hooks::LEASH)
                && crate::entity::leash_knot::can_attach_to(
                    world,
                    uid,
                    me.position,
                    me.dimensions.1,
                )
                && world.vetoes_leash(req.player_uid, uid, me.id, me.position, true)
            {
                refused = true;
                continue;
            }
            let controlled = super::leash::has_mob_rider(world.level(), uid);
            let mut attached = false;
            world.with_entity_mut(uid, &mut |other| {
                let position = other.position;
                let height = other.dimensions.1;
                other.with_leashable(|_, other_mob| {
                    let can = super::leash::can_have_a_leash_attached_to(
                        other_mob,
                        controlled,
                        position,
                        height,
                        me.position,
                        me.dimensions.1,
                        now,
                    );
                    if can {
                        super::leash::set_leashed_to(
                            other_mob,
                            me.id,
                            super::leash::LeashDelayed::Entity(own_uuid),
                        );
                        attached = true;
                    }
                });
            });
            tied |= attached;
        }
        if tied {
            // `level.gameEvent(ENTITY_ACTION, blockPosition(), Context.of(player))`：在自己
            // 所在那一格的中心，先于放音。
            // At the centre of this entity's block, before the sound.
            let block = me.block_position();
            leash_game_event(
                world,
                crate::game_event::GameEvent::EntityAction,
                Vec3::new(
                    f64::from(block.x) + 0.5,
                    f64::from(block.y) + 0.5,
                    f64::from(block.z) + 0.5,
                ),
                req,
            );
            mob.events().push(MobEvent::Sound {
                sound: "minecraft:item.lead.tied",
                volume: 1.0,
                pitch: 1.0,
                position: me.position,
                hostile,
                seed: None,
            });
            return Some(MobInteraction {
                result: InteractionResult::SuccessServer,
                ..MobInteraction::pass()
            });
        }
        if refused {
            return Some(MobInteraction::pass());
        }
    }
    // 分支 2：剪刀 → 剪断自己牵着的和牵着自己的所有拴绳。
    if req.held.item == items::SHEARS {
        match shear_off_all(world, me, mob, Some(req)) {
            Some(true) => {
                return Some(MobInteraction {
                    result: InteractionResult::Success,
                    damage_held: true,
                    ..MobInteraction::pass()
                });
            }
            None => return Some(MobInteraction::pass()),
            Some(false) => {}
        }
    }
    // `Mob.attemptToShearEquipment`：可剪下的 BODY 装备（挽具）。官方在
    // `Entity.interact` 的拴绳剪断之后、`mobInteract` 之前处理。
    // `Mob.attemptToShearEquipment`: a shearable BODY item (harness). Vanilla
    // handles it after the leash shear and before `mobInteract`.
    if req.held.item == items::SHEARS
        && !req.sneaking
        && let Some(m) = mob.mob_mut()
        && m.mob_type == MobType::HappyGhast
        && let Some(outcome) = super::happy_ghast::shear_harness(me, m, req)
    {
        // `Mob.shearItem`：`setItemSlot(EMPTY)` 里 `onEquipItem` 在不是首刻时让自己发
        // `UNEQUIP`，随后 `gameEvent(SHEAR, player)`，都在自己的位置。
        // `Mob.shearItem`: `setItemSlot(EMPTY)` runs `onEquipItem`, which emits `UNEQUIP` from
        // this mob unless it is the first tick, then `gameEvent(SHEAR, player)`, both at
        // this mob.
        if !me.first_tick {
            world.game_event(
                crate::game_event::GameEvent::Unequip,
                me.position,
                crate::game_event::dispatch::EventContext {
                    source_entity: Some(me.id),
                    ..Default::default()
                },
            );
        }
        leash_game_event(world, crate::game_event::GameEvent::Shear, me.position, req);
        return Some(outcome);
    }
    if !alive {
        return None;
    }
    // 分支 4a：已经拴在自己身上 → 解开。创造模式 `removeLeash()`，生存 `dropLeash()`。
    if super::leash::leash_holder(mob) == Some(req.player_uid) {
        if world.vetoes_leash(req.player_uid, me.id, req.player_uid, me.position, false) {
            return Some(MobInteraction::pass());
        }
        if req.creative {
            super::leash::remove_leash(mob);
        } else {
            super::leash::drop_leash_world(world, me, mob);
        }
        // `gameEvent(ENTITY_INTERACT, player)`：在自己的位置，先于放音。
        // At this entity's position, before the sound.
        leash_game_event(
            world,
            crate::game_event::GameEvent::EntityInteract,
            me.position,
            req,
        );
        mob.events().push(MobEvent::Sound {
            sound: "minecraft:item.lead.untied",
            volume: 1.0,
            pitch: 1.0,
            position: me.position,
            hostile,
            seed: None,
        });
        return Some(MobInteraction {
            result: InteractionResult::Success,
            ..MobInteraction::pass()
        });
    }
    // 分支 4b：拿拴绳 → 拴到玩家。
    if req.held.item == items::LEAD && !leash_holder_is_player(world, mob) {
        if !super::leash::can_have_a_leash_attached_to(
            mob,
            crate::entity::boat::is_mob_controlled(world.level().entities_table(), &me.passengers),
            me.position,
            me.dimensions.1,
            req.position,
            req.player_height,
            now,
        ) {
            return None;
        }
        if world.vetoes_leash(req.player_uid, me.id, req.player_uid, me.position, true) {
            return Some(MobInteraction::pass());
        }
        if super::leash::is_leashed(mob) {
            // 官方 `setLeashedTo` 前对旧绳子调 `dropLeash()`：掉一根拴绳、通知旧 holder。
            super::leash::drop_leash_world(world, me, mob);
        }
        super::leash::set_leashed_to(
            mob,
            req.player_uid,
            super::leash::LeashDelayed::Entity(req.player_uuid),
        );
        mob.events().push(MobEvent::Sound {
            sound: "minecraft:item.lead.tied",
            volume: 1.0,
            pitch: 1.0,
            position: me.position,
            hostile,
            seed: None,
        });
        return Some(MobInteraction {
            result: InteractionResult::SuccessServer,
            shrink_held: !req.creative,
            ..MobInteraction::pass()
        });
    }
    None
}

/// 拴绳分支里以交互玩家为源的游戏事件（`GameEvent.Context.of(player)`）。
///
/// A leash-branch game event sourced by the interacting player.
fn leash_game_event(
    world: &mut World,
    event: crate::game_event::GameEvent,
    at: Vec3,
    req: &MobInteractRequest,
) {
    world.game_event(
        event,
        at,
        crate::game_event::dispatch::EventContext {
            sneaking: req.sneaking,
            spectator: req.spectator,
            source_player: Some(req.player_uid),
            source_entity: Some(req.player_uid),
            ..Default::default()
        },
    );
}

/// 牵引者是不是玩家。
fn leash_holder_is_player(world: &World, mob: &dyn super::leash::Leashable) -> bool {
    let Some(holder) = super::leash::leash_holder(mob) else {
        return false;
    };
    world.player_views().iter().any(|view| view.uid == holder)
}

/// `shearOffAllLeashConnections` → `dropAllLeashConnections(player)`。
pub(crate) fn shear_off_all(
    world: &mut World,
    me: &mut Entity,
    mob: &mut dyn super::leash::Leashable,
    req: Option<&MobInteractRequest>,
) -> Option<bool> {
    // None 表示全被拒绝，不能再走空手解绳。 / A full veto must not fall through to untying.
    let mut refused = false;
    let others = world.nearby_leashed_to(me);
    let mut drops = Vec::new();
    if let Some(holder) = super::leash::leash_holder(mob) {
        if req.is_some_and(|r| world.vetoes_leash(r.player_uid, me.id, holder, me.position, false))
        {
            refused = true;
        } else if let Some(drop) = super::leash::begin_drop_leash(me, mob) {
            drops.push(drop);
        }
    }
    for uid in others {
        if req.is_some_and(|r| world.vetoes_leash(r.player_uid, uid, me.id, me.position, false)) {
            refused = true;
            continue;
        }
        let mut drop = None;
        world.with_entity_mut(uid, &mut |other| {
            other.with_leashable(|other_me, other_mob| {
                drop = super::leash::begin_drop_leash(other_me, other_mob);
            });
        });
        if let Some(drop) = drop {
            drops.push(drop);
        }
    }
    let dropped = !drops.is_empty();
    if dropped {
        // 官方顺序：每根绳子 `dropLeash()` → `gameEvent(SHEAR, player)` → 剪刀音。
        for drop in drops {
            if drop.leashee == me.id {
                super::leash::finish_detached_leash(world, drop, me, mob);
            } else {
                super::leash::finish_drop_leash(world, drop);
            }
        }
        crate::entity::leash_knot::shear_game_event(
            world,
            me.position,
            req.map(|r| r.player_uid),
            req.is_some_and(|r| r.sneaking),
        );
        if req.is_none() {
            use mc_bamboo_data::sounds;
            let source = match mob.mob() {
                Some(mob) if mob.mob_type.sound_is_hostile() => sounds::HOSTILE,
                _ => sounds::NEUTRAL,
            };
            let pos = mc_bamboo_core::BlockPos::containing(me.position);
            world.play_sound(
                crate::world::block_center_public(pos),
                sounds::sound_event("minecraft:item.shears.snip"),
                source,
                1.0,
                1.0,
                false,
            );
            return Some(true);
        }
        // `shearOffAllLeashConnections`：`ServerLevel.playSound(null, blockPosition,
        // SHEARS_SNIP, player.getSoundSource())`。Bamboo 的音源按玩家的处理，这里记实体事件。
        mob.events().push(MobEvent::Sound {
            sound: "minecraft:item.shears.snip",
            volume: 1.0,
            pitch: 1.0,
            position: me.position,
            hostile: false,
            seed: None,
        });
    }
    (dropped || !refused).then_some(dropped)
}

/// `AgeableMob.mobInteract` 的金蒲公英一支（`canUseGoldenDandelion` + `setAgeLocked`）：只看
/// 这只手的物品；切换年龄锁，年龄恢复到该物种的幼年起点（`getBabyStartAge`，嗅探兽
/// -48000），锁住时标持久化，在自己那一格放 `USE` / `UNUSE`。蝌蚪不是 `AgeableMob`，但
/// `Tadpole.mobInteract` 调的是同一对静态方法（幼年恒真，年龄归零）。
///
/// The golden dandelion branch of `AgeableMob.mobInteract` (`canUseGoldenDandelion` +
/// `setAgeLocked`): only this hand's item counts; toggle the age lock and reset the age to the
/// species' starting baby age (`getBabyStartAge`, -48000 for sniffers), mark the mob persistent
/// once locked and play `USE` / `UNUSE` at its block. Tadpoles are no `AgeableMob`, but
/// `Tadpole.mobInteract` calls the same static pair (always a baby, age back to 0).
pub(super) fn golden_dandelion(
    me: &mut Entity,
    mob: &mut Mob,
    req: &MobInteractRequest,
) -> Option<MobInteraction> {
    // 僵尸一类的幼年标志不是年龄，它们也不是 `AgeableMob`。
    // The zombie kinds' baby flag is no age, and they are no `AgeableMob`.
    if req.held.item == items::GOLDEN_DANDELION
        && ((mob.mob_type.is_ageable() && mob.is_baby()) || mob.mob_type == MobType::Tadpole)
        && mob.age_lock_particle_timer == 0
        && !mob.mob_type.in_entity_tag("minecraft:cannot_be_age_locked")
    {
        mob.age_locked = !mob.age_locked;
        if mob.mob_type == MobType::Tadpole {
            mob.tadpole_age = 0;
        } else {
            living::set_age(me, mob, mob.baby_start_age());
        }
        mob.age_lock_particle_timer = 40;
        if mob.age_locked {
            mob.persistence_required = true;
        }
        let here = me.block_position();
        mob.events.push(MobEvent::PlayerSound {
            sound: if mob.age_locked {
                "minecraft:item.golden_dandelion.use"
            } else {
                "minecraft:item.golden_dandelion.unuse"
            },
            position: Vec3::new(
                f64::from(here.x) + 0.5,
                f64::from(here.y) + 0.5,
                f64::from(here.z) + 0.5,
            ),
        });
        return Some(MobInteraction {
            result: InteractionResult::Success,
            shrink_held: !req.creative,
            ..MobInteraction::pass()
        });
    }
    None
}

#[inline]
pub(super) fn refuses_love(me: &Entity, mob: &Mob, req: &MobInteractRequest) -> bool {
    use crate::entity::hooks::{self, EntityEvent, Subject};
    hooks::active(hooks::LOVE)
        && hooks::detached(
            Subject::of(me, mob.mob_type.entity_type()),
            EntityEvent::Love(req.player_uid),
        )
}

/// `Animal.mobInteract`：吃的能让成年动物发情、让幼崽长大。
///
/// `Animal.mobInteract`: food puts adults in love or ages babies up.
pub(super) fn animal_interact(
    me: &mut Entity,
    mob: &mut Mob,
    req: &MobInteractRequest,
    level_next_float: &mut dyn FnMut() -> f32,
) -> MobInteraction {
    if mob.mob_type == MobType::Sheep
        && let Some(outcome) = sheep::interact_shears(mob, req)
    {
        return outcome;
    }
    if mob.mob_type == MobType::Bogged {
        return super::bogged::interact(mob, req);
    }
    let food = !req.held.is_empty() && is_food(mob.mob_type, req.held.item);
    if !food {
        let outcome = match mob.mob_type {
            // `Strider.mobInteract` 和 `Pig.mobInteract` 的非食物分支一模一样：骑上去，
            // 否则装鞍。
            // `Strider.mobInteract`'s non-food branch matches `Pig.mobInteract`: mount,
            // otherwise saddle.
            MobType::Pig | MobType::Strider => pig::interact_not_food(me, mob, req),
            MobType::Sheep => sheep::interact_dye(me, mob, req),
            _ => MobInteraction::pass(),
        };
        if outcome.result != InteractionResult::Pass {
            return outcome;
        }
        // 不是食物时 `Animal.mobInteract` 交给 `AgeableMob.mobInteract`：金蒲公英锁年龄。
        // 鞍和染料要的是别的物品，和它互斥，放在它们后面判也一样。
        // With no food `Animal.mobInteract` defers to `AgeableMob.mobInteract`: the golden
        // dandelion age lock. Saddles and dyes need other items, so checking it after them is
        // the same.
        return ageable_interact(me, mob, req).unwrap_or(outcome);
    }
    let age = mob.age;
    // `Turtle.canFallInLove`：身上有蛋时不进求爱；
    // `HappyGhast.canFallInLove()` 恒假（成年不繁殖也不求爱）。
    // `Turtle.canFallInLove`: no love while carrying an egg;
    // `HappyGhast.canFallInLove()` is always false (adults never breed).
    // `Hoglin.canFallInLove`：被驱避物安抚（`PACIFIED`）时不求爱。
    // `Hoglin.canFallInLove`: no love while pacified by a repellent (`PACIFIED`).
    let can_fall_in_love = mob.mob_type != MobType::HappyGhast
        && (mob.mob_type != MobType::Turtle || !mob.turtle.has_egg)
        && !super::hoglin::is_pacified(mob);
    // `Hoglin.mobInteract`：父类的结果消耗了动作就 `setPersistenceRequired`。
    // `Hoglin.mobInteract`: `setPersistenceRequired` whenever the superclass consumed it.
    if mob.mob_type == MobType::Hoglin
        && ((age == 0 && mob.in_love <= 0 && can_fall_in_love) || mob.can_age_up())
    {
        mob.persistence_required = true;
    }
    // `Axolotl.usePlayerItem`：热带鱼桶喂完换成水桶（创造模式手里不变）。
    // `Axolotl.usePlayerItem`: the tropical fish bucket turns into a water bucket
    // (creative keeps the bucket).
    let (shrink_held, replacement) =
        if mob.mob_type == MobType::Axolotl && req.held.item == items::TROPICAL_FISH_BUCKET {
            (false, Some(ItemStack::new(items::WATER_BUCKET, 1)))
        } else {
            (!req.creative, None)
        };
    if age == 0 && mob.in_love <= 0 && can_fall_in_love {
        if refuses_love(me, mob, req) {
            return MobInteraction::pass();
        }
        // `Animal.setInLove(player)`：600 刻求爱、记住玩家 UUID、发爱心事件 18。
        mob.in_love = 600;
        mob.love_cause = Some(req.player_uuid);
        mob.events.push(MobEvent::Hearts);
        play_eating_sound(me, mob, level_next_float);
        return MobInteraction {
            result: InteractionResult::SuccessServer,
            shrink_held,
            replacement,
            ..MobInteraction::pass()
        };
    }
    if mob.can_age_up() {
        // `getSpeedUpSecondsWhenFeeding(-age)`：int 除法先算，再乘 0.1F 截成 int。
        let seconds = (((-age) / 20) as f32 * 0.1_f32) as i32;
        age_up(me, mob, seconds, true);
        play_eating_sound(me, mob, level_next_float);
        return MobInteraction {
            result: InteractionResult::Success,
            shrink_held,
            replacement,
            ..MobInteraction::pass()
        };
    }
    // 官方只有客户端这一支返回 `CONSUME`；服务端落到 `AgeableMob.mobInteract`，手里是食物，
    // 金蒲公英那一支不中，`PASS`。
    // Only the client side returns `CONSUME` here; the server falls through to
    // `AgeableMob.mobInteract`, whose golden dandelion branch misses food, so `PASS`.
    MobInteraction::pass()
}

/// `AgeableMob.mobInteract`：金蒲公英锁年龄，不中就是 `Mob.mobInteract` 的 `PASS`（这里给
/// `None`）。疣猪兽的 `mobInteract` 在父类消耗了动作时一律 `setPersistenceRequired`，解锁也算。
/// 直接继承它的鱿鱼、海豚、硫磺方块怪幼年和流浪商人幼年也从这里进来。
///
/// `AgeableMob.mobInteract`: the golden dandelion age lock, otherwise the `PASS` of
/// `Mob.mobInteract` (`None` here). `Hoglin.mobInteract` calls `setPersistenceRequired` whenever
/// the superclass consumed the action, unlocking included. Squids, dolphins, baby sulfur cubes
/// and baby wandering traders, which inherit it directly, come in here too.
pub(super) fn ageable_interact(
    me: &mut Entity,
    mob: &mut Mob,
    req: &MobInteractRequest,
) -> Option<MobInteraction> {
    let outcome = golden_dandelion(me, mob, req)?;
    if mob.mob_type == MobType::Hoglin {
        mob.persistence_required = true;
    }
    Some(outcome)
}

/// `Animal.playEatingSound`：缺省不出声，猪、犰狳、青蛙和鹦鹉螺等各有自己的。
/// `level_next_float` 给嗅探兽取音高（`Mth.randomBetween(level.random, 0.8, 1.2)`）。
///
/// `Animal.playEatingSound`: silent by default; pigs, armadillos, frogs, nautiluses and a
/// few others have their own.
/// `level_next_float` feeds the sniffer's pitch (`Mth.randomBetween(level.random, 0.8, 1.2)`).
fn play_eating_sound(me: &mut Entity, mob: &mut Mob, level_next_float: &mut dyn FnMut() -> f32) {
    match mob.mob_type {
        MobType::Pig => pig::play_eating_sound(me, mob),
        MobType::Cat => super::cat::play_eating_sound(me, mob),
        MobType::Armadillo => living::make_sound(me, mob, "minecraft:entity.armadillo.eat"),
        MobType::Fox => living::play_sound(me, mob, "minecraft:entity.fox.eat", 1.0, 1.0),
        // `Nautilus.playEatingSound` / `ZombieNautilus.playEatingSound`：`makeSound`（幼年鹦鹉螺
        // 是 `BABY_NAUTILUS_EAT`），音高取实体自己的随机源。
        // `Nautilus.playEatingSound` / `ZombieNautilus.playEatingSound`: `makeSound`
        // (`BABY_NAUTILUS_EAT` for a baby nautilus), pitch from the entity random.
        MobType::Nautilus | MobType::ZombieNautilus => {
            let sound = super::nautilus::voice(
                mob.mob_type,
                mob.is_baby(),
                false,
                super::nautilus::Voice::Eat,
            );
            living::make_sound(me, mob, sound);
        }
        // `Frog.playEatingSound`：`level.playSound(null, this, FROG_EAT, NEUTRAL, 2.0F, 1.0F)`，
        // 不看 `isSilent`、不取音高。
        // `Frog.playEatingSound`: `level.playSound(null, this, FROG_EAT, NEUTRAL, 2.0F,
        // 1.0F)`, ignoring `isSilent` and drawing no pitch.
        MobType::Frog => living::entity_sound(
            me,
            mob,
            "minecraft:entity.frog.eat",
            mc_bamboo_data::sounds::NEUTRAL,
            2.0,
            1.0,
            None,
        ),
        // `Sniffer.playEatingSound`：`level.playSound(null, this, SNIFFER_EAT, NEUTRAL,
        // 1.0F, randomBetween(level.random, 0.8, 1.2))`。
        MobType::Sniffer => sniffer_eat_sound(me, mob, level_next_float),
        // `Strider.mobInteract`：`Animal.mobInteract` 消耗了动作、手里是食物且不静音时，
        // `level.playSound(null, x, y, z, STRIDER_EAT, 音源, 1.0F, 1 + (r1 - r2) * 0.2F)`，
        // 音高取实体自己的随机源。紧跟在求爱 / 长大之后，和这里的位置一致。
        // `Strider.mobInteract`: once `Animal.mobInteract` consumed the action with food in
        // hand and the strider is not silent, play `STRIDER_EAT` at volume 1 with pitch
        // `1 + (r1 - r2) * 0.2F` from the entity random, right after love / ageing up.
        MobType::Strider if !mob.silent => {
            let first = me.random.next_float();
            let second = me.random.next_float();
            mob.events.push(MobEvent::Sound {
                sound: "minecraft:entity.strider.eat",
                volume: 1.0,
                pitch: 1.0 + (first - second) * 0.2,
                position: me.position,
                hostile: false,
                seed: None,
            });
        }
        _ => {}
    }
}

/// `Sniffer.playEatingSound`：音高 `0.8 + level.random.nextFloat() * 0.4`。
///
/// `Sniffer.playEatingSound`: pitch `0.8 + level.random.nextFloat() * 0.4`.
fn sniffer_eat_sound(me: &mut Entity, mob: &mut Mob, level_next_float: &mut dyn FnMut() -> f32) {
    let pitch = 0.8 + level_next_float() * 0.4;
    living::entity_sound(
        me,
        mob,
        "minecraft:entity.sniffer.eat",
        mc_bamboo_data::sounds::NEUTRAL,
        1.0,
        pitch,
        None,
    );
}

pub(super) fn shear_sound(
    world: &mut World,
    mob: &mut Mob,
    entity: &Entity,
    sound: &'static str,
    dispenser: bool,
) {
    use mc_bamboo_data::sounds;
    let source = if dispenser {
        sounds::BLOCKS
    } else {
        sounds::PLAYERS
    };
    let event = crate::level::EntitySound::on(entity, sounds::sound_event(sound), source);
    if dispenser {
        world.push_effect(crate::Effect::EntitySound(event));
    } else {
        mob.events.push(MobEvent::EntitySound(event));
    }
}

/// `Shearable.shear` 的落地：按种类分给羊或哞菇。
///
/// Applies `Shearable.shear` for the sheep or the mooshroom.
pub(crate) fn apply_shear(
    world: &mut crate::world::World,
    entity: &mut Entity,
    dispenser: bool,
    tool: &ItemStack,
    drops: Option<Vec<ItemStack>>,
) {
    match entity.kind.mob().map(|mob| mob.mob_type) {
        Some(MobType::Sheep) => sheep::apply_shear(world, entity, dispenser, tool, drops),
        Some(MobType::Mooshroom) => mooshroom::apply_shear(world, entity, dispenser, tool, drops),
        Some(MobType::Bogged) => super::bogged::apply_shear(world, entity, dispenser, tool, drops),
        Some(MobType::SnowGolem) => {
            super::snow_golem::apply_shear(world, entity, dispenser, tool, drops);
        }
        // 玩家剪的那一支在 `copper_golem::interact` 里做完，这里只有发射器。
        // The player's branch already ran in `copper_golem::interact`; only dispensers land here.
        Some(MobType::CopperGolem) if dispenser => {
            super::copper_golem::dispense_shear(world, entity, drops);
        }
        // 玩家剪的那一支已经在 `sulfur_cube::interact` 里做完，这里只有发射器。
        // The player's branch already ran in `sulfur_cube::interact`; only dispensers land here.
        Some(MobType::SulfurCube) if dispenser => {
            let Some((old, event, offset)) = entity.with_mob(|me, mob| {
                let (old, event) = super::sulfur_cube::shear(me, mob);
                (old, event, super::sulfur_cube::passenger_offset(mob))
            }) else {
                return;
            };
            if let Some(event) = event {
                world.game_event_with_entity(event, entity.position, Some(entity.id), None);
            }
            // 剪毛事件给了掉落时按它掉（可能清空或换掉），否则掉原来的身体装备。
            // The shear event's drops, possibly cleared or replaced, else the old body item.
            for stack in drops.unwrap_or_else(|| vec![old]) {
                world.drop_from_entity(entity, entity.position.add(offset), stack);
            }
        }
        _ => {}
    }
}

/// `Shearable.readyForShearing` 加活着：发射器和玩家剪之前都看它。
/// `Shearable.readyForShearing` plus alive, checked before dispensers and players shear.
pub(crate) fn ready_for_shearing(mob: &super::Mob) -> bool {
    !mob.is_dead_or_dying()
        && match mob.mob_type {
            MobType::Sheep => !mob.is_baby() && !sheep::is_sheared(mob),
            MobType::Mooshroom => !mob.is_baby(),
            MobType::Bogged => !mob.bogged_sheared,
            MobType::SnowGolem => mob.snow_golem.has_pumpkin(),
            MobType::CopperGolem => super::copper_golem::ready_for_shearing(mob),
            // `SulfurCube.readyForShearing` 只看 BODY 有没有东西。
            // `SulfurCube.readyForShearing` only checks BODY.
            MobType::SulfurCube => super::sulfur_cube::has_body_item(mob),
            _ => false,
        }
}

/// 剪毛事件要用的掉落：按种类求剪毛战利品表（各表走自己的随机序列，提前求不影响世界随机源），
/// 硫磺方块怪是身上的装备。只在有人监听时调用。
///
/// The drops a shear event offers: the shearing loot table by kind (each has its own random
/// sequence, so rolling early leaves the level random alone), or a sulfur cube's body item.
/// Called only when someone listens.
pub(crate) fn shear_drops(
    world: &mut crate::world::World,
    me: &Entity,
    mob: &super::Mob,
    tool: &ItemStack,
) -> Vec<ItemStack> {
    let table = match mob.mob_type {
        MobType::Sheep => "minecraft:shearing/sheep",
        MobType::Mooshroom => "minecraft:shearing/mooshroom",
        MobType::Bogged => "minecraft:shearing/bogged",
        MobType::SnowGolem => "minecraft:shearing/snow_golem",
        MobType::SulfurCube => {
            return vec![
                mob.equipment
                    .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Body)
                    .clone(),
            ];
        }
        // 铜傀儡剪下来的是头上的天线。 / A copper golem drops its antenna.
        MobType::CopperGolem => {
            return vec![
                mob.equipment
                    .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Saddle)
                    .clone(),
            ];
        }
        _ => return Vec::new(),
    };
    let request = super::EntityLootRequest::new(table, me, mob, Some(tool.clone()));
    world.entity_loot_drops(request)
}

/// `AgeableMob.ageUp(int, boolean)`：跨过 0 时换尺寸，forcedAge 和粒子计时一起推进。
pub fn age_up(me: &mut Entity, mob: &mut Mob, seconds: i32, force: bool) {
    let before = mob.age;
    let grown = (before + seconds * 20).min(0);
    let delta = grown - before;
    living::set_age(me, mob, grown);
    if force {
        mob.forced_age += delta;
        if mob.forced_age_timer == 0 {
            mob.forced_age_timer = 40;
        }
    }
    if mob.age == 0 {
        living::set_age(me, mob, mob.forced_age);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_sound(
        mob: &mut Mob,
        name: &str,
        category: mc_bamboo_data::SoundSource,
        loudness: f32,
        exclude: Option<i32>,
    ) {
        let sounds: Vec<_> = mob
            .events
            .drain(..)
            .filter_map(|event| match event {
                MobEvent::EntitySound(sound) => Some((
                    mc_bamboo_data::sounds::SOUND_EVENTS[sound.sound as usize].name,
                    sound.source,
                    sound.volume,
                    sound.except,
                )),
                MobEvent::Sound { sound, .. } | MobEvent::PlayerSound { sound, .. } => {
                    panic!("unexpected positional sound {sound}")
                }
                _ => None,
            })
            .collect();
        assert_eq!(sounds, [(name, category, loudness, exclude)]);
    }

    #[test]
    fn attached_interaction_sounds_exclude_only_dye_and_allay_initiators() {
        use crate::entity::mob::copper_golem::{IGNORE_WEATHERING_TICK, WeatherState};
        use mc_bamboo_data::sounds::{NEUTRAL, PLAYERS};
        use mc_bamboo_protocol::packet::play::EquipmentSlot;
        let mut allay = Entity::by_mob_type(MobType::Allay, Vec3::default());
        allay
            .with_mob(|me, mob| {
                mob.silent = true;
                mob.allay.dancing = true;
                mob.allay.can_duplicate = true;
                for (item, sound) in [
                    (
                        items::AMETHYST_SHARD,
                        "minecraft:block.amethyst_block.chime",
                    ),
                    (items::STONE, "minecraft:entity.allay.item_given"),
                    (items::AIR, "minecraft:entity.allay.item_taken"),
                ] {
                    super::super::allay::interact(me, mob, &request(item)).unwrap();
                    check_sound(mob, sound, NEUTRAL, 2.0, Some(1));
                }
            })
            .unwrap();
        let mut sheep = Entity::by_mob_type(MobType::Sheep, Vec3::default());
        sheep
            .with_mob(|me, mob| {
                sheep::interact_dye(me, mob, &request(items::RED_DYE));
                check_sound(mob, "minecraft:item.dye.use", PLAYERS, 1.0, Some(1));
            })
            .unwrap();
        let mut golem = Entity::by_mob_type(MobType::CopperGolem, Vec3::default());
        golem
            .with_mob(|me, mob| {
                mob.silent = true;
                mob.equipment
                    .set(EquipmentSlot::Saddle, ItemStack::new(items::POPPY, 1));
                interact(me, mob, &request(items::SHEARS), 0, false, &mut || 0.0);
                check_sound(
                    mob,
                    "minecraft:entity.copper_golem.shear",
                    PLAYERS,
                    1.0,
                    None,
                );
                mob.copper_golem.next_weathering_tick = IGNORE_WEATHERING_TICK;
                mob.copper_golem.weather_state = WeatherState::Exposed;
                for _ in 0..2 {
                    interact(me, mob, &request(items::IRON_AXE), 0, false, &mut || 0.0);
                    check_sound(mob, "minecraft:item.axe.scrape", NEUTRAL, 1.0, None);
                }
            })
            .unwrap();
    }

    #[test]
    fn feeding_sounds_follow_the_animal() {
        for (kind, name, volume) in [
            (MobType::Goat, "minecraft:entity.goat.eat", 1.0),
            (MobType::Frog, "minecraft:entity.frog.eat", 2.0),
            (MobType::Sniffer, "minecraft:entity.sniffer.eat", 1.0),
        ] {
            Entity::by_mob_type(kind, Vec3::default())
                .with_mob(|me, mob| {
                    mob.silent = true;
                    if kind == MobType::Goat {
                        super::super::goat::play_eating_sound(me, mob, 0.5);
                    } else {
                        play_eating_sound(me, mob, &mut || 0.5);
                    }
                    check_sound(mob, name, mc_bamboo_data::sounds::NEUTRAL, volume, None);
                })
                .unwrap();
        }
    }

    #[test]
    fn feeding_a_fox_makes_it_chew() {
        Entity::by_mob_type(MobType::Fox, Vec3::default())
            .with_mob(|me, mob| {
                play_eating_sound(me, mob, &mut || 0.5);
                let [
                    MobEvent::Sound {
                        sound,
                        volume,
                        pitch,
                        hostile,
                        ..
                    },
                ] = mob.events[..]
                else {
                    panic!("one sound");
                };
                assert_eq!(sound, "minecraft:entity.fox.eat");
                assert_eq!((volume, pitch, hostile), (1.0, 1.0, false));
            })
            .unwrap();
    }

    #[test]
    fn a_dispenser_does_not_return_a_sheared_mooshroom_to_the_table() {
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = crate::BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let id = world.spawn_entity(Entity::by_mob_type(
            MobType::Mooshroom,
            Vec3::new(0.5, 64.0, 0.5),
        ));
        assert!(world.shear_for_dispenser(
            mc_bamboo_core::BlockPos::new(0, 64, -1),
            mc_bamboo_core::BlockPos::new(0, 64, 0),
            &ItemStack::new(items::SHEARS, 1)
        ));
        assert!(world.entity(id).is_none());
        assert_eq!(
            world
                .live_entities()
                .iter()
                .filter(|e| e.kind.mob().is_some_and(|m| m.mob_type == MobType::Cow))
                .count(),
            1
        );
    }

    #[test]
    fn shear_events_distinguish_player_and_dispenser_and_skip_vetoed_cuts() {
        use crate::{
            block_hooks::{
                PLAYER_SHEAR, SHEAR,
                tests::{listen, seen},
            },
            game_event::GameEvent,
            testing::TestLevel,
        };
        use mc_bamboo_core::BlockPos;
        let target = BlockPos::new(0, 64, 0);
        let at = Vec3::new(0.25, 64.0, 0.75);
        for kind in [
            MobType::Sheep,
            MobType::Mooshroom,
            MobType::Bogged,
            MobType::SnowGolem,
        ] {
            for dispenser in [false, true] {
                for veto in [false, true] {
                    let mut level = TestLevel::new();
                    let sink = veto.then(|| listen(&mut level, SHEAR | PLAYER_SHEAR, None));
                    level.enable_game_event_log();
                    let mut ticks = crate::BlockTicks::new();
                    let mut world = World::new(&mut level, &mut ticks);
                    let id = world.spawn_entity(Entity::by_mob_type(kind, at));
                    let req = request(items::SHEARS);
                    let success = if dispenser {
                        world.shear_for_dispenser(BlockPos::new(0, 64, -1), target, &req.held)
                    } else {
                        world.interact_mob(id, &req).shear
                    };
                    assert_eq!(success, !veto, "{kind:?} dispenser={dispenser}");
                    let effects = world.into_effects();
                    let emitted: Vec<_> = level
                        .take_game_event_log()
                        .into_iter()
                        .filter(|(e, _, _)| {
                            matches!(e, GameEvent::Shear | GameEvent::EntityInteract)
                        })
                        .map(|(e, pos, ctx)| (e, pos, ctx.source_player, ctx.source_entity))
                        .collect();
                    if let Some(sink) = sink {
                        assert_eq!(seen(&sink), [if dispenser { SHEAR } else { PLAYER_SHEAR }]);
                        assert!(emitted.is_empty());
                        assert!(!effects.iter().any(|effect| matches!(
                            effect,
                            crate::Effect::Particles { .. } | crate::Effect::EntitySound(_)
                        )));
                        let entity = level.entities().get(id).unwrap();
                        let mob = entity.kind.mob().unwrap();
                        assert!(ready_for_shearing(mob));
                        assert!(
                            !mob.events
                                .iter()
                                .any(|e| matches!(e, MobEvent::EntitySound(_)))
                        );
                    } else if dispenser {
                        assert_eq!(
                            emitted,
                            [(GameEvent::Shear, Vec3::new(0.5, 64.5, 0.5), None, None)]
                        );
                    } else {
                        let source = Some(req.player_uid);
                        assert_eq!(
                            emitted,
                            [
                                (GameEvent::Shear, at, source, source),
                                (GameEvent::EntityInteract, at, source, source),
                            ]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn shearing_attaches_to_the_original_entity_with_the_callers_category() {
        for (kind, name) in [
            (MobType::Sheep, "minecraft:entity.sheep.shear"),
            (MobType::Mooshroom, "minecraft:entity.mooshroom.shear"),
            (MobType::SnowGolem, "minecraft:entity.snow_golem.shear"),
            (MobType::Bogged, "minecraft:entity.bogged.shear"),
        ] {
            for dispenser in [false, true] {
                let mut level = crate::testing::TestLevel::new();
                let mut ticks = crate::BlockTicks::new();
                let mut world = World::new(&mut level, &mut ticks);
                let mut entity = world.prepare_entity(Entity::by_mob_type(kind, Vec3::default()));
                apply_shear(
                    &mut world,
                    &mut entity,
                    dispenser,
                    &ItemStack::new(items::SHEARS, 1),
                    None,
                );
                if dispenser {
                    assert!(world.drain_effects().iter().any(|e| matches!(
                        e, crate::Effect::EntitySound(sound)
                        if sound.entity == entity.id
                            && sound.source == mc_bamboo_data::sounds::BLOCKS
                            && sound.sound == i32::from(mc_bamboo_data::sound_event(name))
                    )));
                } else {
                    check_sound(
                        entity.kind.mob_mut().unwrap(),
                        name,
                        mc_bamboo_data::sounds::PLAYERS,
                        1.0,
                        None,
                    );
                }
            }
        }
    }

    #[test]
    fn profession_veto_suppresses_love_spells_and_barter() {
        use crate::entity::hooks::{BARTER, LOVE, SPELL, testing};
        use crate::entity::mob::{
            EntityLootRequest,
            evoker::EvokerGoal,
            piglin_ai,
            spellcaster::{IllagerSpell, SpellcasterUseSpell},
        };
        let mut level = crate::testing::TestLevel::new();
        let sink = testing::listen(&mut level, LOVE | SPELL | BARTER, true);
        let mut ticks = crate::BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let hooks = world.level().entity_hooks().clone();
        let at = Vec3::new(0.5, 64., 0.5);
        let cow = world.spawn_entity(Entity::cow(at));
        assert!(!world.interact_mob(cow, &request(items::WHEAT)).shrink_held);
        assert_eq!(world.entity(cow).unwrap().kind.mob().unwrap().in_love, 0);
        let evoker = world.spawn_entity(Entity::by_mob_type(MobType::Evoker, at));
        hooks
            .scope(|| {
                world.run_on_mob(evoker, |me, mob, ctx| {
                    mob.spellcaster.set_spell(IllagerSpell::SummonVex);
                    let mut goal = EvokerGoal::SummonSpell {
                        spell: SpellcasterUseSpell {
                            attack_warmup_delay: 1,
                            next_attack_tick_count: 340,
                        },
                    };
                    goal.tick(me, mob, ctx);
                })
            })
            .unwrap();
        let mut piglin = Entity::by_mob_type(MobType::Piglin, at);
        piglin
            .with_mob(|me, mob| {
                let request = EntityLootRequest::new(piglin_ai::BARTER_LOOT_TABLE, me, mob, None);
                piglin_ai::apply_barter(&mut world, me, mob, request, at);
            })
            .unwrap();
        assert_eq!(world.entity_ids().len(), 2);
        assert_eq!(testing::seen(&sink), ["love", "spell", "barter"]);
    }

    #[test]
    fn species_veto_preserves_wool_and_cold_and_rest_but_allows_growth() {
        use crate::entity::hooks::{DYE, REGROW, REST, SPLIT, TEMPERATURE, testing};
        let mut level = crate::testing::TestLevel::new();
        let sink = testing::listen(&mut level, DYE | REGROW | TEMPERATURE | REST | SPLIT, true);
        let mut ticks = crate::BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let hooks = world.level().entity_hooks().clone();
        let spawn = |world: &mut World<'_>, kind| {
            world.spawn_entity(Entity::by_mob_type(kind, Vec3::new(0.5, 64., 0.5)))
        };
        let id = spawn(&mut world, MobType::Sheep);
        let before = sheep::color(world.entity(id).unwrap().kind.mob().unwrap());
        let req = request(if before.id() == 14 {
            items::WHITE_DYE
        } else {
            items::RED_DYE
        });
        assert!(!world.interact_mob(id, &req).shrink_held);
        hooks.scope(|| {
            world
                .run_on_mob(id, |me, mob, _| {
                    assert_eq!(sheep::color(mob), before);
                    sheep::set_sheared(mob, true);
                    living::set_age(me, mob, -2400);
                    sheep::ate(me, mob);
                    assert!(sheep::is_sheared(mob));
                    assert_eq!(mob.age, -1200);
                })
                .unwrap();
            let id = spawn(&mut world, MobType::Strider);
            world
                .run_on_mob(id, |me, mob, ctx| {
                    super::super::strider::tick_before(me, mob, ctx);
                    assert!(!mob.strider_suffocating);
                })
                .unwrap();
            let id = spawn(&mut world, MobType::Bat);
            world
                .run_on_mob(id, |me, mob, ctx| {
                    super::super::bat::custom_server_ai_step(me, mob, ctx);
                    assert!(mob.bat.is_resting());
                })
                .unwrap();
            let id = spawn(&mut world, MobType::Slime);
            world
                .run_on_mob(id, |me, mob, ctx| {
                    super::super::slime::set_size(me, mob, 4, true);
                    mob.health = 0.;
                    super::super::slime::split_on_remove(me, mob, ctx);
                })
                .unwrap();
        });
        assert_eq!(world.entity_ids().len(), 4);
        assert_eq!(
            testing::seen(&sink),
            ["dye", "regrow", "temperature", "rest", "split"]
        );
    }

    fn request(item: i32) -> MobInteractRequest {
        MobInteractRequest {
            player_uid: 1,
            player_uuid: [0; 16],
            hand: Hand::Main,
            held: ItemStack::new(item, 1),
            other_item: mc_bamboo_data::items::AIR,
            creative: false,
            position: Vec3::default(),
            player_height: 1.8,
            sneaking: false,
            difficulty: 2,
            hit_pos: None,
            spectator: false,
        }
    }

    /// `Axolotl.usePlayerItem`：热带鱼桶喂完交回一个水桶，不单纯扣掉。
    ///
    /// `Axolotl.usePlayerItem`: feeding with a tropical fish bucket hands back a
    /// water bucket instead of consuming the bucket outright.
    #[test]
    fn an_axolotl_fed_a_tropical_fish_bucket_gets_a_water_bucket_back() {
        let mut entity = Entity::by_mob_type(MobType::Axolotl, Vec3::new(0.5, 62.0, 0.5));
        let outcome = entity
            .with_mob(|me, mob| {
                interact(
                    me,
                    mob,
                    &request(items::TROPICAL_FISH_BUCKET),
                    0,
                    false,
                    &mut || 0.0,
                )
            })
            .expect("an axolotl mob");
        assert_eq!(outcome.result, InteractionResult::SuccessServer);
        assert!(!outcome.shrink_held);
        assert_eq!(
            outcome.replacement.expect("a water bucket").item,
            items::WATER_BUCKET
        );
        assert_eq!(entity.kind.mob().expect("a mob").in_love, 600);
    }

    /// 别的食物照旧只扣一个。
    ///
    /// Other foods still just shrink the held stack.
    #[test]
    fn an_axolotl_fed_something_else_just_shrinks_the_stack() {
        let mut entity = Entity::by_mob_type(MobType::Axolotl, Vec3::new(0.5, 62.0, 0.5));
        let outcome = entity
            .with_mob(|me, mob| {
                interact(
                    me,
                    mob,
                    &request(items::TROPICAL_FISH),
                    0,
                    false,
                    &mut || 0.0,
                )
            })
            .expect("an axolotl mob");
        assert_eq!(outcome.result, InteractionResult::Pass);
    }

    /// `AgeableMob.mobInteract` 的金蒲公英：不是 `Animal` 的鱿鱼也能锁年龄，锁住就不长；
    /// 嗅探兽幼年的起点是 `getBabyStartAge()` 的 -48000；`cannot_be_age_locked` 里的村民
    /// 不起作用，骷髅马幼年 `canAgeUp` 恒假。
    ///
    /// `AgeableMob.mobInteract`'s golden dandelion: a squid, which is no `Animal`, locks its
    /// age too and stops growing; a sniffer's baby restarts at `getBabyStartAge()`'s -48000;
    /// villagers in `cannot_be_age_locked` ignore it, and a skeleton foal never `canAgeUp`.
    #[test]
    fn golden_dandelions_lock_every_ageable_baby() {
        let dandelion = request(items::GOLDEN_DANDELION);
        for (kind, start) in [(MobType::Squid, -24000), (MobType::Sniffer, -48000)] {
            let mut entity = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
            entity
                .with_mob(|me, mob| {
                    living::set_age(me, mob, -100);
                    let outcome = interact(me, mob, &dandelion, 0, false, &mut || 0.0);
                    assert_eq!(outcome.result, InteractionResult::Success, "{kind:?}");
                    assert!(outcome.shrink_held);
                    assert!(mob.age_locked && mob.persistence_required, "{kind:?}");
                    assert_eq!(mob.age, start, "{kind:?}");
                    assert!(!mob.can_age_up());
                    assert!(matches!(
                        mob.events.last(),
                        Some(MobEvent::PlayerSound {
                            sound: "minecraft:item.golden_dandelion.use",
                            ..
                        })
                    ));
                })
                .expect("a mob");
        }
        let mut villager = Entity::by_mob_type(MobType::Villager, Vec3::new(0.5, 64.0, 0.5));
        villager
            .with_mob(|me, mob| {
                living::set_age(me, mob, -100);
                let outcome = interact(me, mob, &dandelion, 0, false, &mut || 0.0);
                assert!(!outcome.result.consumes_action());
                assert!(!mob.age_locked);
            })
            .expect("a villager");
        let mut foal = Entity::by_mob_type(MobType::SkeletonHorse, Vec3::new(0.5, 64.0, 0.5));
        foal.with_mob(|me, mob| {
            living::set_age(me, mob, -100);
            assert!(mob.is_baby());
            assert!(!mob.can_age_up());
        })
        .expect("a skeleton horse");
    }
}
