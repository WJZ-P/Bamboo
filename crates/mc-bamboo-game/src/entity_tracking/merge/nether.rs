//! 下落方块过下界门。 / Falling sand crossing nether portals.

use super::*;

/// 固定下界门出口，比较原地落地、实际通过的副本、冷却与原观察者的全部即时包。
/// Compare source landing, arrivals at a fixed exit, cooldown and all immediate viewer packets.
#[derive(Debug, PartialEq)]
pub struct NetherSand {
    /// 原处方块。 / Source block.
    pub state: u32,
    /// 离开原维度的实体数。 / Departing entities.
    pub copies: usize,
    /// 原维度掉出的沙子。 / Sand items dropped in the source dimension.
    pub drops: usize,
    /// 存活实体的冷却、时间、位置及垂直速度的原始位。 / Cooldown, age, position and vertical velocity bits.
    pub body: Vec<i64>,
    /// 原身观察者收到的包。 / Packets received by the source observer.
    pub packets: Vec<Vec<u8>>,
}

/// 下落方块在同一次移动中接触下界门和地面，或悬空过门。
/// Sweep falling sand through a nether portal, with or without ground in the same move.
pub fn replay_nether_sand(name: &str, threads: usize) -> NetherSand {
    use crate::dimension_change::{TransitTarget, arrive_entities_through_portal};
    use mc_bamboo_blocks::portal_travel::{FoundRectangle, exit_position};
    use mc_bamboo_core::{Axis, DimId};
    use mc_bamboo_data::{blocks, gamerules};

    let (mut region, capture) = scene();
    region.dim = match name {
        "return" => DimId::Nether,
        "from_end" => DimId::End,
        _ => DimId::Overworld,
    };
    region.facts = mc_bamboo_data::dimension::DimensionFacts::of(region.dim);
    if name.starts_with("blocked") || name == "return" {
        let _ = Arc::make_mut(&mut region.global.rules)
            .assign(gamerules::ALLOW_ENTERING_NETHER_USING_PORTALS, "false");
    }
    let pos = BlockPos::new(2, 64, 0);
    if !name.ends_with("air") && !name.starts_with("cooldown") {
        region.chunks.set_block(pos.below(), blocks::STONE);
    }
    if name.ends_with("drop") {
        region.chunks.set_block(pos, blocks::TORCH);
    }
    region.chunks.set_block(pos.above(), blocks::NETHER_PORTAL);
    let mut sand = Entity::falling_block(pos.offset(0, 3, 0), BlockState(blocks::SAND));
    sand.delta.y = -3.0;
    if name.starts_with("cooldown") {
        sand.portal_cooldown = 3;
    }
    if name == "cooldown_player" {
        sand.passengers.push(1);
    }
    let id = region.entities.spawn_row(sand.split());
    sync(&mut region);
    assert!(!capture.take(&mut region).is_empty());
    interaction::run_entity_ticks(threads, &mut region, None);
    let packets = capture.take(&mut region);
    let copies = region
        .dimension_departures
        .iter()
        .map(|trip| trip.rows.len())
        .sum();
    let live = if let Some(trip) = region.dimension_departures.pop() {
        assert_eq!(trip.to, crate::nether_portal::other_side(region.dim));
        assert!(region.entities.public_at(id).is_none());
        let TransitTarget::NetherPortal { axis, relative, .. } = trip.target else {
            panic!("expected nether portal");
        };
        let (width, height) = trip.rows[0].public.kind.dimensions();
        let (point, yaw) = exit_position(
            FoundRectangle {
                min_corner: BlockPos::new(10, 64, 0),
                axis1_size: 2,
                axis2_size: 3,
            },
            Axis::X,
            axis,
            relative,
            width,
            height,
        );
        let (mut target, _) = scene();
        target.dim = trip.to;
        target.facts = mc_bamboo_data::dimension::DimensionFacts::of(target.dim);
        arrive_entities_through_portal(&mut target, trip.rows, trip.persistent_data, point, yaw);
        target.entities.get(id)
    } else {
        region.entities.get(id)
    };
    let body = live.map_or_else(Vec::new, |row| {
        let EntityKind::FallingBlock(data) = &row.kind else {
            panic!("lost sand")
        };
        assert!(data.state.is(blocks::SAND) && !row.removed);
        vec![
            i64::from(row.portal_cooldown),
            i64::from(data.time),
            row.position.x.to_bits() as i64,
            row.position.y.to_bits() as i64,
            row.position.z.to_bits() as i64,
            row.delta.y.to_bits() as i64,
        ]
    });
    let drops = region
        .entities
        .iter()
        .filter(|e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item == items::SAND))
        .count();
    if threads != 0 {
        interaction::release_local_entity_pool();
    }
    NetherSand {
        state: region.chunks.block(pos).unwrap(),
        copies,
        drops,
        body,
        packets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::blocks;

    #[test]
    fn nether_portal_moves_sand_without_source_landing_unless_leaving_the_end() {
        let remove = packet_body(&RemoveEntities {
            entity_ids: &[FIRST_ENTITY_ID],
        });
        for name in ["enter", "return", "air", "from_end", "drop"] {
            let result = replay_nether_sand(name, 0);
            assert_eq!(result, replay_nether_sand(name, 2));
            assert_eq!(result.copies, 1, "{name}");
            assert_eq!(result.state == blocks::SAND, name == "from_end");
            assert_eq!(result.drops, 0);
            assert_eq!(result.body[..2], [300, 1]);
            assert_eq!(result.packets, std::slice::from_ref(&remove));
        }
    }

    #[test]
    fn blocked_or_cooling_sand_still_ticks_at_the_source() {
        for name in [
            "blocked",
            "blocked_drop",
            "blocked_air",
            "cooldown",
            "cooldown_player",
        ] {
            let result = replay_nether_sand(name, 0);
            assert_eq!(result, replay_nether_sand(name, 2));
            assert_eq!(result.copies, 0);
            assert_eq!(result.drops, usize::from(name == "blocked_drop"));
            match name {
                "blocked" => {
                    assert_eq!(result.state, blocks::SAND);
                    assert_eq!(result.packets.len(), 3);
                }
                "blocked_drop" => assert_eq!(result.packets.len(), 1),
                _ => {
                    assert!(result.packets.is_empty());
                    assert_eq!(
                        result.body[0],
                        match name {
                            "cooldown" => 299,
                            "cooldown_player" => 9,
                            _ => 300,
                        }
                    );
                }
            }
        }
    }
}
