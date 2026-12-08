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
    /// 场景有 `watch` 时每刻每名玩家的着火刻数。
    /// Each player's remaining fire ticks per tick, when the scene has `watch`.
    #[serde(default)]
    fires: Vec<Vec<i32>>,
    /// 场景有 `watch` 时每刻每名玩家的冻结刻数。
    /// Each player's frozen ticks per tick, when the scene has `watch`.
    #[serde(default)]
    frozens: Vec<Vec<i32>>,
    /// 场景有 `watch` 时每刻被盯格子的方块状态。
    /// The watched cells' block states per tick, when the scene has `watch`.
    #[serde(default)]
    watched: Vec<Vec<u32>>,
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
        for (index, (official, tick)) in case.events.iter().zip(&ticks).enumerate() {
            self.steps += 1;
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
                if sounds != tick.sounds.as_slice() {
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
