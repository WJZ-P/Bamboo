//! 下界生物的 `SpawnPlacements` 登记和各自的 `checkXxxSpawnRules`，写成不读世界的纯函数。
//!
//! 下界群系的自然刷怪表（`gameplay/natural_mob_spawns`）和下界要塞的 `spawn_overrides`
//! 要等维度骨架接上以后才生效；这里先把每种生物自己的规则照字节码做好、单测钉住，
//! 主世界里 `/summon` 和刷怪笼用到的部分已经从 [`super::natural`] 调过来。
//! 怪物的光照判断按维度的 `MonsterSettings` 取参数（[`MonsterSpawnLight`]），主世界、
//! 下界、末地三份常量和 `DimensionTypes.bootstrap` 一致。
//!
//! The `SpawnPlacements` registrations and `checkXxxSpawnRules` of the nether mobs as pure
//! functions that read no world. The nether biome spawn tables and the fortress
//! `spawn_overrides` only take effect once the dimension skeleton lands; each mob's own rule
//! is ported from the bytecode and pinned by unit tests now, and [`super::natural`] already
//! calls the parts the overworld needs. The monster light test takes its parameters from the
//! dimension's `MonsterSettings` ([`MonsterSpawnLight`]); the three constants match
//! `DimensionTypes.bootstrap`.

use super::MobType;
use crate::random::RandomSource;

/// `SpawnPlacementTypes` 里用到的那一种。
///
/// The `SpawnPlacementTypes` value in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementType {
    /// `SpawnPlacementTypes.ON_GROUND`：脚下能落脚，脚和头两格是可生成的空格。
    ///
    /// `SpawnPlacementTypes.ON_GROUND`: valid footing below, and the feet and head cells
    /// are valid empty spawn blocks.
    OnGround,
}

/// 登记时给的 `Heightmap.Types`。
///
/// The `Heightmap.Types` given at registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementHeightmap {
    /// `Heightmap.Types.MOTION_BLOCKING_NO_LEAVES`。
    MotionBlockingNoLeaves,
}

/// `SpawnPlacements.register(type, placement, heightmap, predicate)` 的前两项。
///
/// The placement and heightmap of `SpawnPlacements.register(type, placement, heightmap,
/// predicate)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnPlacement {
    pub placement: PlacementType,
    pub heightmap: PlacementHeightmap,
}

/// 这几种下界生物在 `SpawnPlacements` 里的登记；不归这里管的种类返回 `None`。
///
/// The `SpawnPlacements` registration of these nether mobs; `None` for other kinds.
pub const fn spawn_placement(kind: MobType) -> Option<SpawnPlacement> {
    match kind {
        // 猪灵蛮兵没有登记（只在堡垒遗迹里随结构生成）。
        // Piglin brutes are not registered (they only come with bastion remnants).
        MobType::MagmaCube
        | MobType::WitherSkeleton
        | MobType::ZombifiedPiglin
        | MobType::Piglin => Some(SpawnPlacement {
            placement: PlacementType::OnGround,
            heightmap: PlacementHeightmap::MotionBlockingNoLeaves,
        }),
        _ => None,
    }
}

/// `MagmaCube.checkMagmaCubeSpawnRules`：只看难度，和平难度不刷，别的什么都不查、不取随机数。
///
/// `MagmaCube.checkMagmaCubeSpawnRules`: difficulty only; peaceful refuses, nothing else is
/// checked and nothing is drawn.
pub const fn check_magma_cube_spawn_rules(difficulty: i32) -> bool {
    difficulty != 0
}

/// `Monster.checkMonsterSpawnRules`（凋灵骷髅登记的就是它）：不忽略光照的生成原因要先
/// [`is_dark_enough_to_spawn`]，然后 `Mob.checkMobSpawnRules`——刷怪笼直接放行，否则脚下
/// 那格 `isValidSpawn`。难度不在这里查（`Builder.notInPeaceful` 在刷怪器里挡）。两个判断
/// 按官方先后懒算，`dark_enough` 取的随机数只在需要时取。
///
/// `Monster.checkMonsterSpawnRules` (the rule registered for wither skeletons): unless the
/// reason ignores light, [`is_dark_enough_to_spawn`] first, then `Mob.checkMobSpawnRules` —
/// spawners pass, otherwise the block below must be `isValidSpawn`. Difficulty is not
/// checked here (`Builder.notInPeaceful` gates it in the spawner). Both checks are lazy in
/// vanilla order, so `dark_enough` only draws when needed.
pub fn check_monster_spawn_rules(
    ignores_light: bool,
    spawner: bool,
    dark_enough: impl FnOnce() -> bool,
    below_is_valid_spawn: impl FnOnce() -> bool,
) -> bool {
    (ignores_light || dark_enough()) && (spawner || below_is_valid_spawn())
}

/// `Monster.isDarkEnoughToSpawn` 用的维度参数：`DimensionType.monsterSpawnLightTest()`
/// 和 `monsterSpawnBlockLightLimit()`。
///
/// The dimension parameters of `Monster.isDarkEnoughToSpawn`:
/// `DimensionType.monsterSpawnLightTest()` and `monsterSpawnBlockLightLimit()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonsterSpawnLight {
    /// `monsterSpawnLightTest` 这个 `IntProvider`。
    pub light_test: LightTest,
    /// `monsterSpawnBlockLightLimit`；15 及以上时不查方块光。
    pub block_light_limit: i32,
}

/// `monsterSpawnLightTest` 的两种取值方式。
///
/// The two shapes of `monsterSpawnLightTest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightTest {
    /// `ConstantInt`：不取随机数。
    Constant(i32),
    /// `UniformInt(min, max)`：`nextInt(max - min + 1) + min`。
    Uniform(i32, i32),
}

impl LightTest {
    /// `IntProvider.sample(random)`。
    pub fn sample(self, random: &dyn RandomSource) -> i32 {
        match self {
            Self::Constant(value) => value,
            Self::Uniform(min, max) => random.next_int_between_inclusive(min, max),
        }
    }
}

impl MonsterSpawnLight {
    /// 主世界：`uniform(0, 7)`，方块光上限 0。
    pub const OVERWORLD: Self = Self {
        light_test: LightTest::Uniform(0, 7),
        block_light_limit: 0,
    };
    /// 下界：常数 7，方块光上限 15（不查方块光）。
    pub const NETHER: Self = Self {
        light_test: LightTest::Constant(7),
        block_light_limit: 15,
    };
    /// 末地：常数 15，方块光上限 0。
    pub const END: Self = Self {
        light_test: LightTest::Constant(15),
        block_light_limit: 0,
    };

    /// 从维度事实表里的 `MonsterSettings` 取，等维度接进刷怪时用它代替上面的常数。
    ///
    /// Read from the `MonsterSettings` of a dimension fact table; the spawner switches
    /// to this instead of the constants above once dimensions reach spawning.
    pub const fn of(facts: &mc_bamboo_data::dimension::DimensionFacts) -> Self {
        let light_test = match facts.monster_spawn_light {
            mc_bamboo_data::dimension::LightTest::Constant(value) => LightTest::Constant(value),
            mc_bamboo_data::dimension::LightTest::Uniform { min, max } => {
                LightTest::Uniform(min, max)
            }
        };
        Self {
            light_test,
            block_light_limit: facts.monster_spawn_block_light_limit,
        }
    }
}

/// `Monster.isDarkEnoughToSpawn`：天空光大于 `nextInt(32)` 不刷；方块光上限小于 15 时方块光
/// 超过上限不刷；最后局部亮度（打雷时 `skyDarken = 10`）不超过 `monsterSpawnLightTest` 的
/// 一次取样。三个亮度按官方的先后懒读，取数顺序和短路照字节码。
///
/// `Monster.isDarkEnoughToSpawn`: sky light above `nextInt(32)` refuses; with a block light
/// limit below 15, block light above it refuses; finally the local brightness (`skyDarken =
/// 10` while thundering) must not exceed one `monsterSpawnLightTest` sample. The three
/// brightness reads are lazy in vanilla order, and draws and short-circuits follow the
/// bytecode.
pub fn is_dark_enough_to_spawn(
    light: MonsterSpawnLight,
    random: &dyn RandomSource,
    sky_brightness: i32,
    block_brightness: impl FnOnce() -> i32,
    local_brightness: impl FnOnce() -> i32,
) -> bool {
    if sky_brightness > random.next_int(32) {
        return false;
    }
    if light.block_light_limit < 15 && block_brightness() > light.block_light_limit {
        return false;
    }
    local_brightness() <= light.light_test.sample(random)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::LegacyRandom;

    #[test]
    fn magma_cubes_spawn_outside_peaceful_only() {
        assert!(!check_magma_cube_spawn_rules(0));
        for difficulty in 1..=3 {
            assert!(check_magma_cube_spawn_rules(difficulty));
        }
        assert_eq!(
            spawn_placement(MobType::MagmaCube),
            Some(SpawnPlacement {
                placement: PlacementType::OnGround,
                heightmap: PlacementHeightmap::MotionBlockingNoLeaves,
            })
        );
        assert_eq!(spawn_placement(MobType::Slime), None);
    }

    /// 凋灵骷髅：`ON_GROUND` 加怪物规则；刷怪笼不看脚下，光照不够时连脚下都不看。
    ///
    /// Wither skeletons: `ON_GROUND` plus the monster rules; spawners skip the footing,
    /// and a failed light test skips it too.
    /// 猪灵和别的下界生物一样站地上、按 `MOTION_BLOCKING_NO_LEAVES`；蛮兵没登记。
    ///
    /// Piglins stand on the ground with `MOTION_BLOCKING_NO_LEAVES` like the other nether
    /// mobs; brutes are not registered.
    #[test]
    fn piglins_are_registered_but_brutes_are_not() {
        assert_eq!(
            spawn_placement(MobType::Piglin),
            Some(SpawnPlacement {
                placement: PlacementType::OnGround,
                heightmap: PlacementHeightmap::MotionBlockingNoLeaves,
            })
        );
        assert_eq!(spawn_placement(MobType::PiglinBrute), None);
    }

    #[test]
    fn wither_skeletons_use_the_monster_rules() {
        assert_eq!(
            spawn_placement(MobType::WitherSkeleton),
            spawn_placement(MobType::MagmaCube)
        );
        assert!(check_monster_spawn_rules(false, false, || true, || true));
        assert!(!check_monster_spawn_rules(false, false, || true, || false));
        assert!(check_monster_spawn_rules(false, true, || true, || false));
        assert!(check_monster_spawn_rules(true, false, || false, || true));
        let mut below_read = false;
        assert!(!check_monster_spawn_rules(
            false,
            false,
            || false,
            || {
                below_read = true;
                true
            }
        ));
        assert!(!below_read);
    }

    /// 三份常数和维度事实表（官方注册表导出的 `MonsterSettings`）一致。
    ///
    /// The three constants match the dimension fact tables exported from the vanilla
    /// registries.
    #[test]
    fn light_constants_match_the_dimension_facts() {
        use mc_bamboo_data::dimension;
        assert_eq!(
            MonsterSpawnLight::of(&dimension::OVERWORLD),
            MonsterSpawnLight::OVERWORLD
        );
        assert_eq!(
            MonsterSpawnLight::of(&dimension::NETHER),
            MonsterSpawnLight::NETHER
        );
        assert_eq!(
            MonsterSpawnLight::of(&dimension::END),
            MonsterSpawnLight::END
        );
    }

    /// 主世界的 `uniform(0, 7)` 等于 `nextInt(8)`；下界常数 7 不取数、不看方块光。
    ///
    /// The overworld `uniform(0, 7)` is `nextInt(8)`; the nether constant 7 draws nothing
    /// and ignores block light.
    #[test]
    fn monster_light_follows_the_dimension_settings() {
        let random = LegacyRandom::new(42);
        let reference = LegacyRandom::new(42);
        let sky_roll = reference.next_int(32);
        let light_roll = reference.next_int(8);
        let dark = is_dark_enough_to_spawn(
            MonsterSpawnLight::OVERWORLD,
            &random,
            0,
            || 0,
            || light_roll,
        );
        assert!(dark && sky_roll >= 0);
        assert_eq!(random.next_long(), reference.next_long());

        // 下界：方块光再亮也不查；局部亮度 7 可以，8 不行；只取 `nextInt(32)` 一次。
        // Nether: block light is ignored; local brightness 7 passes, 8 fails; only the
        // `nextInt(32)` is drawn.
        let random = LegacyRandom::new(7);
        let reference = LegacyRandom::new(7);
        let mut block_read = false;
        assert!(is_dark_enough_to_spawn(
            MonsterSpawnLight::NETHER,
            &random,
            0,
            || {
                block_read = true;
                15
            },
            || 7,
        ));
        assert!(!block_read);
        reference.next_int(32);
        assert_eq!(random.next_long(), reference.next_long());
        assert!(!is_dark_enough_to_spawn(
            MonsterSpawnLight::NETHER,
            &LegacyRandom::new(7),
            0,
            || 15,
            || 8,
        ));

        // 主世界有方块光就不刷，而且不再读局部亮度、不再取第二个数。
        // Any block light refuses in the overworld before the local read and second draw.
        let random = LegacyRandom::new(9);
        let reference = LegacyRandom::new(9);
        let mut local_read = false;
        assert!(!is_dark_enough_to_spawn(
            MonsterSpawnLight::OVERWORLD,
            &random,
            0,
            || 1,
            || {
                local_read = true;
                0
            },
        ));
        assert!(!local_read);
        reference.next_int(32);
        assert_eq!(random.next_long(), reference.next_long());

        // 末地常数 15：局部亮度满格也能刷。
        // The end constant 15 admits full local brightness.
        assert!(is_dark_enough_to_spawn(
            MonsterSpawnLight::END,
            &LegacyRandom::new(3),
            0,
            || 0,
            || 15,
        ));
    }
}
