//! 坐垫场景对拍的 Bamboo 一侧：和 `EntityOracle.java` 的坐垫场景摆同样的方块、玩家和动作，
//! 每步记下结果、坐垫、掉落物、音效、乘客和玩家位置。只给对拍工具用。
//!
//! The Bamboo side of the cushion scenes in `EntityOracle.java`: the same blocks,
//! player and actions, recording the result, cushions, drops, sounds, passengers
//! and player position after every step. Only the oracle uses it.

use mc_bamboo_blocks::{InteractionResult, entity::KindPublic};
use mc_bamboo_core::{Hand, Vec3};

use crate::{decor::interact, inbound::PlayerId, interaction, region::Region};

/// 坐垫场景对拍的一步：结果、场上的坐垫、这一步新掉出的物品、听到的音效、乘客和玩家。
///
/// One step of a cushion scene: the result, the cushions present, items dropped
/// in this step, the sounds heard, the passengers and the player.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq)]
pub struct CushionStep {
    pub label: String,
    /// `success` / `success_server` / `consume` / `fail` / `pass`，没有结果的步骤是空串。
    pub result: String,
    /// 每个坐垫：位置 x/y/z 的位、朝向的位、颜色、贴附格 x/y/z。
    pub cushions: Vec<[i64; 8]>,
    /// 新掉出的物品：物品 ID、数量、自定义名（SNBT，没有是空串）、位置 x/y/z 的位。
    pub items: Vec<(i32, i32, String, [i64; 3])>,
    /// 这一步发给玩家的音效名。
    pub sounds: Vec<String>,
    /// 第一个坐垫上坐着几个人。
    pub passengers: usize,
    /// 玩家没在骑时的位置 x/y/z 的位；骑着时是空表（官方的坐姿位置另扣了玩家的载具挂点）。
    pub player: Vec<i64>,
    /// 主手的数量。
    pub held: i32,
}

fn result_name(result: InteractionResult) -> &'static str {
    match result {
        InteractionResult::Success => "success",
        InteractionResult::SuccessServer => "success_server",
        InteractionResult::Consume => "consume",
        InteractionResult::Fail => "fail",
        InteractionResult::Pass | InteractionResult::TryEmptyHandInteraction => "pass",
    }
}

/// 从抓到的帧里挑出 `sound` 包，按注册表名列出来。
///
/// The `sound` packets among the captured frames, by registry name.
fn sound_names(frames: &[u8]) -> Vec<String> {
    use mc_bamboo_protocol::components::cursor::Cursor;
    let mut names = Vec::new();
    let mut cursor = Cursor::new(frames);
    while !cursor.remaining().is_empty() {
        let Ok(length) = cursor.varint() else {
            break;
        };
        let Ok(body) = cursor.bytes(length.max(0) as usize) else {
            break;
        };
        let mut packet = Cursor::new(body);
        if packet.varint().ok() != Some(mc_bamboo_data::packets::play::clientbound::SOUND) {
            continue;
        }
        if let Ok(holder) = packet.varint()
            && let Some(sound) =
                mc_bamboo_data::sounds::SOUND_EVENTS.get((holder - 1).max(0) as usize)
        {
            names.push(sound.name.to_owned());
        }
    }
    names
}

/// 官方 `CushionOracle` 场景的 Bamboo 版：同样的方块、玩家和动作，每步记下可比的事实。
///
/// The Bamboo side of the official cushion scenes: the same blocks, player and
/// actions, with the comparable facts recorded after every step.
#[doc(hidden)]
pub fn replay_cushion_scene(name: &str) -> Result<Vec<CushionStep>, String> {
    use mc_bamboo_blocks::{BlockHit, ItemExchange};
    use mc_bamboo_core::{BlockPos, Direction};
    use mc_bamboo_data::{blocks, items, registries::data_component_type};
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry, text::checked_component},
        item::ItemStack,
        packet::play::GameMode,
    };

    use crate::player::Player;

    let mut region = Region::new(2, 20, false);
    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        uuid::Uuid::from_u64_pair(1, 9),
        "CushionOracle".to_owned(),
        GameMode::Survival,
        mc_bamboo_protocol::packet::play::ClientInformation::default(),
        Vec3::new(0.5, 64.0, 3.5),
    );
    player.yaw = 170.0;
    let mut patch = ComponentPatch::new();
    let seat = checked_component(&mc_bamboo_nbt::Tag::String("Seat".to_owned()))
        .ok_or("bad custom name")?;
    patch.put(
        data_component_type::CUSTOM_NAME,
        PatchEntry::Set(ComponentValue::CustomName(seat)),
    );
    let (added, removed) = patch.to_opaque();
    let hand_slot = player.inventory.hand_slot(Hand::Main);
    player.inventory.slots[hand_slot] = ItemStack {
        item: items::RED_CUSHION,
        count: 3,
        added,
        removed,
        bundle_selected: None,
    };
    region.insert_player(player);
    let capture = crate::boat_facts::Capture::default();
    region.links.add(id, Box::new(capture.clone()));
    region
        .chunks
        .set_block(BlockPos::new(0, 63, 0), blocks::STONE);
    region
        .chunks
        .set_block(BlockPos::new(2, 63, 0), blocks::STONE);
    region
        .chunks
        .set_block(BlockPos::new(2, 64, 0), blocks::STONE);
    region
        .chunks
        .set_block(BlockPos::new(4, 63, 0), blocks::COMPOSTER);

    let mut steps = Vec::new();
    let mut known: std::collections::BTreeSet<i32> = region.entities.ids().into_iter().collect();
    let mut record = |region: &mut Region, label: &str, result: Option<InteractionResult>| {
        region.links.flush();
        let sounds = sound_names(&capture.take());
        let mut cushions = Vec::new();
        let mut items = Vec::new();
        let mut passengers = None;
        for uid in region.entities.ids() {
            let Some(public) = region.entities.public_at(uid) else {
                continue;
            };
            if public.removed {
                continue;
            }
            match &public.kind {
                KindPublic::Cushion(cushion) => {
                    passengers.get_or_insert(cushion.passengers.len());
                    cushions.push([
                        public.position.x.to_bits() as i64,
                        public.position.y.to_bits() as i64,
                        public.position.z.to_bits() as i64,
                        i64::from(public.yaw.to_bits()),
                        i64::from(cushion.color),
                        i64::from(cushion.pos.x),
                        i64::from(cushion.pos.y),
                        i64::from(cushion.pos.z),
                    ]);
                }
                KindPublic::Item { stack, .. } if !known.contains(&uid) => {
                    let name = mc_bamboo_blocks::entity::hanging::stack_custom_name(stack)
                        .map(|tag| tag.to_snbt())
                        .unwrap_or_default();
                    items.push((
                        stack.item,
                        stack.count,
                        name,
                        [
                            public.position.x.to_bits() as i64,
                            public.position.y.to_bits() as i64,
                            public.position.z.to_bits() as i64,
                        ],
                    ));
                }
                _ => {}
            }
        }
        known = region.entities.ids().into_iter().collect();
        let player = region.players.get(&id).expect("场景里的玩家");
        let position = player.position();
        steps.push(CushionStep {
            label: label.to_owned(),
            result: result.map(result_name).unwrap_or_default().to_owned(),
            cushions,
            items,
            sounds,
            passengers: passengers.unwrap_or(0),
            player: if player.riding.is_passenger() {
                Vec::new()
            } else {
                vec![
                    position.x.to_bits() as i64,
                    position.y.to_bits() as i64,
                    position.z.to_bits() as i64,
                ]
            },
            held: player.inventory.held(Hand::Main).count,
        });
    };
    let place = |region: &mut Region, pos: BlockPos, face: Direction, at: Vec3| {
        let player = region.players.get(&id).expect("场景里的玩家");
        let actor = crate::interaction::actor_of(player, id);
        let stack = player.inventory.held(Hand::Main).clone();
        let outcome = {
            let (mut level, ticks) = region.block_level();
            mc_bamboo_blocks::use_item_on_with_stack(
                &mut level,
                ticks,
                &actor,
                Hand::Main,
                &BlockHit {
                    pos,
                    face,
                    location: at,
                    inside: false,
                },
                &stack,
            )
        };
        interaction::send_effects(region, Some(id), &outcome.effects);
        if outcome.item_exchange == Some(ItemExchange::Shrink) {
            crate::inventory::shrink_held(region, id, Hand::Main);
        }
        outcome.result
    };
    let first_cushion = |region: &Region| {
        region.entities.ids().into_iter().find(|&uid| {
            region.entities.public_at(uid).is_some_and(|public| {
                !public.removed && matches!(public.kind, KindPublic::Cushion(_))
            })
        })
    };
    let set_game_mode = |region: &mut Region, mode: GameMode| {
        if let Some(player) = region.players.get_mut(&id) {
            player.game_mode = mode;
        }
    };
    let top = Vec3::new(0.3, 64.0, 0.7);
    match name {
        "cushion_place" => {
            let result = place(&mut region, BlockPos::new(0, 63, 0), Direction::Up, top);
            record(&mut region, "place", Some(result));
            let result = place(&mut region, BlockPos::new(0, 63, 0), Direction::Up, top);
            record(&mut region, "place_again", Some(result));
            let result = place(
                &mut region,
                BlockPos::new(2, 63, 0),
                Direction::North,
                Vec3::new(2.5, 63.5, 0.0),
            );
            record(&mut region, "place_side", Some(result));
            let result = place(
                &mut region,
                BlockPos::new(2, 63, 0),
                Direction::Up,
                Vec3::new(2.5, 64.0, 0.5),
            );
            record(&mut region, "place_buried", Some(result));
            // 站到堆肥桶正上方往下点：视线穿过桶口落到桶底。
            // Stand right above the composter and click down through its mouth.
            if let Some(player) = region.players.get_mut(&id) {
                player.set_position(&mut region.player_grid, Vec3::new(4.5, 65.0, 0.5));
            }
            let result = place(
                &mut region,
                BlockPos::new(4, 63, 0),
                Direction::Up,
                Vec3::new(4.5, 63.125, 0.5),
            );
            record(&mut region, "place_composter", Some(result));
        }
        "cushion_support_mined" => {
            let result = place(&mut region, BlockPos::new(0, 63, 0), Direction::Up, top);
            record(&mut region, "place", Some(result));
            region
                .chunks
                .set_block(BlockPos::new(0, 63, 0), blocks::AIR);
            for tick in 1..=105 {
                region.start_clock(crate::global::GameTime(tick));
                crate::interaction::run_entity_ticks(0, &mut region, None);
                record(&mut region, &format!("tick {tick}"), None);
            }
        }
        "cushion_punched" => {
            let result = place(&mut region, BlockPos::new(0, 63, 0), Direction::Up, top);
            record(&mut region, "place", Some(result));
            let cushion = first_cushion(&region).ok_or("no cushion placed")?;
            crate::player_attack::on_attack(&mut region, id, cushion);
            record(&mut region, "punch", None);
            let result = place(&mut region, BlockPos::new(0, 63, 0), Direction::Up, top);
            record(&mut region, "place_creative", Some(result));
            set_game_mode(&mut region, GameMode::Creative);
            let cushion = first_cushion(&region).ok_or("no cushion placed")?;
            crate::player_attack::on_attack(&mut region, id, cushion);
            record(&mut region, "punch_creative", None);
        }
        "cushion_sit" => {
            let result = place(&mut region, BlockPos::new(0, 63, 0), Direction::Up, top);
            record(&mut region, "place", Some(result));
            let cushion = first_cushion(&region).ok_or("no cushion placed")?;
            let held = "minecraft:red_cushion";
            let result = interact(&mut region, id, cushion, Hand::Main, false, held);
            record(&mut region, "sit", result);
            let result = interact(&mut region, id, cushion, Hand::Main, false, held);
            record(&mut region, "sit_occupied", result);
            crate::riding::stop_riding(&mut region, id);
            record(&mut region, "stand", None);
            let result = interact(&mut region, id, cushion, Hand::Main, true, held);
            record(&mut region, "sit_sneaking", result);
            let result = interact(&mut region, id, cushion, Hand::Main, false, held);
            record(&mut region, "sit_again", result);
        }
        _ => return Err(format!("unknown cushion scene {name}")),
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::replay_cushion_scene;

    #[test]
    fn placing_checks_the_spot() {
        let steps = replay_cushion_scene("cushion_place").expect("scene");
        let results: Vec<_> = steps.iter().map(|step| step.result.as_str()).collect();
        assert_eq!(results, ["success", "fail", "fail", "fail", "success"]);
        assert_eq!(steps[0].sounds, ["minecraft:entity.cushion.place"]);
        // 堆肥桶里的那个坐在桶底（63.125），颜色是红色 14。
        let inner = steps[4].cushions[1];
        assert_eq!(f64::from_bits(inner[1] as u64), 63.125);
        assert_eq!(inner[4], 14);
        assert_eq!(steps[4].held, 1);
    }

    #[test]
    fn a_cushion_falls_off_on_the_hundred_and_first_tick() {
        let steps = replay_cushion_scene("cushion_support_mined").expect("scene");
        let gone = steps
            .iter()
            .position(|step| step.cushions.is_empty())
            .expect("the cushion drops");
        assert_eq!(steps[gone].label, "tick 101");
        assert_eq!(steps[gone].items.len(), 1);
        assert_eq!(steps[gone].items[0].2, "\"Seat\"");
        assert_eq!(steps[gone].sounds, ["minecraft:entity.cushion.break"]);
    }

    #[test]
    fn punching_drops_unless_creative() {
        let steps = replay_cushion_scene("cushion_punched").expect("scene");
        assert!(steps[1].cushions.is_empty());
        assert_eq!(steps[1].items.len(), 1);
        assert!(steps[3].cushions.is_empty());
        assert!(steps[3].items.is_empty());
        assert_eq!(steps[3].sounds, ["minecraft:entity.cushion.break"]);
    }

    #[test]
    fn sitting_and_standing_up() {
        let steps = replay_cushion_scene("cushion_sit").expect("scene");
        let results: Vec<_> = steps.iter().map(|step| step.result.as_str()).collect();
        assert_eq!(
            results,
            [
                "success",
                "success_server",
                "pass",
                "",
                "pass",
                "success_server"
            ]
        );
        assert_eq!(steps[1].passengers, 1);
        assert_eq!(steps[1].sounds, ["minecraft:entity.cushion.sit"]);
        assert_eq!(steps[3].sounds, ["minecraft:entity.cushion.get_up"]);
        assert_eq!(f64::from_bits(steps[3].player[1] as u64), 64.25);
    }
}
