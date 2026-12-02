//! 方块逻辑要读的那几条游戏规则。
//!
//! 权威副本在世界线程的 `Global` 上。这里只放方块代码用得到的快照，默认值和
//! `mc-bamboo-data` 里导出的官方表一致。测试和 oracle 不改规则时行为与原来相同。
//!
//! The game rules block logic reads.
//!
//! The authoritative copy lives on the world thread's `Global`. This is only the snapshot
//! block code needs. Defaults match the official table exported into `mc-bamboo-data`.
//! Tests and the oracle keep the old behaviour when they leave the rules alone.

use mc_bamboo_data::gamerules::{self, GameRuleKind, RULES};

/// 方块和流体用到的游戏规则。
///
/// Game rules read by blocks and fluids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockGameRules {
    /// `GameRules.RANDOM_TICK_SPEED`。`ServerLevel.tickChunk` 的第二个参数。
    pub random_tick_speed: i32,
    /// `GameRules.FIRE_SPREAD_RADIUS_AROUND_PLAYER`。`-1` 表示不限距离。
    ///
    /// `-1` means the distance is unlimited.
    pub fire_spread_radius_around_player: i32,
    /// `GameRules.TNT_EXPLODES`。`TntBlock.prime` 和 `wasExploded` 先看它。
    pub tnt_explodes: bool,
    /// `GameRules.BLOCK_DROPS`。`Block.dropResources` 在生成掉落物之前看它。
    ///
    /// `Block.dropResources` checks this before spawning drops.
    pub block_drops: bool,
    /// `GameRules.ENTITY_DROPS`。`FallingBlockEntity.tick` 在 `spawnAtLocation` 之前看它。
    ///
    /// `FallingBlockEntity.tick` checks this before `spawnAtLocation`.
    pub entity_drops: bool,
    /// `WaterFluid.canConvertToSource` 读的 `GameRules.WATER_SOURCE_CONVERSION`。
    pub water_source_conversion: bool,
    /// `LavaFluid.canConvertToSource` 读的 `GameRules.LAVA_SOURCE_CONVERSION`。
    pub lava_source_conversion: bool,
    /// `VineBlock.randomTick` 开头的 `GameRules.SPREAD_VINES`。
    pub spread_vines: bool,
    /// `GameRules.MAX_BLOCK_MODIFICATIONS`。`FillCommand` 用它限制体积。
    pub max_block_modifications: i32,
    /// `GameRules.MAX_SNOW_ACCUMULATION_HEIGHT`。`ServerLevel.tickPrecipitation` 在下雨时读它。
    ///
    /// `ServerLevel.tickPrecipitation` reads this while it is raining.
    pub max_snow_accumulation_height: i32,
    /// `GameRules.SPAWN_MOBS`。`ServerLevel.tickThunder` 在雷击命中时读它。
    pub spawn_mobs: bool,
    /// `GameRules.SPAWN_MONSTERS`。和 `spawn_mobs` 一起决定 `isSpawningMonsters()`。
    pub spawn_monsters: bool,
    /// `GameRules.ENDER_PEARLS_VANISH_ON_DEATH`：主人死后飞行中的珍珠消失。
    pub ender_pearls_vanish_on_death: bool,
    /// `GameRules.SPAWN_PHANTOMS`。`PhantomSpawner.tick` 开头读它。
    ///
    /// `GameRules.SPAWN_PHANTOMS`, read at the top of `PhantomSpawner.tick`.
    pub spawn_phantoms: bool,
    /// `GameRules.SPAWN_WARDENS`。幽匿尖啸体 `canRespond` 读它。
    pub spawn_wardens: bool,
    /// `GameRules.MOB_GRIEFING`。
    pub mob_griefing: bool,
    /// `universalAnger`：中立生物和猪灵被一名玩家惹怒后迁怒所有玩家。
    ///
    /// `universalAnger`: neutral mobs and piglins angered by one player turn on all.
    pub universal_anger: bool,
    /// `forgiveDeadPlayers`：目标玩家死后中立生物和猪灵消气。
    ///
    /// `forgiveDeadPlayers`: neutral mobs and piglins calm down once the player dies.
    pub forgive_dead_players: bool,
    /// `GameRules.MOB_DROPS`：生物死时掉不掉战利品和经验。
    pub mob_drops: bool,
    /// `GameRules.MOB_EXPLOSION_DROP_DECAY`：生物爆炸炸掉的方块按 1/半径 的概率才掉落。
    ///
    /// `GameRules.MOB_EXPLOSION_DROP_DECAY`: blocks broken by a mob explosion drop with
    /// probability 1/radius.
    pub mob_explosion_drop_decay: bool,
    /// `GameRules.BLOCK_EXPLOSION_DROP_DECAY`：方块来源的爆炸（重生锚）按 1/半径 的概率掉落。
    ///
    /// `GameRules.BLOCK_EXPLOSION_DROP_DECAY`: block-caused blasts (respawn anchors) drop
    /// with probability 1/radius.
    pub block_explosion_drop_decay: bool,
    /// `GameRules.TNT_EXPLOSION_DROP_DECAY`：`ExplosionInteraction.TNT` 的爆炸（点燃的 TNT、
    /// TNT 矿车）炸掉的方块按 1/半径 的概率才掉落。
    ///
    /// `GameRules.TNT_EXPLOSION_DROP_DECAY`: blocks broken by a `TNT`-interaction blast (primed
    /// TNT, TNT minecarts) drop with probability 1/radius.
    pub tnt_explosion_drop_decay: bool,
    /// `GameRules.SPAWNER_BLOCKS_WORK`：刷怪笼会不会刷怪（`ServerLevel.isSpawnerBlockEnabled`）。
    ///
    /// `GameRules.SPAWNER_BLOCKS_WORK`: whether spawners work.
    pub spawner_blocks_work: bool,
    /// `GameRules.PROJECTILES_CAN_BREAK_BLOCKS`：`Projectile.mayBreak` 读它（打碎紫颂花、饰纹
    /// 陶罐和滴水石锥）。
    ///
    /// `GameRules.PROJECTILES_CAN_BREAK_BLOCKS`, read by `Projectile.mayBreak` (breaking
    /// chorus flowers, decorated pots and pointed dripstone).
    pub projectiles_can_break_blocks: bool,
    /// `GameRules.MAX_ENTITY_CRAMMING`：`pushEntities` 的挤压伤害上限。
    pub max_entity_cramming: i32,
    /// Bamboo 的 `max_entity_collisions`：每只生物每刻最多处理几次推挤。
    /// 0 = 不限（精确模式）。不是官方游戏规则，不进存档。
    pub max_entity_collisions: usize,
    /// Bamboo 的 `mob_throttle_distance`：降频档起点（到最近玩家的水平距离）。
    /// 0 = 不启用降频档。不是官方游戏规则，不进存档。
    pub mob_throttle_distance: i32,
    /// Bamboo 的 `mob_sleep_distance`：休眠档起点。0 = 不启用休眠档。
    pub mob_sleep_distance: i32,
    /// Bamboo 的 `mob_wakeups_scale`：每刻唤醒名额的倍率（1 = Paper 缺省值）。
    /// 0 按 1 算，防止配置写坏让整套唤醒失效。
    pub mob_wakeups_scale: usize,
    /// Bamboo 的独立寻路阶段开关。false = 官方当场同步算（精确模式）。
    /// 不是官方游戏规则，不进存档、不同步客户端。
    pub mob_pathfinding_phase: bool,
    /// 每个岛每刻最多展开的 A* 节点数；0 = 用缺省预算。不进存档。
    pub mob_pathfinding_budget: u32,
    /// 连续寻路失败超过 10 次后 40 刻内不再试（Paper 的数值）。不进存档。
    pub mob_pathfinding_fail_cooldown: bool,
    /// 被困村民降频（照 Purpur 的 lobotomize，缺省关）：四水平邻格均不可通行时按
    /// `villager_lobotomize_interval` 刻运行一次大脑。不进存档、不同步客户端。
    pub villager_lobotomize: bool,
    /// 被困村民大脑运行间隔（刻），推荐 100，至少 1。不进存档。
    pub villager_lobotomize_interval: i32,
    /// 为真时只对已锁定交易（`xp > 0`）的被困村民降频。推荐 true。不进存档。
    pub villager_lobotomize_wait_trade_lock: bool,
    /// 睡觉村民大脑运行间隔（刻）：0 = 关（精确模式），推荐 5。不进存档。
    pub villager_sleep_brain_interval: i32,
}

impl BlockGameRules {
    /// 官方 `new GameRules(FeatureFlags.DEFAULT_FLAGS)` 里这些规则的默认值。
    ///
    /// Defaults from `new GameRules(FeatureFlags.DEFAULT_FLAGS)`.
    pub fn vanilla() -> Self {
        Self {
            random_tick_speed: int_default(gamerules::RANDOM_TICK_SPEED),
            fire_spread_radius_around_player: int_default(
                gamerules::FIRE_SPREAD_RADIUS_AROUND_PLAYER,
            ),
            tnt_explodes: bool_default(gamerules::TNT_EXPLODES),
            block_drops: bool_default(gamerules::BLOCK_DROPS),
            entity_drops: bool_default(gamerules::ENTITY_DROPS),
            water_source_conversion: bool_default(gamerules::WATER_SOURCE_CONVERSION),
            lava_source_conversion: bool_default(gamerules::LAVA_SOURCE_CONVERSION),
            spread_vines: bool_default(gamerules::SPREAD_VINES),
            max_block_modifications: int_default(gamerules::MAX_BLOCK_MODIFICATIONS),
            max_snow_accumulation_height: int_default(gamerules::MAX_SNOW_ACCUMULATION_HEIGHT),
            spawn_mobs: bool_default(gamerules::SPAWN_MOBS),
            spawn_monsters: bool_default(gamerules::SPAWN_MONSTERS),
            ender_pearls_vanish_on_death: bool_default(gamerules::ENDER_PEARLS_VANISH_ON_DEATH),
            spawn_phantoms: bool_default(gamerules::SPAWN_PHANTOMS),
            spawn_wardens: bool_default(gamerules::SPAWN_WARDENS),
            mob_griefing: bool_default(gamerules::MOB_GRIEFING),
            universal_anger: bool_default(gamerules::UNIVERSAL_ANGER),
            forgive_dead_players: bool_default(gamerules::FORGIVE_DEAD_PLAYERS),
            mob_drops: bool_default(gamerules::MOB_DROPS),
            mob_explosion_drop_decay: bool_default(gamerules::MOB_EXPLOSION_DROP_DECAY),
            block_explosion_drop_decay: bool_default(gamerules::BLOCK_EXPLOSION_DROP_DECAY),
            tnt_explosion_drop_decay: bool_default(gamerules::TNT_EXPLOSION_DROP_DECAY),
            spawner_blocks_work: bool_default(gamerules::SPAWNER_BLOCKS_WORK),
            projectiles_can_break_blocks: bool_default(gamerules::PROJECTILES_CAN_BREAK_BLOCKS),
            max_entity_cramming: int_default(gamerules::MAX_ENTITY_CRAMMING),
            max_entity_collisions: 0,
            mob_throttle_distance: 0,
            mob_sleep_distance: 0,
            mob_wakeups_scale: 1,
            mob_pathfinding_phase: false,
            mob_pathfinding_budget: 0,
            mob_pathfinding_fail_cooldown: false,
            villager_lobotomize: false,
            villager_lobotomize_interval: 100,
            villager_lobotomize_wait_trade_lock: true,
            villager_sleep_brain_interval: 0,
        }
    }
}

fn bool_default(index: usize) -> bool {
    let rule = &RULES[index];
    debug_assert!(rule.kind == GameRuleKind::Bool);
    rule.default_bool
}

fn int_default(index: usize) -> i32 {
    let rule = &RULES[index];
    debug_assert!(rule.kind == GameRuleKind::Int);
    rule.default_int
}

/// `Block.dropResources` 会不会生成掉落物。
///
/// 创造模式的 `preventsBlockDrops`（`instabuild`）另外挡住掉落，和这条规则是两回事。
/// 调用方在判断为真时再按战利品表生成物品实体。
///
/// Whether `Block.dropResources` would spawn drops.
///
/// Creative `preventsBlockDrops` (`instabuild`) is a separate gate. Callers spawn the
/// loot-table item entities when this check passes.
pub fn block_drops_allowed(rules: BlockGameRules, prevents_block_drops: bool) -> bool {
    rules.block_drops && !prevents_block_drops
}

/// 用官方序列化过的文本覆盖规则。没列出的规则保持默认值。
///
/// 名字必须是已启用的规则，值必须能被官方参数类型整段吃掉。不影响方块的规则只做校验。
///
/// Overrides rules with officially serialized text. Rules that are absent keep their defaults.
///
/// The name must be an enabled rule, and the value must be consumed by the official argument
/// type. Rules that do not affect blocks are only validated.
pub fn apply_text(rules: &mut BlockGameRules, name: &str, value: &str) -> Result<(), String> {
    let index = gamerules::find(name).ok_or_else(|| format!("unknown game rule {name}"))?;
    let rule = &RULES[index];
    if !rule.enabled {
        return Err(format!("game rule {name} is not enabled"));
    }
    match rule.kind {
        GameRuleKind::Bool => {
            let parsed = parse_bool(value)?;
            assign_bool(rules, rule.name, parsed);
        }
        GameRuleKind::Int => {
            let parsed = parse_int(value, rule.min, rule.max)?;
            assign_int(rules, rule.name, parsed);
        }
    }
    Ok(())
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("invalid boolean {value}")),
    }
}

fn parse_int(value: &str, min: i32, max: i32) -> Result<i32, String> {
    let parsed: i32 = value
        .parse()
        .map_err(|_| format!("invalid integer {value}"))?;
    if parsed < min || parsed > max {
        return Err(format!("integer {parsed} is outside {min}..={max}"));
    }
    Ok(parsed)
}

fn assign_bool(rules: &mut BlockGameRules, name: &str, value: bool) {
    match name {
        "tnt_explodes" => rules.tnt_explodes = value,
        "block_drops" => rules.block_drops = value,
        "entity_drops" => rules.entity_drops = value,
        "water_source_conversion" => rules.water_source_conversion = value,
        "lava_source_conversion" => rules.lava_source_conversion = value,
        "spread_vines" => rules.spread_vines = value,
        "spawn_mobs" => rules.spawn_mobs = value,
        "spawn_phantoms" => rules.spawn_phantoms = value,
        "spawn_wardens" => rules.spawn_wardens = value,
        "mob_griefing" => rules.mob_griefing = value,
        "universal_anger" => rules.universal_anger = value,
        "forgive_dead_players" => rules.forgive_dead_players = value,
        "mob_drops" => rules.mob_drops = value,
        "mob_explosion_drop_decay" => rules.mob_explosion_drop_decay = value,
        "block_explosion_drop_decay" => rules.block_explosion_drop_decay = value,
        "tnt_explosion_drop_decay" => rules.tnt_explosion_drop_decay = value,
        "spawner_blocks_work" => rules.spawner_blocks_work = value,
        "projectiles_can_break_blocks" => rules.projectiles_can_break_blocks = value,
        _ => {}
    }
}

fn assign_int(rules: &mut BlockGameRules, name: &str, value: i32) {
    match name {
        "random_tick_speed" => rules.random_tick_speed = value,
        "fire_spread_radius_around_player" => rules.fire_spread_radius_around_player = value,
        "max_block_modifications" => rules.max_block_modifications = value,
        "max_snow_accumulation_height" => rules.max_snow_accumulation_height = value,
        "max_entity_cramming" => rules.max_entity_cramming = value,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tnt_explosion_drop_decay` 缺省关着，官方文本能把它打开。
    /// `tnt_explosion_drop_decay` defaults off and the official text turns it on.
    #[test]
    fn tnt_explosion_drop_decay_follows_the_rule_text() {
        let mut rules = BlockGameRules::vanilla();
        assert!(!rules.tnt_explosion_drop_decay);
        assert_eq!(
            rules.tnt_explosion_drop_decay,
            RULES[gamerules::TNT_EXPLOSION_DROP_DECAY].default_bool
        );
        apply_text(&mut rules, "minecraft:tnt_explosion_drop_decay", "true").unwrap();
        assert!(rules.tnt_explosion_drop_decay);
    }

    #[test]
    fn vanilla_matches_the_generated_defaults() {
        let rules = BlockGameRules::vanilla();
        assert_eq!(
            rules.random_tick_speed,
            crate::random_tick::DEFAULT_RANDOM_TICK_SPEED
        );
        assert_eq!(
            rules.random_tick_speed,
            RULES[gamerules::RANDOM_TICK_SPEED].default_int
        );
        assert_eq!(
            rules.fire_spread_radius_around_player,
            RULES[gamerules::FIRE_SPREAD_RADIUS_AROUND_PLAYER].default_int
        );
        assert_eq!(
            rules.tnt_explodes,
            RULES[gamerules::TNT_EXPLODES].default_bool
        );
        assert_eq!(
            rules.block_drops,
            RULES[gamerules::BLOCK_DROPS].default_bool
        );
        assert_eq!(
            rules.entity_drops,
            RULES[gamerules::ENTITY_DROPS].default_bool
        );
        assert_eq!(
            rules.water_source_conversion,
            RULES[gamerules::WATER_SOURCE_CONVERSION].default_bool
        );
        assert_eq!(
            rules.lava_source_conversion,
            RULES[gamerules::LAVA_SOURCE_CONVERSION].default_bool
        );
        assert_eq!(
            rules.spread_vines,
            RULES[gamerules::SPREAD_VINES].default_bool
        );
        assert_eq!(
            rules.max_block_modifications,
            RULES[gamerules::MAX_BLOCK_MODIFICATIONS].default_int
        );
        assert_eq!(
            rules.max_snow_accumulation_height,
            RULES[gamerules::MAX_SNOW_ACCUMULATION_HEIGHT].default_int
        );
        assert_eq!(rules.spawn_mobs, RULES[gamerules::SPAWN_MOBS].default_bool);
        assert_eq!(
            rules.spawn_wardens,
            RULES[gamerules::SPAWN_WARDENS].default_bool
        );
    }

    #[test]
    fn text_overrides_reject_unknown_and_out_of_range_values() {
        let mut rules = BlockGameRules::vanilla();
        apply_text(&mut rules, "tnt_explodes", "false").unwrap();
        assert!(!rules.tnt_explodes);
        assert!(apply_text(&mut rules, "no_such_rule", "true").is_err());
        assert!(apply_text(&mut rules, "random_tick_speed", "-1").is_err());
        assert!(apply_text(&mut rules, "tnt_explodes", "TRUE").is_err());
        assert!(apply_text(&mut rules, "max_minecart_speed", "8").is_err());
    }
}
