//! 1.4 的玩家、名单和只给一个人看的反馈。 / 1.4 players, the roster and per-player feedback.
#![allow(clippy::too_many_arguments)]
use super::{
    anywhere::anywhere,
    args::{self, Receipt, Result, act, check, one, rows, run, sized},
    fault::early,
};
use crate::abi::{self, DataTarget, Handle, Status, Uuid};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::text::Component;

/// 侧栏最多几行，和官方一样。 / Sidebar lines, as in vanilla.
const SIDEBAR_LINES: u32 = 15;
/// 资源包地址的长度，和官方一样。 / Resource pack URL length, as in vanilla.
const URL: usize = 32_767;

/// 一个资源包。 / One resource pack.
#[derive(Clone, Copy, Debug)]
pub struct ResourcePack<'a> {
    /// 编号。 / Identifier.
    pub id: Uuid,
    /// 下载地址。 / Download URL.
    pub url: &'a str,
    /// 小写的 40 位十六进制，或空串。 / 40 lowercase hex digits, or empty.
    pub sha1: &'a str,
    /// 不接受就断开。 / Disconnect when declined.
    pub required: bool,
}

defaults! {
    /// 契约一、二。发包的几个「人不在本岛就转交」：转交了返回 `Ok`，人已经不在线返回 `GONE`。
    /// Sections 1 and 2 of the contract. Packet-only calls are forwarded to the player's island:
    /// `Ok` once forwarded, `GONE` when the player is offline.
    pub trait PlayersContext(&mut self) {
        /// 能用 `player_info` 的回调都能用。 / Works wherever `player_info` does.
        fn player_view(player: Handle) -> abi::PlayerView;
        /// 0–8，照发 `HeldSlotChange`。 / 0-8, asking `HeldSlotChange`.
        fn set_held_slot(player: Handle, slot: i32) -> ();
        /// 插件停用时宿主收回。 / Withdrawn when the plugin is disabled.
        fn set_flight(plugin: usize, player: Handle, allowed: bool, flying: bool, speed: Option<f32>) -> ();
        /// 没死返回 `REFUSED`。 / `REFUSED` unless the player is dead.
        fn respawn(player: Handle, at: Option<abi::Location>) -> ();
        /// 玩家和生物。 / Players and mobs.
        fn effects(target: DataTarget) -> Vec<abi::MobEffect>;
        /// 要带数据版本。写回时读不回来的，宿主替你答 `REFUSED`。
        /// The tag must carry its data version. The host refuses one that could not be read back.
        fn capture_player(player: Handle, parts: u32) -> Tag;
        /// 位置落地后回执，别的当场写完；死着的人一样都不写。
        /// Settles after landing when moving, otherwise at once; a dead player is left untouched.
        fn restore_player(player: Handle, data: &Tag, parts: u32, receipt: Receipt) -> ();
        /// 没有返回 `NOT_FOUND`。 / `NOT_FOUND` when there is none.
        fn player_spawn(player: Handle) -> abi::SpawnPoint;
        /// `None` 清掉。 / `None` clears it.
        fn set_player_spawn(player: Handle, at: Option<abi::SpawnPoint>, forced: bool) -> ();
        /// 离线玩家的存档，回执里带句柄。 / An offline save; the receipt carries its handle.
        fn open_player(uuid: Uuid, receipt: Receipt) -> ();
        /// 只认自己打开的。 / Only saves this plugin opened.
        fn close_player(plugin: usize, data: Handle, save: bool) -> ();
        /// 转交。时间 -1 不改。 / Forwarded. A time of -1 is left alone.
        fn title_json(player: Handle, title: Option<Component>, subtitle: Option<Component>, times: [i32; 3]) -> ();
        /// 转交。 / Forwarded.
        fn clear_title(player: Handle, reset: bool) -> ();
        /// 转交。 / Forwarded.
        fn action_bar_json(player: Handle, text: Component) -> ();
        /// 转交。 / Forwarded.
        fn kick_json(player: Handle, reason: Component) -> ();
        /// 转交。没有标题就是撤掉自己这一份。 / Forwarded. No title removes this plugin's sidebar.
        fn set_sidebar(plugin: usize, player: Handle, title: Option<Component>, lines: Vec<Component>) -> ();
        /// 转交。`None` 恢复真的。 / Forwarded. `None` restores the real values.
        fn show_experience(player: Handle, level: Option<i32>, progress: Option<f32>) -> ();
        /// 转交。 / Forwarded.
        fn send_resource_pack(player: Handle, pack: ResourcePack<'_>, prompt: Option<Component>) -> ();
        /// 转交。`None` 撤掉全部。 / Forwarded. `None` removes every pack.
        fn remove_resource_pack(player: Handle, id: Option<Uuid>) -> ();
    }
}

defaults! {
    /// 任何线程都能问的名单，读主控发布的不可变快照。
    /// The roster, readable on any thread from the master's immutable snapshot.
    pub trait PlayersAnywhere(&self): Send + Sync {
        /// `PLAYER_TEXT_*`。人不在线返回 `NOT_FOUND`。 / `NOT_FOUND` when offline.
        fn player_text(player: Handle, what: u8) -> String;
        /// 隐身的人也给，带着 `hidden`。 / Hidden players are listed with their `hidden` bits.
        fn online_players() -> Vec<abi::PlayerRef>;
        /// 先在线（不分大小写），再 `usercache`，不联网。 / Online ignoring case, then `usercache`; no network.
        fn find_player(name: &str) -> abi::PlayerRef;
        /// 不在线也没来过返回 `NOT_FOUND`。 / `NOT_FOUND` when never seen.
        fn player_by_uuid(uuid: Uuid) -> abi::PlayerRef;
        /// 同上。 / Same.
        fn known_name(uuid: Uuid) -> String;
    }
}

pub(crate) unsafe extern "C" fn player_view(
    player: Handle,
    out: *mut abi::PlayerView,
    size: u32,
) -> Status {
    unsafe { sized(out, size, || run(|ctx, _| ctx.player_view(player))) }
}
pub(crate) unsafe extern "C" fn player_text(
    player: Handle,
    what: u8,
    out: *mut abi::TextBuffer,
) -> Status {
    unsafe {
        args::blob(out, || {
            check(
                (abi::PLAYER_TEXT_LANGUAGE..=abi::PLAYER_TEXT_BRAND).contains(&what),
                (),
                "there is no such PLAYER_TEXT_*",
            )?;
            anywhere(|hooks, _| hooks.players().player_text(player, what))
        })
    }
}
pub(crate) unsafe extern "C" fn online_players(
    out: *mut abi::PlayerRef,
    capacity: u32,
    count: *mut u32,
) -> Status {
    unsafe {
        rows(out, capacity, count, || {
            anywhere(|hooks, _| hooks.players().online_players())
        })
    }
}
pub(crate) unsafe extern "C" fn find_player(name: abi::Str, out: *mut abi::PlayerRef) -> Status {
    unsafe {
        one(out, || {
            let name = args::name(name)?;
            anywhere(|hooks, _| hooks.players().find_player(name))
        })
    }
}
pub(crate) unsafe extern "C" fn player_by_uuid(uuid: Uuid, out: *mut abi::PlayerRef) -> Status {
    unsafe {
        one(out, || {
            anywhere(|hooks, _| hooks.players().player_by_uuid(uuid))
        })
    }
}
pub(crate) unsafe extern "C" fn known_name(uuid: Uuid, out: *mut abi::TextBuffer) -> Status {
    unsafe {
        args::blob(out, || {
            anywhere(|hooks, _| hooks.players().known_name(uuid))
        })
    }
}
pub(crate) extern "C" fn set_held_slot(player: Handle, slot: i32) -> Status {
    if !(0..9).contains(&slot) {
        return early!(INVALID, "slot {slot} is not in the hotbar, 0 to 8");
    }
    act(|ctx, _| ctx.set_held_slot(player, slot))
}
pub(crate) extern "C" fn set_flight(player: Handle, allowed: u8, flying: u8, speed: f32) -> Status {
    act(|ctx, plugin| {
        let (allowed, flying) = (args::switch(allowed)?, args::switch(flying)?);
        // 不许飞却在飞说不通。 / Flying without permission makes no sense.
        check(allowed || !flying, (), "flying without being allowed to")?;
        let speed = args::keep_or_finite(speed)?;
        ctx.set_flight(plugin, player, allowed, flying, speed)
    })
}
pub(crate) unsafe extern "C" fn respawn(player: Handle, at: *const abi::Location) -> Status {
    act(|ctx, _| {
        let at = unsafe { args::optional(at) }.map(args::place).transpose()?;
        ctx.respawn(player, at)
    })
}
pub(crate) unsafe extern "C" fn effects(
    target: DataTarget,
    out: *mut abi::MobEffect,
    capacity: u32,
    count: *mut u32,
) -> Status {
    unsafe { rows(out, capacity, count, || run(|ctx, _| ctx.effects(target))) }
}

fn parts(value: u32) -> Result<u32> {
    check(value != 0, (), "no PART_* is asked for")?;
    args::bits(value, abi::PART_ALL)
}
pub(crate) unsafe extern "C" fn capture_player(
    player: Handle,
    what: u32,
    data: *mut abi::TextBuffer,
) -> Status {
    unsafe {
        args::blob(data, || {
            let what = parts(what)?;
            run(|ctx, _| ctx.capture_player(player, what)).and_then(|tag| args::readable(&tag))
        })
    }
}
pub(crate) unsafe extern "C" fn restore_player(
    player: Handle,
    data: abi::Bytes,
    what: u32,
    user: u64,
    done: Option<abi::TaskFn>,
    retired: Option<abi::TaskFn>,
) -> Status {
    act(|ctx, plugin| {
        let what = parts(what)?;
        check(data.len != 0, (), "the data is empty")?;
        let data = unsafe { args::compound(data) }?;
        Receipt::give(plugin, user, done, retired, |receipt| {
            ctx.restore_player(player, &data, what, receipt)
        })
    })
}
pub(crate) unsafe extern "C" fn player_spawn(player: Handle, out: *mut abi::SpawnPoint) -> Status {
    unsafe { one(out, || run(|ctx, _| ctx.player_spawn(player))) }
}
pub(crate) unsafe extern "C" fn set_player_spawn(
    player: Handle,
    at: *const abi::SpawnPoint,
    forced: u8,
) -> Status {
    act(|ctx, _| {
        let at = unsafe { args::optional(at) }
            .map(args::spawn_point)
            .transpose()?;
        ctx.set_player_spawn(player, at, args::switch(forced)?)
    })
}

pub(crate) extern "C" fn open_player(
    uuid: Uuid,
    user: u64,
    done: Option<abi::TaskFn>,
    retired: Option<abi::TaskFn>,
) -> Status {
    act(|ctx, plugin| {
        Receipt::give(plugin, user, done, retired, |receipt| {
            ctx.open_player(uuid, receipt)
        })
    })
}
pub(crate) extern "C" fn close_player(data: Handle, save: u8) -> Status {
    act(|ctx, plugin| ctx.close_player(plugin, data, args::switch(save)?))
}

pub(crate) unsafe extern "C" fn title_json(
    player: Handle,
    title: abi::Str,
    subtitle: abi::Str,
    fade_in: i32,
    stay: i32,
    fade_out: i32,
) -> Status {
    act(|ctx, _| {
        let times = [fade_in, stay, fade_out];
        let known = times.iter().all(|&time| time >= -1);
        check(known, (), "a time is below -1, which keeps it")?;
        let title = unsafe { args::optional_component(title) }?;
        let subtitle = unsafe { args::optional_component(subtitle) }?;
        ctx.title_json(player, title, subtitle, times)
    })
}
pub(crate) extern "C" fn clear_title(player: Handle, reset: u8) -> Status {
    act(|ctx, _| ctx.clear_title(player, args::switch(reset)?))
}
pub(crate) unsafe extern "C" fn action_bar_json(player: Handle, text: abi::Str) -> Status {
    act(|ctx, _| ctx.action_bar_json(player, unsafe { args::component(text) }?))
}
pub(crate) unsafe extern "C" fn kick_json(player: Handle, reason: abi::Str) -> Status {
    act(|ctx, _| ctx.kick_json(player, unsafe { args::component(reason) }?))
}
pub(crate) unsafe extern "C" fn set_sidebar(
    player: Handle,
    title: abi::Str,
    lines: *const abi::Str,
    count: u32,
) -> Status {
    act(|ctx, plugin| {
        let title = unsafe { args::optional_component(title) }?;
        let lines = unsafe { args::list(lines, count, SIDEBAR_LINES) }?;
        check(
            title.is_some() || lines.is_empty(),
            (),
            "lines without a title",
        )?;
        let lines = unsafe { args::components(lines) }?;
        ctx.set_sidebar(plugin, player, title, lines)
    })
}
pub(crate) extern "C" fn show_experience(player: Handle, level: i32, progress: f32) -> Status {
    act(|ctx, _| {
        check(level >= -1, (), "the level is below -1, which restores it")?;
        // -1 是恢复，别的要在 0 到 1 之间；NaN 两样都不是。 / -1 restores; NaN fits neither.
        let progress = match progress {
            -1. => None,
            value => check(
                (0. ..=1.).contains(&value),
                Some(value),
                "the progress is not between 0 and 1, nor -1 to restore it",
            )?,
        };
        ctx.show_experience(player, (level >= 0).then_some(level), progress)
    })
}
pub(crate) unsafe extern "C" fn send_resource_pack(
    player: Handle,
    id: Uuid,
    url: abi::Str,
    sha1: abi::Str,
    required: u8,
    prompt: abi::Str,
) -> Status {
    act(|ctx, _| {
        let url = unsafe { args::text(url, URL) }?;
        let sha1 = unsafe { args::text(sha1, 40) }?;
        check(
            id != Uuid::default()
                && (url.starts_with("https://") || url.starts_with("http://"))
                && (sha1.is_empty() || sha1.len() == 40)
                && sha1.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            (),
            "a pack needs an id, an http or https address, and no SHA-1 or 40 lowercase hex digits",
        )?;
        let pack = ResourcePack {
            id,
            url,
            sha1,
            required: args::switch(required)?,
        };
        let prompt = unsafe { args::optional_component(prompt) }?;
        ctx.send_resource_pack(player, pack, prompt)
    })
}
pub(crate) extern "C" fn remove_resource_pack(player: Handle, id: Uuid) -> Status {
    act(|ctx, _| ctx.remove_resource_pack(player, (id != Uuid::default()).then_some(id)))
}

#[cfg(test)]
#[allow(unused_unsafe)]
mod tests {
    use super::{
        super::{
            TASK,
            probe::{done, inside, judge, str},
        },
        *,
    };
    use std::ptr::{null, null_mut};

    const HTTP: &str = "https://example.com/pack.zip";
    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn arguments_are_checked_before_the_game_sees_them() {
        let (mut view, mut who, mut spawn) = Default::default();
        let (view, who, spawn): (*mut abi::PlayerView, *mut abi::PlayerRef, *mut _) =
            (&mut view, &mut who, &mut spawn);
        let mut count = 0u32;
        let count: *mut u32 = &mut count;
        let mut buffer = abi::TextBuffer::default();
        let buffer: *mut abi::TextBuffer = &mut buffer;
        let at = abi::Location::default();
        let lost = abi::Location {
            y: f64::NAN,
            ..Default::default()
        };
        let bed = abi::SpawnPoint::default();
        let tilted = abi::SpawnPoint {
            yaw: f32::INFINITY,
            ..Default::default()
        };
        // 名字是空的复合标签：0x0a 0x00。 / An empty compound: 0x0a 0x00.
        let nbt = abi::Bytes::borrowed(&[10, 0]);
        let id = Uuid { high: 1, low: 2 };
        let lines = [str("\"a\""); 16];
        judge!(Some(TASK), passes {
            player_view(1, view, 48);
            player_text(1, abi::PLAYER_TEXT_BRAND, buffer);
            online_players(null_mut(), 0, count);
            find_player(str("Steve"), who);
            player_by_uuid(id, who);
            known_name(id, buffer);
            set_held_slot(1, 8);
            set_flight(1, 1, 1, f32::NAN);
            respawn(1, null());
            respawn(1, &at);
            effects(DataTarget::default(), null_mut(), 0, count);
            capture_player(1, abi::PART_ALL, buffer);
            restore_player(1, nbt, abi::PART_INVENTORY, 0, Some(done), Some(done));
            player_spawn(1, spawn);
            set_player_spawn(1, &bed, 1);
            set_player_spawn(1, null(), 0);
            open_player(id, 0, Some(done), Some(done));
            close_player(1, 1);
            title_json(1, str("\"a\""), str(""), -1, 0, 20);
            clear_title(1, 0);
            action_bar_json(1, str("\"a\""));
            kick_json(1, str("\"a\""));
            set_sidebar(1, str("\"a\""), lines.as_ptr(), 15);
            set_sidebar(1, str(""), null(), 0);
            show_experience(1, -1, -1.);
            show_experience(1, 30, 1.);
            send_resource_pack(1, id, str(HTTP), str(SHA), 1, str(""));
            remove_resource_pack(1, Uuid::default());
        } fails {
            player_view(1, null_mut(), 48);
            player_view(1, view, 0);
            player_text(1, 0, buffer);
            player_text(1, 5, buffer);
            player_text(1, abi::PLAYER_TEXT_BRAND, null_mut());
            online_players(null_mut(), 1, count);
            online_players(null_mut(), 0, null_mut());
            find_player(str(""), who);
            find_player(str(&"x".repeat(257)), who);
            find_player(str("Steve"), null_mut());
            set_held_slot(1, 9);
            set_held_slot(1, -1);
            set_flight(1, 0, 1, f32::NAN);
            set_flight(1, 2, 0, f32::NAN);
            set_flight(1, 1, 0, f32::INFINITY);
            respawn(1, &lost);
            capture_player(1, 0, buffer);
            capture_player(1, 256, buffer);
            restore_player(1, abi::Bytes::default(), 1, 0, Some(done), Some(done));
            restore_player(1, abi::Bytes::borrowed(&[8, 0, 0]), 1, 0, Some(done), Some(done));
            restore_player(1, nbt, 1, 0, Some(done), None);
            restore_player(1, nbt, 1, 0, None, Some(done));
            set_player_spawn(1, &tilted, 0);
            set_player_spawn(1, &bed, 2);
            open_player(id, 0, None, None);
            close_player(1, 2);
            title_json(1, str("plain"), str(""), 0, 0, 0);
            title_json(1, str(""), str(""), 0, -2, 0);
            clear_title(1, 2);
            action_bar_json(1, str(""));
            kick_json(1, str("{}"));
            set_sidebar(1, str("\"a\""), lines.as_ptr(), 16);
            set_sidebar(1, str(""), lines.as_ptr(), 1);
            show_experience(1, -2, 0.);
            show_experience(1, 0, 1.5);
            show_experience(1, 0, f32::NAN);
            send_resource_pack(1, Uuid::default(), str(HTTP), str(SHA), 1, str(""));
            send_resource_pack(1, id, str("ftp://x"), str(SHA), 1, str(""));
            send_resource_pack(1, id, str(HTTP), str("ABC"), 1, str(""));
            send_resource_pack(1, id, str(HTTP), str(&"G".repeat(40)), 1, str(""));
        });
    }

    #[test]
    fn answers_and_parsed_values_cross_the_boundary() {
        #[derive(Default)]
        struct Game(Option<(Tag, u32, Receipt)>, Vec<Component>);
        impl crate::EntitiesContext for Game {}
        impl crate::StacksContext for Game {}
        impl crate::BlocksContext for Game {}
        impl crate::RegionsContext for Game {}
        impl crate::ServerContext for Game {}
        impl crate::Context for Game {}
        impl PlayersContext for Game {
            fn capture_player(&mut self, _: Handle, parts: u32) -> Result<Tag> {
                Ok(Tag::Compound(
                    [("parts".into(), Tag::Int(parts as i32))].into(),
                ))
            }
            fn restore_player(
                &mut self,
                _: Handle,
                data: &Tag,
                parts: u32,
                receipt: Receipt,
            ) -> Result<()> {
                self.0 = Some((data.clone(), parts, receipt));
                Ok(())
            }
            fn set_sidebar(
                &mut self,
                _: usize,
                _: Handle,
                _: Option<Component>,
                lines: Vec<Component>,
            ) -> Result<()> {
                self.1 = lines;
                Err(Status::GONE)
            }
        }
        let mut game = Game::default();
        inside(TASK, &mut game, || unsafe {
            let mut bytes = [0u8; 64];
            let mut out = abi::TextBuffer {
                ptr: bytes.as_mut_ptr(),
                capacity: 3,
                len: 0,
            };
            assert_eq!(capture_player(1, 5, &mut out), Status::TOO_SMALL);
            let needed = out.len;
            out.capacity = needed;
            assert_eq!(capture_player(1, 5, &mut out), Status::OK);
            let saved = abi::Bytes::borrowed(&bytes[..needed]);
            let restored = restore_player(1, saved, 5, 77, Some(done), Some(done));
            assert_eq!(restored, Status::OK);
            let line = str(r#"{"text":"x"}"#);
            assert_eq!(set_sidebar(1, str("\"t\""), &line, 1), Status::GONE);
        });
        let (data, parts, receipt) = game.0.unwrap();
        assert_eq!(data, Tag::Compound([("parts".into(), Tag::Int(5))].into()));
        assert_eq!((parts, receipt.plugin()), (5, 0));
        assert_eq!(game.1.len(), 1);
    }

    #[test]
    fn whatever_was_captured_can_be_restored() {
        struct Game(Tag, Option<Tag>);
        impl crate::StacksContext for Game {}
        impl crate::BlocksContext for Game {}
        impl crate::RegionsContext for Game {}
        impl crate::ServerContext for Game {}
        impl crate::Context for Game {}
        impl crate::EntitiesContext for Game {
            fn merge_entity_data(&mut self, _: Handle, data: &Tag) -> Result<()> {
                self.1 = Some(data.clone());
                Ok(())
            }
        }
        impl PlayersContext for Game {
            fn capture_player(&mut self, _: Handle, _: u32) -> Result<Tag> {
                Ok(self.0.clone())
            }
            fn restore_player(&mut self, _: Handle, data: &Tag, _: u32, _: Receipt) -> Result<()> {
                self.1 = Some(data.clone());
                Ok(())
            }
        }
        fn field(name: &str, value: Tag) -> Tag {
            Tag::Compound([(name.into(), value)].into())
        }
        fn capture(game: &mut Game) -> (Status, Vec<u8>) {
            let mut bytes = Vec::new();
            let mut status = Status::OK;
            inside(TASK, game, || unsafe {
                let mut out = abi::TextBuffer::default();
                status = capture_player(1, abi::PART_INVENTORY, &mut out);
                if status == Status::TOO_SMALL {
                    bytes.resize(out.len, 0);
                    out.ptr = bytes.as_mut_ptr();
                    out.capacity = bytes.len();
                    status = capture_player(1, abi::PART_INVENTORY, &mut out);
                }
            });
            (status, bytes)
        }

        // 一盒写满的书：字节数就超过单件物品的 2 MiB。很多小标签：字节不多，展开后超过 2 MiB。
        // A box of full books is past the 2 MiB of one item in bytes, many small tags once expanded.
        let page = Tag::String("a".repeat(1000));
        let book = Tag::List(vec![page; 100]);
        let books = field("Inventory", Tag::List(vec![book; 27]));
        let small = field(
            "Inventory",
            Tag::List(vec![field("a", Tag::Byte(1)); 60_000]),
        );
        for (tag, large) in [(books, true), (small, false)] {
            let mut game = Game(tag, None);
            let (status, saved) = capture(&mut game);
            assert_eq!(status, Status::OK);
            assert_eq!(saved.len() > 2 << 20, large);
            for restore in [true, false] {
                inside(TASK, &mut game, || unsafe {
                    let data = abi::Bytes::borrowed(&saved);
                    let status = if restore {
                        restore_player(1, data, 1, 0, Some(done), Some(done))
                    } else {
                        super::super::entities::merge_entity_data(1, data)
                    };
                    assert_eq!(status, Status::OK);
                });
                assert!(game.1.take().unwrap() == game.0);
            }
        }

        // 还的时候读不回来的，存的时候就说。 / What could not be read back is refused up front.
        let mut deep = Tag::Byte(1);
        for _ in 0..crate::fields::VALUE_DEPTH {
            deep = field("a", deep);
        }
        assert_eq!(capture(&mut Game(deep.clone(), None)).0, Status::OK);
        let deeper = field("a", deep);
        assert_eq!(capture(&mut Game(deeper, None)).0, Status::REFUSED);
        let not_compound = Game(Tag::Int(1), None);
        assert_eq!(capture(&mut { not_compound }).0, Status::REFUSED);
    }
}
