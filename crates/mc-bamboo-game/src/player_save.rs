//! 玩家运行时状态 ⇄ `PlayerData` 存盘字段的转换（纯函数，不碰 IO）。
//!
//! 存盘走 `PlayerData::from_runtime_parts`（把菜单槽换算成官方 `Inventory.items`
//! 的下标）；读盘走这里的 [`restore_inventory`]，用 [`disk_to_menu`] 做反向换算。
//! 官方参照：`ServerPlayer.addAdditionalSaveData` / `Player.readAdditionalSaveData`。
//!
//! Conversion between a live `Player` and the persisted `PlayerData` fields.
//! Saving uses `PlayerData::from_runtime_parts` (menu slots -> official inventory
//! slots); loading uses [`restore_inventory`] with the inverse [`disk_to_menu`].
//!
//! 经验三字段和 `XpSeed` 也走同一对函数：存档里 `XpSeed == 0` 表示要从玩家随机源
//! 抽一个新的附魔种子，见 [`restore_inventory`]。
//!
//! The three experience fields and `XpSeed` take the same route. A saved
//! `XpSeed == 0` means a new enchantment seed is drawn from the player's
//! random source, see [`restore_inventory`].

use mc_bamboo_protocol::packet::play::GameMode;
use mc_bamboo_storage::player_data::{PlayerData, RuntimeParts};

use crate::{experience::Experience, player::Player};

/// 官方 `NbtPredicate.getEntityTagToCompare`（`/data get entity`、实体谓词 `nbt` 和文本组件
/// `nbt` 都用它）：`Entity.saveWithoutId`，玩家再补上 `SelectedItem`。玩家的
/// `saveWithoutId` 和存档里的根标签相同，只是没有 `PlayerDataStorage` 加的 `DataVersion`。
/// 骑着载具时的 `RootVehicle` 这里不写（要整棵载具树）。
///
/// The official `NbtPredicate.getEntityTagToCompare` (used by `/data get entity`, the
/// `nbt` entity predicate and the `nbt` text component): `Entity.saveWithoutId`, plus
/// `SelectedItem` for a player. A player's `saveWithoutId` is the saved root without the
/// `DataVersion` that `PlayerDataStorage` adds. `RootVehicle` while riding is not written
/// here, as it needs the whole vehicle tree.
pub(crate) fn entity_tag(player: &Player) -> mc_bamboo_nbt::Tag {
    comparison_tag(player, runtime_player_data(player))
}

/// 玩家比较标签还带有手持物品。 / Include the selected item when comparing player NBT.
pub(crate) fn comparison_tag(player: &Player, data: PlayerData) -> mc_bamboo_nbt::Tag {
    let mut tag = data.encode();
    if let mc_bamboo_nbt::Tag::Compound(entries) = &mut tag {
        entries.retain(|(key, _)| key != "DataVersion");
        let selected = player.inventory.held(mc_bamboo_core::Hand::Main);
        if !selected.is_empty()
            && let Ok(item) = mc_bamboo_protocol::components::archive::slots::encode_item(selected)
        {
            entries.push(("SelectedItem".to_owned(), item));
        }
    }
    tag
}

/// 读盘带来、Bamboo 运行时没有建模的存档内容。存盘是从运行时状态重新造一份
/// `PlayerData`，这些东西不跟着玩家走的话，官方世界里的配方书（`recipeBook`）、
/// `seenCredits` 等在 Bamboo 第一次存盘时就没了。
///
/// Saved content loaded from disk that Bamboo has no runtime model for. A save
/// rebuilds `PlayerData` from runtime state, so unless these travel with the
/// player a vanilla world loses the recipe book (`recipeBook`), `seenCredits`
/// and the like on Bamboo's first save.
#[derive(Debug, Clone, Default)]
pub(crate) struct CarriedSave {
    pub(crate) preserved: Vec<(String, mc_bamboo_nbt::Tag)>,
    nested_preserved: Vec<(String, mc_bamboo_nbt::Tag)>,
    equipment_preserved: Vec<(String, mc_bamboo_nbt::Tag)>,
    seen_credits: bool,
    spawn_extra_particles_on_fall: bool,
    pub(crate) impulse_impact: Option<mc_bamboo_core::Vec3>,
    pub(crate) impulse_grace: i32,
}

/// 这一刻不在背包里、但归他的东西：插件窗口里他放的、光标上的、还没掉到地上的。正常关窗时都会还，
/// 只有服务器崩了才用得上，下次进服还给他。官方服务端不认识这个键。
///
/// What belongs to the player but is outside the inventory at this moment: put into a plugin
/// window, on its cursor, or about to drop. A closing window returns it anyway, so only a crash
/// leaves it to the next join. Vanilla ignores the key.
const OUTSIDE_ITEMS: &str = "bamboo:outside_items";

/// 把 `stacks` 记进存档。 / Record `stacks` in the save.
pub(crate) fn keep_outside_items(
    data: &mut PlayerData,
    stacks: impl IntoIterator<Item = mc_bamboo_protocol::item::ItemStack>,
) {
    let kept: Vec<_> = stacks
        .into_iter()
        .filter(|stack| !stack.is_empty())
        .filter_map(|stack| {
            mc_bamboo_protocol::components::archive::slots::encode_item(&stack)
                .map_err(
                    |error| tracing::warn!(%error, "an item outside the inventory is not saved"),
                )
                .ok()
        })
        .collect();
    if !kept.is_empty() {
        data.preserved
            .push((OUTSIDE_ITEMS.into(), mc_bamboo_nbt::Tag::List(kept)));
    }
}

/// 存档里有 [`OUTSIDE_ITEMS`] 就还给他：放得下的进背包，放不下的和死人的掉在脚边。
/// Return saved [`OUTSIDE_ITEMS`]: into the inventory, or at the feet when full or dead.
fn return_outside_items(player: &mut Player, data: &PlayerData) {
    let Some((_, mc_bamboo_nbt::Tag::List(kept))) =
        data.preserved.iter().find(|(key, _)| key == OUTSIDE_ITEMS)
    else {
        return;
    };
    for tag in kept {
        let stack = match mc_bamboo_protocol::components::archive::slots::decode_item(tag) {
            Ok(stack) => stack,
            Err(error) => {
                tracing::warn!(%error, "a saved item outside the inventory does not read");
                continue;
            }
        };
        let rest = if player.dead {
            stack
        } else {
            player.inventory.receive(stack, false)
        };
        if !rest.is_empty() {
            let toss = crate::drops::toss(player);
            player.pending_given_drops.push(crate::drops::GivenDrop {
                toss,
                stack: rest,
                fake: false,
            });
        }
    }
}

const IMPULSE_GRACE: &str = "current_impulse_context_reset_grace_time";

impl CarriedSave {
    /// 突进给予十刻宽限，较长的宽限保留。
    /// Lunge grants ten ticks without shortening a longer grace period.
    pub(crate) fn apply_lunge_grace(&mut self) {
        self.impulse_grace = self.impulse_grace.max(10);
    }

    /// 记录冲量起点，连续下砸沿用较低的位置。 / Consecutive smashes retain the lower origin.
    pub(crate) fn start_impulse(&mut self, origin: mc_bamboo_core::Vec3, smash: bool) {
        if !smash || self.impulse_impact.is_none_or(|pos| pos.y > origin.y) {
            self.impulse_impact = Some(origin);
        }
        self.impulse_grace = self.impulse_grace.max(40);
    }

    /// 清除冲量落点和宽限期。 / Clear the impulse position and grace period.
    pub(crate) fn reset_impulse_context(&mut self) {
        self.impulse_impact = None;
        self.impulse_grace = 0;
    }

    /// 官方 `ServerPlayer.seenCredits`：看过片尾（存档键 `seenCredits`）。
    ///
    /// Vanilla `ServerPlayer.seenCredits` (save key `seenCredits`).
    pub(crate) fn seen_credits(&self) -> bool {
        self.seen_credits
    }

    /// 记下看过片尾（`ServerPlayer.showEndCredits`）。
    ///
    /// Record that the credits were seen (`ServerPlayer.showEndCredits`).
    pub(crate) fn set_seen_credits(&mut self, seen: bool) {
        self.seen_credits = seen;
    }

    fn of(data: &PlayerData) -> Self {
        use mc_bamboo_nbt::Tag;
        let mut impulse_impact = None;
        let mut impulse_grace = 0;
        for (key, tag) in &data.preserved {
            match (key.as_str(), tag) {
                ("current_explosion_impact_pos", Tag::List(pos)) => {
                    if let [Tag::Double(x), Tag::Double(y), Tag::Double(z)] = pos.as_slice()
                        && x.is_finite()
                        && y.is_finite()
                        && z.is_finite()
                    {
                        impulse_impact = Some(mc_bamboo_core::Vec3::new(*x, *y, *z));
                    }
                }
                (IMPULSE_GRACE, Tag::Int(ticks)) => impulse_grace = (*ticks).max(0),
                _ => {}
            }
        }
        Self {
            impulse_impact,
            impulse_grace,
            preserved: data
                .preserved
                .iter()
                .filter(|(name, _)| {
                    !matches!(
                        name.as_str(),
                        "locator_bar_icon"
                            | "current_explosion_impact_pos"
                            | IMPULSE_GRACE
                            | OUTSIDE_ITEMS
                    )
                })
                .cloned()
                .collect(),
            nested_preserved: data.nested_preserved.clone(),
            equipment_preserved: data.equipment.preserved.clone(),
            seen_credits: data.seen_credits,
            spawn_extra_particles_on_fall: data.spawn_extra_particles_on_fall,
        }
    }

    fn write(&self, data: &mut PlayerData) {
        use mc_bamboo_nbt::Tag;
        data.preserved.clone_from(&self.preserved);
        if self.impulse_grace != 0 || self.impulse_impact.is_some() {
            data.preserved
                .push((IMPULSE_GRACE.into(), Tag::Int(self.impulse_grace)));
        }
        if let Some(pos) = self.impulse_impact {
            data.preserved.push((
                "current_explosion_impact_pos".into(),
                Tag::List(vec![
                    Tag::Double(pos.x),
                    Tag::Double(pos.y),
                    Tag::Double(pos.z),
                ]),
            ));
        }
        data.nested_preserved.clone_from(&self.nested_preserved);
        data.equipment
            .preserved
            .clone_from(&self.equipment_preserved);
        data.seen_credits = self.seen_credits;
        data.spawn_extra_particles_on_fall = self.spawn_extra_particles_on_fall;
    }
}

/// 从一名在线玩家造出要存档的 `PlayerData`。
pub fn runtime_player_data(player: &Player) -> PlayerData {
    let mut data = snapshot_without_recipes(player);
    // `ServerPlayer.addAdditionalSaveData`：总是写 `recipeBook`。
    // `ServerPlayer.addAdditionalSaveData`: `recipeBook` is always written.
    data.recipe_book = Some(player.recipe_book.to_tag());
    data
}

/// 同 [`runtime_player_data`]，只差 `recipe_book`。配方书列出全部解锁的配方名，玩得久的玩家
/// 有一千多个，存盘时放到编码的线程上去列。
///
/// [`runtime_player_data`] without `recipe_book`. The book lists every unlocked recipe by name,
/// over a thousand for someone who has played for long; a save leaves that to the thread that
/// encodes it.
pub(crate) fn snapshot_without_recipes(player: &Player) -> PlayerData {
    let position = player.position();
    let mut data = PlayerData::from_runtime_parts(&RuntimeParts {
        uuid: *player.uuid.as_bytes(),
        position: [position.x, position.y, position.z],
        rotation: [player.yaw, player.pitch],
        on_ground: player.on_ground,
        game_type: player.game_mode as i32,
        selected_slot: i32::from(player.inventory.selected),
        menu_slots: &player.inventory.slots,
        ender_slots: &player.ender_chest.slots,
        xp_p: player.experience.progress,
        xp_level: player.experience.level,
        xp_total: player.experience.total,
        xp_seed: player.enchantment_seed,
        score: player.score,
    });
    // 插件给的飞行许可和速度不进存档。 / Flight and speed granted by plugins are not saved.
    data.abilities.flying =
        crate::region::abilities_for_player(player.game_mode, player.sync.flying).flying;
    data.abilities.fly_speed = player.fly_speed;
    data.abilities.walk_speed = player.walk_speed;
    data.equipment.body.clone_from(&player.inventory.body);
    data.equipment.saddle.clone_from(&player.inventory.saddle);
    player.carried_save.write(&mut data);
    data.previous_game_type = player.previous_game_mode.map(|mode| mode as i32);
    if let Some(icon) = player.waypoints.icon.save() {
        data.preserved.push(("locator_bar_icon".to_owned(), icon));
    }
    data.warden_spawn_tracker = mc_bamboo_storage::player_data::WardenSpawnTracker {
        ticks_since_last_warning: player.warden_spawn_tracker.ticks_since_last_warning,
        warning_level: player.warden_spawn_tracker.warning_level,
        cooldown_ticks: player.warden_spawn_tracker.cooldown_ticks,
    };
    data.sleep_timer = player.sleep_timer() as i16;
    data.sleeping_pos = player.sleep.map(|bed| [bed.pos.x, bed.pos.y, bed.pos.z]);
    data.tags.clone_from(&player.tags);
    data.fall_flying = player.sync.is_fall_flying();
    player.health.save(&mut data);
    player.environment.save(&mut data);
    // `LivingEntity.addAdditionalSaveData`：总是写 `attributes`（只含已实例化属性的基础值和永久修饰符）。
    // `LivingEntity.addAdditionalSaveData`: always writes `attributes` (instantiated bases + permanent modifiers only).
    data.attributes = Some(mc_bamboo_blocks::entity::mob::nbt::attributes_tag(
        &player.attributes,
    ));
    data.post_effects.clone_from(&player.post_effects);
    // `LivingEntity.addAdditionalSaveData`：空表不写 `active_effects`。
    if !player.effects.is_empty() {
        data.active_effects = Some(mc_bamboo_blocks::entity::mob::nbt::effects_tag(
            &player.effects,
        ));
    }
    data.portal_cooldown = player.portal.cooldown;
    // `Player.addAdditionalSaveData`：只有 Optional 非空才写 `LastDeathLocation`。
    if let Some((dim, pos)) = player.last_death_location {
        data.last_death_location = Some((dim.key().to_owned(), [pos.x, pos.y, pos.z]));
    }
    // `ServerPlayer.addAdditionalSaveData`：`Dimension` 是所在维度，`entered_nether_pos` 和
    // `respawn` 可空。
    // `ServerPlayer.addAdditionalSaveData`: `Dimension` is the current
    // dimension; `entered_nether_pos` and `respawn` are nullable.
    data.dimension = player.dim.key().to_owned();
    data.entered_nether_pos = player
        .entered_nether_position
        .map(|pos| [pos.x, pos.y, pos.z]);
    data.respawn = player
        .respawn
        .map(|spawn| mc_bamboo_storage::player_data::RespawnConfig {
            dimension: spawn.dim.key().to_owned(),
            pos: [spawn.pos.x, spawn.pos.y, spawn.pos.z],
            yaw: spawn.yaw,
            pitch: spawn.pitch,
            forced: player.respawn_forced,
        });
    // `ServerPlayer.saveEnderPearls`：空集合不写 `ender_pearls` 键。
    data.ender_pearls = player.saved_ender_pearls.clone();
    // `ServerPlayer.addAdditionalSaveData`：非空肩才写 ShoulderEntityLeft / Right。
    data.shoulder_left = player.shoulder.left.clone();
    data.shoulder_right = player.shoulder.right.clone();
    // `dead` 是运行时标志（官方 `dead` 不存档），重生后由 health 字段推：
    // 官方读档时 Health<=0 会立刻进入死亡状态，这里按官方存档字段保留。
    data
}

/// 官方 `GameType.LEGACY_ID_CODEC`：0 生存、1 创造、2 冒险、3 旁观，其余折回生存。
pub fn game_mode_from_id(id: i32) -> GameMode {
    match id {
        1 => GameMode::Creative,
        2 => GameMode::Adventure,
        3 => GameMode::Spectator,
        _ => GameMode::Survival,
    }
}

/// 进服时把玩家文件里读不出来的维度和朝向换成世界出生点的（官方 `PrepareSpawnTask.start` 对
/// `ServerPlayer.SavedPosition` 的回退）。位置读不出来由调用方走出生点寻找，游戏模式读不出来
/// 由调用方用服务端默认值。
///
/// On join, replace an unread dimension and rotation with the world spawn's (the fallback of
/// vanilla `PrepareSpawnTask.start` for `ServerPlayer.SavedPosition`). Callers run the spawn
/// finder for an unread position and use the server default for an unread game mode.
pub(crate) fn fill_unread_for_join(data: &mut PlayerData, spawn: crate::world_state::RespawnData) {
    if data.unread.dimension {
        data.dimension = spawn.dim.key().to_owned();
    }
    if data.unread.rotation {
        data.rotation = [spawn.yaw, spawn.pitch];
    }
}

/// 存档位置所在的方块：每个坐标向下取整，和官方 `BlockPos.containing` 一样。
/// 直接转整数是向零截断，负坐标会落到相邻的方块里（x = −10.7 在方块 −11，
/// 截断得到 −10）。
///
/// The block holding a saved position: each coordinate floored, like vanilla
/// `BlockPos.containing`. A plain integer cast truncates toward zero and lands
/// in the neighbouring block for negative coordinates (x = −10.7 is in block
/// −11, truncation gives −10).
pub(crate) fn saved_block_pos(position: [f64; 3]) -> mc_bamboo_core::BlockPos {
    let [x, y, z] = position.map(|value| value.floor() as i32);
    mc_bamboo_core::BlockPos::new(x, y, z)
}

/// 磁盘槽位 → Bamboo 菜单槽位，和 `PlayerData::menu_to_disk` 互逆。
/// 0..8 快捷栏、9..35 背包；盔甲和副手不在 `Inventory` 里，走 `equipment`。
///
/// 0..8 hotbar, 9..35 main inventory; armour and the offhand are not part of
/// `Inventory` and travel in `equipment`.
pub(crate) fn disk_to_menu(disk: i32) -> Option<usize> {
    match disk {
        0..=8 => Some(36 + disk as usize),
        9..=35 => Some(disk as usize),
        _ => None,
    }
}

/// 官方 `Player.readAdditionalSaveData` 里 `XpSeed` 的那一段：
/// `enchantmentSeed = input.getIntOr("XpSeed", 0)`；只有 0（NO_ENCHANTMENT_SEED）
/// 才 `this.random.nextInt()` 重抽。没有存档的新玩家同样走「0 → 抽一次」。
/// 分开成一个函数，是因为 `Player` 构造函数自己不取随机数。
///
/// The `XpSeed` part of official `Player.readAdditionalSaveData`:
/// `enchantmentSeed = input.getIntOr("XpSeed", 0)`, and only a zero value
/// (NO_ENCHANTMENT_SEED) draws `this.random.nextInt()`. A new player with no
/// save takes the same "zero → draw once" path. This is separate because the
/// `Player` constructor itself draws nothing.
pub fn restore_experience_seed(player: &mut Player, data: Option<&PlayerData>) {
    let saved = data.map_or(0, |data| data.xp_seed);
    player.enchantment_seed = if saved == 0 {
        player.random.next_int()
    } else {
        saved
    };
}

/// 读取死亡地点的维度和方块坐标。
/// Read the dimension and block position of the last death.
pub(crate) fn saved_death_location(
    data: &PlayerData,
) -> Option<(mc_bamboo_core::DimId, mc_bamboo_core::BlockPos)> {
    data.last_death_location
        .as_ref()
        .and_then(|(dimension, pos)| {
            let dim = mc_bamboo_core::DimId::from_key(dimension)?;
            Some((dim, mc_bamboo_core::BlockPos::new(pos[0], pos[1], pos[2])))
        })
}

/// 把 `PlayerData` 里的物品栏、末影箱、经验、生命和饥饿写回玩家。
/// 能力还没有对应的运行时状态，保存时用官方默认值。
/// `XpSeed` 由 [`restore_experience_seed`] 单独处理，因为要不要取随机数取决于它。
///
/// Restores inventory, ender chest, experience, health and hunger from
/// `PlayerData`. Abilities still keep the official defaults.
/// [`restore_experience_seed`] handles `XpSeed` because it decides whether a
/// random number is drawn.
pub fn restore_inventory(player: &mut Player, data: &PlayerData) {
    restore_all_but_recipes(player, data);
    player.recipe_book = crate::recipe_book::RecipeBook::read(
        data.recipe_book.as_ref(),
        player.recipe_book.source.clone(),
    );
}

/// 同 [`restore_inventory`]，只差配方书：进服时要先发给客户端，已经读好放在玩家身上了。
///
/// [`restore_inventory`] without the recipe book, which a join has read already to send it.
pub(crate) fn restore_all_but_recipes(player: &mut Player, data: &PlayerData) {
    // 官方 `LivingEntity.readAdditionalSaveData` 先读 `attributes` 和 `active_effects`，
    // 再读 `Health` 并按 `getMaxHealth()` 夹取。先恢复物品栏、属性和效果，再重建临时修饰符，
    // 这样超过 20 的最大生命在读盘时不会被截断。
    //
    // Vanilla `LivingEntity.readAdditionalSaveData` loads `attributes` and
    // `active_effects` before `Health`. Restore inventory, attributes and effects
    // first, then rebuild transient modifiers so health > 20 is not truncated.
    player.attributes = mc_bamboo_blocks::entity::mob::attributes::Attributes::player();
    if let Some(tag) = &data.attributes {
        mc_bamboo_blocks::entity::mob::nbt::read_attributes_tag(&mut player.attributes, tag);
    }
    // `Player.readAdditionalSaveData` 在加载属性之后才用行走速度覆盖基础值。
    // The walk speed overrides the base after attributes and their modifiers have loaded.
    player.fly_speed = data.abilities.fly_speed;
    player.walk_speed = data.abilities.walk_speed;
    player.attributes.set_base(
        mc_bamboo_data::registries::attribute::MOVEMENT_SPEED,
        f64::from(player.walk_speed),
    );
    // `LivingEntity.readAdditionalSaveData`：读盘不触发 `onEffectAdded` 的包。
    player.post_effects.clone_from(&data.post_effects);
    player.effects = data
        .active_effects
        .as_ref()
        .map(mc_bamboo_blocks::entity::mob::nbt::read_effects_tag)
        .unwrap_or_default();
    player.carried_save = CarriedSave::of(data);
    player.previous_game_mode = data.previous_game_type.map(game_mode_from_id);
    player.warden_spawn_tracker = mc_bamboo_blocks::behaviour::misc::warden::WardenSpawnTracker {
        ticks_since_last_warning: data.warden_spawn_tracker.ticks_since_last_warning,
        warning_level: data.warden_spawn_tracker.warning_level,
        cooldown_ticks: data.warden_spawn_tracker.cooldown_ticks,
    };
    player.waypoints.icon = data
        .preserved
        .iter()
        .find(|(key, _)| key == "locator_bar_icon")
        .map(|(_, tag)| crate::waypoints::read_icon(tag))
        .unwrap_or_default();
    player.inventory.selected = data.selected_item_slot.clamp(0, 8) as u8;
    for item in &data.inventory {
        if let Some(menu) = disk_to_menu(item.slot)
            && let Some(slot) = player.inventory.slots.get_mut(menu)
        {
            *slot = item.stack.clone();
        }
    }
    // `LivingEntity.readAdditionalSaveData`：`equipment` 的头、胸、腿、脚在菜单槽
    // 5..8，副手在 45。
    // `LivingEntity.readAdditionalSaveData`: `equipment`'s head, chest, legs and
    // feet sit in menu slots 5..8 and the offhand in 45.
    let worn = &data.equipment;
    player.inventory.body.clone_from(&worn.body);
    player.inventory.saddle.clone_from(&worn.saddle);
    for (menu, stack) in [
        (5, &worn.head),
        (6, &worn.chest),
        (7, &worn.legs),
        (8, &worn.feet),
        (45, &worn.offhand),
    ] {
        if let Some(slot) = player.inventory.slots.get_mut(menu) {
            *slot = stack.clone();
        }
    }
    for item in &data.ender_items {
        if item.slot >= 0
            && let Some(slot) = player.ender_chest.slots.get_mut(item.slot as usize)
        {
            *slot = item.stack.clone();
        }
    }
    crate::player_attributes::rebuild_player(player, false);
    let max_health = player
        .attributes
        .value(mc_bamboo_data::registries::attribute::MAX_HEALTH) as f32;
    player.health.restore(data, max_health);
    player.environment.restore(data);
    player.experience = Experience {
        level: data.xp_level,
        total: data.xp_total,
        progress: data.xp_p,
    };
    player.score = data.score;
    player.tags.clone_from(&data.tags);
    player.tag_capacity.clone_from(&data.tag_capacity);
    // 不认识的维度（数据包自定义维度）读不进来：Bamboo 只有三个原版维度。
    // Unknown dimensions (datapack ones) do not load: Bamboo has the three vanilla ones.
    player.portal.cooldown = data.portal_cooldown;
    player.last_death_location = saved_death_location(data);
    player.entered_nether_position = data
        .entered_nether_pos
        .map(|[x, y, z]| mc_bamboo_core::Vec3::new(x, y, z));
    // `ServerPlayer.readAdditionalSaveData`：`respawn` 读成 `RespawnConfig`；维度不认识时官方
    // 照样留着、重生时 `getLevel` 找不到就用世界出生点，Bamboo 直接不读。
    // `ServerPlayer.readAdditionalSaveData` reads `respawn` as a
    // `RespawnConfig`; vanilla keeps an unknown dimension and falls back to
    // the world spawn when `getLevel` finds nothing, Bamboo simply drops it.
    if let Some(config) = &data.respawn
        && let Some(dim) = mc_bamboo_core::DimId::from_key(&config.dimension)
    {
        player.respawn = Some(crate::world_state::RespawnData::of(
            dim,
            mc_bamboo_core::BlockPos::new(config.pos[0], config.pos[1], config.pos[2]),
            config.yaw,
            config.pitch,
        ));
        player.respawn_forced = config.forced;
    }
    player.dead = player.health.health <= 0.0;
    player.awaiting_respawn = player.dead;
    player.awake_sleep_counter = i32::from(data.sleep_timer);
    player.yaw = data.rotation[0];
    player.pitch = data.rotation[1];
    player.head_yaw = data.rotation[0];
    player.on_ground = data.on_ground;
    player.sync.set_fall_flying(data.fall_flying);
    // `ServerPlayer.readAdditionalSaveData`：把肩膀鹦鹉读回运行时状态。
    player.shoulder.left = data.shoulder_left.clone();
    player.shoulder.right = data.shoulder_right.clone();
    // 读档没有「刚上肩」的冷却，立刻允许离肩。
    player.shoulder.since = i32::MAX;
    return_outside_items(player, data);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movement_checks_saved_grace_keeps_longer_impulses_and_clears_on_creative() {
        let (_, mut region, id) = crate::command::tests::world_with("Traveller", 2);
        let player = region.players.get_mut(&id).unwrap();
        player.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
        let start = player.position();
        player.carried_save.start_impulse(start, false);
        for _ in 0..3 {
            crate::player_hurt::tick(&mut region);
        }
        let player = region.players.get_mut(&id).unwrap();
        assert_eq!(player.carried_save.impulse_grace, 37);
        player.carried_save.apply_lunge_grace();
        let saved = PlayerData::decode(&runtime_player_data(player).encode()).unwrap();
        assert_eq!(CarriedSave::of(&saved).impulse_grace, 37);
        assert_eq!(CarriedSave::of(&saved).impulse_impact, Some(start));
        assert!(crate::command::set_mode(
            &mut region,
            id,
            mc_bamboo_protocol::packet::play::GameMode::Creative
        ));
        assert_eq!(region.players[&id].carried_save.impulse_grace, 0);
        assert_eq!(region.players[&id].carried_save.impulse_impact, None);
    }

    #[test]
    fn impulse_origin_and_grace_survive_a_save_and_reset() {
        use mc_bamboo_core::Vec3;
        let mut state = CarriedSave::default();
        let start = Vec3::new(1.5, 64.5, 2.5);
        state.start_impulse(start, false);
        state.start_impulse(Vec3::new(1.5, 69.0, 3.5), true);
        assert_eq!(state.impulse_grace, 40);
        state.impulse_grace -= 3;
        let mut disk = PlayerData::default();
        state.write(&mut disk);
        let mut state = CarriedSave::of(&disk);
        assert_eq!(state.impulse_impact, Some(start));
        assert_eq!(state.impulse_grace, 37);
        state.reset_impulse_context();
        state.write(&mut disk);
        assert_eq!(CarriedSave::of(&disk).impulse_impact, None);
        assert_eq!(CarriedSave::of(&disk).impulse_grace, 0);
    }

    #[test]
    fn saved_locator_icon_follows_live_changes_and_reset() {
        use mc_bamboo_nbt::Tag;
        let mut player = Player::new(
            crate::inbound::PlayerId(1),
            uuid::Uuid::nil(),
            "Kitten".into(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            mc_bamboo_core::Vec3::default(),
        );
        let mut disk = runtime_player_data(&player);
        disk.preserved.push((
            "locator_bar_icon".to_owned(),
            mc_bamboo_nbt::parse_snbt("{style:'bowtie',color:1}").unwrap(),
        ));
        restore_inventory(&mut player, &disk);
        assert_eq!(
            player.waypoints.icon.style.as_deref(),
            Some("minecraft:bowtie")
        );
        player.waypoints.icon.color = Some(0x123456);
        let saved = PlayerData::decode(&runtime_player_data(&player).encode()).unwrap();
        let entries: Vec<_> = saved
            .preserved
            .iter()
            .filter(|(key, _)| key == "locator_bar_icon")
            .collect();
        assert_eq!(entries.len(), 1);
        assert!(matches!(&entries[0].1, Tag::Compound(_)));
        restore_inventory(&mut player, &saved);
        assert_eq!(player.waypoints.icon.color, Some(0x123456));
        player.waypoints.icon = Default::default();
        let reset = runtime_player_data(&player);
        assert!(
            !reset
                .preserved
                .iter()
                .any(|(name, _)| name == "locator_bar_icon")
        );
    }

    #[test]
    fn fall_flying_round_trips_through_player_data() {
        let mut player = Player::new(
            crate::inbound::PlayerId(1),
            uuid::Uuid::nil(),
            "Glider".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            mc_bamboo_core::Vec3::default(),
        );
        player.sync.set_fall_flying(true);
        let data = runtime_player_data(&player);
        assert!(data.fall_flying);
        player.sync.set_fall_flying(false);
        restore_inventory(&mut player, &data);
        assert!(player.sync.is_fall_flying());
    }

    /// 盔甲和副手要活过一次存盘再进服。官方 `Inventory.save` 只写 0..35 的物品，
    /// 装备在 `LivingEntity` 的 `equipment` 复合标签里（`EntityEquipment.CODEC`，
    /// 键是 `head` / `chest` / `legs` / `feet` / `offhand`）。
    ///
    /// Armour and the offhand item must survive a save and rejoin. Vanilla
    /// `Inventory.save` writes only item slots 0..35; equipment lives in
    /// `LivingEntity`'s `equipment` compound (`EntityEquipment.CODEC`, keyed by
    /// `head` / `chest` / `legs` / `feet` / `offhand`).
    #[test]
    fn armour_and_offhand_survive_a_save_and_rejoin() {
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;
        use mc_bamboo_storage::player_data::field;

        let fresh = || {
            Player::new(
                crate::inbound::PlayerId(1),
                uuid::Uuid::nil(),
                "Knight".to_owned(),
                GameMode::Survival,
                mc_bamboo_protocol::packet::play::ClientInformation::default(),
                mc_bamboo_core::Vec3::default(),
            )
        };
        let mut player = fresh();
        // 菜单槽 5..8 是头、胸、腿、脚，45 是副手，36 是快捷栏第一格。
        // Menu slots 5..8 are head, chest, legs, feet; 45 is the offhand; 36 is hotbar 0.
        player.inventory.slots[5] = ItemStack::new(items::DIAMOND_HELMET, 1);
        player.inventory.slots[6] = ItemStack::new(items::DIAMOND_CHESTPLATE, 1);
        player.inventory.slots[7] = ItemStack::new(items::DIAMOND_LEGGINGS, 1);
        player.inventory.slots[8] = ItemStack::new(items::DIAMOND_BOOTS, 1);
        player.inventory.slots[45] = ItemStack::new(items::SHIELD, 1);
        player.inventory.slots[36] = ItemStack::new(items::DIAMOND, 3);

        let data = runtime_player_data(&player);
        let root = data.encode();
        let equipment = field(&root, "equipment").expect("equipment is written");
        for key in ["head", "chest", "legs", "feet", "offhand"] {
            assert!(field(equipment, key).is_some(), "equipment.{key}");
        }
        let Some(mc_bamboo_nbt::Tag::List(inventory)) = field(&root, "Inventory") else {
            panic!("Inventory is a list");
        };
        assert_eq!(inventory.len(), 1, "Inventory holds only item slots 0..35");

        let loaded = PlayerData::from_gzip(&data.to_gzip().unwrap()).unwrap();
        let mut restored = fresh();
        restore_inventory(&mut restored, &loaded);
        for slot in [5, 6, 7, 8, 45, 36] {
            assert_eq!(
                restored.inventory.slots[slot], player.inventory.slots[slot],
                "menu slot {slot}"
            );
        }
    }

    /// 进服位置取所在的方块：负坐标也向下取整，不能挪到相邻的方块里。
    ///
    /// The join position is the block the player stood in: negative coordinates
    /// floor too instead of moving one block over.
    #[test]
    fn a_saved_position_maps_to_the_block_it_is_in() {
        use mc_bamboo_core::BlockPos;
        assert_eq!(
            saved_block_pos([-10.7, 64.0, -0.3]),
            BlockPos::new(-11, 64, -1)
        );
        assert_eq!(
            saved_block_pos([10.7, -59.5, 0.3]),
            BlockPos::new(10, -60, 0)
        );
        assert_eq!(
            saved_block_pos([-16.0, 70.9, -32.0]),
            BlockPos::new(-16, 70, -32)
        );
    }

    /// 官方存档里 Bamboo 没有建模的内容（配方书
    /// `recipeBook`、`seenCredits`、`previousPlayerGameType`、监守者警告等级）在
    /// 玩家进服再存盘以后必须还在：存盘是从运行时状态重新造一份 `PlayerData`，
    /// 读盘带来的这些东西要跟着玩家走。
    ///
    /// What a vanilla save holds that Bamboo does not model (`recipeBook`, `seenCredits`, `previousPlayerGameType`, the warden
    /// warning level) must still be there after the player joins and is saved:
    /// a save rebuilds `PlayerData` from runtime state, so what was loaded has to
    /// travel with the player.
    #[test]
    fn unmodelled_save_keys_survive_a_join_and_save() {
        use mc_bamboo_nbt::Tag;

        let preserved = vec![(
            "recipeBook".to_owned(),
            Tag::Compound(vec![(
                "recipes".to_owned(),
                Tag::List(vec![Tag::String("minecraft:oak_planks".to_owned())]),
            )]),
        )];
        let disk = PlayerData {
            preserved,
            nested_preserved: vec![("abilities/bamboo:extra".to_owned(), Tag::Byte(1))],
            seen_credits: true,
            previous_game_type: Some(1),
            warden_spawn_tracker: mc_bamboo_storage::player_data::WardenSpawnTracker {
                warning_level: 2,
                ..Default::default()
            },
            spawn_extra_particles_on_fall: true,
            respawn: Some(mc_bamboo_storage::player_data::RespawnConfig {
                dimension: "minecraft:the_nether".to_owned(),
                pos: [12, 70, -8],
                yaw: 90.0,
                pitch: 0.0,
                forced: false,
            }),
            entered_nether_pos: Some([1.5, 64.0, -3.25]),
            last_death_location: Some(("minecraft:the_end".to_owned(), [4, 50, 6])),
            ..PlayerData::default()
        };
        let loaded = PlayerData::from_gzip(&disk.to_gzip().unwrap()).unwrap();

        let mut player = Player::new(
            crate::inbound::PlayerId(1),
            uuid::Uuid::nil(),
            "Migrant".to_owned(),
            GameMode::Survival,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            mc_bamboo_core::Vec3::default(),
        );
        restore_inventory(&mut player, &loaded);
        let saved = runtime_player_data(&player);
        assert_eq!(saved.preserved, loaded.preserved);
        assert_eq!(saved.nested_preserved, loaded.nested_preserved);
        assert!(saved.seen_credits);
        assert_eq!(saved.previous_game_type, Some(1));
        assert_eq!(saved.warden_spawn_tracker.warning_level, 2);
        assert!(saved.spawn_extra_particles_on_fall);
        // 重生点、进下界的位置和上次死亡地点带着各自的维度读进来、写回去。
        // The respawn point, entered-nether position and last death location
        // load and save with their dimensions.
        assert_eq!(saved.respawn, disk.respawn);
        assert_eq!(saved.entered_nether_pos, disk.entered_nether_pos);
        assert_eq!(saved.last_death_location, disk.last_death_location);
    }

    #[test]
    fn menu_and_disk_slot_mappings_are_inverses() {
        // `PlayerData::menu_to_disk` 的合法菜单槽（跳过合成格 0..4）。
        for menu in [5, 6, 7, 8, 9, 20, 35, 36, 40, 44, 45] {
            // 复刻 from_runtime_parts 里的换算，验证往返一致。
            let disk = match menu {
                5..=8 => 36 + (8 - menu),
                9..=35 => menu,
                36..=44 => menu - 36,
                45 => 40,
                _ => unreachable!(),
            } as i32;
            if let Some(back) = disk_to_menu(disk) {
                assert_eq!(back, menu, "slot {disk}");
            }
        }
    }

    #[test]
    fn attributes_save_only_bases_and_permanent_modifiers_and_preserve_high_health() {
        use mc_bamboo_blocks::entity::mob::{
            attributes::{Modifier, Operation},
            effects::EffectInstance,
        };
        use mc_bamboo_core::Vec3;
        use mc_bamboo_data::registries::{attribute, mob_effect};
        use mc_bamboo_protocol::packet::play::{ClientInformation, ENTITY_FLAG_SPRINTING};

        let mut player = Player::new(
            crate::inbound::PlayerId(1),
            uuid::Uuid::nil(),
            "Attr".to_owned(),
            GameMode::Creative,
            ClientInformation::default(),
            Vec3::default(),
        );
        // 修改基础值 + 三种永久修饰符。
        if let Some(inst) = player.attributes.instance(attribute::MAX_HEALTH) {
            inst.base = 30.0;
            inst.modifiers.push(Modifier {
                id: "minecraft:perm_add".to_owned(),
                amount: 10.0,
                operation: Operation::AddValue,
                permanent: true,
            });
        }
        if let Some(inst) = player.attributes.instance(attribute::MOVEMENT_SPEED) {
            inst.modifiers.push(Modifier {
                id: "minecraft:perm_mul_base".to_owned(),
                amount: 0.25,
                operation: Operation::AddMultipliedBase,
                permanent: true,
            });
            inst.modifiers.push(Modifier {
                id: "minecraft:perm_mul_total".to_owned(),
                amount: 0.1,
                operation: Operation::AddMultipliedTotal,
                permanent: true,
            });
        }
        // 加上各种临时修饰符（药水、疾跑、创造触及距离）：绝不能写进磁盘 modifiers。
        player
            .effects
            .add(EffectInstance::with_amplifier(mob_effect::SPEED, 200, 1));
        player.sync.shared_flags |= ENTITY_FLAG_SPRINTING;
        crate::player_attributes::rebuild_player(&mut player, false);
        player.health.health = 36.5;

        let data = runtime_player_data(&player);
        let gzip = data.to_gzip().expect("gzip encodes");
        let loaded_data = PlayerData::from_gzip(&gzip).expect("gzip decodes");

        // 磁盘上不含任何临时修饰符（minecraft:effect.speed / minecraft:sprinting / creative）。
        let nbt_text = format!("{:?}", loaded_data.attributes);
        assert!(!nbt_text.contains("minecraft:effect.speed"), "{nbt_text}");
        assert!(!nbt_text.contains("minecraft:sprinting"), "{nbt_text}");
        assert!(
            !nbt_text.contains("minecraft:creative_mode_block_range"),
            "{nbt_text}"
        );
        assert!(nbt_text.contains("minecraft:perm_add"), "{nbt_text}");

        // 读回新玩家：永久修饰符、修改过的基础值和 36.5 血量都保留。
        let mut restored = Player::new(
            crate::inbound::PlayerId(1),
            uuid::Uuid::nil(),
            "Attr".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::default(),
        );
        restore_inventory(&mut restored, &loaded_data);
        assert_eq!(restored.attributes.base(attribute::MAX_HEALTH), 30.0);
        assert_eq!(restored.attributes.value(attribute::MAX_HEALTH), 40.0);
        assert_eq!(restored.health.health, 36.5);
        let speed = restored
            .attributes
            .get(attribute::MOVEMENT_SPEED)
            .expect("movement_speed");
        assert!(speed.modifier("minecraft:perm_mul_base").is_some());
        assert!(speed.modifier("minecraft:perm_mul_total").is_some());
        // 疾跑没恢复（不存档），但药水效果随 active_effects 恢复并重建了修饰符。
        assert!(speed.modifier("minecraft:sprinting").is_none());
        assert!(speed.modifier("minecraft:effect.speed").is_some());
    }
}
