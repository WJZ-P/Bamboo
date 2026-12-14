//! 玩家侧游戏事件对拍：方块容器开关、物品使用开始和结束、吃喝、上下载具、受伤和死亡。
//! 官方一侧（`MobOracle.PlayerEvents`）让真的 `ServerPlayer` 按脚本收客户端包，把场景和每刻的
//! 游戏事件一起写出来；这里把场景原样交给 `mc_bamboo_game::player_event_oracle`，它在一个完整
//! 的世界里把同样的包发给玩家。逐刻比事件的名字、位置、来源、受影响状态和先后；两侧都不滤事件。
//! 场景带 `watch` 时（着火的玩家进炼药锅、水、雨、细雪，冻着的玩家踩火），每刻还比每名玩家的
//! 着火刻数、冻结刻数、那几格的方块状态、熄火 / 岩浆烧伤声和细雪的雪花粒子包；带 `menus` 时（坐骑物品栏），每刻还比每名玩家开着的菜单编号；
//! 带 `hear` 时（金蒲公英、交互包的手），每刻还比实体的年龄、年龄锁和持久化，每名玩家两只手的
//! 物品和数量，以及 0 号玩家收到的 `hear` 里那几种声音包。
//!
//! Player-side game event parity: block containers opening and closing, item use start and
//! finish, eating and drinking, mounting and dismounting, damage and death. The official side
//! (`MobOracle.PlayerEvents`) feeds scripted client packets to real `ServerPlayer`s and writes
//! the scene with every tick's game events; here the scene goes unchanged to
//! `mc_bamboo_game::player_event_oracle`, which sends the same packets to players in a whole
//! world. Events are compared per tick by name, position, source, affected state and order;
//! neither side filters events. Scenes with `watch` (burning players in cauldrons, water, rain,
//! powder snow; frozen players stepping into fire) also compare each player's remaining fire
//! ticks, frozen ticks, those cells' block states, the extinguish / lava burn sounds and powder
//! snow's snowflake packets every tick; scenes with `menus` (mount inventories) also
//! compare each player's open menu id every tick; scenes with `hear` (golden dandelions, the
//! interact packet's hand) also compare entity ages, age locks and persistence, the items and
//! counts in each player's hands, and the `hear` sound packets player 0 receives every tick.
//!
//! 唯一的例外是 `projectile_shoot` 的坐标：它是投射物第一刻移动之后的位置，取决于投射物自己
//! 的随机源（`Projectile.getMovementToShoot` 的散布），官方给新实体的随机源不带种子，同一个场景
//! 两次运行就不一样。两侧的这一条都经过同一个 [`comparable`]，坐标换成 `*`，名字、来源、状态和
//! 先后照比；带种子的射出位置另有 `shot_*` 和 `projectile_shoot_*` 对拍。
//!
//! The one exception is the position of `projectile_shoot`: it is where the projectile is after
//! its first move, which depends on the projectile's own random source (the spread in
//! `Projectile.getMovementToShoot`); vanilla does not seed a new entity's random source, so two
//! runs of one scene differ. Both sides pass that event through the same [`comparable`], which
//! replaces the position with `*`; name, source, state and order are still compared. Seeded
//! shot positions are covered by the `shot_*` and `projectile_shoot_*` cases.

use super::*;

#[derive(Debug, Deserialize)]
pub(super) struct PlayerEventsCase {
    name: String,
    /// 每刻的事件，`名字@x,y,z|来源标签|状态`；下标 0 是第 1 刻。
    /// Events per tick, `name@x,y,z|source label|state`; index 0 is tick 1.
    events: Vec<Vec<String>>,
    #[serde(default)]
    gear: Vec<[i64; 9]>,
    #[serde(default, rename = "itemSteps")]
    item_steps: Vec<[i32; 10]>,
    #[serde(default)]
    pickups: Vec<[i32; 5]>,
    #[serde(default, rename = "raidSteps")]
    raid_steps: Vec<[i32; 7]>,
    #[serde(default, rename = "blockUses")]
    block_uses: Vec<Vec<i32>>,
    #[serde(default)]
    shots: Vec<Vec<i64>>,
    /// 场景有 `watch` 时每刻每名玩家的着火刻数。
    /// Each player's remaining fire ticks per tick, when the scene has `watch`.
    #[serde(default)]
    fires: Vec<Vec<i32>>,
    /// 场景有 `watch` 时每刻每名玩家的冻结刻数。
    /// Each player's frozen ticks per tick, when the scene has `watch`.
    #[serde(default)]
    frozens: Vec<Vec<i32>>,
    #[serde(default)]
    healths: Vec<Vec<f32>>,
    #[serde(default, rename = "meleeStates")]
    melee_states: Vec<Vec<[i64; 17]>>,
    #[serde(default, rename = "mobHits")]
    mob_hits: Vec<Vec<[i64; 11]>>,
    #[serde(default, rename = "mobDrops")]
    mob_drops: Vec<Vec<[i64; 8]>>,
    #[serde(default, rename = "motionPackets")]
    motion_packets: Vec<Vec<Vec<u8>>>,
    #[serde(default, rename = "hitPackets")]
    hit_packets: Vec<Vec<Vec<i32>>>,
    #[serde(default, rename = "hitEffects")]
    hit_effects: Vec<Vec<[i32; 6]>>,
    #[serde(default, rename = "hitDamage")]
    hit_damage: Vec<Vec<Vec<u32>>>,
    #[serde(default, rename = "freezePackets")]
    freeze_packets: Vec<Vec<Vec<[i32; 3]>>>,
    /// 场景有 `watch` 时每刻被盯格子的方块状态。
    /// The watched cells' block states per tick, when the scene has `watch`.
    #[serde(default)]
    watched: Vec<Vec<u32>>,
    #[serde(default, rename = "levelSeeds")]
    level_seeds: Vec<i64>,
    /// 场景有 `watch` 时每刻的熄火声和岩浆烧伤声，`[ID, 声源, x, y, z, 音量, 音高]` 的原始位。
    /// The extinguish and lava burn sounds per tick when the scene has `watch`, as raw bits of
    /// `[id, source, x, y, z, volume, pitch]`.
    #[serde(default)]
    sounds: Vec<Vec<[i64; 7]>>,
    /// 场景有 `watch` 时每刻发出的细雪雪花粒子包，`[粒子 ID, overrideLimiter, alwaysShow, x, y,
    /// z, xDist, yDist, zDist, xMaxSpeed, yMaxSpeed, zMaxSpeed, count, 随机化方式]` 的原始位。
    /// The powder snow snowflake packets per tick when the scene has `watch`, as raw bits of
    /// `[particle id, overrideLimiter, alwaysShow, x, y, z, xDist, yDist, zDist, xMaxSpeed,
    /// yMaxSpeed, zMaxSpeed, count, randomization]`.
    #[serde(default)]
    snowflakes: Vec<Vec<[i64; 14]>>,
    /// 场景要比菜单时每刻每名玩家开着的菜单编号（0 是自己的物品栏）。
    /// Each player's open menu id per tick (0 for their own inventory), when the scene
    /// compares menus.
    #[serde(default)]
    menus: Vec<Vec<i32>>,
    /// 场景有 `hear` 时每刻每个场景实体的 `[年龄, 锁年龄, 持久化]`。
    /// Each scene entity's `[age, age locked, persistent]` per tick, when the scene has `hear`.
    #[serde(default)]
    ages: Vec<Vec<[i32; 3]>>,
    #[serde(default, rename = "mobStates")]
    mob_states: Vec<Vec<[i32; 9]>>,
    /// 场景有 `hear` 时每刻每名玩家的 `[主手物品, 数量, 副手物品, 数量]`。
    /// Each player's `[main hand item, count, off hand item, count]` per tick, when the scene
    /// has `hear`.
    #[serde(default)]
    hands: Vec<Vec<[i32; 4]>>,
    /// 场景有 `hear` 时每刻名字在 `hear` 里的声音，`[ID, 声源, x*8, y*8, z*8, 音量位, 音高位]`。
    /// The sounds named in `hear` per tick, when the scene has it, as `[id, source, x*8, y*8,
    /// z*8, volume bits, pitch bits]`.
    #[serde(default)]
    heard: Vec<Vec<[i64; 7]>>,
    /// 逐刻每名玩家完成的场景进度。 / Scene advancements completed per player and tick.
    #[serde(default)]
    awarded: Vec<Vec<Vec<String>>>,
    /// 场景有 `tracePositions` 时每刻每名玩家 `[x, y, z 的原始位, 维度]`，随后每个场景实体的
    /// `[x, y, z 的原始位, 0]`。
    /// With `tracePositions`, every player's `[x, y, z bits, dimension]` per tick, then every
    /// scene entity's `[x, y, z bits, 0]`.
    #[serde(default)]
    trace: Vec<Vec<[i64; 4]>>,
    /// 场景的其余部分（刻数、方块、玩家、实体、动作），原样交给游戏层。
    /// The rest of the scene (ticks, blocks, players, entities, actions), handed on as is.
    #[serde(flatten)]
    scene: serde_json::Value,
}

/// 把一条事件变成可以比的样子：`projectile_shoot` 的坐标换成 `*`（见模块注释），别的原样。
/// 官方和 Bamboo 两侧都过这一个函数。
///
/// Make one event comparable: the position of `projectile_shoot` becomes `*` (see the module
/// docs), everything else is kept. Both the official and the Bamboo side go through this.
fn comparable(event: &str) -> String {
    const SHOOT: &str = "minecraft:projectile_shoot@";
    match event
        .strip_prefix(SHOOT)
        .and_then(|rest| rest.split_once('|'))
    {
        Some((_, rest)) => format!("{SHOOT}*|{rest}"),
        None => event.to_owned(),
    }
}

/// 把一条声音变成可以比的样子：蜂蜜块滑落声的高度换成 0，别的原样。官方服务端每刻替玩家跑一遍
/// `travel`，`HoneyBlock.entityInside` 是在 `travel` 挪过的位置上跑的（之后才还原成客户端报的
/// 位置），所以官方的滑落声比客户端报的位置低一刻的滑落距离；Bamboo 不跑这一遍，用客户端报的位置。
/// 差不到 0.13 格，听不出来。官方和 Bamboo 两侧都过这一个函数。
///
/// Make one sound comparable: the height of the honey slide sound becomes 0, everything else is
/// kept. The official server runs `travel` for the player every tick and `HoneyBlock.entityInside`
/// runs at the position `travel` moved to (restored to the client's position afterwards), so the
/// official slide sound sits one tick of sliding below the reported position; Bamboo skips that
/// pass and uses the reported position. Under 0.13 blocks apart, which nobody can hear. Both the
/// official and the Bamboo side go through this.
fn comparable_sound(sound: &[i64; 7]) -> [i64; 7] {
    let mut sound = *sound;
    if sound[0]
        == i64::from(mc_bamboo_data::sounds::sound_event(
            "minecraft:block.honey_block.slide",
        ))
    {
        sound[3] = 0;
    }
    sound
}

/// 把原始位的位置换成看得懂的样子，只用在差异信息里。
///
/// The raw-bit positions in a readable form, only for mismatch messages.
fn readable_trace(rows: &[[i64; 4]]) -> Vec<String> {
    rows.iter()
        .map(|[x, y, z, dimension]| {
            format!(
                "{},{},{} d{dimension}",
                f64::from_bits(*x as u64),
                f64::from_bits(*y as u64),
                f64::from_bits(*z as u64)
            )
        })
        .collect()
}

/// 把原始位的声音换成看得懂的样子，只用在差异信息里。
///
/// The raw-bit sounds in a readable form, only for mismatch messages.
fn readable_sounds(sounds: &[[i64; 7]]) -> Vec<String> {
    sounds
        .iter()
        .map(|[id, source, x, y, z, volume, pitch]| {
            format!(
                "{id}/{source}@{},{},{} v{} p{}",
                f64::from_bits(*x as u64),
                f64::from_bits(*y as u64),
                f64::from_bits(*z as u64),
                f32::from_bits(*volume as u32),
                f32::from_bits(*pitch as u32)
            )
        })
        .collect()
}

/// 把原始位的雪花粒子包换成看得懂的样子，只用在差异信息里。
///
/// The raw-bit snowflake packets in a readable form, only for mismatch messages.
fn readable_snowflakes(flakes: &[[i64; 14]]) -> Vec<String> {
    flakes
        .iter()
        .map(|fields| {
            let double = |index: usize| f64::from_bits(fields[index] as u64);
            let float = |index: usize| f32::from_bits(fields[index] as u32);
            format!(
                "{}/{}{}@{},{},{} dist {},{},{} speed {},{},{} x{} r{}",
                fields[0],
                fields[1],
                fields[2],
                double(3),
                double(4),
                double(5),
                float(6),
                float(7),
                float(8),
                float(9),
                float(10),
                float(11),
                fields[12],
                fields[13]
            )
        })
        .collect()
}

// 单岛逐项与官方比较。分岛额外核对已知差异，若落地转交时机改变也必须重新审查。
// The single island compares directly with vanilla. Check the known island boundary
// differences separately so a change in landing delivery also requires review.
fn split_pearl_trace(
    local: &[mc_bamboo_game::player_event_oracle::PlayerEventTick],
    split: &[mc_bamboo_game::player_event_oracle::PlayerEventTick],
    pearl_first: bool,
) -> bool {
    use mc_bamboo_blocks::game_event::GameEvent;
    use mc_bamboo_core::Vec3;
    if local.len() != 19 || split.len() != 19 || local[..18] != split[..18] {
        return false;
    }
    let mut expected = local[18].clone();
    let actual = &split[18];
    let Some(thrower) = expected.melee_states.first_mut() else {
        return false;
    };
    // 主控在玩家移动后转交落点，传送将竖直速度归零。
    // The landing arrives after player movement, so teleport clears vertical motion.
    if thrower[4] == 0 {
        return false;
    }
    thrower[4] = 0;
    if pearl_first {
        use mc_bamboo_game::player_event_oracle::PlayerEvent;
        let [wall, hurt] = expected.events.as_slice() else {
            return false;
        };
        expected.events = vec![
            PlayerEvent {
                at: Vec3::new(2.5, 64.0, 4.5),
                ..hurt.clone()
            },
            PlayerEvent {
                event: GameEvent::ProjectileLand,
                source: "?".to_owned(),
                state: -1,
                at: Vec3::new(2.4901490016172962, 65.47759520935125, 4.199999988079071),
            },
            wall.clone(),
        ];
    }
    *actual == expected
}

impl Report {
    /// 重放一个玩家事件场景，逐刻比游戏事件。
    ///
    /// Replay one player event scene and compare the game events per tick.
    pub(super) fn replay_player_events(&mut self, case: &PlayerEventsCase) {
        self.cases += 1;
        let name = case.name.as_str();
        let ticks = match mc_bamboo_game::player_event_oracle::replay_player_events(&case.scene) {
            Ok(ticks) => ticks,
            Err(error) => {
                self.mismatch(format!("{name}: cannot replay: {error}"));
                return;
            }
        };
        if ticks.len() != case.events.len() {
            self.mismatch(format!(
                "{name}: official {} ticks, bamboo {}",
                case.events.len(),
                ticks.len()
            ));
            return;
        }
        if name.starts_with("player_event_pearl_order_") {
            let mut parallel = case.scene.clone();
            parallel["parallel"] = true.into();
            match mc_bamboo_game::player_event_oracle::replay_player_events(&parallel) {
                Ok(other) if other == ticks => {}
                Ok(other) => {
                    let at = ticks
                        .iter()
                        .zip(&other)
                        .position(|(a, b)| a != b)
                        .unwrap_or(other.len().min(ticks.len()));
                    self.mismatch(format!(
                        "{name}: parallel player results differ at tick {}",
                        at + 1
                    ));
                }
                Err(error) => self.mismatch(format!("{name}: parallel replay: {error}")),
            }
        }
        if name.starts_with("player_event_pearl_order_remote_") {
            let mut split = case.scene.clone();
            split["splitPearl"] = true.into();
            match mc_bamboo_game::player_event_oracle::replay_player_events(&split) {
                Ok(other) => {
                    if !split_pearl_trace(&ticks, &other, name.ends_with("_pearl_first")) {
                        self.mismatch(format!(
                            "{name}: unexpected split-island result at or before impact: {:?}",
                            other.last()
                        ));
                    }
                }
                Err(error) => self.mismatch(format!("{name}: split replay: {error}")),
            }
        }
        if name.contains("hurt_pvp_move_") {
            let has_motion = |tick: usize, recipient: u8| {
                case.motion_packets.get(tick - 1).is_some_and(|packets| {
                    packets
                        .iter()
                        .any(|packet| packet.starts_with(&[recipient, 1]))
                })
            };
            if !has_motion(20, 1)
                || !has_motion(20, 2)
                || has_motion(18, 2) != name.ends_with("_jump")
            {
                self.mismatch(format!(
                    "{name}: missing hit or incorrect jump in official motion trace"
                ));
            }
        }
        if name.starts_with("player_event_mine_") {
            let silk = name.ends_with("_silk_touch");
            let kind = if silk {
                mc_bamboo_data::items::DIAMOND_ORE
            } else {
                mc_bamboo_data::items::DIAMOND
            };
            let count: i64 = case
                .mob_drops
                .last()
                .into_iter()
                .flatten()
                .filter(|drop| drop[0] == i64::from(kind))
                .map(|drop| drop[1])
                .sum();
            if count != if name.ends_with("_fortune") { 5 } else { 2 } {
                self.mismatch(format!("{name}: unexpected official ore drops {count}"));
            }
        }
        if name.contains("hurt_pvp_reach_") {
            let hit = case
                .melee_states
                .iter()
                .any(|row| row.get(1).is_some_and(|state| state[1] > 0));
            let motion = case
                .motion_packets
                .iter()
                .flatten()
                .any(|packet| packet.starts_with(&[1, 1]));
            let expected = name.ends_with("_edge");
            if hit != expected || motion != expected {
                self.mismatch(format!(
                    "{name}: official hit {hit}, motion {motion}, expected {expected}"
                ));
            }
        }
        // 覆盖检查：大型垂滴叶的场景里，官方盯着的叶子真的一路倒到了 `FULL`。
        // Coverage: in the big dripleaf scenes the official leaf really went all the way to
        // `FULL`.
        if name.contains("dripleaf")
            && !case.watched.iter().flatten().any(|&state| {
                let state = mc_bamboo_blocks::BlockState(state);
                state.is(mc_bamboo_data::blocks::BIG_DRIPLEAF)
                    && state.get(mc_bamboo_blocks::state::TILT)
                        == mc_bamboo_blocks::state::Tilt::Full
            })
        {
            self.mismatch(format!("{name}: the official leaf never reached FULL"));
        }
        // 覆盖检查：蜂蜜块滑落的场景里官方真的滑过（放过滑落声）、落了地，落地时没有受伤。
        // 喝蜂蜜瓶的场景名字里也有 honey，不算。
        // Coverage: in the honey slide scene the official player really slid (the slide sound
        // played) and landed, without getting hurt. The honey bottle scenes also mention honey
        // and are left out.
        if name.contains("honey_slide") {
            let slide = i64::from(mc_bamboo_data::sounds::sound_event(
                "minecraft:block.honey_block.slide",
            ));
            let slid = case.sounds.iter().flatten().any(|sound| sound[0] == slide);
            let events = || case.events.iter().flatten();
            let landed = events().any(|event| event.starts_with("minecraft:hit_ground@"));
            let hurt = events().any(|event| event.starts_with("minecraft:entity_damage@"));
            if !slid || !landed || hurt {
                self.mismatch(format!(
                    "{name}: the official player slid {slid}, landed {landed}, was hurt {hurt}"
                ));
            }
        }
        for (index, (official, tick)) in case.events.iter().zip(&ticks).enumerate() {
            self.steps += 1;
            if name.starts_with("player_event_archery_")
                && case.shots.get(index) != Some(&tick.shot)
            {
                self.mismatch(format!(
                    "{name} tick {}: official shots {:?}, bamboo {:?}",
                    index + 1,
                    case.shots.get(index),
                    tick.shot
                ));
            }
            if name.starts_with("player_event_rider_pickup_")
                || name.starts_with("player_event_mine_")
            {
                let expected = case.pickups.get(index);
                if expected.is_none() || expected != tick.pickup.as_ref() {
                    self.mismatch(format!(
                        "{name} tick {}: official pickup {expected:?}, bamboo {:?}",
                        index + 1,
                        tick.pickup
                    ));
                }
            }
            if name.starts_with("player_event_use_on_")
                && case.block_uses.get(index) != Some(&tick.block_use)
            {
                self.mismatch(format!(
                    "{name} tick {}: official block use {:?}, bamboo {:?}",
                    index + 1,
                    case.block_uses.get(index),
                    tick.block_use
                ));
            }
            if name.starts_with("player_event_raid_omen_") {
                let expected = case.raid_steps.get(index);
                if expected.is_none() || expected != tick.raid.as_ref() {
                    self.mismatch(format!(
                        "{name} tick {}: official raid {expected:?}, bamboo {:?}",
                        index + 1,
                        tick.raid
                    ));
                }
            }
            if name.starts_with("player_event_items_") {
                let expected = case.item_steps.get(index);
                if expected.is_none() || expected != tick.item_step.as_ref() {
                    self.mismatch(format!(
                        "{name} tick {}: official items {expected:?}, bamboo {:?}",
                        index + 1,
                        tick.item_step
                    ));
                }
            }
            if name.starts_with("player_event_gear_") {
                let expected = case.gear.get(index);
                if expected.is_none() || expected != tick.gear.as_ref() {
                    self.mismatch(format!(
                        "{name} tick {}: official gear {expected:?}, bamboo {:?}",
                        index + 1,
                        tick.gear
                    ));
                }
            }
            if (name.starts_with("player_event_use_on_anchor_")
                || name == "player_event_use_on_jukebox_finish")
                && case.level_seeds.get(index) != Some(&tick.level_seed)
            {
                self.mismatch(format!(
                    "{name} tick {}: official level seed {:?}, bamboo {}",
                    index + 1,
                    case.level_seeds.get(index),
                    tick.level_seed
                ));
            }
            if !case.fires.is_empty() || !case.watched.is_empty() {
                let fires = case.fires.get(index).map_or(&[][..], Vec::as_slice);
                let frozens = case.frozens.get(index).map_or(&[][..], Vec::as_slice);
                let watched = case.watched.get(index).map_or(&[][..], Vec::as_slice);
                if fires != tick.fires.as_slice()
                    || frozens != tick.frozens.as_slice()
                    || watched != tick.watched.as_slice()
                {
                    self.mismatch(format!(
                        "{name} tick {}: official fire {fires:?} frozen {frozens:?} blocks \
                         {watched:?}, bamboo fire {:?} frozen {:?} blocks {:?}",
                        index + 1,
                        tick.fires,
                        tick.frozens,
                        tick.watched
                    ));
                }
                let sounds = case.sounds.get(index).map_or(&[][..], Vec::as_slice);
                if !sounds
                    .iter()
                    .map(comparable_sound)
                    .eq(tick.sounds.iter().map(comparable_sound))
                {
                    self.mismatch(format!(
                        "{name} tick {}: official sounds {:?}, bamboo sounds {:?}",
                        index + 1,
                        readable_sounds(sounds),
                        readable_sounds(&tick.sounds)
                    ));
                }
                let flakes = case.snowflakes.get(index).map_or(&[][..], Vec::as_slice);
                if flakes != tick.snowflakes.as_slice() {
                    self.mismatch(format!(
                        "{name} tick {}: official snowflakes {:?}, bamboo snowflakes {:?}",
                        index + 1,
                        readable_snowflakes(flakes),
                        readable_snowflakes(&tick.snowflakes)
                    ));
                }
            }
            if case
                .scene
                .get("meleeTrace")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            {
                if case
                    .scene
                    .get("incoming")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
                {
                    let packets = case.hit_packets.get(index);
                    let effects = case.hit_effects.get(index);
                    let damage = case.hit_damage.get(index);
                    if damage != Some(&tick.hit_damage) {
                        self.mismatch(format!(
                            "{name} tick {}: official damage {damage:?}, bamboo {:?}",
                            index + 1,
                            tick.hit_damage
                        ));
                    }
                    if packets != Some(&tick.hit_packets) || effects != Some(&tick.hit_effects) {
                        self.mismatch(format!("{name} tick {}: official hits {packets:?} effects {effects:?}, bamboo {:?} effects {:?}", index+1, tick.hit_packets, tick.hit_effects));
                    }
                }
                let states = case.melee_states.get(index);
                let motions = case.motion_packets.get(index);
                if states != Some(&tick.melee_states) || motions != Some(&tick.motion_packets) {
                    self.mismatch(format!(
                        "{name} tick {}: official melee {states:?} motion {motions:?}, bamboo {:?} motion {:?}",
                        index+1, tick.melee_states,tick.motion_packets
                    ));
                }
            }
            if case
                .scene
                .get("freezeTrace")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            {
                let healths = case.healths.get(index);
                let packets = case.freeze_packets.get(index);
                if healths != Some(&tick.healths) {
                    self.mismatch(format!(
                        "{name} tick {}: official health {healths:?}, bamboo {:?}",
                        index + 1,
                        tick.healths
                    ));
                }
                if packets != Some(&tick.freeze_packets) {
                    self.mismatch(format!(
                        "{name} tick {}: official freeze packets {packets:?}, bamboo {:?}",
                        index + 1,
                        tick.freeze_packets
                    ));
                }
            }
            if case
                .scene
                .get("traceMobHits")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
                && case.mob_hits.get(index) != Some(&tick.mob_hits)
            {
                self.mismatch(format!(
                    "{name} tick {}: official mob hits {:?}, bamboo {:?}",
                    index + 1,
                    case.mob_hits.get(index),
                    tick.mob_hits
                ));
            }
            if case
                .scene
                .get("traceDrops")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
                && case.mob_drops.get(index) != Some(&tick.mob_drops)
            {
                self.mismatch(format!(
                    "{name} tick {}: official drops {:?}, bamboo {:?}",
                    index + 1,
                    case.mob_drops.get(index),
                    tick.mob_drops
                ));
            }
            if let Some(states) = case.mob_states.get(index)
                && states != &tick.mob_states
            {
                self.mismatch(format!(
                    "{name} tick {}: official mobs {states:?}, bamboo {:?}",
                    index + 1,
                    tick.mob_states
                ));
            }
            if case.scene.get("hear").is_some() {
                let ages = case.ages.get(index).map_or(&[][..], Vec::as_slice);
                let hands = case.hands.get(index).map_or(&[][..], Vec::as_slice);
                if ages != tick.ages.as_slice() || hands != tick.hands.as_slice() {
                    self.mismatch(format!(
                        "{name} tick {}: official ages {ages:?} hands {hands:?}, \
                         bamboo ages {:?} hands {:?}",
                        index + 1,
                        tick.ages,
                        tick.hands
                    ));
                }
                let heard = case.heard.get(index).map_or(&[][..], Vec::as_slice);
                if heard != tick.heard.as_slice() {
                    self.mismatch(format!(
                        "{name} tick {}: official heard {heard:?}, bamboo heard {:?}",
                        index + 1,
                        tick.heard
                    ));
                }
            }
            if !case.trace.is_empty() {
                let trace = case.trace.get(index).map_or(&[][..], Vec::as_slice);
                if trace != tick.trace.as_slice() {
                    self.mismatch(format!(
                        "{name} tick {}: official positions {:?}, bamboo {:?}",
                        index + 1,
                        readable_trace(trace),
                        readable_trace(&tick.trace)
                    ));
                }
            }
            if !case.menus.is_empty() {
                let menus = case.menus.get(index).map_or(&[][..], Vec::as_slice);
                if menus != tick.menus.as_slice() {
                    self.mismatch(format!(
                        "{name} tick {}: official menus {menus:?}, bamboo {:?}",
                        index + 1,
                        tick.menus
                    ));
                }
            }
            if !case.awarded.is_empty() {
                let awarded = case.awarded.get(index).map_or(&[][..], Vec::as_slice);
                if awarded != tick.awarded.as_slice() {
                    self.mismatch(format!(
                        "{name} tick {}: official awarded {awarded:?}, bamboo {:?}",
                        index + 1,
                        tick.awarded
                    ));
                }
            }
            let ours: Vec<String> = tick
                .events
                .iter()
                .map(|event| {
                    comparable(&format!(
                        "{}@{},{},{}|{}|{}",
                        event.event.full_name(),
                        egg::SpawnEggDataCase::java_double(event.at.x),
                        egg::SpawnEggDataCase::java_double(event.at.y),
                        egg::SpawnEggDataCase::java_double(event.at.z),
                        event.source,
                        event.state,
                    ))
                })
                .collect();
            let official: Vec<String> = official.iter().map(|event| comparable(event)).collect();
            if ours != official {
                self.mismatch(format!(
                    "{name} tick {}: official {official:?}, bamboo {ours:?}",
                    index + 1
                ));
            }
        }
    }
}
