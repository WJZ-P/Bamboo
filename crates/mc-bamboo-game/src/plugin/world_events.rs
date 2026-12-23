use mc_bamboo_core::ChunkPos;
use mc_bamboo_world::director::{Event as DirectorEvent, RegionId};

use super::*;
use crate::{global::Global, island::MailReport, world_state::Weather};

pub(crate) const CHUNK_EVENTS: mc_bamboo_plugin::HookMask =
    (1 << abi::CHUNK_DELIVERED) | (1 << abi::CHUNK_RECLAIMED);

pub(crate) struct ChunkNotice {
    pub pos: ChunkPos,
    pub island: RegionId,
    generation: u64,
    pub delivered: bool,
}

#[cold]
#[inline(never)]
pub(crate) fn receive_chunk_notices(
    region: &mut Region,
    island: RegionId,
    report: &MailReport,
    first_event: usize,
    first_move: usize,
) {
    let Some(local) = &mut region.plugins else {
        return;
    };
    let queue = &mut local.chunk_events;
    let moves = &report.moves[first_move..];
    let offset = queue.len();
    queue.reserve(moves.len());
    let mut acks = report.events[first_event..].iter().rev();
    for &(pos, delivered) in moves.iter().rev() {
        let generation = acks.find_map(|event| match event {
            DirectorEvent::Delivered {
                pos: at,
                generation,
                ..
            } if delivered && *at == pos => Some(*generation),
            DirectorEvent::Returned {
                pos: at,
                generation,
                ..
            } if !delivered && *at == pos => Some(*generation),
            _ => None,
        });
        if let Some(generation) = generation {
            queue.push(ChunkNotice {
                pos,
                island,
                generation,
                delivered,
            });
        }
    }
    queue[offset..].reverse();
}

#[cold]
#[inline(never)]
pub(crate) fn run_chunk_events(region: &mut Region) {
    let Some(local) = &mut region.plugins else {
        return;
    };
    if local.chunk_events.is_empty() {
        return;
    }
    let dimension = region.dim.index() as u64;
    let mut context = Call::global(
        region.tick.game_time(),
        super::GlobalSnapshot {
            roster: Some(local.session.roster.clone()),
            blocks: Some(local.session.blocks.clone()),
            ..super::GlobalSnapshot::from_view(&region.global)
        },
    );
    for ChunkNotice {
        pos,
        island,
        generation,
        delivered,
    } in local.chunk_events.drain(..)
    {
        if delivered {
            let mut event = abi::ChunkDelivered {
                header: header::<abi::ChunkDelivered>(),
                dimension,
                island,
                x: pos.x,
                z: pos.z,
                generation,
            };
            unsafe {
                local
                    .session
                    .hooks
                    .dispatch(&mut event, &mut context, local.lease.as_deref())
            };
        } else {
            let mut event = abi::ChunkReclaimed {
                header: header::<abi::ChunkReclaimed>(),
                dimension,
                island,
                x: pos.x,
                z: pos.z,
                generation,
            };
            unsafe {
                local
                    .session
                    .hooks
                    .dispatch(&mut event, &mut context, local.lease.as_deref())
            };
        }
    }
    if !context.effects.is_empty() {
        local.bridge.append(context.effects);
    }
}

fn global_event<E: Event>(global: &mut Global, make: impl FnOnce() -> E) -> bool {
    let Some(session) = &global.plugin_session else {
        return false;
    };
    if !session.hooks.listens(E::KIND) {
        return false;
    }
    let mut context = Call::global(global.time().0, super::GlobalSnapshot::from_global(global));
    let mut event = make();
    unsafe { session.hooks.dispatch(&mut event, &mut context, None) };
    global.plugin_world_effects.extend(context.effects);
    event.header().flags & abi::CANCELLED != 0
}

pub(crate) fn console_command(global: &mut Global, line: &str) -> bool {
    global_event(global, || abi::ConsoleCommand {
        header: header::<abi::ConsoleCommand>(),
        text: abi::Str::borrowed(line.strip_prefix('/').unwrap_or(line)),
    })
}

pub(super) fn weather_kind(weather: Weather) -> u8 {
    if !weather.raining {
        abi::WEATHER_CLEAR
    } else if weather.thundering {
        abi::WEATHER_THUNDER
    } else {
        abi::WEATHER_RAIN
    }
}

pub(crate) fn weather(global: &mut Global, before: Weather) {
    let previous = weather_kind(before);
    let weather = weather_kind(global.state().weather);
    if previous != weather {
        global_event(global, || abi::WeatherChange {
            header: header::<abi::WeatherChange>(),
            dimension: DimId::Overworld.index() as u64,
            previous,
            weather,
        });
    }
}

pub(crate) fn time(global: &mut Global, dimension: DimId, previous: i64, time: i64) {
    if previous != time {
        global_event(global, || abi::TimeJump {
            header: header::<abi::TimeJump>(),
            dimension: dimension.index() as u64,
            previous,
            time,
        });
    }
}

pub(crate) fn save(global: &mut Global, reason: u8, flush: bool) {
    let game_tick = global.time().0;
    global_event(global, || abi::WorldSave {
        header: header::<abi::WorldSave>(),
        game_tick,
        reason,
        flush: u8::from(flush),
    });
}

pub(crate) fn reload(global: &mut Global, previous: u64) {
    let generation = global.packs.data.id;
    global_event(global, || abi::DatapackReload {
        header: header::<abi::DatapackReload>(),
        previous,
        generation,
    });
}
