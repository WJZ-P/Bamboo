//! 按坐标给人看、给人听的：粒子、声音和地图画。人在别的岛、或者回调里只有快照时，排给主控，下一刻
//! 由各岛自己发。
//!
//! What people see and hear at a position: particles, sounds and map pictures. For players on other
//! islands, and in callbacks that only have a snapshot, it is queued with the master and each island
//! sends its share next tick.
use std::sync::Arc;

use mc_bamboo_core::Vec3;
use mc_bamboo_data::sounds::{SOUND_EVENTS, SoundSource};
use mc_bamboo_plugin::MapRect;
use mc_bamboo_protocol::packet::play::{
    LevelParticles, MapItemData, MapPatch, Randomization, Sound,
};

use super::{
    super::{world_api::owns_chunk, *},
    Message,
};
use crate::{links::encode_frames, map::MapItemSavedData};

/// 一处要发的：在哪、多远以内、编好的帧。 / One thing to send: where, how far it reaches, its frames.
struct Cue {
    at: Vec3,
    reach: f64,
    frames: Vec<u8>,
}

impl Cue {
    fn heard_from(&self, position: Vec3) -> bool {
        position.distance_to_sqr(self.at) < self.reach * self.reach
    }
}

/// 粒子按人站的那一格的中心算远近，声音按人本身，都照官方。
/// Particles measure from the centre of the viewer's block and sounds from the viewer, as in vanilla.
fn send_near(r: &mut Region, cues: &[Cue], centred: bool) {
    for (&id, player) in &r.players {
        let mut position = player.position();
        if centred {
            position = BlockPos::containing(position).corner();
            position = Vec3::new(position.x + 0.5, position.y + 0.5, position.z + 0.5);
        }
        for cue in cues.iter().filter(|cue| cue.heard_from(position)) {
            r.links.send_frames(id, &cue.frames);
        }
    }
}

fn send_to(r: &mut Region, viewers: &[PlayerId], dim: DimId, frames: &[u8]) {
    if r.dim != dim {
        return;
    }
    for &id in viewers.iter().filter(|id| r.players.contains_key(id)) {
        r.links.send_frames(id, frames);
    }
}

impl Call<'_, '_> {
    /// `viewers` 为空时给附近的人，不然只给点名的，不看远近、只看是不是在同一个维度。
    /// Everyone near when `viewers` is empty; otherwise those named, at any distance in the dimension.
    fn show_cues(
        &mut self,
        dim: DimId,
        cues: Vec<Cue>,
        viewers: Option<&[Handle]>,
        centred: bool,
    ) -> Result<(), Status> {
        let whole = matches!(self.access, Access::World(_));
        let here = match &mut self.access {
            Access::World(world) => world.region_mut(dim),
            Access::Island(region) if region.dim == dim => Some(&mut **region),
            _ => None,
        };
        let Some(viewers) = viewers else {
            // 附近的人一定也在这座岛上：岛和岛隔着好几块区块。`force` 的五百多格就不一定了。
            // Anyone near is on this island too, as islands lie chunks apart. The reach of `force` is
            // too far for that.
            let local = |region: &Region| {
                cues.iter().all(|cue| {
                    let chunk = BlockPos::containing(cue.at).chunk();
                    cue.reach <= 32.0 && owns_chunk(region, chunk, whole)
                })
            };
            return match here {
                Some(region) if whole || local(region) => {
                    send_near(region, &cues, centred);
                    Ok(())
                }
                _ => self.shared()?.deliver(Arc::new(move |r| {
                    if r.dim == dim {
                        send_near(r, &cues, centred);
                    }
                })),
            };
        };
        let mut viewers: Vec<PlayerId> = viewers
            .iter()
            .map(|&viewer| {
                player_id(viewer).ok_or_else(|| fail!(INVALID, "{viewer} is no player handle"))
            })
            .collect::<Result<_, _>>()?;
        let frames: Vec<u8> = cues.into_iter().flat_map(|cue| cue.frames).collect();
        if let Some(region) = here {
            send_to(region, &viewers, dim, &frames);
            viewers.retain(|id| !region.players.contains_key(id));
        }
        if whole || viewers.is_empty() {
            return Ok(());
        }
        self.shared()?
            .deliver(Arc::new(move |r| send_to(r, &viewers, dim, &frames)))
    }

    pub(super) fn particles_everywhere(
        &mut self,
        dim: Handle,
        options: &str,
        points: &[abi::ParticlePoint],
        viewers: Option<&[Handle]>,
        force: bool,
    ) -> Result<(), Status> {
        let dim = dimension(dim)?;
        let mut reader = mc_bamboo_command::StringReader::new(options);
        let parsed = mc_bamboo_command::argument::particle::parse_particle(&mut reader)
            .map_err(|_| fail!(INVALID, "cannot parse the particle {options:?}"))?;
        let particle = parsed
            .as_particle()
            .ok_or_else(|| fail!(INVALID, "there is no particle {options:?}"))?;
        if reader.can_read() {
            return Err(fail!(
                INVALID,
                "text left over after the particle in {options:?}"
            ));
        }
        let cues = points
            .iter()
            .map(|point| Cue {
                at: Vec3::new(point.x, point.y, point.z),
                reach: if force { 512.0 } else { 32.0 },
                frames: encode_frames(&LevelParticles {
                    options: &particle.bytes,
                    override_limiter: force,
                    always_show: force,
                    x: point.x,
                    y: point.y,
                    z: point.z,
                    x_dist: point.dx,
                    y_dist: point.dy,
                    z_dist: point.dz,
                    max_speed: [point.speed; 3],
                    count: point.count,
                    randomization: Randomization::Default,
                }),
            })
            .collect();
        self.show_cues(dim, cues, viewers, true)
    }

    pub(super) fn sound_everywhere(
        &mut self,
        at: abi::Location,
        sound: &str,
        source: u8,
        volume: f32,
        pitch: f32,
        viewers: Option<&[Handle]>,
    ) -> Result<(), Status> {
        let dim = dimension(at.dimension)?;
        let full = if sound.contains(':') {
            sound.to_owned()
        } else {
            format!("minecraft:{sound}")
        };
        let known = SOUND_EVENTS.iter().position(|event| event.name == full);
        let packet = Sound {
            sound: known.unwrap_or(0) as i32,
            inline: known.is_none().then_some(full),
            source: SoundSource::from_id(source),
            x: at.x,
            y: at.y,
            z: at.z,
            volume,
            pitch,
            seed: uuid::Uuid::new_v4().as_u64_pair().0 as i64,
        };
        let cue = Cue {
            at: Vec3::new(at.x, at.y, at.z),
            // `SoundEvent.getRange`。 / `SoundEvent.getRange`.
            reach: f64::from(if volume > 1.0 { 16.0 * volume } else { 16.0 }),
            frames: encode_frames(&packet),
        };
        self.show_cues(dim, vec![cue], viewers, false)
    }

    pub(super) fn new_map(&mut self) -> Result<i32, Status> {
        let shared = self.shared()?;
        let id = shared.maps.next_map_id();
        shared.push(Message::NewMap(id));
        Ok(id)
    }

    pub(super) fn draw_map(&mut self, id: i32, at: MapRect, colors: &[u8]) -> Result<(), Status> {
        let shared = self.shared()?;
        // 编号从 0 连着发，地图也不会删，所以发到过的就是有的。
        // Numbers are handed out from 0 without gaps and maps are never deleted.
        if id > shared.maps.last_map_id() {
            return Err(fail!(NOT_FOUND, "map {id} was never created"));
        }
        shared.push(Message::PaintMap(id, at, colors.into()));
        Ok(())
    }

    pub(super) fn show_map(
        &mut self,
        player: Handle,
        id: i32,
        at: MapRect,
        colors: &[u8],
    ) -> Result<(), Status> {
        let viewer =
            player_id(player).ok_or_else(|| fail!(INVALID, "{player} is no player handle"))?;
        let frames = encode_frames(&MapItemData {
            map_id: id,
            scale: 0,
            locked: true,
            decorations: None,
            color_patch: Some(MapPatch {
                start_x: at.x,
                start_y: at.y,
                width: at.width,
                height: at.height,
                colors,
            }),
        });
        if let Ok((region, id)) = self.owned_region(player) {
            region.links.send_frames(id, &frames);
            return Ok(());
        }
        let shared = self.shared()?;
        if !shared.online(viewer) {
            return Err(fail!(GONE, "player {player} is not online"));
        }
        shared.deliver(Arc::new(move |r| {
            if r.players.contains_key(&viewer) {
                r.links.send_frames(viewer, &frames);
            }
        }))
    }
}

/// 插件画的地图：锁着，拿在手里不会被地形盖掉。
/// A map for plugins to paint: locked, so holding it never draws terrain over the picture.
pub(crate) fn blank_map() -> MapItemSavedData {
    MapItemSavedData::create_for_client(0, true, "minecraft:overworld")
}

/// 画进去，只记真变了的像素；同一刻画几次，拿着的人只收一个合起来的矩形。
/// Paint, noting only pixels that change; several paints in one tick reach holders as one rectangle.
pub(crate) fn paint(map: &mut MapItemSavedData, at: MapRect, colors: &[u8]) {
    for (row, line) in colors.chunks_exact(usize::from(at.width)).enumerate() {
        for (column, &color) in line.iter().enumerate() {
            map.update_color(usize::from(at.x) + column, usize::from(at.y) + row, color);
        }
    }
}
