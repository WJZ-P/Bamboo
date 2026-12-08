//! 玩家左键打船和矿车的对拍：`Player.attack` 对非生物目标那一支（击退音、`hurtOrSimulate`、
//! `causeExtraKnockback` 的 `push`、横扫、攻击音和附魔暴击动画、`doPostAttackEffectsWithItemSource`、
//! 0.1 饥饿，没打进去放 `nodamage`；`damageStatsAndHearts` 只对生物）。官方侧场景见
//! `MobOracle.playVehicleMelee`。两侧都只留音效、粒子、动画、实体事件、伤害事件和（风爆的）爆炸包，
//! 音效包去掉末尾的随机种子（见 `normalize_attack_effect`），排序后逐字节比。
//!
//! Oracle replays for a player left-clicking boats and minecarts: the non-living branch of
//! `Player.attack` (knockback sound, `hurtOrSimulate`, the `push` of `causeExtraKnockback`,
//! sweep, attack sounds and the magic-crit animation, `doPostAttackEffectsWithItemSource`, 0.1
//! exhaustion, or `nodamage` on a failed hit; `damageStatsAndHearts` is for living targets).
//! The reference scene is `MobOracle.playVehicleMelee`. Both sides keep only sound, particle,
//! animate, entity-event, damage-event and explode (wind burst) packets, drop the sound seed
//! (see `normalize_attack_effect`), sort them and compare bytes.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VehicleMeleeCase {
    name: String,
    /// 0 船、1 矿车、2 永久无敌的船……6–13 长矛穿刺，9 下落方块，10–13 `Invulnerable` 的下落方块、
    /// 点燃的 TNT、潜影弹、风弹，14 左键点燃的 TNT（见 `MobOracle.playVehicleMelee`）。
    ///
    /// 0 boat, 1 minecart, 2 permanently invulnerable boat, ...; spear stabs for 6–13, 9 a
    /// falling block, 10–13 an `Invulnerable` falling block, primed TNT, shulker bullet and wind
    /// charge, 14 a left click on primed TNT (see `MobOracle.playVehicleMelee`).
    kind: i32,
    item: i32,
    /// `[附魔名, 等级]`。 / `[enchantment, level]`.
    enchants: Vec<(String, i32)>,
    charge: i32,
    sprint: bool,
    /// 下落距离的原始位。 / The fall distance's raw bits.
    fall: i64,
    ground: bool,
    /// 攻击者这一下收到的包（base64，包 ID + 包体）。
    /// The packets the attacker received for the hit (base64 of id + body).
    packets: Vec<String>,
    /// 目标还在时 `[伤害位, 受伤时间, 受伤方向, dx, dy, dz, 火刻数]`，速度是原始位；下落方块和
    /// 点燃的 TNT 的第一位是有没有 `markHurt`。
    /// `[damage bits, hurt time, hurt dir, dx, dy, dz, fire ticks]` while the target is
    /// present, velocity as raw bits; for falling blocks and primed TNT the first slot is
    /// whether it marked hurt.
    target: Option<[i64; 7]>,
    exhaustion: i32,
    delta: [i64; 3],
    sprinting: bool,
    ticker: i32,
    damage_dealt: i32,
    damage_dealt_dirty: bool,
}

impl Report {
    /// 玩家左键打载具。
    ///
    /// Replay a player left-clicking a vehicle.
    pub(super) fn replay_vehicle_melee(&mut self, case: &VehicleMeleeCase) {
        self.cases += 1;
        let name = case.name.as_str();
        let sample = mc_bamboo_game::boat_facts::replay_vehicle_melee(
            &mc_bamboo_game::boat_facts::VehicleMeleeScene {
                kind: case.kind,
                item: case.item,
                enchants: case.enchants.clone(),
                charge: case.charge,
                sprint: case.sprint,
                fall: f64::from_bits(case.fall as u64),
                ground: case.ground,
            },
        );
        let keep = |bytes: &[u8]| {
            packet_id(bytes).is_some_and(|id| {
                is_attack_effect_packet(id)
                    || id == mc_bamboo_data::packets::play::clientbound::EXPLODE
            })
        };
        let mut official = Vec::new();
        for packet in &case.packets {
            match base64_stub::decode(packet) {
                Ok(bytes) if keep(&bytes) => official.push(normalize_attack_effect(&bytes)),
                Ok(_) => {}
                Err(error) => {
                    self.mismatch(format!("{name}: bad packet {error}"));
                    return;
                }
            }
        }
        let mut ours: Vec<Vec<u8>> = sample
            .packets
            .iter()
            .filter(|bytes| keep(bytes))
            .map(|bytes| normalize_attack_effect(bytes))
            .collect();
        official.sort();
        ours.sort();
        let checks: [(&str, String, String); 8] = [
            (
                "packets",
                format!("{:?}", official.iter().map(|b| hex(b)).collect::<Vec<_>>()),
                format!("{:?}", ours.iter().map(|b| hex(b)).collect::<Vec<_>>()),
            ),
            (
                "target",
                format!("{:?}", case.target),
                format!("{:?}", sample.target),
            ),
            (
                "exhaustion",
                f32::from_bits(case.exhaustion as u32).to_string(),
                f32::from_bits(sample.exhaustion as u32).to_string(),
            ),
            (
                "delta",
                format!("{:?}", case.delta.map(|v| f64::from_bits(v as u64))),
                format!("{:?}", sample.delta.map(|v| f64::from_bits(v as u64))),
            ),
            (
                "sprinting",
                case.sprinting.to_string(),
                sample.sprinting.to_string(),
            ),
            ("ticker", case.ticker.to_string(), sample.ticker.to_string()),
            (
                "damageDealt",
                case.damage_dealt.to_string(),
                sample.damage_dealt.to_string(),
            ),
            (
                "damageDealtDirty",
                case.damage_dealt_dirty.to_string(),
                sample.damage_dealt_dirty.to_string(),
            ),
        ];
        for (what, official, ours) in checks {
            self.steps += 1;
            if official != ours {
                self.mismatch(format!("{name} {what}: official {official}, bamboo {ours}"));
            }
        }
    }
}
