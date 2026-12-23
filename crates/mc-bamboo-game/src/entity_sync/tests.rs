//! `entities.md` 的官方字节和多人场景。
//!
//! 字节例子用固定的实体 7，由 [`Stage`] 直接驱动 [`send_changes`]。
//! 多人场景走 [`Harness`]，经过完整的 tick，实体 ID 从 1 开始。

use std::sync::{Arc, Mutex};

use mc_bamboo_core::ChunkPos;
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::{
    codec::Reader,
    frame::{MAX_FRAME_LEN, find_frame},
    packet::play::{GameMode, PlayRequest},
};
use uuid::Uuid;

use super::*;
use crate::{
    inbound::PlayerSink,
    outgoing::Outgoing,
    world::tests::{
        Client, Frame, Harness, SPAWN_X, SPAWN_Y, SPAWN_Z, client_requesting, frames_with_id,
        received_chunks,
    },
};

const STEVE: PlayerId = PlayerId(7);
const STEVE_UUID: Uuid = Uuid::from_u128(0x069a79f4_44e9_4726_a5be_fca90e38aaf5);
const WATCHER: PlayerId = PlayerId(9);

/// 规格里的例子用的位置，和移动之后的位置。
const POSITION: Vec3 = Vec3::new(8.5, 65.0, -3.25);
const MOVED: Vec3 = Vec3::new(8.75, 65.0, -3.375);
const POSITION_HEX: &str = "40 21 00 00 00 00 00 00
                            40 50 40 00 00 00 00 00
                            c0 0a 00 00 00 00 00 00";

/// 菜单槽位，`blocks-inventory.md` 8.1。
const HEAD_SLOT: usize = 5;
const HOTBAR_SLOT: usize = 36;
const OFF_HAND_SLOT: usize = 45;

const STONE: i32 = 1;
const DIAMOND_HELMET: i32 = 1084;

const SHIFT: u8 = 0x20;
const FLYING: u8 = 0x02;

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    digits
        .chunks(2)
        .map(|pair| {
            let pair = str::from_utf8(pair).expect("十六进制文本应该是 ASCII");
            u8::from_str_radix(pair, 16).expect("十六进制文本写错了")
        })
        .collect()
}

fn frame(id: i32, body: &str) -> Frame {
    Frame {
        id,
        body: hex(body),
    }
}

fn parse_frames(bytes: &[u8]) -> Vec<Frame> {
    let mut rest = bytes;
    let mut frames = Vec::new();
    while let Some(bounds) = find_frame(rest, MAX_FRAME_LEN).unwrap() {
        let end = bounds.header_len + bounds.payload_len;
        let mut reader = Reader::new(&rest[bounds.header_len..end]);
        let id = reader.varint().unwrap();
        frames.push(Frame {
            id,
            body: reader.rest().to_vec(),
        });
        rest = &rest[end..];
    }
    frames
}

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<u8>>>);

impl PlayerSink for Recorder {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0.lock().unwrap().extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

impl Recorder {
    fn take_bytes(&self) -> Vec<u8> {
        mem::take(&mut *self.0.lock().unwrap())
    }

    fn take_frames(&self) -> Vec<Frame> {
        parse_frames(&self.take_bytes())
    }
}

/// 实体 7 和一名观察者。观察者只有链路，不在世界里，所以不会被 `visible` 解除。
struct Stage {
    region: Region,
    /// 玩家自己收到的字节。
    own: Recorder,
    /// 观察者收到的字节。
    watcher: Recorder,
    tick: u32,
    /// [`run`](Self::run) 期间观察者收到的包和当时的 tick。
    received: Vec<(u32, Frame)>,
}

impl Stage {
    fn at(position: Vec3) -> Self {
        Self::with_client(position, ClientInformation::default())
    }

    fn with_client(position: Vec3, client: ClientInformation) -> Self {
        let mut region = Region::new(8, 20, false);
        let own = Recorder::default();
        let watcher = Recorder::default();
        region.links.add(STEVE, Box::new(own.clone()));
        region.links.add(WATCHER, Box::new(watcher.clone()));

        let mut player = Player::new(
            STEVE,
            STEVE_UUID,
            "Steve".to_owned(),
            GameMode::Creative,
            client,
            position,
        );
        player.sync.seen_by.insert(WATCHER);
        player.motion.mark_loaded();
        region.insert_player(player);

        Self {
            region,
            own,
            watcher,
            tick: 0,
            received: Vec::new(),
        }
    }

    fn player(&mut self) -> &mut Player {
        self.region.players.get_mut(&STEVE).expect("玩家在世界里")
    }

    fn shift(&mut self, dx: f64, dy: f64, dz: f64) {
        let Vec3 { x, y, z } = self.player().position();
        self.region
            .move_player(STEVE, Vec3::new(x + dx, y + dy, z + dz));
    }

    /// 只跑 `send_changes`，和官方跑 `sendChanges` 的 trace 一样。
    fn run(&mut self, ticks: u32) {
        for _ in 0..ticks {
            let Region { players, links, .. } = &mut self.region;
            let player = players.get_mut(&STEVE).expect("玩家在世界里");
            send_changes(player, links);
            self.collect();
        }
    }

    /// 派生状态加 `send_changes`，和世界的 tick 里实体相关的部分一样。
    fn step(&mut self) {
        update_derived_state(&mut self.region);
        self.run(1);
    }

    fn collect(&mut self) {
        self.region.links.flush();
        let tick = self.tick;
        let frames = self.watcher.take_frames();
        self.received
            .extend(frames.into_iter().map(|frame| (tick, frame)));
        self.tick += 1;
    }

    /// 观察者这段时间收到的包，不带 tick。
    fn take_received(&mut self) -> Vec<Frame> {
        mem::take(&mut self.received)
            .into_iter()
            .map(|(_, frame)| frame)
            .collect()
    }

    /// 第一个周期是特殊的，大部分例子都要跳过它。跑完之后下一 tick 就是一个周期。
    fn skip_first_cycle(&mut self) {
        self.run(2);
        self.received.clear();
    }

    fn flush_watcher(&mut self) -> Vec<Frame> {
        self.region.links.flush();
        self.watcher.take_frames()
    }

    fn flush_own(&mut self) -> Vec<Frame> {
        self.region.links.flush();
        self.own.take_frames()
    }
}

fn stepped_sync(position: Vec3, ticks: u8, yaw: f32, on_ground: bool) -> Frame {
    let mut body = hex("07 01 01");
    for coordinate in [position.x, position.y, position.z] {
        body.extend(coordinate.to_be_bytes());
    }
    body.push(ticks);
    body.extend(yaw.to_be_bytes());
    body.extend(0f32.to_be_bytes());
    body.push(u8::from(on_ground));
    Frame {
        id: clientbound::ENTITY_POSITION_SYNC,
        body,
    }
}

/// `entities.md` 7.3 的 `[跑]`。脚本和 `Trace.java` 相同，期望值是 `trace.out` 的全部输出。
#[test]
fn official_trace_replays_byte_for_byte() {
    let mut stage = Stage::at(Vec3::new(0.0, 64.0, 0.0));

    stage.run(125);
    for _ in 0..6 {
        stage.shift(0.1, 0.0, 0.0);
        stage.run(1);
    }

    stage.player().yaw = 90.0;
    stage.run(2);

    for yaw in [100.0, 110.0] {
        stage.shift(0.1, 0.0, 0.0);
        stage.player().yaw = yaw;
        stage.run(1);
    }

    stage.shift(0.002, 0.0, 0.0);
    stage.run(2);

    stage.player().on_ground = true;
    stage.run(2);

    stage.player().on_ground = false;
    stage.shift(0.0, 0.4, 0.0);
    stage.run(2);

    stage.shift(10.0, 0.0, 0.0);
    stage.run(2);

    assert_eq!(stage.tick, 143);
    stage.shift(0.1, 0.0, 0.0);
    stage.player().sync.shared_flags = ENTITY_FLAG_SHIFT_KEY_DOWN;
    stage.player().sync.metadata_dirty = true;
    stage.run(1);
    assert_eq!(
        stage.flush_own(),
        [frame(clientbound::SET_ENTITY_DATA, "07 00 00 02 ff")]
    );

    stage.shift(0.1, 0.0, 0.0);
    stage.run(1);

    stage.run(1000);

    let pos = |body| frame(clientbound::MOVE_ENTITY_POS, body);
    let idle = || pos("07 02 02 0000 0000 0000");
    let mut expected = vec![
        (0, pos("07 00 0000 0000 0000")),
        (60, idle()),
        (120, idle()),
        (126, pos("07 02 02 0333 0000 0000")),
        (128, pos("07 02 02 0333 0000 0000")),
        (130, pos("07 02 02 0334 0000 0000")),
        (132, frame(clientbound::MOVE_ENTITY_ROT, "07 00 40 00")),
        (
            134,
            frame(
                clientbound::MOVE_ENTITY_POS_ROT,
                "07 02 02 0333 0000 0000 4e 00",
            ),
        ),
        (
            138,
            stepped_sync(
                Vec3::new(0.801_999_999_999_999_9, 64.0, 0.0),
                2,
                110.0,
                true,
            ),
        ),
        (
            140,
            stepped_sync(
                Vec3::new(0.801_999_999_999_999_9, 64.4, 0.0),
                2,
                110.0,
                false,
            ),
        ),
        (
            142,
            stepped_sync(Vec3::new(10.802, 64.4, 0.0), 2, 110.0, false),
        ),
        (143, pos("07 02 01 019a 0000 0000")),
        (143, frame(clientbound::SET_ENTITY_DATA, "07 00 00 02 ff")),
        (144, pos("07 02 01 0199 0000 0000")),
    ];
    expected.extend((180..=900).step_by(60).map(|tick| (tick, idle())));
    expected.push((
        940,
        stepped_sync(
            Vec3::new(11.001_999_999_999_999, 64.4, 0.0),
            2,
            110.0,
            false,
        ),
    ));
    expected.extend((960..=1140).step_by(60).map(|tick| (tick, idle())));

    assert_eq!(stage.received, expected);
}

/// `entities.md` 1.2、7.4 的 `[跑]`：(8.5, 65, -3.25) 移到 (8.75, 65, -3.375)。
#[test]
fn first_cycle_uses_a_linear_delta() {
    let mut stage = Stage::at(POSITION);
    stage.player().on_ground = true;
    stage.player().sync.was_on_ground = true;

    stage.region.move_player(STEVE, MOVED);
    stage.run(1);

    assert_eq!(
        stage.take_received(),
        [frame(
            clientbound::MOVE_ENTITY_POS,
            "07 01 04 00 00 00 fe 00"
        )]
    );
}

#[test]
fn later_cycles_use_one_step_with_the_ticks_since_the_last_cycle() {
    let mut stage = Stage::at(POSITION);
    stage.player().on_ground = true;
    stage.player().sync.was_on_ground = true;
    stage.skip_first_cycle();

    stage.region.move_player(STEVE, MOVED);
    stage.run(1);

    assert_eq!(
        stage.take_received(),
        [frame(
            clientbound::MOVE_ENTITY_POS,
            "07 03 02 04 00 00 00 fe 00"
        )]
    );
}

#[test]
fn moving_and_turning_matches_official_bytes() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    stage.region.move_player(STEVE, MOVED);
    stage.player().yaw = 90.0;
    stage.player().pitch = -45.0;
    stage.run(1);

    assert_eq!(
        stage.take_received(),
        [frame(
            clientbound::MOVE_ENTITY_POS_ROT,
            "07 02 02 04 00 00 00 fe 00 40 e0"
        )]
    );
}

#[test]
fn turning_on_the_ground_matches_official_bytes() {
    let mut stage = Stage::at(POSITION);
    stage.player().on_ground = true;
    stage.player().sync.was_on_ground = true;
    stage.skip_first_cycle();

    stage.player().yaw = 90.0;
    stage.player().pitch = -45.0;
    stage.run(1);

    assert_eq!(
        stage.take_received(),
        [frame(clientbound::MOVE_ENTITY_ROT, "07 01 40 e0")]
    );
}

#[test]
fn sync_in_the_first_cycle_is_linear() {
    let mut stage = Stage::at(POSITION);
    stage.player().yaw = 90.0;

    stage.player().on_ground = true;
    stage.run(1);

    let expected = format!("07 00 {POSITION_HEX} 42 b4 00 00 00 00 00 00 01");
    assert_eq!(
        stage.take_received(),
        [frame(clientbound::ENTITY_POSITION_SYNC, &expected)]
    );
}

#[test]
fn sync_in_later_cycles_is_one_step() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();
    stage.player().yaw = 90.0;

    stage.player().on_ground = true;
    stage.run(1);

    let expected = format!("07 01 01 {POSITION_HEX} 02 42 b4 00 00 00 00 00 00 01");
    assert_eq!(
        stage.take_received(),
        [frame(clientbound::ENTITY_POSITION_SYNC, &expected)]
    );
}

#[test]
fn landing_on_an_odd_tick_waits_for_the_next_cycle() {
    let mut stage = Stage::at(POSITION);
    stage.run(5);
    stage.received.clear();

    // 官方这里有 `needsSync`，马上发 `set_entity_motion` 和 ticks = 1 的全量同步。
    // Bamboo 没有服务端物理，不设这个标记，下一个周期才发。
    stage.player().on_ground = true;
    stage.run(1);
    assert!(stage.take_received().is_empty());

    stage.run(1);
    assert_eq!(
        stage.take_received(),
        [stepped_sync(POSITION, 2, 0.0, true)]
    );
}

#[test]
fn sync_carries_the_exact_angles_and_also_updates_the_last_sent_ones() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    stage.player().yaw = 1.4;
    stage.player().pitch = 45.0;
    stage.player().on_ground = true;
    stage.run(1);

    assert_eq!(stage.player().sync.last_yaw, 0x00);
    assert_eq!(stage.player().sync.last_pitch, 0x20);
    let frames = stage.take_received();
    let body = &frames[0].body;
    assert_eq!(body[body.len() - 9..body.len() - 5], 1.4f32.to_be_bytes());
    assert_eq!(body[body.len() - 5..body.len() - 1], 45f32.to_be_bytes());

    // 这两个角度已经发过了，下一个周期没有东西要发。
    stage.run(2);
    assert!(stage.take_received().is_empty());
}

#[test]
fn angles_below_the_resolution_of_a_byte_are_not_sent() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    stage.player().yaw = 1.4;
    stage.run(2);

    assert!(stage.take_received().is_empty());

    stage.player().yaw = 1.41;
    stage.run(2);

    assert_eq!(
        stage.take_received(),
        [frame(clientbound::MOVE_ENTITY_ROT, "07 00 01 00")]
    );
}

#[test]
fn base_stays_put_below_the_threshold_and_later_deltas_start_from_it() {
    let mut stage = Stage::at(Vec3::new(0.0, 64.0, 0.0));
    stage.skip_first_cycle();

    // 0.002² 小于 2⁻¹⁷。
    stage.shift(0.002, 0.0, 0.0);
    stage.run(2);
    assert!(stage.take_received().is_empty());
    assert_eq!(stage.player().sync.base, Vec3::new(0.0, 64.0, 0.0));

    // 第二步单独看也低于阈值，累积起来超过了，位移从原来的 `base` 算：round(0.004 × 4096) = 16。
    stage.shift(0.002, 0.0, 0.0);
    stage.run(2);
    assert_eq!(
        stage.take_received(),
        [frame(
            clientbound::MOVE_ENTITY_POS,
            "07 02 02 0010 0000 0000"
        )]
    );
    assert_eq!(stage.player().sync.base.x, 0.004);
}

#[test]
fn rotation_alone_does_not_move_the_base() {
    let mut stage = Stage::at(Vec3::new(0.0, 64.0, 0.0));
    stage.skip_first_cycle();

    stage.shift(0.002, 0.0, 0.0);
    stage.player().yaw = 90.0;
    stage.run(2);

    assert_eq!(
        stage.take_received(),
        [frame(clientbound::MOVE_ENTITY_ROT, "07 00 40 00")]
    );
    assert_eq!(stage.player().sync.base, Vec3::new(0.0, 64.0, 0.0));
}

#[test]
fn delta_overflow_falls_back_to_a_sync_without_resetting_the_teleport_timer() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();
    let delay = stage.player().sync.teleport_delay;

    // 32767 / 4096 不到 8 格。
    stage.shift(8.0, 0.0, 0.0);
    stage.run(1);

    let target = Vec3::new(POSITION.x + 8.0, POSITION.y, POSITION.z);
    assert_eq!(stage.take_received(), [stepped_sync(target, 2, 0.0, false)]);
    assert_eq!(stage.player().sync.base, target);
    assert_eq!(stage.player().sync.teleport_delay, delay + 1);
}

#[test]
fn largest_delta_still_fits_in_a_short() {
    let mut stage = Stage::at(Vec3::new(0.0, 64.0, 0.0));
    stage.skip_first_cycle();

    stage.shift(32767.0 / 4096.0, 0.0, -8.0);
    stage.run(1);

    assert_eq!(
        stage.take_received(),
        [frame(
            clientbound::MOVE_ENTITY_POS,
            "07 02 02 7fff 0000 8000"
        )]
    );
}

#[test]
fn one_cycle_sends_movement_then_metadata_then_the_head() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    stage.region.move_player(STEVE, MOVED);
    stage.player().yaw = 90.0;
    stage.player().sync.shared_flags = ENTITY_FLAG_SPRINTING;
    stage.step();

    assert_eq!(
        stage.take_received(),
        [
            frame(
                clientbound::MOVE_ENTITY_POS_ROT,
                "07 02 02 04 00 00 00 fe 00 40 00"
            ),
            frame(clientbound::SET_ENTITY_DATA, "07 00 00 08 ff"),
            frame(clientbound::ROTATE_HEAD, "07 40"),
        ]
    );
    // 玩家自己只收到元数据。
    assert_eq!(
        stage.flush_own(),
        [frame(clientbound::SET_ENTITY_DATA, "07 00 00 08 ff")]
    );
}

#[test]
fn head_follows_the_yaw_and_is_only_sent_when_it_changes() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    stage.player().yaw = 90.0;
    stage.step();
    assert_eq!(stage.player().head_yaw, 90.0);
    assert_eq!(
        stage.take_received(),
        [
            frame(clientbound::MOVE_ENTITY_ROT, "07 00 40 00"),
            frame(clientbound::ROTATE_HEAD, "07 40"),
        ]
    );

    stage.step();
    stage.step();
    assert!(stage.take_received().is_empty());
}

#[test]
fn head_waits_for_the_next_cycle_on_an_odd_tick() {
    let mut stage = Stage::at(POSITION);
    stage.run(3);
    stage.received.clear();

    stage.player().yaw = 90.0;
    stage.step();
    assert!(stage.take_received().is_empty());

    stage.step();
    assert_eq!(stage.take_received().len(), 2);
}

#[test]
fn sync_state_moves_on_while_nobody_watches() {
    let mut stage = Stage::at(POSITION);
    stage.player().sync.seen_by.clear();

    stage.region.move_player(STEVE, MOVED);
    stage.player().yaw = 90.0;
    stage.run(4);

    // 没有观察者时状态照样往前走，之后的新观察者从这里开始。
    assert!(stage.take_received().is_empty());
    assert!(stage.flush_own().is_empty());
    assert_eq!(stage.player().sync.base, MOVED);
    assert_eq!(stage.player().sync.last_yaw, 0x40);
}

fn left_handed_client() -> ClientInformation {
    ClientInformation {
        model_customisation: 0x7f,
        main_hand: HumanoidArm::Left,
        ..ClientInformation::default()
    }
}

/// `entities.md` 第 5 节和第 8 节的 `[跑]`，两个例子放在同一个 bundle 里。
#[test]
fn pairing_bundle_matches_official_bytes() {
    let mut stage = Stage::with_client(POSITION, left_handed_client());
    stage.player().yaw = 90.0;
    on_player_input(&mut stage.region, STEVE, SHIFT);
    on_player_command(
        &mut stage.region,
        STEVE,
        PlayerCommandKind::StartSprinting,
        0,
    );
    stage.step();

    let bytes = pairing_frames(stage.player());

    let add_entity = format!(
        "07
         06 9a 79 f4 44 e9 47 26 a5 be fc a9 0e 38 aa f5
         9f 01
         {POSITION_HEX}
         00
         00 40 40
         00"
    );
    let delimiter = frame(clientbound::BUNDLE_DELIMITER, "");
    assert_eq!(
        parse_frames(&bytes),
        [
            delimiter.clone(),
            frame(clientbound::ADD_ENTITY, &add_entity),
            frame(
                clientbound::SET_ENTITY_DATA,
                "07
                 00 00 0a
                 06 14 05
                 09 03 41 a0 00 00
                 0f 2a 00
                 10 00 7f
                 ff"
            ),
            delimiter,
        ]
    );
    assert_eq!(bytes[..2], hex("01 00"));
    assert_eq!(bytes[bytes.len() - 2..], hex("01 00"));
}

#[test]
fn pairing_sends_only_the_values_that_are_not_default() {
    let mut stage = Stage::at(POSITION);

    let frames = parse_frames(&pairing_frames(stage.player()));

    assert_eq!(
        frames[2],
        frame(clientbound::SET_ENTITY_DATA, "07 09 03 41 a0 00 00 ff")
    );
}

#[test]
fn pairing_lists_the_non_empty_equipment_in_ordinal_order() {
    let mut stage = Stage::at(POSITION);
    let inventory = &mut stage.player().inventory;
    inventory.slots[HEAD_SLOT] = ItemStack::new(DIAMOND_HELMET, 1);
    inventory.slots[HOTBAR_SLOT] = ItemStack::new(STONE, 64);

    let frames = parse_frames(&pairing_frames(stage.player()));

    let ids: Vec<i32> = frames.iter().map(|frame| frame.id).collect();
    assert_eq!(
        ids,
        [
            clientbound::BUNDLE_DELIMITER,
            clientbound::ADD_ENTITY,
            clientbound::SET_ENTITY_DATA,
            clientbound::SET_EQUIPMENT,
            clientbound::BUNDLE_DELIMITER,
        ]
    );
    assert_eq!(frames[3].body, hex("07 80 40 01 00 00 05 01 bc 08 00 00"));
}

#[test]
fn pairing_starts_from_what_was_last_sent_not_from_the_current_state() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    // 这些变化还没进入周期。
    stage.region.move_player(STEVE, MOVED);
    stage.player().yaw = 90.0;
    stage.player().pitch = 45.0;
    stage.player().head_yaw = 90.0;
    stage.player().sync.shared_flags = ENTITY_FLAG_SPRINTING;

    let frames = parse_frames(&pairing_frames(stage.player()));

    let add_entity = format!(
        "07 06 9a 79 f4 44 e9 47 26 a5 be fc a9 0e 38 aa f5 9f 01 {POSITION_HEX} 00 00 00 00 00"
    );
    assert_eq!(frames[1], frame(clientbound::ADD_ENTITY, &add_entity));
    assert_eq!(
        frames[2],
        frame(clientbound::SET_ENTITY_DATA, "07 09 03 41 a0 00 00 ff")
    );
}

#[test]
fn metadata_dirty_starts_a_cycle_on_an_odd_tick_even_without_movement() {
    let mut stage = Stage::at(POSITION);
    stage.run(1);
    stage.received.clear();
    assert_eq!(stage.tick % 2, 1);

    stage.player().sync.shared_flags = ENTITY_FLAG_SPRINTING;
    stage.step();

    assert_eq!(
        stage.take_received(),
        [frame(clientbound::SET_ENTITY_DATA, "07 00 00 08 ff")]
    );
    assert!(!stage.player().sync.metadata_dirty);
}

/// 身上多插一支箭：`DATA_ARROW_COUNT_ID`（12 号，INT）照常进下一轮的元数据。
///
/// One more stuck arrow: `DATA_ARROW_COUNT_ID` (12, INT) goes out with the next cycle's
/// metadata.
#[test]
fn a_stuck_arrow_is_sent_as_the_arrow_count() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    stage.player().arrows.add();
    stage.step();

    assert_eq!(
        stage.take_received(),
        [frame(clientbound::SET_ENTITY_DATA, "07 0c 01 01 ff")]
    );
}

#[test]
fn metadata_that_went_back_to_the_sent_value_sends_nothing() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    stage.player().sync.metadata_dirty = true;
    stage.run(1);

    assert!(stage.take_received().is_empty());
    assert!(stage.flush_own().is_empty());
    assert!(!stage.player().sync.metadata_dirty);
}

#[test]
fn frozen_ticks_send_to_self_and_observers_even_if_they_return_to_the_sent_value() {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks::{AIR, POWDER_SNOW};

    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();
    let feet = BlockPos::containing(POSITION);
    let frozen = frame(clientbound::SET_ENTITY_DATA, "07 07 01 01 ff");
    stage.region.chunks.set_block(feet, POWDER_SNOW);
    crate::player_move::finish_tick(&mut stage.region);
    stage.step();
    assert_eq!(
        stage.take_received().as_slice(),
        std::slice::from_ref(&frozen)
    );
    assert_eq!(stage.flush_own().as_slice(), std::slice::from_ref(&frozen));
    assert_eq!(
        parse_frames(&pairing_frames(stage.player()))[2],
        frame(
            clientbound::SET_ENTITY_DATA,
            "07 07 01 01 09 03 41 a0 00 00 ff"
        )
    );

    stage.region.chunks.set_block(feet, AIR);
    crate::player_move::finish_tick(&mut stage.region);
    stage.region.chunks.set_block(feet, POWDER_SNOW);
    crate::player_move::finish_tick(&mut stage.region);
    stage.step();
    assert_eq!(
        stage.take_received().as_slice(),
        std::slice::from_ref(&frozen)
    );
    assert_eq!(stage.flush_own(), [frozen]);

    stage.step();
    assert!(stage.take_received().is_empty());
    assert!(stage.flush_own().is_empty());
}

#[test]
fn join_values_count_as_already_sent() {
    let mut stage = Stage::with_client(POSITION, left_handed_client());

    stage.step();

    assert!(stage.flush_own().is_empty());
    assert!(!stage.player().sync.metadata_dirty);
}

#[test]
fn skin_parts_and_main_hand_only_send_the_index_that_changed() {
    let mut stage = Stage::with_client(POSITION, left_handed_client());
    stage.skip_first_cycle();

    stage.player().client.model_customisation = 0x3f;
    stage.step();
    assert_eq!(
        stage.take_received(),
        [frame(clientbound::SET_ENTITY_DATA, "07 10 00 3f ff")]
    );

    stage.player().client.main_hand = HumanoidArm::Right;
    stage.step();
    assert_eq!(
        stage.take_received(),
        [frame(clientbound::SET_ENTITY_DATA, "07 0f 2a 01 ff")]
    );
    assert_eq!(stage.flush_own().len(), 2);
}

/// 吃喝、吹山羊角也走 `LivingEntity.startUsingItem`：观察者在 index 8 看到使用位，副手再加 2，
/// 停下后清零。
///
/// Eating, drinking and goat horns also go through `startUsingItem`: observers see the
/// using bit at index 8, plus 2 for the off hand, cleared when the use stops.
#[test]
fn using_an_item_sets_the_living_flags_for_observers() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();
    let using = |hand| crate::player_consume::UsingItem {
        hand,
        item: mc_bamboo_data::items::GOAT_HORN,
        remaining: 140,
        total: 140,
        bundle: false,
        bites: None,
    };

    stage.player().use_item = Some(using(Hand::Main));
    stage.player().sync.metadata_dirty = true;
    stage.step();
    assert_eq!(
        stage.take_received(),
        [frame(clientbound::SET_ENTITY_DATA, "07 08 00 01 ff")]
    );

    stage.player().use_item = Some(using(Hand::Off));
    stage.player().sync.metadata_dirty = true;
    stage.step();
    assert_eq!(
        stage.take_received(),
        [frame(clientbound::SET_ENTITY_DATA, "07 08 00 03 ff")]
    );

    stage.player().use_item = None;
    stage.player().sync.metadata_dirty = true;
    stage.step();
    assert_eq!(
        stage.take_received(),
        [frame(clientbound::SET_ENTITY_DATA, "07 08 00 00 ff")]
    );
}

/// `entities.md` 第 10 节的 `[跑]`：前进 + 潜行 + 冲刺键。冲刺键不代表正在冲刺。
#[test]
fn sneaking_changes_the_flag_and_the_pose_in_one_packet() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    on_player_input(&mut stage.region, STEVE, 0x61);
    stage.step();

    let sneaking = frame(clientbound::SET_ENTITY_DATA, "07 00 00 02 06 14 05 ff");
    assert_eq!(stage.take_received(), std::slice::from_ref(&sneaking));
    assert_eq!(stage.flush_own(), [sneaking]);
    assert!(stage.player().sync.shift_key_down);
    assert!(stage.player().sync.is_crouching());

    on_player_input(&mut stage.region, STEVE, 0x01);
    stage.step();

    let standing = frame(clientbound::SET_ENTITY_DATA, "07 00 00 00 06 14 00 ff");
    assert_eq!(stage.take_received(), std::slice::from_ref(&standing));
    assert_eq!(stage.flush_own(), [standing]);
    assert!(!stage.player().sync.is_crouching());
}

/// `Player.DATA_PLAYER_ABSORPTION_ID`（index 17，FLOAT）和 `Player.DATA_SCORE_ID`（index 18，
/// INT）：客户端的黄心和死亡界面上的分数只看这两项。
///
/// `Player.DATA_PLAYER_ABSORPTION_ID` (index 17, FLOAT) and `Player.DATA_SCORE_ID` (index 18,
/// INT): the client draws its absorption hearts and the score on the death screen from these.
#[test]
fn absorption_and_score_reach_the_client() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    stage.player().health.absorption = 4.0;
    stage.player().score = 5;
    stage.step();

    let sent = frame(
        clientbound::SET_ENTITY_DATA,
        "07 11 03 40 80 00 00 12 01 05 ff",
    );
    assert_eq!(stage.take_received(), std::slice::from_ref(&sent));
    assert_eq!(stage.flush_own(), [sent]);

    stage.player().health.absorption = 0.0;
    stage.step();
    assert_eq!(
        stage.take_received(),
        [frame(
            clientbound::SET_ENTITY_DATA,
            "07 11 03 00 00 00 00 ff"
        )]
    );
}

/// `Entity.setSwimming` 的共享标志位 4 和 `Player.updatePlayerPose` 的 `SWIMMING`（姿势 3）：
/// 别的玩家靠姿势看到游泳动作。
///
/// Shared flag 4 from `Entity.setSwimming` and `SWIMMING` (pose 3) from
/// `Player.updatePlayerPose`: other players see the swimming animation from the pose.
#[test]
fn swimming_sends_its_flag_and_pose() {
    use mc_bamboo_core::BlockPos;

    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();
    let feet = BlockPos::containing(POSITION);
    for y in 0..=2 {
        for x in -1..=1 {
            for z in -1..=1 {
                stage
                    .region
                    .chunks
                    .set_block(feet.offset(x, y, z), mc_bamboo_data::blocks::WATER);
            }
        }
    }
    stage.player().sync.shared_flags |= ENTITY_FLAG_SPRINTING;
    crate::player_move::finish_tick(&mut stage.region);
    stage.step();
    let sent: Vec<_> = stage
        .take_received()
        .into_iter()
        .filter(|frame| frame.id == clientbound::SET_ENTITY_DATA)
        .collect();
    assert_eq!(
        sent,
        [frame(
            clientbound::SET_ENTITY_DATA,
            "07 00 00 18 06 14 03 ff"
        )]
    );
}

#[test]
fn shift_while_flying_keeps_the_pose_until_the_player_lands() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    on_player_abilities(&mut stage.region, STEVE, FLYING);
    on_player_input(&mut stage.region, STEVE, SHIFT);
    stage.step();
    assert_eq!(
        stage.take_received(),
        [frame(clientbound::SET_ENTITY_DATA, "07 00 00 02 ff")]
    );
    assert!(!stage.player().sync.is_crouching());

    on_player_abilities(&mut stage.region, STEVE, 0);
    stage.step();
    assert_eq!(
        stage.take_received(),
        [frame(clientbound::SET_ENTITY_DATA, "07 06 14 05 ff")]
    );
    assert!(stage.player().sync.is_crouching());
}

#[test]
fn only_players_that_may_fly_can_be_flying() {
    let mut stage = Stage::at(POSITION);

    stage.player().game_mode = GameMode::Survival;
    on_player_abilities(&mut stage.region, STEVE, FLYING);
    assert!(!stage.player().sync.flying);

    stage.player().game_mode = GameMode::Creative;
    on_player_abilities(&mut stage.region, STEVE, FLYING);
    assert!(stage.player().sync.flying);
}

#[test]
fn sprinting_sets_and_clears_its_flag_next_to_sneaking() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    on_player_command(
        &mut stage.region,
        STEVE,
        PlayerCommandKind::StartSprinting,
        0,
    );
    stage.step();
    assert_eq!(
        stage.take_received(),
        [frame(clientbound::SET_ENTITY_DATA, "07 00 00 08 ff")]
    );

    on_player_input(&mut stage.region, STEVE, SHIFT);
    stage.step();
    assert_eq!(
        stage.take_received(),
        [frame(
            clientbound::SET_ENTITY_DATA,
            "07 00 00 0a 06 14 05 ff"
        )]
    );

    on_player_command(
        &mut stage.region,
        STEVE,
        PlayerCommandKind::StopSprinting,
        0,
    );
    stage.step();
    assert_eq!(
        stage.take_received(),
        [frame(clientbound::SET_ENTITY_DATA, "07 00 00 02 ff")]
    );
}

#[test]
fn other_player_commands_change_nothing() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    for action in [
        PlayerCommandKind::StopSleeping,
        PlayerCommandKind::StartRidingJump,
        PlayerCommandKind::StopRidingJump,
        PlayerCommandKind::OpenInventory,
    ] {
        on_player_command(&mut stage.region, STEVE, action, 0);
    }
    stage.step();

    assert!(stage.take_received().is_empty());
    assert!(stage.flush_own().is_empty());
}

/// `entities.md` 第 10 节的 `[跑]`：拒绝时 0 号被强制标脏，下一个周期发给本人和观察者。
#[test]
fn fall_flying_refusal_broadcasts_the_current_flags_in_the_next_cycle() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    on_player_command(
        &mut stage.region,
        STEVE,
        PlayerCommandKind::StartFallFlying,
        0,
    );
    // 包在请求到达的这一刻还没有发。
    stage.region.links.flush();
    assert!(stage.own.take_bytes().is_empty());
    assert!(stage.watcher.take_bytes().is_empty());
    assert!(stage.player().sync.force_shared_flags);

    stage.step();
    let cleared = frame(clientbound::SET_ENTITY_DATA, "07 00 00 00 ff");
    assert_eq!(stage.take_received(), std::slice::from_ref(&cleared));
    assert_eq!(stage.flush_own(), [cleared]);
    assert!(!stage.player().sync.force_shared_flags);

    // 冲刺位还没进过周期，强制脏的 0 号也要带上它。
    on_player_command(
        &mut stage.region,
        STEVE,
        PlayerCommandKind::StartSprinting,
        0,
    );
    on_player_command(
        &mut stage.region,
        STEVE,
        PlayerCommandKind::StartFallFlying,
        0,
    );
    stage.step();
    let sprinting = frame(clientbound::SET_ENTITY_DATA, "07 00 00 08 ff");
    assert_eq!(stage.take_received(), std::slice::from_ref(&sprinting));
    assert_eq!(stage.flush_own(), [sprinting]);
}

/// 0 号和别的项一起脏时，按 `packDirty` 的 index 升序只发一次 0 号。
#[test]
fn forced_shared_flags_are_merged_into_the_same_cycle() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();

    on_player_command(
        &mut stage.region,
        STEVE,
        PlayerCommandKind::StartFallFlying,
        0,
    );
    on_player_input(&mut stage.region, STEVE, SHIFT);
    stage.step();

    let sneaking = frame(clientbound::SET_ENTITY_DATA, "07 00 00 02 06 14 05 ff");
    assert_eq!(stage.take_received(), std::slice::from_ref(&sneaking));
    assert_eq!(stage.flush_own(), [sneaking]);
}

/// 效果项已经同步过时，强制脏只补 0 号，不把别的 index 重复发一遍。
#[test]
fn forced_shared_flags_do_not_repeat_unchanged_items() {
    use mc_bamboo_blocks::entity::mob::effects::EffectInstance;
    use mc_bamboo_data::registries::mob_effect;

    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();
    stage.player().effects.add(EffectInstance::with_flags(
        mob_effect::SPEED,
        100,
        0,
        true,
        true,
    ));
    stage.step();
    stage.take_received();
    stage.flush_own();

    on_player_command(
        &mut stage.region,
        STEVE,
        PlayerCommandKind::StartFallFlying,
        0,
    );
    stage.step();

    let frames = stage.take_received();
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0].id, clientbound::SET_ENTITY_DATA);
    // 0 号强制脏，10、11 号没变：包里只有 0 号，不能重复发效果项。
    assert_eq!(
        frames[0],
        frame(clientbound::SET_ENTITY_DATA, "07 00 00 00 ff")
    );
    assert_eq!(stage.flush_own(), frames);
}

#[test]
fn fall_flying_starts_and_sends_the_shared_flag_to_observers() {
    let mut stage = Stage::at(POSITION);
    stage.skip_first_cycle();
    let standing_pair = parse_frames(&pairing_frames(stage.player()));
    stage.player().on_ground = false;
    stage.player().inventory.slots[6] = ItemStack::new(mc_bamboo_data::items::ELYTRA, 1);

    on_player_command(
        &mut stage.region,
        STEVE,
        PlayerCommandKind::StartFallFlying,
        0,
    );
    assert!(stage.player().sync.is_fall_flying());
    let velocity = Vec3::new(1.0, 0.0, 0.0);
    stage.player().motion.delta = velocity;
    stage.step();
    assert_eq!(stage.player().height(), 0.6_f32);
    assert_eq!(stage.player().eye_height(), f64::from(0.4_f32));
    let gliding = stage.take_received();
    assert_eq!(
        gliding
            .iter()
            .filter(|frame| frame.id == clientbound::SET_ENTITY_MOTION)
            .collect::<Vec<_>>(),
        parse_frames(&encode_frames(&SetEntityMotion {
            entity_id: STEVE.0,
            movement: velocity
        }))
        .iter()
        .collect::<Vec<_>>(),
    );
    assert_eq!(
        gliding
            .into_iter()
            .filter(|frame| frame.id == clientbound::SET_ENTITY_DATA)
            .collect::<Vec<_>>(),
        [frame(
            clientbound::SET_ENTITY_DATA,
            "07 00 00 80 06 14 01 ff"
        )],
    );

    on_player_command(
        &mut stage.region,
        STEVE,
        PlayerCommandKind::StartFallFlying,
        0,
    );
    assert!(!stage.player().sync.is_fall_flying());
    stage.step();
    assert_eq!(
        stage
            .take_received()
            .into_iter()
            .filter(|frame| frame.id == clientbound::SET_ENTITY_DATA)
            .collect::<Vec<_>>(),
        [frame(
            clientbound::SET_ENTITY_DATA,
            "07 00 00 00 06 14 00 ff"
        )],
    );
    let stopped_pair = parse_frames(&pairing_frames(stage.player()));
    // 取消滑翔只改姿势，后加入的观察者仍收到上次同步的速度。
    // Leaving the glide pose keeps the last tracked velocity for newly paired viewers.
    let cached = format!(
        "07 06 9a 79 f4 44 e9 47 26 a5 be fc a9 0e 38 aa f5 9f 01 {POSITION_HEX} f1 ff 7f fe ff ff 00 00 00 00"
    );
    assert_eq!(stopped_pair[1], frame(clientbound::ADD_ENTITY, &cached));
    stage.player().motion.delta = Vec3::default();
    stage.player().sync.needs_sync = true;
    before_entity_ticks(&mut stage.region);
    stage.step();
    let settled_pair = parse_frames(&pairing_frames(stage.player()));
    assert_eq!(standing_pair[1], settled_pair[1]);
}

#[test]
fn fall_flying_start_checks_equipment_and_environment() {
    use mc_bamboo_blocks::{durability::set_damage_value, entity::mob::effects::EffectInstance};
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{
        blocks, items,
        registries::{data_component_type, mob_effect},
    };
    use mc_bamboo_protocol::components::{ComponentValue, PatchEntry};

    for condition in [
        "grounded",
        "riding",
        "flying",
        "levitating",
        "water",
        "lava",
        "empty",
        "wrong slot",
        "worn out",
        "glider removed",
        "invalid max damage",
    ] {
        let mut stage = Stage::at(POSITION);
        let feet = BlockPos::containing(POSITION);
        let player = stage.player();
        player.on_ground = false;
        player.inventory.slots[6] = ItemStack::new(items::ELYTRA, 1);
        match condition {
            "grounded" => player.on_ground = true,
            "riding" => player.riding.vehicle = Some(123),
            "flying" => player.sync.flying = true,
            "levitating" => {
                player.effects.add(EffectInstance::with_amplifier(
                    mob_effect::LEVITATION,
                    100,
                    0,
                ));
            }
            "water" | "lava" => {
                let state = if condition == "water" {
                    blocks::WATER
                } else {
                    blocks::LAVA
                };
                stage.region.chunks.set_block(feet, state);
            }
            "empty" => player.inventory.slots[6] = ItemStack::empty(),
            "wrong slot" => player.inventory.slots.swap(6, HEAD_SLOT),
            "worn out" => set_damage_value(&mut player.inventory.slots[6], 431),
            "glider removed" | "invalid max damage" => {
                let glider = &mut player.inventory.slots[6];
                let mut patch = glider.patch();
                if condition == "glider removed" {
                    patch.put(data_component_type::GLIDER, PatchEntry::Removed);
                } else {
                    patch.put(
                        data_component_type::MAX_DAMAGE,
                        PatchEntry::Set(ComponentValue::MaxDamage(i32::MIN)),
                    );
                }
                (glider.added, glider.removed) = patch.to_opaque();
            }
            _ => unreachable!(),
        }
        on_player_command(
            &mut stage.region,
            STEVE,
            PlayerCommandKind::StartFallFlying,
            0,
        );
        assert!(!stage.player().sync.is_fall_flying(), "{condition}");
    }
}

#[test]
fn fall_flying_spends_durability_every_twenty_ticks_in_survival() {
    use mc_bamboo_blocks::durability::{damage_of, set_damage_value};
    use mc_bamboo_data::items;

    for mode in [GameMode::Survival, GameMode::Creative] {
        let mut stage = Stage::at(POSITION);
        let player = stage.player();
        player.game_mode = mode;
        let mut glider = ItemStack::new(items::ELYTRA, 1);
        set_damage_value(&mut glider, 430);
        player.inventory.slots[6] = glider;
        on_player_command(
            &mut stage.region,
            STEVE,
            PlayerCommandKind::StartFallFlying,
            0,
        );

        for _ in 0..19 {
            crate::player_glide::tick(&mut stage.region);
        }
        assert_eq!(damage_of(&stage.player().inventory.slots[6]), Some(430));
        assert!(stage.player().sync.is_fall_flying());
        crate::player_glide::tick(&mut stage.region);
        assert_eq!(
            damage_of(&stage.player().inventory.slots[6]),
            Some(if mode == GameMode::Survival { 431 } else { 430 }),
        );
        assert!(stage.player().sync.is_fall_flying());
        crate::player_glide::tick(&mut stage.region);
        assert_eq!(
            stage.player().sync.is_fall_flying(),
            mode == GameMode::Creative
        );
    }
}

#[test]
fn fall_flying_stops_when_the_player_lands_or_unequips() {
    use mc_bamboo_data::items;

    for condition in ["landed", "unequipped"] {
        let mut stage = Stage::at(POSITION);
        stage.player().inventory.slots[6] = ItemStack::new(items::ELYTRA, 1);
        on_player_command(
            &mut stage.region,
            STEVE,
            PlayerCommandKind::StartFallFlying,
            0,
        );
        crate::player_glide::tick(&mut stage.region);
        assert_eq!(stage.player().fall_fly_ticks, 1);
        match condition {
            "landed" => stage.player().on_ground = true,
            "unequipped" => stage.player().inventory.slots[6] = ItemStack::empty(),
            _ => unreachable!(),
        }
        crate::player_glide::tick(&mut stage.region);
        assert!(!stage.player().sync.is_fall_flying(), "{condition}");
        assert_eq!(stage.player().fall_fly_ticks, 0, "{condition}");
    }
}

/// 官方 `tryToStartFallFlying` 不看梯子，`updateFallFlying` 服务端只看 `canGlide()`：
/// 站在梯子格里也能开始滑翔，滑翔中碰到水也不会被服务端停下（液体只拦开始）。
///
/// Vanilla's `tryToStartFallFlying` ignores ladders and server-side `updateFallFlying`
/// only checks `canGlide()`: a ladder does not block the start, and touching water does
/// not stop an ongoing glide (liquids only block the start).
#[test]
fn ladders_do_not_block_gliding_and_water_does_not_stop_it() {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{blocks, items};

    let mut stage = Stage::at(POSITION);
    stage.player().inventory.slots[6] = ItemStack::new(items::ELYTRA, 1);
    let feet = BlockPos::containing(stage.player().position());
    stage.region.chunks.set_block(feet, blocks::LADDER);
    on_player_command(
        &mut stage.region,
        STEVE,
        PlayerCommandKind::StartFallFlying,
        0,
    );
    assert!(stage.player().sync.is_fall_flying(), "ladder");

    stage.region.chunks.set_block(feet, blocks::AIR);
    stage.shift(0.0, -0.25, 0.0);
    let feet = BlockPos::containing(stage.player().position());
    stage.region.chunks.set_block(feet, blocks::WATER);
    crate::player_glide::tick(&mut stage.region);
    assert!(stage.player().sync.is_fall_flying(), "water");
}

/// `entities.md` 第 9 节的 `[跑]`。
#[test]
fn punch_swings_the_main_hand_for_viewers_only() {
    let mut stage = Stage::at(POSITION);

    on_punch(&mut stage.region, STEVE);
    stage.region.links.flush();

    assert_eq!(stage.watcher.take_bytes(), hex("05 7b 07 00 01 06"));
    assert!(stage.flush_own().is_empty());
}

#[test]
fn punch_reads_only_the_main_hand_attack_animation_and_preserves_its_duration() {
    use mc_bamboo_data::{items, registries::data_component_type as kinds};
    let mut stage = Stage::at(POSITION);
    let hand = stage.player().inventory.hand_slot(Hand::Main);
    let mut punch = |held: ItemStack, bytes: &str| {
        stage.player().inventory.slots[hand] = held;
        stage.player().attack_strength_ticker = 14;
        on_punch(&mut stage.region, STEVE);
        assert_eq!(stage.player().attack_strength_ticker, 0);
        assert_eq!(
            stage.flush_watcher(),
            [frame(clientbound::SWING_ANIMATION, bytes)]
        );
        assert!(stage.flush_own().is_empty());
    };
    let mut spear = ItemStack::new(items::IRON_SPEAR, 1);
    punch(spear.clone(), "07 00 02 13");
    spear.removed.push(kinds::ATTACK_ANIMATION);
    punch(spear, "07 00 01 06");
    let mut held = ItemStack::new(items::STONE, 1);
    held.added.push((kinds::INTERACT_ANIMATION, vec![1, 7]));
    held.added.push((kinds::ATTACK_ANIMATION, vec![2, 0x82, 1]));
    punch(held.clone(), "07 00 02 82 01");
    held.added[1].1 = vec![0, 8];
    punch(held.clone(), "07 00 00 08");
    held.added[1].1 = vec![1, 0x80];
    punch(held, "07 00 01 06");
}

#[test]
fn placing_with_the_off_hand_swings_that_hand() {
    let mut stage = Stage::at(POSITION);

    broadcast_swing(&mut stage.region, STEVE, Hand::Off);

    assert_eq!(
        stage.flush_watcher(),
        [frame(clientbound::SWING_ANIMATION, "07 01 01 06")]
    );
    assert!(stage.flush_own().is_empty());
}

/// `entities.md` 第 6 节。
#[test]
fn leaving_tells_the_viewers_to_remove_the_entity() {
    let mut stage = Stage::at(POSITION);

    on_leave(&mut stage.region, STEVE);

    assert_eq!(
        stage.flush_watcher(),
        [frame(clientbound::REMOVE_ENTITIES, "01 07")]
    );
    assert!(stage.flush_own().is_empty());
}

#[test]
fn requests_for_a_player_that_is_gone_are_ignored() {
    let mut stage = Stage::at(POSITION);
    let gone = PlayerId(99);

    on_punch(&mut stage.region, gone);
    on_player_input(&mut stage.region, gone, SHIFT);
    on_player_abilities(&mut stage.region, gone, FLYING);
    on_player_command(
        &mut stage.region,
        gone,
        PlayerCommandKind::StartSprinting,
        0,
    );
    on_player_command(
        &mut stage.region,
        gone,
        PlayerCommandKind::StartFallFlying,
        0,
    );
    on_leave(&mut stage.region, gone);

    assert!(stage.flush_watcher().is_empty());
    assert!(stage.flush_own().is_empty());
}

/// `entities.md` 第 11 节的 `[跑]`。
#[test]
fn equipment_change_matches_official_bytes() {
    let mut stage = Stage::at(POSITION);
    stage.player().inventory.slots[OFF_HAND_SLOT] = ItemStack::new(STONE, 1);
    send_equipment_changes(&mut stage.region);
    stage.flush_watcher();

    let inventory = &mut stage.player().inventory;
    inventory.slots[HOTBAR_SLOT] = ItemStack::new(STONE, 64);
    inventory.slots[OFF_HAND_SLOT] = ItemStack::empty();
    inventory.slots[HEAD_SLOT] = ItemStack::new(DIAMOND_HELMET, 1);
    send_equipment_changes(&mut stage.region);

    assert_eq!(
        stage.flush_watcher(),
        [frame(
            clientbound::SET_EQUIPMENT,
            "07
             80 40 01 00 00
             81 00
             05 01 bc 08 00 00"
        )]
    );
    assert!(stage.flush_own().is_empty());
}

#[test]
fn start_using_sends_the_active_hand_immediately_without_consuming_the_equipment_diff() {
    let mut stage = Stage::at(POSITION);
    stage.player().inventory.slots[OFF_HAND_SLOT] =
        ItemStack::new(mc_bamboo_data::items::SHIELD, 1);
    let off = frame(clientbound::SET_EQUIPMENT, "07 01 01 a6 0b 00 00");
    assert!(crate::player_shield::start(
        &mut stage.region,
        STEVE,
        Hand::Off
    ));
    assert_eq!(stage.flush_watcher(), std::slice::from_ref(&off));
    assert!(stage.flush_own().is_empty());
    assert!(crate::player_shield::start(
        &mut stage.region,
        STEVE,
        Hand::Off
    ));
    assert!(stage.flush_watcher().is_empty());
    send_equipment_changes(&mut stage.region);
    assert_eq!(stage.flush_watcher(), [off]);

    crate::player_consume::stop_using_item(&mut stage.region, STEVE);
    stage.player().inventory.slots[HOTBAR_SLOT] = ItemStack::new(mc_bamboo_data::items::APPLE, 2);
    send_equipment_changes(&mut stage.region);
    stage.flush_watcher();
    assert!(crate::player_consume::start(
        &mut stage.region,
        STEVE,
        Hand::Main
    ));
    assert_eq!(
        stage.flush_watcher(),
        [frame(clientbound::SET_EQUIPMENT, "07 00 02 ef 07 00 00")]
    );
    send_equipment_changes(&mut stage.region);
    assert!(stage.flush_watcher().is_empty());
    assert!(stage.flush_own().is_empty());
}

#[test]
fn equipment_is_only_sent_for_the_slots_that_changed() {
    let mut stage = Stage::at(POSITION);
    stage.player().inventory.slots[HOTBAR_SLOT] = ItemStack::new(STONE, 64);
    stage.player().inventory.slots[HEAD_SLOT] = ItemStack::new(DIAMOND_HELMET, 1);
    send_equipment_changes(&mut stage.region);
    stage.flush_watcher();

    stage.player().inventory.slots[HOTBAR_SLOT].count = 63;
    send_equipment_changes(&mut stage.region);
    assert_eq!(
        stage.flush_watcher(),
        [frame(clientbound::SET_EQUIPMENT, "07 00 3f 01 00 00")]
    );

    send_equipment_changes(&mut stage.region);
    assert!(stage.flush_watcher().is_empty());
}

#[test]
fn components_reach_the_viewers_and_count_as_a_change() {
    let mut stage = Stage::at(POSITION);
    stage.player().inventory.slots[HOTBAR_SLOT] = ItemStack {
        item: STONE,
        count: 2,
        added: vec![(1, vec![0x10])],
        removed: vec![12],
        bundle_selected: None,
    };
    send_equipment_changes(&mut stage.region);
    assert_eq!(
        stage.flush_watcher(),
        [frame(
            clientbound::SET_EQUIPMENT,
            "07 00 02 01 01 01 01 10 0c"
        )]
    );

    // 官方 `equipmentHasChanged` 用 `ItemStack.matches` 比，组件变了也要重发。
    stage.player().inventory.slots[HOTBAR_SLOT].added.clear();
    send_equipment_changes(&mut stage.region);
    assert_eq!(
        stage.flush_watcher(),
        [frame(clientbound::SET_EQUIPMENT, "07 00 02 01 00 01 0c")]
    );

    let frames = parse_frames(&pairing_frames(stage.player()));
    assert_eq!(frames[3].body, hex("07 00 02 01 00 01 0c"));
}

#[test]
fn a_stack_with_a_zero_count_is_the_same_as_an_empty_slot() {
    let mut stage = Stage::at(POSITION);

    stage.player().inventory.slots[HOTBAR_SLOT] = ItemStack::new(STONE, 0);
    send_equipment_changes(&mut stage.region);

    assert!(stage.flush_watcher().is_empty());
}

/// 数量不是零的空气照官方 `ItemStack.matches` 算变了一次，发出去的还是一个空槽位。
///
/// 客户端发不出这种物品：`set_creative_mode_slot` 里空气一律变成空物品堆。
#[test]
fn air_with_a_count_counts_as_a_change_once() {
    let mut stage = Stage::at(POSITION);

    stage.player().inventory.slots[OFF_HAND_SLOT] = ItemStack::new(0, 5);
    send_equipment_changes(&mut stage.region);
    assert_eq!(
        stage.flush_watcher(),
        [frame(clientbound::SET_EQUIPMENT, "07 01 00")]
    );

    send_equipment_changes(&mut stage.region);
    assert!(stage.flush_watcher().is_empty());
}

#[test]
fn equipment_changes_without_viewers_are_remembered() {
    let mut stage = Stage::at(POSITION);
    stage.player().sync.seen_by.clear();
    stage.player().inventory.slots[HOTBAR_SLOT] = ItemStack::new(STONE, 1);
    send_equipment_changes(&mut stage.region);

    stage.player().sync.seen_by.insert(WATCHER);
    send_equipment_changes(&mut stage.region);

    assert!(stage.flush_watcher().is_empty());
}

#[test]
fn range_is_sixteen_blocks_per_chunk_up_to_the_tracking_limit() {
    assert_eq!(visible_range(2, MAX_TRACKING_RANGE), 32.0);
    assert_eq!(visible_range(10, MAX_TRACKING_RANGE), 160.0);
    assert_eq!(visible_range(32, MAX_TRACKING_RANGE), 512.0);
    assert_eq!(visible_range(33, MAX_TRACKING_RANGE), 512.0);
}

// 下面是走完整 tick 的多人场景。

fn entity_id(frame: &Frame) -> i32 {
    Reader::new(&frame.body).varint().unwrap()
}

fn added(frames: &[Frame]) -> Vec<i32> {
    frames_with_id(frames, clientbound::ADD_ENTITY)
        .into_iter()
        .map(entity_id)
        .collect()
}

fn removed(frames: &[Frame]) -> Vec<i32> {
    frames_with_id(frames, clientbound::REMOVE_ENTITIES)
        .into_iter()
        .map(|frame| {
            let mut reader = Reader::new(&frame.body);
            assert_eq!(reader.varint(), Ok(1));
            reader.varint().unwrap()
        })
        .collect()
}

/// `add_entity` 里的 x。
fn added_x(frame: &Frame) -> f64 {
    let mut reader = Reader::new(&frame.body);
    reader.varint().unwrap();
    reader.uuid().unwrap();
    reader.varint().unwrap();
    reader.f64().unwrap()
}

/// 一步的 `entity_position_sync` 里的 x。
fn synced_x(frame: &Frame) -> f64 {
    let mut reader = Reader::new(&frame.body);
    for _ in 0..3 {
        reader.varint().unwrap();
    }
    reader.f64().unwrap()
}

fn sees(server: &Harness, viewer: &Client, target: &Client) -> bool {
    server.player(target).sync.seen_by.contains(&viewer.id)
}

fn settle_with(server: &mut Harness, name: &str, view_distance: i8) -> Client {
    let client = server.join_with(name, client_requesting(view_distance));
    server.confirm_teleport(&client);
    server.receive_all_chunks(&client);
    client
}

/// 跑几个 tick 并回确认，留下收到的所有包。`receive_all_chunks` 只留区块。
fn receive_frames(server: &mut Harness, client: &Client, ticks: usize) -> Vec<Frame> {
    let mut received = Vec::new();
    for _ in 0..ticks {
        server.tick();
        let frames = client.take_frames();
        for _ in frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED) {
            server.acknowledge_batch(client, 64.0);
        }
        received.extend(frames);
    }
    received
}

/// 两名站在出生点的玩家，已经互相看见，`onGround` 也发过了。
fn two_players() -> (Harness, Client, Client) {
    let mut server = Harness::new(8);
    let alice = server.join_and_settle("Alice");
    let bob = server.join_and_settle("Bob");
    server.move_to(&alice, SPAWN_X, SPAWN_Z);
    server.move_to(&bob, SPAWN_X, SPAWN_Z);
    server.tick();
    server.tick();
    assert!(sees(&server, &alice, &bob) && sees(&server, &bob, &alice));
    alice.take_frames();
    bob.take_frames();
    (server, alice, bob)
}

fn assert_info_comes_first(frames: &[Frame], target: &Client) {
    let info = frames
        .iter()
        .position(|frame| {
            frame.id == clientbound::PLAYER_INFO_UPDATE
                && frame.body[0] == 0xff
                && frame
                    .body
                    .windows(16)
                    .any(|part| part == target.uuid.as_bytes())
        })
        .expect("进服时发了 ADD_PLAYER");
    let add = frames
        .iter()
        .position(|frame| frame.id == clientbound::ADD_ENTITY)
        .expect("这一段里配对了");
    assert!(info < add);
    assert_eq!(frames[add].body[1..17], *target.uuid.as_bytes());
    assert_eq!(frames[add - 1].id, clientbound::BUNDLE_DELIMITER);
}

#[test]
fn player_info_comes_before_add_entity_across_two_joins() {
    let mut server = Harness::new(8);
    let alice = server.join_and_settle("Alice");
    alice.take_frames();

    let bob = server.join("Bob");
    server.confirm_teleport(&bob);
    server.tick();

    // Alice 早就有出生点的区块了，Bob 这时候一个区块也没有。
    let seen_by_alice = alice.take_frames();
    assert_eq!(added(&seen_by_alice), [bob.id.0]);
    assert_info_comes_first(&seen_by_alice, &bob);
    let mut seen_by_bob = bob.take_frames();
    assert!(added(&seen_by_bob).is_empty());

    server.tick();

    seen_by_bob.extend(bob.take_frames());
    assert_eq!(added(&seen_by_bob), [alice.id.0]);
    assert_info_comes_first(&seen_by_bob, &alice);
    assert!(added(&alice.take_frames()).is_empty());
}

#[test]
fn add_entity_uses_the_same_id_as_the_login_of_that_player() {
    let mut server = Harness::new(8);
    let alice = server.join_and_settle("Alice");
    alice.take_frames();
    let bob = server.join("Bob");

    server.tick();

    let login = bob.take_frames().remove(0);
    assert_eq!(login.id, clientbound::LOGIN);
    let frames = alice.take_frames();
    let add_entity = frames_with_id(&frames, clientbound::ADD_ENTITY)[0];
    assert_eq!(login.body[..4], bob.id.0.to_be_bytes());
    assert_eq!(entity_id(add_entity), bob.id.0);
}

#[test]
fn nobody_is_paired_with_itself() {
    let mut server = Harness::new(8);
    let alice = server.join_and_settle("Alice");

    for _ in 0..5 {
        server.tick();
    }

    assert!(added(&alice.take_frames()).is_empty());
    assert!(server.player(&alice).sync.seen_by.is_empty());
}

#[test]
fn range_depends_on_the_view_distance_of_the_viewer() {
    let mut server = Harness::new(10);
    let alice = settle_with(&mut server, "Alice", 12);
    let bob = settle_with(&mut server, "Bob", 2);
    server.tick();

    let walk = |server: &mut Harness, distance: f64| {
        server.move_to(&bob, SPAWN_X + distance, SPAWN_Z);
        server.receive_all_chunks(&bob);
        (sees(server, &alice, &bob), sees(server, &bob, &alice))
    };

    // Bob 请求 2，范围是 32 格。Alice 请求 12，被服务端限制到 10，范围是 160 格。
    assert_eq!(walk(&mut server, 32.0), (true, true));
    // Alice 的区块还在 Bob 的跟踪范围里，挡住它的只有距离。
    assert_eq!(walk(&mut server, 32.5), (true, false));
    assert_eq!(walk(&mut server, 160.0), (true, false));
    assert_eq!(walk(&mut server, 160.5), (false, false));
}

#[test]
fn distance_ignores_height() {
    let (mut server, alice, bob) = two_players();

    server.request(
        &bob,
        PlayRequest::MovePlayer {
            position: Some(Vec3::new(SPAWN_X, 300.0, SPAWN_Z)),
            rotation: None,
            on_ground: false,
            horizontal_collision: false,
        },
    );
    server.tick();

    assert!(sees(&server, &alice, &bob));
    assert!(removed(&alice.take_frames()).is_empty());
}

#[test]
fn pairing_waits_until_the_chunk_of_the_target_was_sent() {
    let mut server = Harness::new(8);
    let alice = settle_with(&mut server, "Alice", 8);
    // 确认之前只发出生点周围 5×5，Alice 站在它外面的区块里。
    server.move_to(&alice, SPAWN_X + 48.0, SPAWN_Z);
    server.receive_all_chunks(&alice);
    alice.take_frames();
    let chunk_of_alice = ChunkPos::new(3, 0);

    let bob = server.join_with("Bob", client_requesting(8));
    server.confirm_teleport(&bob);
    for _ in 0..10 {
        server.tick();
    }

    let waiting = bob.take_frames();
    assert!(!received_chunks(&waiting).contains(&chunk_of_alice));
    assert!(added(&waiting).is_empty());
    assert!(!sees(&server, &bob, &alice));
    // 反方向不受影响，Alice 早就有出生点的区块了。
    assert_eq!(added(&alice.take_frames()), [bob.id.0]);

    server.acknowledge_batch(&bob, 64.0);
    server.tick();

    // 区块批次排在 tick 的最后，这一 tick 的配对已经过去了。
    let arrived = bob.take_frames();
    assert!(received_chunks(&arrived).contains(&chunk_of_alice));
    assert!(added(&arrived).is_empty());

    server.tick();

    assert_eq!(added(&bob.take_frames()), [alice.id.0]);
}

#[test]
fn walking_into_a_chunk_the_viewer_is_still_waiting_for_removes_the_entity() {
    let mut server = Harness::new(8);
    let alice = settle_with(&mut server, "Alice", 8);
    let bob = server.join_with("Bob", client_requesting(8));
    server.confirm_teleport(&bob);
    server.tick();
    server.tick();
    assert!(sees(&server, &bob, &alice));
    bob.take_frames();

    // Bob 没确认过，只收到了 5×5，这个区块还在 `pending`。
    server.move_to(&alice, SPAWN_X + 48.0, SPAWN_Z);
    server.tick();

    assert_eq!(removed(&bob.take_frames()), [alice.id.0]);
    assert!(!sees(&server, &bob, &alice));
}

#[test]
fn walking_out_of_range_and_back_reintroduces_the_entity() {
    let (mut server, alice, bob) = two_players();

    server.move_to(&bob, SPAWN_X + 100.0, SPAWN_Z);
    server.tick();

    assert_eq!(removed(&alice.take_frames()), [bob.id.0]);
    assert_eq!(removed(&bob.take_frames()), [alice.id.0]);
    assert!(!sees(&server, &alice, &bob) && !sees(&server, &bob, &alice));

    // 没有人看着的时候同步也在继续，这一段走完 `base` 已经在远处了。
    let far_away = receive_frames(&mut server, &bob, 4);
    assert!(added(&far_away).is_empty());
    // 实体包一个都没有；只有定位栏上 Bob 的点换成了区块路标（官方 `updateWaypoint`）。
    // No entity packet at all; only Bob's locator bar dot became a chunk
    // waypoint (vanilla `updateWaypoint`).
    assert_eq!(alice.take_ids(), [clientbound::WAYPOINT]);

    server.move_to(&bob, SPAWN_X, SPAWN_Z);
    let back = receive_frames(&mut server, &bob, 4);

    let frames = alice.take_frames();
    assert_eq!(added(&frames), [bob.id.0]);
    let add_entity = frames_with_id(&frames, clientbound::ADD_ENTITY)[0];
    assert_eq!(added_x(add_entity), SPAWN_X + 100.0);
    // 新观察者从上次发出去的位置开始，全量同步把它带回来。
    let sync = frames_with_id(&frames, clientbound::ENTITY_POSITION_SYNC)[0];
    assert_eq!(entity_id(sync), bob.id.0);
    assert_eq!(synced_x(sync), SPAWN_X);
    assert_eq!(added(&back), [alice.id.0]);
    assert!(removed(&frames).is_empty());
}

#[test]
fn leaving_while_watched_removes_the_entity_before_the_tab_entry() {
    let (mut server, alice, bob) = two_players();

    server.leave(&bob);
    server.tick();

    let frames = alice.take_frames();
    let ids: Vec<i32> = frames.iter().map(|frame| frame.id).collect();
    assert_eq!(
        ids,
        [
            clientbound::SYSTEM_CHAT,
            clientbound::REMOVE_ENTITIES,
            clientbound::PLAYER_INFO_REMOVE,
        ]
    );
    assert_eq!(removed(&frames), [bob.id.0]);
    // Bob 也是 Alice 的观察者，走了之后不能留在她的 `seen_by` 里。
    assert!(server.player(&alice).sync.seen_by.is_empty());
}

#[test]
fn leaving_unseen_tells_nobody_to_remove_an_entity() {
    let mut server = Harness::new(8);
    let alice = server.join_and_settle("Alice");
    let bob = server.join_and_settle("Bob");
    server.move_to(&bob, SPAWN_X + 100.0, SPAWN_Z);
    server.tick();
    alice.take_frames();

    server.leave(&bob);
    server.tick();

    assert!(removed(&alice.take_frames()).is_empty());
}

#[test]
fn rejoining_gets_a_new_entity_for_everyone() {
    let (mut server, alice, bob) = two_players();

    server.leave(&bob);
    let carol = server.join("Carol");
    server.tick();

    let frames = alice.take_frames();
    assert_eq!(removed(&frames), [bob.id.0]);
    assert_eq!(added(&frames), [carol.id.0]);
}

#[test]
fn metadata_reaches_the_viewers_and_the_player_itself() {
    let (mut server, alice, bob) = two_players();

    server.request(&bob, PlayRequest::PlayerInput { flags: SHIFT });
    server.tick();

    let id = bob.id.0 as u8;
    for receiver in [&alice, &bob] {
        let frames = receiver.take_frames();
        let data = frames_with_id(&frames, clientbound::SET_ENTITY_DATA);
        assert_eq!(data.len(), 1);
        assert_eq!(data[0].body, [id, 0x00, 0x00, 0x02, 0x06, 0x14, 0x05, 0xff]);
    }
}

#[test]
fn changed_client_information_reaches_the_viewers_and_the_player_itself() {
    let (mut server, alice, bob) = two_players();

    server.request(
        &bob,
        PlayRequest::ClientInformation(ClientInformation {
            main_hand: HumanoidArm::Right,
            ..client_requesting(2)
        }),
    );
    server.tick();

    let id = bob.id.0 as u8;
    for receiver in [&alice, &bob] {
        let frames = receiver.take_frames();
        let data = frames_with_id(&frames, clientbound::SET_ENTITY_DATA);
        assert_eq!(data.len(), 1);
        assert_eq!(data[0].body, [id, 0x0f, 0x2a, 0x01, 0xff]);
    }
    assert!(!server.player(&bob).sync.metadata_dirty);
}

/// 箭插在玩家身上：`DATA_ARROW_COUNT_ID`（index 12，INT）随下一轮元数据发给观看者和本人。
///
/// An arrow stuck in a player: `DATA_ARROW_COUNT_ID` (index 12, INT) goes to the viewers and
/// the player in the next metadata round.
#[test]
fn a_stuck_arrow_reaches_the_viewers_and_the_player_itself() {
    let (mut server, alice, bob) = two_players();
    for receiver in [&alice, &bob] {
        receiver.take_frames();
    }

    server
        .world
        .islands
        .region
        .players
        .get_mut(&bob.id)
        .expect("鲍勃在主岛上")
        .arrows
        .add();
    server.tick();

    let id = bob.id.0 as u8;
    for receiver in [&alice, &bob] {
        let frames = receiver.take_frames();
        let data = frames_with_id(&frames, clientbound::SET_ENTITY_DATA);
        assert_eq!(data.len(), 1);
        assert_eq!(data[0].body, [id, 0x0c, 0x01, 0x01, 0xff]);
    }
}

#[test]
fn new_viewer_gets_the_metadata_set_before_it_arrived() {
    let mut server = Harness::new(8);
    let alice = server.join_and_settle("Alice");
    server.request(&alice, PlayRequest::PlayerInput { flags: SHIFT });
    server.tick();

    let bob = server.join("Bob");
    server.confirm_teleport(&bob);
    let frames = receive_frames(&mut server, &bob, 2);

    let index = frames
        .iter()
        .position(|frame| frame.id == clientbound::ADD_ENTITY)
        .expect("Bob 看得见 Alice");
    let id = alice.id.0 as u8;
    assert_eq!(frames[index + 1].id, clientbound::SET_ENTITY_DATA);
    assert_eq!(
        frames[index + 1].body,
        [
            &[id, 0x00, 0x00, 0x02, 0x06, 0x14, 0x05][..],
            &[0x09, 0x03, 0x41, 0xa0, 0x00, 0x00],
            &[0x0f, 0x2a, 0x00, 0x10, 0x00, 0x7f, 0xff],
        ]
        .concat()
    );
}

#[test]
fn delta_overflow_falls_back_to_entity_position_sync() {
    let (mut server, alice, bob) = two_players();

    server.move_to(&bob, SPAWN_X + 10.0, SPAWN_Z);
    server.tick();
    server.tick();

    let frames = alice.take_frames();
    let syncs = frames_with_id(&frames, clientbound::ENTITY_POSITION_SYNC);
    assert_eq!(syncs.len(), 1);
    assert_eq!(entity_id(syncs[0]), bob.id.0);
    assert_eq!(synced_x(syncs[0]), SPAWN_X + 10.0);
    assert!(frames_with_id(&frames, clientbound::MOVE_ENTITY_POS).is_empty());
}

#[test]
fn walking_sends_small_deltas() {
    let (mut server, alice, bob) = two_players();

    server.move_to(&bob, SPAWN_X + 0.25, SPAWN_Z);
    server.tick();
    server.tick();

    let frames = alice.take_frames();
    let moves = frames_with_id(&frames, clientbound::MOVE_ENTITY_POS);
    assert_eq!(moves.len(), 1);
    let id = bob.id.0 as u8;
    assert_eq!(moves[0].body[..2], [id, 0x03]);
    assert_eq!(moves[0].body[3..], [0x04, 0x00, 0x00, 0x00, 0x00, 0x00]);
}

#[test]
fn moves_below_the_threshold_send_nothing_and_keep_the_base() {
    let (mut server, alice, bob) = two_players();
    let base = server.player(&bob).sync.base;

    server.move_to(&bob, SPAWN_X + 0.002, SPAWN_Z);
    server.tick();
    server.tick();

    let frames = alice.take_frames();
    assert!(frames_with_id(&frames, clientbound::MOVE_ENTITY_POS).is_empty());
    assert_eq!(server.player(&bob).sync.base, base);
}

#[test]
fn turning_reaches_the_viewers_as_rotation_and_head() {
    let (mut server, alice, bob) = two_players();

    server.request(
        &bob,
        PlayRequest::MovePlayer {
            position: None,
            rotation: Some((90.0, 0.0)),
            on_ground: true,
            horizontal_collision: false,
        },
    );
    server.tick();
    server.tick();

    let frames = alice.take_frames();
    let id = bob.id.0 as u8;
    let turn = frames_with_id(&frames, clientbound::MOVE_ENTITY_ROT);
    assert_eq!(turn[0].body, [id, 0x01, 0x40, 0x00]);
    let head = frames_with_id(&frames, clientbound::ROTATE_HEAD);
    assert_eq!(head[0].body, [id, 0x40]);
    assert!(frames_with_id(&bob.take_frames(), clientbound::MOVE_ENTITY_ROT).is_empty());
}

#[test]
fn every_viewer_gets_the_same_bytes() {
    let mut server = Harness::new(8);
    let alice = server.join_and_settle("Alice");
    let bob = server.join_and_settle("Bob");
    let carol = server.join_and_settle("Carol");
    server.tick();
    server.tick();
    alice.take_frames();
    carol.take_frames();

    server.request(
        &bob,
        PlayRequest::MovePlayer {
            position: Some(Vec3::new(SPAWN_X + 0.25, SPAWN_Y, SPAWN_Z)),
            rotation: Some((45.0, 10.0)),
            on_ground: true,
            horizontal_collision: false,
        },
    );
    server.request(&bob, PlayRequest::Punch);
    server.tick();
    server.tick();

    let about_bob = |client: &Client| -> Vec<Frame> {
        client
            .take_frames()
            .into_iter()
            .filter(|frame| Reader::new(&frame.body).varint() == Ok(bob.id.0))
            .collect()
    };
    let seen_by_alice = about_bob(&alice);
    assert!(seen_by_alice.len() >= 3);
    assert_eq!(seen_by_alice, about_bob(&carol));
}

#[test]
fn punching_reaches_viewers_but_not_the_puncher() {
    let (mut server, alice, bob) = two_players();

    server.request(&bob, PlayRequest::Punch);
    server.tick();

    let frames = alice.take_frames();
    let swings = frames_with_id(&frames, clientbound::SWING_ANIMATION);
    assert_eq!(swings[0].body, [bob.id.0 as u8, 0x00, 0x01, 0x06]);
    assert!(frames_with_id(&bob.take_frames(), clientbound::SWING_ANIMATION).is_empty());
}

#[test]
fn switching_the_held_item_updates_the_main_hand_for_viewers_only() {
    let (mut server, alice, bob) = two_players();
    let player = server.region().players.get_mut(&bob.id).unwrap();
    player.inventory.slots[HOTBAR_SLOT] = ItemStack::new(STONE, 64);
    player.inventory.slots[HOTBAR_SLOT + 1] = ItemStack::new(DIAMOND_HELMET, 1);
    server.tick();
    let id = bob.id.0 as u8;
    let frames = alice.take_frames();
    assert_eq!(
        frames_with_id(&frames, clientbound::SET_EQUIPMENT)[0].body,
        [id, 0x00, 0x40, 0x01, 0x00, 0x00]
    );

    server.request(&bob, PlayRequest::SetCarriedItem { slot: 1 });
    server.tick();

    let frames = alice.take_frames();
    let equipment = frames_with_id(&frames, clientbound::SET_EQUIPMENT);
    assert_eq!(equipment.len(), 1);
    assert_eq!(equipment[0].body, [id, 0x00, 0x01, 0xbc, 0x08, 0x00, 0x00]);
    assert!(frames_with_id(&bob.take_frames(), clientbound::SET_EQUIPMENT).is_empty());
}

#[test]
fn new_viewer_gets_the_equipment_in_the_pairing_bundle() {
    let mut server = Harness::new(8);
    let alice = server.join_and_settle("Alice");
    let player = server.region().players.get_mut(&alice.id).unwrap();
    player.inventory.slots[HOTBAR_SLOT] = ItemStack::new(STONE, 64);
    server.tick();

    let bob = server.join("Bob");
    server.confirm_teleport(&bob);
    let frames = receive_frames(&mut server, &bob, 2);

    let index = frames
        .iter()
        .position(|frame| frame.id == clientbound::ADD_ENTITY)
        .expect("Bob 看得见 Alice");
    assert_eq!(frames[index + 2].id, clientbound::SET_EQUIPMENT);
    assert_eq!(
        frames[index + 2].body,
        [alice.id.0 as u8, 0x00, 0x40, 0x01, 0x00, 0x00]
    );
    assert_eq!(frames[index + 3].id, clientbound::BUNDLE_DELIMITER);
}

#[test]
fn kicked_viewer_stays_harmless_until_it_leaves() {
    let (mut server, alice, bob) = two_players();

    server.request(
        &alice,
        PlayRequest::MovePlayer {
            position: Some(Vec3::new(f64::NAN, 0.0, 0.0)),
            rotation: None,
            on_ground: false,
            horizontal_collision: false,
        },
    );
    server.request(&bob, PlayRequest::Punch);
    server.move_to(&bob, SPAWN_X + 0.5, SPAWN_Z);
    server.tick();
    server.tick();
    assert!(alice.is_closed());

    server.leave(&alice);
    server.tick();

    assert!(server.player(&bob).sync.seen_by.is_empty());
}

#[test]
fn world_borders_do_not_break_the_sync() {
    let (mut server, alice, bob) = two_players();

    for (x, z) in [
        (3.0e7, 3.0e7),
        (-3.0e7, -3.0e7),
        (f64::INFINITY, f64::NEG_INFINITY),
        (SPAWN_X, SPAWN_Z),
    ] {
        server.move_to(&bob, x, z);
        server.tick();
        server.tick();
    }

    assert!(!alice.is_closed() && !bob.is_closed());
}

#[test]
fn a_suppressed_punch_resets_attack_strength_but_does_not_resend_the_swing() {
    let mut stage = Stage::at(POSITION);
    let mut held = ItemStack::new(mc_bamboo_data::items::STONE, 1);
    held.added.push((
        mc_bamboo_data::registries::data_component_type::ATTACK_ANIMATION,
        vec![2, 5],
    ));
    *stage
        .player()
        .inventory
        .equipment_mut(EquipmentSlot::MainHand)
        .unwrap() = held;
    on_punch(&mut stage.region, STEVE);
    assert_eq!(
        stage.flush_watcher(),
        [frame(clientbound::SWING_ANIMATION, "07 00 02 05")]
    );
    stage.player().entity_ticks = 2;
    stage.player().attack_strength_ticker = 5;
    on_punch(&mut stage.region, STEVE);
    assert!(stage.flush_watcher().is_empty());
    assert_eq!(stage.player().attack_strength_ticker, 0);
    stage.player().entity_ticks = 3;
    on_punch(&mut stage.region, STEVE);
    assert_eq!(
        stage.flush_watcher(),
        [frame(clientbound::SWING_ANIMATION, "07 00 02 05")]
    );
}
