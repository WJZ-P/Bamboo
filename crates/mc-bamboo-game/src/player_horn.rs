//! 山羊角：官方 `InstrumentItem.use` / `play`。
//!
//! 右键时 `ServerPlayerGameMode.useItem` 先看冷却，冷却中是 `PASS`。再取 `instrument` 组件，
//! 没有就是 `FAIL`；有就 `startUsingItem`，在玩家身上播乐器的音效（`RECORDS`，音量是听距除以
//! 16，跳过吹的人自己），发 `INSTRUMENT_PLAY`，按乐器扣耐久，挂上 `useDuration` 秒的冷却，记
//! `ITEM_USED`，结果是 `CONSUME`（不挥手）。长按到头时 `ServerPlayer.completeUsingItem` 只给
//! 本人发实体事件 9，`finishUsingItem` 原样返回这一堆，然后 `stopUsingItem` 发
//! `ITEM_INTERACT_FINISH`；收尾在 [`crate::player_consume::tick`] 里。
//!
//! The goat horn, vanilla `InstrumentItem.use` / `play`: a cooldown gives `PASS`, a stack
//! without an `instrument` gives `FAIL`; otherwise the player starts using it, the
//! instrument sound plays on the player for everyone else (`RECORDS`, volume = range / 16),
//! `INSTRUMENT_PLAY` is emitted, durability is spent, a cooldown of the use duration is
//! added and `ITEM_USED` is awarded, returning `CONSUME` without a swing. Completing the use
//! only sends entity event 9 to the user and stops using; see
//! [`crate::player_consume::tick`].

use std::collections::BTreeSet;

use mc_bamboo_blocks::{World, game_event::GameEvent};
use mc_bamboo_core::{Hand, Vec3};
use mc_bamboo_data::{items, registries::data_component_type, sounds};
use mc_bamboo_protocol::{
    components::{ComponentValue, cursor::Holder, defaults},
    item::ItemStack,
    packet::play::{Cooldown, EntityEvent, SoundEntity},
};

use crate::{inbound::PlayerId, links::encode_frames, region::Region};

/// `Instrument.range` 除以它得到音量（`InstrumentItem.play`）。
const RANGE_PER_VOLUME: f32 = 16.0;
/// `useDuration` 是秒，乘它得到刻数（`Mth.floor(useDuration * 20)`）。
const TICKS_PER_SECOND: f32 = 20.0;
/// `ServerPlayer.completeUsingItem` 发给本人的实体事件：用完了（`USE_ITEM_COMPLETE`）。
const USE_ITEM_COMPLETE: u8 = 9;

/// 吹响要用的乐器字段。注册表里的乐器和内联定义的乐器都折成这一份。
///
/// The instrument fields a toot needs, whether registered or inline.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Instrument {
    /// 注册表音效 ID；内联音效时是标识符和可选的固定听距。
    sound: Result<i32, (String, Option<f32>)>,
    use_duration: f32,
    range: f32,
    durability_damage: i32,
}

impl Instrument {
    /// `InstrumentItem.getUseDuration` 和冷却刻数：`Mth.floor(useDuration * 20)`。
    fn use_ticks(&self) -> i32 {
        (self.use_duration * TICKS_PER_SECOND).floor() as i32
    }

    /// `play` 里的音量：`range / 16`。
    fn volume(&self) -> f32 {
        self.range / RANGE_PER_VOLUME
    }

    /// `SoundEvent.getRange(volume)`：有固定听距用它，否则音量大于 1 时是 16 × 音量，否则 16。
    fn audible_range(&self) -> f64 {
        let fixed = match &self.sound {
            Ok(sound) => mc_bamboo_data::sounds::SOUND_EVENTS
                .get(*sound as usize)
                .and_then(|event| event.fixed_range),
            Err((_, fixed)) => *fixed,
        };
        let volume = self.volume();
        f64::from(fixed.unwrap_or(if volume > 1.0 {
            RANGE_PER_VOLUME * volume
        } else {
            RANGE_PER_VOLUME
        }))
    }
}

/// `InstrumentItem.getInstrument`：这一堆的 `instrument` 组件（补丁优先，山羊角缺省是
/// `ponder_goat_horn`）。注册表 ID 认不出来时当作没有。
///
/// `InstrumentItem.getInstrument`: the stack's `instrument` component, patch first. An
/// unknown registry id counts as none.
pub(crate) fn instrument_of(stack: &ItemStack) -> Option<Instrument> {
    let patch = stack.patch();
    let ComponentValue::Instrument(holder) =
        defaults::resolve(stack.item, &patch, data_component_type::INSTRUMENT)?
    else {
        return None;
    };
    Some(match holder {
        Holder::Id(id) => {
            let def = mc_bamboo_data::instruments::get(*id)?;
            Instrument {
                sound: Ok(i32::from(def.sound)),
                use_duration: def.use_duration,
                range: def.range,
                durability_damage: def.durability_damage,
            }
        }
        // `Level.playSound` 用 `wrapAsHolder` 包回去：注册表里的音效还是 ID，内联的照原样发。
        // `Level.playSound` wraps the sound again: registered sounds stay ids, inline ones
        // are sent as they are.
        Holder::Inline(inline) => Instrument {
            sound: match &inline.sound {
                Holder::Id(id) => Ok(*id),
                Holder::Inline(event) => Err((event.location.clone(), event.fixed_range)),
            },
            use_duration: inline.use_duration,
            range: inline.range,
            durability_damage: inline.durability_damage,
        },
    })
}

/// 右键山羊角。不是山羊角返回假，交给后面的物品；是山羊角就到此为止（不论成败都不挥手）。
///
/// Right-click with a goat horn. Returns false for other items; a goat horn ends the
/// chain whatever happens, and never swings.
pub(crate) fn use_horn(region: &mut Region, id: PlayerId, hand: Hand) -> bool {
    let Some(player) = region.players.get(&id) else {
        return false;
    };
    let stack = player.inventory.held(hand).clone();
    if stack.item != items::GOAT_HORN {
        return false;
    }
    // `ServerPlayerGameMode.useItem`：冷却中直接 `PASS`。
    if crate::ender_pearl::on_cooldown(player, &stack) {
        return true;
    }
    let Some(instrument) = instrument_of(&stack) else {
        return true;
    };
    let ticks = instrument.use_ticks();
    start_using(region, id, hand, &stack, ticks);
    play(region, id, &instrument);
    if instrument.durability_damage > 0 {
        let amount = instrument.durability_damage;
        crate::durability::run(region, id, hand, |region| {
            let (mut level, ticks) = region.block_level();
            let world = World::new(&mut level, ticks);
            mc_bamboo_blocks::durability::hurt_hand(&world, hand, amount);
        });
    }
    if instrument.use_duration > 0.0 {
        add_cooldown(region, id, &stack, ticks);
    }
    crate::item_use_stats::award(region, id, items::GOAT_HORN);
    true
}

/// `LivingEntity.startUsingItem`：已经在用别的东西时什么都不做。
fn start_using(region: &mut Region, id: PlayerId, hand: Hand, stack: &ItemStack, ticks: i32) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if player.use_item.is_some() || player.weapon_use.is_some() {
        return;
    }
    player.use_item = Some(crate::player_consume::UsingItem {
        hand,
        item: stack.item,
        remaining: ticks,
        total: ticks,
        bundle: false,
    });
    player.sync.metadata_dirty = true;
    crate::player_consume::use_vibration(region, id, stack, GameEvent::ItemInteractStart);
}

/// `InstrumentItem.play`：`level.playSound(player, player, sound, RECORDS, range / 16, 1)`，
/// 种子取 `soundSeedGenerator.nextLong()`，再在玩家脚下发 `INSTRUMENT_PLAY`。
fn play(region: &mut Region, id: PlayerId, instrument: &Instrument) {
    let Some(origin) = region.players.get(&id).map(crate::player::Player::position) else {
        return;
    };
    let seed = region.sound_seed_generator.source().next_long();
    let (sound, inline) = match &instrument.sound {
        Ok(sound) => (*sound, None),
        Err(inline) => (0, Some(inline.clone())),
    };
    let packet = SoundEntity {
        sound,
        inline,
        source: sounds::RECORDS,
        entity_id: id.0,
        volume: instrument.volume(),
        pitch: 1.0,
        seed,
    };
    broadcast(region, id, origin, instrument.audible_range(), packet);
    crate::player_fishing::player_game_event(region, id, GameEvent::InstrumentPlay);
}

/// `ServerLevel.playSeededSound` 的实体版本 → `PlayerList.broadcast`：同维度、不是吹的人、
/// 离玩家不到听距的每个人收一份。听距 256 格会越过岛界，别的岛在交回时补发（同一名玩家只发
/// 一次）。
///
/// `PlayerList.broadcast` for the entity sound: everyone in the dimension within range
/// except the player. 256 blocks crosses islands, so the other islands get it at hand-back,
/// once per player.
fn broadcast(region: &mut Region, except: PlayerId, origin: Vec3, range: f64, packet: SoundEntity) {
    let dim = region.dim;
    let send = move |region: &mut Region, skip: &BTreeSet<PlayerId>| {
        let Region { players, links, .. } = region;
        let mut frames = None;
        for (id, player) in players.iter() {
            if *id == except
                || skip.contains(id)
                || player.dim != dim
                || player.position().distance_to_sqr(origin) >= range * range
            {
                continue;
            }
            links.send_frames(*id, frames.get_or_insert_with(|| encode_frames(&packet)));
        }
    };
    send(region, &BTreeSet::new());
    let sent = region.players.keys().copied().collect();
    region
        .pending_global_sounds
        .push(std::sync::Arc::new(move |other| send(other, &sent)));
}

/// `ItemCooldowns.addCooldown(stack, ticks)`：键是 `use_cooldown` 的冷却组，没有就是物品；
/// `ServerItemCooldowns.onCooldownStarted` 给本人发冷却包。
fn add_cooldown(region: &mut Region, id: PlayerId, stack: &ItemStack, ticks: i32) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let (_, group) = crate::ender_pearl::use_cooldown(stack);
    player.cooldowns.add(stack.item, group.as_deref(), ticks);
    let key = group.map_or(
        crate::item_cooldowns::CooldownKey::Item(stack.item),
        crate::item_cooldowns::CooldownKey::Group,
    );
    region.links.send(
        id,
        &Cooldown {
            group: key.group_name(),
            duration: ticks,
        },
    );
}

/// 这件物品的使用是不是走山羊角的收尾（不吃、不消耗）。
pub(crate) const fn is_horn(item: i32) -> bool {
    item == items::GOAT_HORN
}

/// `ServerPlayer.completeUsingItem` 的第一步：给本人发实体事件 9。之后的
/// `finishUsingItem` 对山羊角原样返回，`stopUsingItem` 由调用方做。
///
/// The first step of `ServerPlayer.completeUsingItem`: entity event 9 to the user. The
/// horn's `finishUsingItem` returns the stack unchanged; the caller stops using.
pub(crate) fn complete(region: &mut Region, id: PlayerId) {
    region.links.send(
        id,
        &EntityEvent {
            entity_id: id.0,
            event: USE_ITEM_COMPLETE,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_protocol::components::{
        ComponentPatch, PatchEntry,
        value::{Instrument as InlineInstrument, SoundEvent},
    };

    fn horn(holder: Option<Holder<InlineInstrument>>) -> ItemStack {
        let mut patch = ComponentPatch::new();
        match holder {
            Some(holder) => patch.put(
                data_component_type::INSTRUMENT,
                PatchEntry::Set(ComponentValue::Instrument(holder)),
            ),
            None => patch.put(data_component_type::INSTRUMENT, PatchEntry::Removed),
        }
        let (added, removed) = patch.to_opaque();
        ItemStack {
            item: items::GOAT_HORN,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        }
    }

    #[derive(Clone, Default)]
    struct Capture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl crate::inbound::PlayerSink for Capture {
        fn send(&mut self, frames: crate::outgoing::Outgoing) -> bool {
            self.0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend(frames.to_raw_bytes());
            true
        }

        fn close(&mut self) {}
    }

    fn region_with(players: &[(i32, Vec3)]) -> (Region, Vec<Capture>) {
        let mut region = Region::new(2, 20, false);
        let mut captures = Vec::new();
        for &(id, at) in players {
            let id = PlayerId(id);
            region.insert_player(crate::player::Player::new(
                id,
                uuid::Uuid::from_u128(id.0 as u128),
                format!("P{}", id.0),
                mc_bamboo_protocol::packet::play::GameMode::Survival,
                mc_bamboo_protocol::packet::play::ClientInformation::default(),
                at,
            ));
            let capture = Capture::default();
            region.links.add(id, Box::new(capture.clone()));
            captures.push(capture);
        }
        (region, captures)
    }

    /// `PlayerList.broadcast`：吹的人自己、听距外、别的维度都收不到；别的岛交回时补发，
    /// 已经收过的不重复。
    #[test]
    fn the_toot_reaches_everyone_in_range_across_islands() {
        let origin = Vec3::new(0.5, 64.0, 0.5);
        let near = Vec3::new(10.5, 64.0, 0.5);
        let far = Vec3::new(300.5, 64.0, 0.5);
        let edge = Vec3::new(200.5, 64.0, 0.5);
        let packet = SoundEntity {
            sound: 845,
            inline: None,
            source: sounds::RECORDS,
            entity_id: 1,
            volume: 16.0,
            pitch: 1.0,
            seed: 3,
        };
        let expected = encode_frames(&packet);
        let (mut region, captures) = region_with(&[(1, origin), (2, near), (3, far)]);
        broadcast(&mut region, PlayerId(1), origin, 256.0, packet);
        region.links.flush();
        let got = |capture: &Capture| capture.0.lock().unwrap().clone();
        assert!(got(&captures[0]).is_empty());
        assert_eq!(got(&captures[1]), expected);
        assert!(got(&captures[2]).is_empty());

        let (mut other, remote) = region_with(&[(2, near), (4, edge), (5, edge)]);
        other.players.get_mut(&PlayerId(5)).unwrap().dim = mc_bamboo_core::DimId::Nether;
        assert_eq!(region.pending_global_sounds.len(), 1);
        region.pending_global_sounds[0](&mut other);
        other.links.flush();
        assert!(got(&remote[0]).is_empty());
        assert_eq!(got(&remote[1]), expected);
        assert!(got(&remote[2]).is_empty());
    }

    /// 缺省的山羊角是 `ponder_goat_horn`：7 秒、256 格、声音 `item.goat_horn.sound.0`。
    #[test]
    fn a_plain_goat_horn_ponders() {
        let instrument = instrument_of(&ItemStack::new(items::GOAT_HORN, 1)).expect("ponder");
        assert_eq!(
            instrument.sound,
            Ok(i32::from(sounds::sound_event(
                "minecraft:item.goat_horn.sound.0"
            )))
        );
        assert_eq!(instrument.use_ticks(), 140);
        assert_eq!(instrument.volume(), 16.0);
        assert_eq!(instrument.audible_range(), 256.0);
        assert_eq!(instrument.durability_damage, 0);
    }

    /// 注册表 ID 按名字排序：`call_goat_horn` 是 1，声音是第 5 个变体。移除了组件就吹不响。
    /// （越界的注册表 ID 在解码时就被拒了，到不了这里。）
    #[test]
    fn registered_instruments_come_from_the_generated_table() {
        let instrument = instrument_of(&horn(Some(Holder::Id(1)))).expect("call");
        assert_eq!(
            instrument.sound,
            Ok(i32::from(sounds::sound_event(
                "minecraft:item.goat_horn.sound.5"
            )))
        );
        assert!(instrument_of(&horn(None)).is_none());
    }

    /// 内联乐器：内联音效照原样发，固定听距优先；音量不到 1 时听距是 16。
    #[test]
    fn inline_instruments_keep_their_sound() {
        let inline = |sound, use_duration, range| {
            horn(Some(Holder::Inline(InlineInstrument {
                sound,
                use_duration,
                range,
                durability_damage: 2,
                description: mc_bamboo_protocol::text::Component::text(""),
            })))
        };
        let custom = instrument_of(&inline(
            Holder::Inline(SoundEvent {
                location: "a:b".to_owned(),
                fixed_range: Some(40.0),
            }),
            2.56,
            64.0,
        ))
        .expect("inline");
        assert_eq!(custom.sound, Err(("a:b".to_owned(), Some(40.0))));
        assert_eq!(custom.use_ticks(), 51);
        assert_eq!(custom.audible_range(), 40.0);
        assert_eq!(custom.durability_damage, 2);
        let quiet = instrument_of(&inline(Holder::Id(7), 1.0, 8.0)).expect("inline");
        assert_eq!(quiet.sound, Ok(7));
        assert_eq!(quiet.volume(), 0.5);
        assert_eq!(quiet.audible_range(), 16.0);
    }
}
