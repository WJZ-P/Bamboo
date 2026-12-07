//! S6 山羊角对拍：玩家按脚本右键 / 松开山羊角，逐刻比使用状态、冷却、统计、耐久和包。
//!
//! S6 goat horn fixture: the player uses or releases a goat horn on scripted ticks; the
//! use state, cooldown, stat, damage and packets are compared per tick.

use crate::{inbound, outgoing, player, player_consume, region};

/// S6 场景。
///
/// The S6 scene.
#[derive(Debug, Clone)]
pub struct ReplayHornUse {
    pub ticks: usize,
    /// 乐器组件：-1 是山羊角的缺省组件，-2 是移除组件，非负数是注册表 ID。`inline` 有值时忽略。
    ///
    /// The instrument: -1 keeps the default, -2 removes it, otherwise a registry id.
    /// Ignored when `inline` is set.
    pub instrument: i32,
    /// 内联乐器 `[音效 ID（-1 是内联的 oracle:horn，固定听距 40）, useDuration 位, range 位,
    /// durabilityDamage]`；带它的山羊角还有 `max_damage` 10、`damage` 0。
    ///
    /// An inline instrument `[sound id (-1 for an inline oracle:horn with a fixed range of
    /// 40), useDuration bits, range bits, durabilityDamage]`; such a horn also carries
    /// `max_damage` 10 and `damage` 0.
    pub inline: Option<[i32; 4]>,
    /// `[刻, 动作]`：0 是右键，1 是松开。
    ///
    /// `[tick, action]`: 0 uses, 1 releases.
    pub actions: Vec<[i32; 2]>,
}

/// S6 逐刻状态。
///
/// S6 per-tick state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HornUseStep {
    /// `useItemRemaining`，没在用时是 0。
    pub using: i32,
    pub active: bool,
    pub cooldown: bool,
    /// `Stats.ITEM_USED` 里山羊角的计数。
    pub used: i32,
    pub damage: i32,
}

/// 每刻的包，顺序为使用者、旁观者。
///
/// Packets per tick, in user then observer order.
pub type HornUsePackets = [Vec<Vec<u8>>; 2];

/// 山羊角的物品堆，按场景挂组件。
fn horn_stack(scene: &ReplayHornUse) -> mc_bamboo_protocol::item::ItemStack {
    use mc_bamboo_data::registries::data_component_type as kinds;
    use mc_bamboo_protocol::components::{
        ComponentPatch, ComponentValue, PatchEntry,
        cursor::Holder,
        value::{Instrument, SoundEvent},
    };
    let mut patch = ComponentPatch::new();
    if let Some([sound, use_duration, range, durability_damage]) = scene.inline {
        let sound = if sound < 0 {
            Holder::Inline(SoundEvent {
                location: "oracle:horn".to_owned(),
                fixed_range: Some(40.0),
            })
        } else {
            Holder::Id(sound)
        };
        patch.put(
            kinds::INSTRUMENT,
            PatchEntry::Set(ComponentValue::Instrument(Holder::Inline(Instrument {
                sound,
                use_duration: f32::from_bits(use_duration as u32),
                range: f32::from_bits(range as u32),
                durability_damage,
                description: mc_bamboo_protocol::text::Component::text(""),
            }))),
        );
        patch.put(
            kinds::MAX_DAMAGE,
            PatchEntry::Set(ComponentValue::MaxDamage(10)),
        );
        patch.put(kinds::DAMAGE, PatchEntry::Set(ComponentValue::Damage(0)));
    } else if scene.instrument == -2 {
        patch.put(kinds::INSTRUMENT, PatchEntry::Removed);
    } else if scene.instrument >= 0 {
        patch.put(
            kinds::INSTRUMENT,
            PatchEntry::Set(ComponentValue::Instrument(Holder::Id(scene.instrument))),
        );
    }
    let (added, removed) = patch.to_opaque();
    mc_bamboo_protocol::item::ItemStack {
        item: mc_bamboo_data::items::GOAT_HORN,
        count: 1,
        bundle_selected: None,
        added,
        removed,
    }
}

/// S6 山羊角场景的正式重放：右键走 [`crate::interaction::on_use_item`]，松开走
/// [`player_consume::release`]，每刻 [`player_consume::tick`] 后推进物品冷却。
///
/// Replay the goat horn through the production use path, the release path and the item
/// tick followed by the cooldown tick.
pub fn replay_horn_use(scene: &ReplayHornUse) -> (Vec<HornUseStep>, Vec<HornUsePackets>) {
    use mc_bamboo_core::{Hand, Vec3};
    use mc_bamboo_data::{items, packets::play::clientbound};
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl inbound::PlayerSink for Capture {
        fn send(&mut self, frames: outgoing::Outgoing) -> bool {
            self.0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend(frames.to_raw_bytes());
            true
        }
        fn close(&mut self) {}
    }
    let take = |capture: &Capture, kinds: &[i32]| -> Vec<Vec<u8>> {
        let bytes = std::mem::take(
            &mut *capture
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        let mut rest = bytes.as_slice();
        let mut out = Vec::new();
        while !rest.is_empty() {
            let Some(bounds) = mc_bamboo_protocol::frame::find_frame(
                rest,
                mc_bamboo_protocol::frame::MAX_FRAME_LEN,
            )
            .ok()
            .flatten() else {
                break;
            };
            let end = bounds.header_len + bounds.payload_len;
            let body = &rest[bounds.header_len..end];
            if mc_bamboo_protocol::codec::decode_varint(body)
                .is_ok_and(|(packet, _)| kinds.contains(&packet))
            {
                out.push(body.to_vec());
            }
            rest = &rest[end..];
        }
        out
    };
    let mut region = region::Region::new(2, 20, false);
    let id = inbound::PlayerId(1 << 24);
    let mut player = player::Player::new(
        id,
        Uuid::from_u128(1),
        "Oracle0".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(0.5, 64.0, 0.5),
    );
    player.random =
        mc_bamboo_blocks::entity::JavaRandom::new(mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED);
    // 官方假世界的 `Level.random` 是 `RandomSource.create(1)`，
    // `soundSeedGenerator` 是 `RandomSource.create(12345)`。
    // The vanilla fake world seeds `Level.random` with 1 and `soundSeedGenerator` with 12345.
    region.random = mc_bamboo_blocks::LevelRandom::new(1);
    region.sound_seed_generator = mc_bamboo_blocks::LevelRandom::new(12345);
    let slot = player.inventory.hand_slot(Hand::Main);
    player.inventory.slots[slot] = horn_stack(scene);
    player.inventory.set_state_id(1);
    let capture = Capture::default();
    let observer_id = inbound::PlayerId(id.0 + 1);
    let observer = Capture::default();
    region.links.add(observer_id, Box::new(observer.clone()));
    region.insert_player(player::Player::new(
        observer_id,
        Uuid::from_u128(2),
        "Observer".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(1.5, 64.0, 0.5),
    ));
    region.links.add(id, Box::new(capture.clone()));
    region.insert_player(player);
    region.links.flush();
    let user_kinds = [
        clientbound::COOLDOWN,
        clientbound::ENTITY_EVENT,
        clientbound::SOUND,
        clientbound::SOUND_ENTITY,
    ];
    let observer_kinds = [clientbound::SOUND, clientbound::SOUND_ENTITY];
    let _ = take(&capture, &user_kinds);
    let _ = take(&observer, &observer_kinds);

    let step_of = |region: &region::Region| -> HornUseStep {
        let p = &region.players[&id];
        let held = p.inventory.held(Hand::Main);
        HornUseStep {
            using: p.use_item.as_ref().map_or(0, |using| using.remaining),
            active: p.use_item.is_some(),
            cooldown: crate::ender_pearl::on_cooldown(p, held),
            used: p.item_use_stats.item_used(items::GOAT_HORN),
            damage: mc_bamboo_blocks::durability::damage_of(held).unwrap_or(0),
        }
    };
    let mut steps = vec![step_of(&region)];
    let mut packets = vec![[Vec::new(), Vec::new()]];
    let mut sequence = 0;
    for tick in 1..=scene.ticks {
        for &[at, action] in &scene.actions {
            if usize::try_from(at).ok() != Some(tick) {
                continue;
            }
            if action == 0 {
                sequence += 1;
                crate::interaction::on_use_item(&mut region, id, Hand::Main, sequence, (0.0, 0.0));
            } else {
                player_consume::release(&mut region, id);
            }
        }
        player_consume::tick(&mut region);
        // `Player.tick` 的 `cooldowns.tick()`。
        crate::ender_pearl::tick(&mut region);
        steps.push(step_of(&region));
        region.links.flush();
        packets.push([
            take(&capture, &user_kinds),
            take(&observer, &observer_kinds),
        ]);
    }
    (steps, packets)
}
