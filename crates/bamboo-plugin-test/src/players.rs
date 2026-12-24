//! 玩家能做的事。发出去的动作排在下一刻，推进以后才看得到结果；自己会推进的在说明里写着。
//!
//! What players can do. Actions are queued for the next tick and show results once the world has
//! ticked; those that tick by themselves say so.

use crate::{
    Click, ContainerInput, Dimension, Face, GameMode, Mode, Player, PlayerState, SignSide, Stack,
    Target, World, core::Connected, packet_pos,
};
use mc_bamboo_core::{
    BlockPos, Direction, Hand, Vec3,
    sign::{LINES, MAX_LINE_CHARS},
};
use mc_bamboo_game::plugin_test::{Joining, offline_uuid};
use mc_bamboo_nbt::json::tag_to_json;
use mc_bamboo_protocol::packet::play::{
    ClientCommandKind, HashedStack, PlayRequest, PlayerActionKind, PlayerCommandKind,
};
use std::collections::BTreeMap;
use uuid::Uuid;

/// 步行时每刻走多远。 / Distance walked per tick.
const STRIDE: f64 = 0.5;
const JUMP: u8 = 0x10;
const SNEAK: u8 = 0x20;
const SPRINT: u8 = 0x40;

/// 玩家怎样进服，交给 [`World::join_with`] 改。 / How a player joins, for [`World::join_with`].
#[derive(Clone, Debug)]
pub struct Join {
    uuid: Uuid,
    locale: String,
    address: String,
    host: String,
    operator: Option<u8>,
    at: Option<(Dimension, [f64; 3])>,
    beside: Option<Player>,
    game_mode: Option<GameMode>,
    vulnerable: bool,
}

impl Join {
    fn new(name: &str) -> Self {
        Self {
            uuid: offline_uuid(name),
            locale: "en_us".into(),
            address: "127.0.0.1".into(),
            host: "play.example.com".into(),
            operator: None,
            at: None,
            beside: None,
            game_mode: None,
            vulnerable: false,
        }
    }

    /// 用这个身份，不从名字算。 / This identity instead of the one derived from the name.
    pub fn uuid(mut self, uuid: Uuid) -> Self {
        self.uuid = uuid;
        self
    }

    /// 客户端语言，如 `zh_cn`；缺省 `en_us`。 / Client language such as `zh_cn`; `en_us` by default.
    pub fn locale(mut self, locale: &str) -> Self {
        self.locale = locale.to_owned();
        self
    }

    /// 从这个 IP 来。 / Comes from this IP address.
    pub fn address(mut self, ip: &str) -> Self {
        self.address = ip.to_owned();
        self
    }

    /// 客户端里填的服务器地址。 / The server address typed into the client.
    pub fn host(mut self, host: &str) -> Self {
        self.host = host.to_owned();
        self
    }

    /// 进来时已经是这个等级的 OP，1 到 4。 / Already an operator of this level, 1 to 4.
    pub fn op(mut self, level: u8) -> Self {
        self.operator = Some(level);
        self
    }

    /// 主世界里的这个位置。 / This position in the overworld.
    pub fn at(self, position: [f64; 3]) -> Self {
        self.inside(Dimension::Overworld, position)
    }

    /// 某个维度里的这个位置。 / This position in a dimension.
    pub fn inside(mut self, dimension: Dimension, position: [f64; 3]) -> Self {
        self.at = Some((dimension, position));
        self
    }

    /// 站到这个人身边。多岛时不写这个，每个人各在一座岛。
    /// Next to this player. Without it every player gets an island of their own in multi-island
    /// modes.
    pub fn beside(mut self, other: Player) -> Self {
        self.beside = Some(other);
        self
    }

    /// 游戏模式，不写时用世界的。 / Game mode; the world's own by default.
    pub fn game_mode(mut self, mode: GameMode) -> Self {
        self.game_mode = Some(mode);
        self
    }

    /// 马上就能受伤。照官方规则，刚进服和刚重生的 60 刻里不受伤。
    /// Can be hurt right away. By vanilla rules nobody is for 60 ticks after joining or
    /// respawning.
    pub fn vulnerable(mut self) -> Self {
        self.vulnerable = true;
        self
    }
}

/// 在菜单里怎么点。 / How to click in a menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuClick {
    /// 左键。 / Left button.
    Left,
    /// 右键。 / Right button.
    Right,
    /// 按住 Shift 左键。 / Shift and left button.
    ShiftLeft,
    /// 按住 Shift 右键。 / Shift and right button.
    ShiftRight,
    /// 指着它按数字键，0 到 8 是快捷栏的格。 / A number key over it; 0 to 8 are hotbar slots.
    Number(u8),
    /// 指着它按副手键。 / The offhand key over it.
    Offhand,
    /// 双击，收拢同类。 / Double click, gathering alike items.
    Double,
    /// 鼠标中键，创造模式里复制。 / Middle button, copying in creative mode.
    Middle,
    /// 指着它按丢弃键，丢一个。 / The drop key over it, dropping one.
    Drop,
    /// Ctrl 加丢弃键，丢一组。 / Control and the drop key, dropping the stack.
    DropStack,
}

impl MenuClick {
    fn wire(self) -> (ContainerInput, i8) {
        match self {
            Self::Left => (ContainerInput::Pickup, 0),
            Self::Right => (ContainerInput::Pickup, 1),
            Self::ShiftLeft => (ContainerInput::QuickMove, 0),
            Self::ShiftRight => (ContainerInput::QuickMove, 1),
            Self::Number(key) => (ContainerInput::Swap, key as i8),
            Self::Offhand => (ContainerInput::Swap, 40),
            Self::Double => (ContainerInput::PickupAll, 0),
            Self::Middle => (ContainerInput::Clone, 2),
            Self::Drop => (ContainerInput::Throw, 0),
            Self::DropStack => (ContainerInput::Throw, 1),
        }
    }
}

impl World {
    /// 加入玩家并推进到传送确认之后，保留这段期间收到的输出。
    ///
    /// 同一个名字永远是同一个人（离线模式由名字算出的 UUID），离开再进来，背包和位置都在。
    /// 单岛时新玩家都在出生点；多岛时每人相隔 400 格，各在一座岛。被封禁、不在白名单、被插件
    /// 拒绝登录时返回原因。用 `register` 装插件的旧世界没有这些：每次进来都是新的人，也不做登录检查。
    ///
    /// Join a player and tick through teleport confirmation, keeping output received during setup.
    /// The same name is always the same person (the offline-mode UUID of the name), so inventory
    /// and position survive leaving. New players stand at the spawn on a single island, and 400
    /// blocks apart, each on an island of their own, in multi-island modes. Banned, not
    /// whitelisted or refused by a plugin, the error gives the reason. Older worlds using
    /// `register` have none of this: every join is a new person without login checks.
    pub fn join(&mut self, name: &str) -> Result<Player, String> {
        if self.strict {
            return self.join_with(name, |join| join);
        }
        check_name(name)?;
        let index = self.core().players.len();
        let multi_island = self.mode().multi_island();
        let offset = match self.mode() {
            Mode::Lockstep => 0,
            Mode::MultiIsland | Mode::ParallelIslands(_) => place(index)?,
        };
        let name = name.to_owned();
        self.drive("a player joins", move |core, progress| {
            let client = core.harness.join(&name, offset);
            core.admit(progress, name.clone(), client, |core, island| {
                let mut others = core.players[..index]
                    .iter()
                    .filter_map(|p| p.client.as_ref());
                if multi_island && others.any(|c| core.harness.island(c) == Some(island)) {
                    return Err(format!("{name} did not join a separate island"));
                }
                Ok(())
            })
        })?;
        Ok(Player {
            world: self.id,
            index,
        })
    }

    /// 同 [`Self::join`]，先改改他怎么进来。 / Like [`Self::join`], adjusting how they come in.
    ///
    /// ```
    /// # use bamboo_plugin_test::{GameMode, World};
    /// # let mut world = World::builder().build().unwrap();
    /// let admin = world
    ///     .join_with("Admin", |join| join.op(4).locale("zh_cn").game_mode(GameMode::Creative))
    ///     .unwrap();
    /// # assert_eq!(world.state(admin).permission_level, 4);
    /// ```
    pub fn join_with(
        &mut self,
        name: &str,
        adjust: impl FnOnce(Join) -> Join,
    ) -> Result<Player, String> {
        let joining = self.joining(name, adjust(Join::new(name)))?;
        let (mut joining, vulnerable) = joining;
        let hooks = self.hooks.clone();
        let index = self
            .drive("a player joins", move |core, progress| {
                if core
                    .harness
                    .online()
                    .iter()
                    .any(|(uuid, _)| *uuid == joining.uuid)
                {
                    return Err("already in this world; `leave` first".into());
                }
                joining.admitted = core.login(progress, hooks.as_ref(), &joining)?;
                core.join(progress, joining, vulnerable)
            })
            .map_err(|reason: String| {
                if reason.starts_with(name) {
                    reason
                } else {
                    format!("{name} could not join: {reason}")
                }
            })?;
        Ok(Player {
            world: self.id,
            index,
        })
    }

    /// 只走登录检查，不真的进来：插件的 `PreLogin`，再是封禁、白名单、满员，最后插件的
    /// `LoginVerdict`。被拒绝时给出玩家看到的话。
    /// Only the login checks, without joining: the plugins' `PreLogin`, then bans, whitelist and a
    /// full server, then the plugins' `LoginVerdict`. The error is what the player would read.
    pub fn try_login(&mut self, name: &str) -> Result<(), String> {
        self.try_login_with(name, |join| join)
    }

    /// 同 [`Self::try_login`]，先改改他怎么进来。 / Like [`Self::try_login`], with adjustments.
    pub fn try_login_with(
        &mut self,
        name: &str,
        adjust: impl FnOnce(Join) -> Join,
    ) -> Result<(), String> {
        let (joining, _) = self.joining(name, adjust(Join::new(name)))?;
        let hooks = self.hooks.clone();
        self.drive("plugins check a login", move |core, progress| {
            core.login(progress, hooks.as_ref(), &joining).map(|_| ())
        })
    }

    fn joining(&mut self, name: &str, join: Join) -> Result<(Joining, bool), String> {
        check_name(name)?;
        let beside = match join.beside {
            Some(other) => {
                let position = self
                    .position(other)
                    .ok_or("whom to join beside is not here")?;
                let dimension = self.core().dimension_of(other.index);
                Some((dimension, [position[0] + 1.0, position[1], position[2]]))
            }
            None => None,
        };
        let at = join.at.or(beside);
        let mut first_at = None;
        if at.is_none() {
            if self.mode().multi_island() {
                first_at = Some([8.5 + f64::from(place(self.placed)?), -60.0, 8.5]);
            }
            self.placed += 1;
        }
        let joining = Joining {
            name: name.to_owned(),
            uuid: join.uuid,
            locale: join.locale,
            address: join.address,
            host: join.host,
            brand: "vanilla".into(),
            operator: join.operator,
            at: at.map(|(dimension, position)| (dimension.id(), position)),
            first_at,
            game_mode: join.game_mode.map(GameMode::wire),
            admitted: false,
        };
        Ok((joining, join.vulnerable))
    }

    /// 将离服消息送入连接队列，调用方用 `tick` 推进到插件收到退出事件。
    /// 旧句柄立即失效；先前收到的输出仍可以通过 `take_output` 取走。
    /// Queue a disconnect without ticking. Returns false for invalid, already
    /// disconnected or foreign handles. Previously collected output is retained.
    pub fn leave(&mut self, player: Player) -> bool {
        if !self.owns(player) {
            return false;
        }
        let mut core = self.core_mut();
        let Some(client) = core.players[player.index].client.take() else {
            return false;
        };
        core.harness.leave(&client)
    }

    /// 被踢出去的原因，还在线时为空。 / Why this player was kicked, `None` while still online.
    #[track_caller]
    pub fn kicked(&self, player: Player) -> Option<crate::Text> {
        self.player(player).screen.kicked.clone()
    }

    /// 排队发送聊天，返回队列是否接受。 / Queue chat and report whether the queue accepted it.
    pub fn chat(&self, player: Player, message: &str) -> bool {
        self.send(player, PlayRequest::unsigned_chat(message))
    }

    /// 排队发送命令，允许开头带斜杠。 / Queue a command with an optional leading slash.
    pub fn command(&self, player: Player, command: &str) -> bool {
        let command = command.strip_prefix('/').unwrap_or(command);
        self.send(player, PlayRequest::unsigned_command(command))
    }

    /// 让玩家执行命令，推进一刻，返回他因此看到的那些行。[`Self::lines`] 之后还取得到它们。
    /// Run a command as a player, tick once and return the lines it made them see. They stay
    /// available to [`Self::lines`].
    #[track_caller]
    pub fn run(&mut self, player: Player, command: &str) -> Vec<String> {
        let seen = self.player(player).lines.len();
        let line = command.strip_prefix('/').unwrap_or(command);
        self.must(player, PlayRequest::unsigned_command(line));
        self.tick(1);
        self.player(player).lines[seen..].to_vec()
    }

    /// 送一个这里没有包好的客户端请求。 / Send a client request that has no method here.
    #[track_caller]
    pub fn request(&self, player: Player, request: PlayRequest) {
        self.must(player, request);
    }

    /// 转视角：水平角 0 朝南、90 朝西，俯仰角 -90 朝天。
    /// Turn the view: yaw 0 is south and 90 west, pitch -90 is straight up.
    #[track_caller]
    pub fn look(&self, player: Player, yaw: f32, pitch: f32) {
        self.must(
            player,
            PlayRequest::MovePlayer {
                position: None,
                rotation: Some((yaw, pitch)),
                on_ground: true,
                horizontal_collision: false,
            },
        );
        self.core_mut().players[player.index].look = Some((yaw, pitch));
    }

    /// 看着一个点。 / Look at a point.
    #[track_caller]
    pub fn look_at(&self, player: Player, [x, y, z]: [f64; 3]) {
        const EYES: f64 = 1.62;
        let [px, py, pz] = self.here(player);
        let (dx, dy, dz) = (x - px, y - py - EYES, z - pz);
        let yaw = (-dx).atan2(dz).to_degrees() as f32;
        let pitch = (-dy).atan2(dx.hypot(dz)).to_degrees() as f32;
        self.look(player, yaw, pitch);
    }

    /// 按下或松开潜行。 / Hold or release sneak.
    #[track_caller]
    pub fn sneak(&self, player: Player, down: bool) {
        self.key(player, SNEAK, down);
    }

    /// 按下或松开跳跃键。人不会自己跳起来，位置仍由 [`Self::move_player`] 决定。
    /// Hold or release jump. The player does not rise by itself: [`Self::move_player`] still says
    /// where they are.
    #[track_caller]
    pub fn jump(&self, player: Player, down: bool) {
        self.key(player, JUMP, down);
    }

    /// 开始或停止疾跑。 / Start or stop sprinting.
    #[track_caller]
    pub fn sprint(&self, player: Player, on: bool) {
        self.key(player, SPRINT, on);
        self.core_mut().players[player.index].sprinting = on;
        let action = if on {
            PlayerCommandKind::StartSprinting
        } else {
            PlayerCommandKind::StopSprinting
        };
        self.must(player, PlayRequest::PlayerCommand { action, data: 0 });
    }

    #[track_caller]
    fn key(&self, player: Player, key: u8, down: bool) {
        let held = self.player(player).keys;
        let flags = if down { held | key } else { held & !key };
        self.must(player, PlayRequest::PlayerInput { flags });
        self.core_mut().players[player.index].keys = flags;
    }

    /// 切换快捷栏，0 到 8。 / Switch hotbar slot, 0 to 8.
    #[track_caller]
    pub fn select_slot(&self, player: Player, slot: u8) {
        assert!(slot < 9, "hotbar slots are 0 to 8, not {slot}");
        let slot = i16::from(slot);
        self.must(player, PlayRequest::SetCarriedItem { slot });
    }

    /// 排队在指定方块面的中心点击，要够得着。右键也是放方块、开箱子、用按钮；左键只是开始挖，挖到底用
    /// [`Self::break_block`]。
    /// Queue a click at the centre of the specified face, which must be in reach. The right button
    /// also places blocks, opens chests and presses buttons; the left only starts digging, and
    /// [`Self::break_block`] finishes it.
    pub fn click_block(&mut self, player: Player, at: [i32; 3], face: Face, click: Click) -> bool {
        let Some(pos) = packet_pos(at) else {
            return false;
        };
        let (face, cursor) = face.hit();
        let sequence = if self.owns(player) {
            self.next_action(player)
        } else {
            0
        };
        self.send(
            player,
            match click {
                Click::Left => PlayRequest::PlayerAction {
                    action: PlayerActionKind::StartDestroyBlock,
                    pos,
                    face,
                    sequence,
                },
                Click::Right => PlayRequest::UseItemOn {
                    hand: Hand::Main,
                    pos,
                    face,
                    cursor,
                    inside: false,
                    world_border_hit: false,
                    sequence,
                },
            },
        )
    }

    /// 排队提交告示牌的四行文字，不会自动取得编辑权。先用空手右键打开，
    /// 再推进一刻。返回 true 只表示入队成功；玩家资格与插件否决由游戏处理。
    /// Queue four sign lines without granting edit access. Right-click the sign
    /// with an empty hand and tick first. A queued update can still be refused.
    pub fn submit_sign(
        &self,
        player: Player,
        at: [i32; 3],
        slot: SignSide,
        lines: [&str; LINES],
    ) -> bool {
        let Some(pos) = packet_pos(at) else {
            return false;
        };
        if lines.iter().any(|line| {
            line.len() > MAX_LINE_CHARS * 3 || line.encode_utf16().count() > MAX_LINE_CHARS
        }) {
            return false;
        }
        self.send(
            player,
            PlayRequest::SignUpdate {
                pos,
                lines: lines.map(str::to_owned),
                slot,
            },
        )
    }

    /// 对着空气用主手的东西，也就是不指着方块时的右键。弓、食物要按住：推进够了刻再
    /// [`Self::release_use`]。
    /// Use the main-hand item on air: the right button without a block. Bows and food are held:
    /// tick long enough, then [`Self::release_use`].
    #[track_caller]
    pub fn use_item(&self, player: Player) {
        self.use_hand(player, Hand::Main);
    }

    /// 用副手的东西。 / Use the offhand item.
    #[track_caller]
    pub fn use_offhand(&self, player: Player) {
        self.use_hand(player, Hand::Off);
    }

    #[track_caller]
    fn use_hand(&self, player: Player, hand: Hand) {
        let (yaw, pitch) = self.view(player);
        let sequence = self.next_action(player);
        self.must(
            player,
            PlayRequest::UseItem {
                hand,
                sequence,
                yaw,
                pitch,
            },
        );
    }

    /// 松开正在用的东西，射出箭、停下吃喝。 / Let go of the item in use, loosing the arrow.
    #[track_caller]
    pub fn release_use(&self, player: Player) {
        self.action(player, PlayerActionKind::ReleaseUseItem);
    }

    /// 挥一下手。 / Swing the arm.
    #[track_caller]
    pub fn swing(&self, player: Player) {
        self.must(player, PlayRequest::Punch);
    }

    /// 打一下，要够得着。攻击强度随时间恢复，连着打会变轻。
    /// Hit once; the target must be in reach. Strength recovers over time, so quick hits are weak.
    #[track_caller]
    pub fn attack(&self, player: Player, target: impl Into<Target>) {
        let entity_id = self.network_id(target.into());
        self.must(player, PlayRequest::Attack { entity_id });
        self.swing(player);
    }

    /// 右键点一个玩家或实体，要够得着。上船、上马也是它。
    /// Right-click a player or entity in reach. This also boards boats and horses.
    #[track_caller]
    pub fn interact(&self, player: Player, target: impl Into<Target>) {
        let entity_id = self.network_id(target.into());
        let using_secondary_action = self.player(player).keys & SNEAK != 0;
        self.must(
            player,
            PlayRequest::Interact {
                entity_id,
                hand: Hand::Main,
                location: Vec3::new(0.0, 0.5, 0.0),
                using_secondary_action,
            },
        );
    }

    /// 丢一个手里的东西。 / Drop one of the held item.
    #[track_caller]
    pub fn drop_item(&self, player: Player) {
        self.action(player, PlayerActionKind::DropItem);
    }

    /// 丢掉手里的一整组。 / Drop the whole held stack.
    #[track_caller]
    pub fn drop_stack(&self, player: Player) {
        self.action(player, PlayerActionKind::DropAllItems);
    }

    /// 主副手交换。 / Swap main hand and offhand.
    #[track_caller]
    pub fn swap_hands(&self, player: Player) {
        self.action(player, PlayerActionKind::SwapItemWithOffhand);
    }

    #[track_caller]
    fn action(&self, player: Player, action: PlayerActionKind) {
        self.must(
            player,
            PlayRequest::PlayerAction {
                action,
                pos: BlockPos::new(0, 0, 0),
                face: Direction::Down,
                sequence: 0,
            },
        );
    }

    /// 从死亡界面重生，会推进两刻。 / Respawn from the death screen, ticking twice.
    #[track_caller]
    pub fn respawn(&mut self, player: Player) {
        assert!(self.state(player).dead, "the player is not dead");
        let action = ClientCommandKind::PerformRespawn;
        self.must(player, PlayRequest::ClientCommand { action });
        self.tick(2);
    }

    /// 挖到底，边挖边推进，返回挖掉没有。被插件拦下、够不着、10 秒还挖不完都算没有。
    /// Dig until the block is gone, ticking meanwhile. False when a plugin refused, it is out of
    /// reach, or 10 seconds were not enough.
    #[track_caller]
    pub fn break_block(&mut self, player: Player, at: [i32; 3]) -> bool {
        const PATIENCE: usize = 200;
        let dimension = self.core().dimension_of(player.index);
        let before = self.dimension(dimension).block(at);
        let start = PlayerActionKind::StartDestroyBlock;
        self.dig(player, at, start);
        self.tick(1);
        for _ in 0..PATIENCE {
            if self.dimension(dimension).block(at) != before {
                return true;
            }
            // 客户端自己觉得挖完了就说一声，没挖够的服务端接着算。
            // The client says it is done; the server keeps counting when it is not yet.
            self.dig(player, at, PlayerActionKind::StopDestroyBlock);
            self.tick(1);
        }
        self.dig(player, at, PlayerActionKind::AbortDestroyBlock);
        false
    }

    #[track_caller]
    fn dig(&self, player: Player, at: [i32; 3], action: PlayerActionKind) {
        let pos = packet_pos(at).unwrap_or_else(|| panic!("{at:?} is outside the world"));
        let sequence = self.next_action(player);
        self.must(
            player,
            PlayRequest::PlayerAction {
                action,
                pos,
                face: Direction::Up,
                sequence,
            },
        );
    }

    /// 一步一步走过去，每步推进一刻，返回走到没有。不寻路：走直线，遇到墙、被插件拦下、中途被传走就停。
    /// Walk there step by step, one tick each, and return whether they arrived. There is no path
    /// finding: it goes straight and stops at walls, when a plugin refuses, or when moved away.
    #[must_use = "a wall or a plugin may stop the player on the way"]
    #[track_caller]
    pub fn walk(&mut self, player: Player, to: [f64; 3]) -> bool {
        self.travel(
            to,
            |world| world.here(player),
            move |world, at| {
                world.must(player, step(at, true));
            },
        )
    }

    /// 骑着船、马一类自己操纵的坐骑走过去，别的和 [`Self::walk`] 一样。
    /// Ride there on a boat, horse or other vehicle the player steers, otherwise like
    /// [`Self::walk`].
    #[must_use = "a wall or a plugin may stop the vehicle on the way"]
    #[track_caller]
    pub fn ride(&mut self, player: Player, to: [f64; 3]) -> bool {
        let vehicle = self.vehicle(player).expect("the player rides nothing").id;
        let (yaw, pitch) = self.view(player);
        let position = move |world: &World| {
            let vehicle = world.vehicle(player).filter(|now| now.id == vehicle);
            vehicle.map_or([f64::NAN; 3], |now| now.position)
        };
        self.travel(to, position, move |world, [x, y, z]| {
            world.must(
                player,
                PlayRequest::MoveVehicle {
                    position: Vec3::new(x, y, z),
                    yaw,
                    pitch,
                    on_ground: true,
                },
            );
        })
    }

    fn travel(
        &mut self,
        to: [f64; 3],
        position: impl Fn(&World) -> [f64; 3],
        step: impl Fn(&World, [f64; 3]),
    ) -> bool {
        const NEAR: f64 = 1e-3;
        let gap = |from: [f64; 3]| {
            let square = |i: usize| (to[i] - from[i]) * (to[i] - from[i]);
            (square(0) + square(1) + square(2)).sqrt()
        };
        let mut at = position(self);
        loop {
            let left = gap(at);
            if left < NEAR {
                return true;
            }
            let share = (STRIDE / left).min(1.0);
            step(
                self,
                std::array::from_fn(|i| at[i] + (to[i] - at[i]) * share),
            );
            self.tick(1);
            at = position(self);
            // 没有靠近，或者坐骑没了（位置不是数）。
            // No closer, or the vehicle is gone and the position is not a number.
            let closer = gap(at) < left - NEAR / 2.0;
            if !closer {
                return false;
            }
        }
    }

    /// 从坐骑上下来，会推进两刻。 / Get off, ticking twice.
    #[track_caller]
    pub fn dismount(&mut self, player: Player) {
        self.sneak(player, true);
        self.tick(1);
        self.sneak(player, false);
        self.tick(1);
    }

    /// 左键点开着的菜单里的一格，编号从 0 起，菜单自己的格子在前。
    /// Left-click a slot of the open menu. Numbering starts at 0 with the menu's own slots.
    #[track_caller]
    pub fn click_menu(&self, player: Player, slot: usize) {
        self.click_menu_with(player, slot, MenuClick::Left);
    }

    /// 同 [`Self::click_menu`]，换一种点法。 / Like [`Self::click_menu`] with another click.
    #[track_caller]
    pub fn click_menu_with(&self, player: Player, slot: usize, click: MenuClick) {
        let (window, version, slots) = {
            let connected = self.player(player);
            let Some(menu) = &connected.screen.menu else {
                drop(connected);
                panic!(
                    "no menu is open; did the world tick after it was opened?{}",
                    self.trouble()
                );
            };
            (menu.window, menu.version, menu.slots.len())
        };
        assert!(
            slot < slots,
            "this menu has slots 0 to {}, not {slot}",
            slots - 1
        );
        let (input, button) = click.wire();
        self.must(
            player,
            container_click(window, version, slot as i16, button, input),
        );
    }

    /// 没开菜单时在自己的物品栏里点。编号和 SDK 一样：0 到 8 快捷栏，9 到 35 背包，36 到 39
    /// 从脚到头的盔甲，40 副手。
    /// Click in the player's own inventory with no menu open. Numbering follows the SDK: 0 to 8
    /// hotbar, 9 to 35 main, 36 to 39 armour from feet to head, 40 offhand.
    #[track_caller]
    pub fn click_inventory(&self, player: Player, slot: usize, click: MenuClick) {
        let slot = match slot {
            0..=8 => slot + 36,
            9..=35 => slot,
            36..=39 => 44 - slot,
            40 => 45,
            _ => panic!("inventory slots are 0 to 40, not {slot}"),
        };
        let version = self.player(player).screen.inventory_version;
        let (input, button) = click.wire();
        self.must(
            player,
            container_click(0, version, slot as i16, button, input),
        );
    }

    /// 按 Esc 关掉开着的菜单。 / Close the open menu with Escape.
    #[track_caller]
    pub fn close_screen(&self, player: Player) {
        let menu = self.core_mut().players[player.index].screen.menu.take();
        let menu = menu.unwrap_or_else(|| panic!("no menu is open"));
        let container_id = menu.window;
        self.must(player, PlayRequest::ContainerClose { container_id });
    }

    /// 发送真实窗口点击请求，可显式指定旧版本测试拒绝路径。平时用 [`Self::click_menu`]，不用记编号。
    /// Submit a container click, including stale IDs for resync tests. [`Self::click_menu`] is
    /// the usual way and needs no ids.
    pub fn click_slot(
        &self,
        player: Player,
        container_id: i32,
        state_id: i32,
        slot: i16,
        button: i8,
        input: ContainerInput,
    ) -> bool {
        self.send(
            player,
            container_click(container_id, state_id, slot, button, input),
        )
    }

    /// 模拟客户端关闭菜单。 / Simulate a client closing its menu.
    pub fn close_menu(&self, player: Player, container_id: i32) -> bool {
        self.send(player, PlayRequest::ContainerClose { container_id })
    }

    /// 排队发送绝对坐标移动包，按游戏规则验证。每刻最多一次，多了会被踢；走远路用 [`Self::walk`]。
    /// Queue an absolute move subject to gameplay checks. At most one per tick, more is a kick;
    /// [`Self::walk`] covers distance.
    pub fn move_player(&self, player: Player, at: [f64; 3], on_ground: bool) -> bool {
        self.send(player, step(at, on_ground))
    }

    /// 下一个方块动作的序号。 / Sequence number of the next block action.
    #[track_caller]
    fn next_action(&self, player: Player) -> i32 {
        drop(self.player(player));
        let mut core = self.core_mut();
        let connected = &mut core.players[player.index];
        connected.sequence = connected.sequence.saturating_add(1);
        connected.sequence
    }

    /// 读取玩家的当前坐标。 / Read the player's current coordinates.
    pub fn position(&self, player: Player) -> Option<[f64; 3]> {
        if !self.owns(player) {
            return None;
        }
        let core = self.core();
        let client = core.players[player.index].client.as_ref()?;
        let position = core.harness.position(client)?;
        Some([position.x, position.y, position.z])
    }

    /// 玩家在哪，不在世界里就让测试失败。 / Where a player is, failing the test if nowhere.
    #[track_caller]
    fn here(&self, player: Player) -> [f64; 3] {
        let position = self.position(player);
        position.unwrap_or_else(|| panic!("{}", self.player(player).gone()))
    }

    fn view(&self, player: Player) -> (f32, f32) {
        let core = self.core();
        let connected = &core.players[player.index];
        let seen = || core.harness.rotation(connected.client.as_ref()?);
        connected.look.or_else(seen).unwrap_or_default()
    }

    /// 比较玩家是否在同一岛时可用，编号只在当前世界有效。
    /// Compare island ownership using IDs scoped to this world.
    pub fn island(&self, player: Player) -> Option<u32> {
        if !self.owns(player) {
            return None;
        }
        let core = self.core();
        core.harness
            .island(core.players[player.index].client.as_ref()?)
    }

    /// 玩家现在的样子：位置、血量、模式、效果等等。 / How a player is now: position, health,
    /// mode, effects and so on.
    #[track_caller]
    pub fn state(&self, player: Player) -> PlayerState {
        let read = {
            let connected = self.player(player);
            let core = self.core();
            connected.client.as_ref().and_then(|client| {
                let harness = &core.harness;
                let tag = harness.player_data(client)?;
                let data = tag_to_json(&tag);
                tag.release();
                Some(PlayerState::from_save(
                    data,
                    Dimension::of(harness.dimension(client)?),
                    harness.is_dead(client)?,
                    harness.permission_level(client)?,
                ))
            })
        };
        read.unwrap_or_else(|| panic!("{}", self.player(player).gone()))
    }

    /// 插件接口里这名玩家的句柄。 / The handle plugins know this player by.
    #[track_caller]
    pub fn handle(&self, player: Player) -> mc_bamboo_plugin::abi::Handle {
        let connected = self.player(player);
        let handle = connected.client.as_ref().map(|client| client.handle());
        handle.unwrap_or_else(|| panic!("{}", connected.gone()))
    }

    /// 玩家的 UUID。 / The player's UUID.
    #[track_caller]
    pub fn uuid(&self, player: Player) -> Uuid {
        let connected = self.player(player);
        let uuid = connected.client.as_ref().map(|client| client.uuid());
        uuid.unwrap_or_else(|| panic!("{}", connected.gone()))
    }

    #[track_caller]
    pub(crate) fn network_id(&self, target: Target) -> i32 {
        match target {
            Target::Entity(id) => id,
            Target::Player(player) => {
                let connected = self.player(player);
                let id = connected.client.as_ref().map(|client| client.network_id());
                id.unwrap_or_else(|| panic!("{}", connected.gone()))
            }
        }
    }

    /// 读取非空格子。格子编号和 SDK 一致，0–8 是快捷栏，40 是副手。
    /// Read a nonempty slot using SDK numbering. Slots 0–8 are the hotbar and 40 is the offhand.
    pub fn inventory_slot(&self, player: Player, slot: i32) -> Option<crate::Item> {
        if !self.owns(player) {
            return None;
        }
        let core = self.core();
        let client = core.players[player.index].client.as_ref()?;
        let (id, count) = core.harness.inventory_slot(client, slot)?;
        let name = mc_bamboo_data::items::ITEMS.get(id as usize)?.name;
        Some(crate::Item { name, count })
    }

    /// 一格里的东西，连同名字、说明这些组件。 / A slot with its name, lore and other components.
    #[track_caller]
    pub fn slot(&self, player: Player, slot: i32) -> Option<Stack> {
        self.inventory(player).remove(&slot)
    }

    /// 身上全部的东西，键是 SDK 的格子编号。 / Everything carried, by SDK slot number.
    #[track_caller]
    pub fn inventory(&self, player: Player) -> BTreeMap<i32, Stack> {
        const SLOTS: i32 = 41;
        let handle = self.handle(player);
        let mut core = self.core_mut();
        let crate::core::Core {
            harness, players, ..
        } = &mut *core;
        let client = players[player.index].client.as_ref();
        let target = mc_bamboo_plugin::abi::DataTarget::player(handle);
        let items = client.and_then(|client| {
            harness.on_player(client, |call| {
                let read = |slot| Some((slot, call.copy_slot(target, slot).ok()?));
                (0..SLOTS).filter_map(read).collect::<Vec<_>>()
            })
        });
        let items = items.unwrap_or_default().into_iter();
        items
            .filter_map(|(slot, item)| Some((slot, Stack::read(harness, &item)?)))
            .collect()
    }
}

impl crate::core::Core {
    pub(crate) fn dimension_of(&self, player: usize) -> Dimension {
        let client = self.players[player].client.as_ref();
        let dimension = client.and_then(|client| self.harness.dimension(client));
        dimension.map_or(Dimension::Overworld, Dimension::of)
    }

    pub(crate) fn connected(&mut self, player: Player) -> &mut Connected {
        &mut self.players[player.index]
    }
}

fn step([x, y, z]: [f64; 3], on_ground: bool) -> PlayRequest {
    PlayRequest::MovePlayer {
        position: Some(Vec3::new(x, y, z)),
        rotation: None,
        on_ground,
        horizontal_collision: false,
    }
}

fn container_click(
    container_id: i32,
    state_id: i32,
    slot: i16,
    button: i8,
    input: ContainerInput,
) -> PlayRequest {
    PlayRequest::ContainerClick {
        container_id,
        state_id,
        slot,
        button,
        input,
        changed_slots: Default::default(),
        carried: HashedStack::Empty,
    }
}

fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 16 || !name.bytes().all(|b| (33..127).contains(&b)) {
        return Err("a player name must be 1–16 visible ASCII characters".into());
    }
    Ok(())
}

/// 多岛时第几名玩家离出生点多远。 / How far from the spawn the nth player of several islands is.
fn place(index: usize) -> Result<i32, String> {
    let x = index.saturating_mul(400);
    if x >= 29_999_984 {
        return Err("no more spawn positions within the world border".into());
    }
    Ok(x as i32)
}

impl Face {
    pub(crate) fn hit(self) -> (Direction, (f32, f32, f32)) {
        match self {
            Self::Down => (Direction::Down, (0.5, 0.0, 0.5)),
            Self::Up => (Direction::Up, (0.5, 1.0, 0.5)),
            Self::North => (Direction::North, (0.5, 0.5, 0.0)),
            Self::South => (Direction::South, (0.5, 0.5, 1.0)),
            Self::West => (Direction::West, (0.0, 0.5, 0.5)),
            Self::East => (Direction::East, (1.0, 0.5, 0.5)),
        }
    }
}
