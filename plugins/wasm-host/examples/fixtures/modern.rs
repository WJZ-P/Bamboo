//! 测试用：1.4 的窗口、物品、方块、区域、服务、合岛和共用的数据，每样一条命令。
//! Test fixture: windows, items, blocks, regions, services, merging and shared data of 1.4, one
//! command each.
use bamboo_wasm::{
    AccountRow, Area, BlockPos, Counter, DataTarget, Event, EventData, IslandLocal, Location,
    Manifest, MapRect, PlaceSpec, Plugin, Registrar, Shared, Slot, Status, TitleTimes, Window, abi,
    api, kind, log, priority,
};

const TOTAL: Counter = Counter::saved("total");
const NAMES: Shared<Vec<String>> = Shared::new("names");
const TICKET: Shared<u64> = Shared::new("ticket");
const MARK: IslandLocal<u64> = IslandLocal::new(3);
/// 任务的编号。 / Task numbers.
const PLACED: u64 = 1;
const LOADED: u64 = 2;
const HOPPED: u64 = 3;
const COUNTED: u64 = 4;

struct Modern;

fn say(player: u64, text: impl AsRef<str>) -> Result<(), Status> {
    api::message(player, text.as_ref())
}

fn item(name: &str) -> Result<bamboo_wasm::ItemCopy, Status> {
    api::new_item(api::registry_id(abi::REGISTRY_ITEM, name)?, 1)
}

impl Plugin for Modern {
    const MANIFEST: Manifest = Manifest::new("modern", "1.0.0").pooled();

    fn load(_: &str, r: &Registrar) -> Result<Self, Status> {
        r.command("modern", 0, 0)?;
        for kind in [
            kind::WINDOW_CLICK,
            kind::WINDOW_CLOSE,
            kind::REGION_CROSS,
            kind::PLAYER_TELEPORT,
        ] {
            r.event(kind, priority::NORMAL, false, 0)?;
        }
        r.listen_in(kind::USE_BLOCK, priority::NORMAL, false, 7)?;
        r.on_islands_merged(3, 9)?;
        api::provide_call("modern.echo", 2, 11)?;
        // `load` 里能读不能写。 / `load` can read but not write.
        assert_eq!(TOTAL.add(1), Err(Status::NO_CONTEXT));
        TOTAL.get()?;
        Ok(Self)
    }

    fn enable(&mut self) -> Result<(), Status> {
        TOTAL.add(1)?;
        println!("started {} times", TOTAL.get()?);
        eprintln!("a warning");
        Ok(())
    }

    fn on_event(&mut self, event: &mut Event, user: u64) -> Result<(), Status> {
        let player = event.player;
        match &event.data {
            EventData::WindowClick(e) if e.user == 31 => {
                say(player, format!("clicked {}", e.slot))?;
                let stack = item("minecraft:gold_ingot")?;
                api::set_window_slots(player, e.window, &[(4, Slot::button(stack))])?;
                let shown = api::window_item(player, e.window, 4)?.info()?;
                assert_eq!(shown.count, 1);
                api::close_window(player, Some(e.window))
            }
            EventData::WindowClose(e) if e.user == 31 => {
                say(player, format!("closed {}", e.reason))
            }
            EventData::RegionCross(e) => say(player, format!("crossed {} {}", e.user, e.entered)),
            EventData::UseBlock(_) => say(player, format!("inside {user}")),
            EventData::PlayerTeleport(e) if e.cause == abi::TELEPORT_BY_PLUGIN => {
                say(player, "teleported by a plugin")
            }
            _ => Ok(()),
        }
    }

    fn on_task(&mut self, player: u64, user: u64) -> Result<(), Status> {
        if user == COUNTED {
            TOTAL.add(1)?;
            let name = api::player_name(player)?;
            return NAMES.update(|names| names.push(name.clone()));
        }
        let who = NAMES.get()?.and_then(|names| names.last().cloned());
        let who = who.ok_or(Status::NOT_FOUND)?;
        let done = match user {
            PLACED => "placed",
            LOADED => {
                api::release_chunk_ticket(TICKET.get()?.ok_or(Status::NOT_FOUND)?)?;
                "loaded"
            }
            HOPPED => {
                assert_ne!(player, 0);
                "hopped"
            }
            _ => return Err(Status::INVALID),
        };
        say(api::find_player(&who)?.player, done)
    }

    fn on_retired(&mut self, user: u64) -> Result<(), Status> {
        let reason = api::retire_reason()?;
        api::log(log::ERROR, &format!("task {user} retired: {reason}"));
        Ok(())
    }

    fn on_islands_merged(
        &mut self,
        slot: u64,
        kept: &str,
        dropped: &str,
        user: u64,
    ) -> Result<String, Status> {
        assert_eq!((slot, user), (3, 9));
        let number = |text: &str| text.parse::<u64>().map_err(|_| Status::INVALID);
        Ok((number(kept)? + number(dropped)?).to_string())
    }

    fn on_service_call(
        &mut self,
        caller: &str,
        request: &str,
        user: u64,
    ) -> Result<String, Status> {
        if request == "refuse" {
            return Err(Status::REFUSED);
        }
        Ok(format!("{caller} {user} {request}"))
    }

    fn on_command(&mut self, player: u64, args: &str, _: u64) -> Result<(), Status> {
        let me = api::player(player)?;
        let feet = Location {
            dimension: me.dimension,
            x: me.x,
            y: me.y,
            z: me.z,
        };
        let block = |dx: i32, dy: i32, dz: i32| BlockPos {
            x: me.x.floor() as i32 + dx,
            y: me.y.floor() as i32 + dy,
            z: me.z.floor() as i32 + dz,
        };
        let body = DataTarget::player(player);
        let name = api::player_name(player)?;
        let (op, rest) = args.split_once(' ').unwrap_or((args, ""));
        match op {
            // 在这个人的岛上做，各岛同时来。 / Done on this player's island, all at the same time.
            "count" => api::run_on_player(me.uuid, 1, COUNTED)?,
            "total" => {
                let names = NAMES.get()?.unwrap_or_default().len();
                say(player, format!("total {} {names}", TOTAL.get()?))?;
            }
            "kit" => {
                let apple = item("minecraft:apple")?;
                assert_eq!(api::give_item(body, apple, 70, 0)?, 0);
                assert_eq!(api::take_items(body, apple, 6, 0)?, 6);
                let (count, room) = api::count_items(body, apple)?;
                assert!(room > 0);
                let left = api::take_items(body, apple, 99, abi::TAKE_ALL_OR_NOTHING)?;
                say(player, format!("kit {count} {left}"))?;
            }
            "feedback" => {
                let times = TitleTimes {
                    stay: 20,
                    ..TitleTimes::KEEP
                };
                api::title_json(player, Some(r#""hi""#), None, times)?;
                api::set_sidebar(player, Some(r#""board""#), &[r#""one""#, r#""two""#])?;
                api::set_sidebar(player, None, &[])?;
                api::show_experience(player, Some(3), None)?;
                api::set_flight(player, true, true, None)?;
                assert_ne!(api::player_view(player)?.flags & abi::VIEW_FLYING, 0);
                api::sound_at(feet, "block.note_block.bell", 0, 1., 1., Some(&[player]))?;
                let map = api::create_map()?;
                api::paint_map(map, MapRect::ALL, &[5; 128 * 128])?;
                let ranking: Vec<AccountRow> = api::currency_top("coin", 0, 5).unwrap_or_default();
                assert!(ranking.is_empty());
                let saved = api::capture_player(player, abi::PART_INVENTORY)?;
                assert!(!saved.is_empty());
                say(player, "feedback")?;
            }
            "window" => {
                let mut slots = [Slot::EMPTY; 9];
                slots[4] = Slot::button(item("minecraft:compass")?);
                let window = Window {
                    title: r#""Where to""#,
                    kind: abi::WINDOW_CHEST,
                    flags: abi::WINDOW_LOCK_INVENTORY,
                    slots: &slots,
                    user: 31,
                };
                let window = api::open_window(player, window)?;
                say(player, format!("window {window}"))?;
            }
            "build" => {
                let stone = api::find_block("stone")?;
                let area = Area {
                    dimension: me.dimension,
                    min: block(2, 0, 2),
                    max: block(4, 1, 3),
                };
                assert_eq!(
                    api::write_area(area, &[Some(stone), None], abi::EDIT_QUIET)?,
                    1
                );
                let seen = api::snapshot_blocks(area)?;
                assert_eq!(seen[0], Some(stone));
                assert_ne!(seen[1], Some(stone));
                let copy = api::capture_structure(area, false)?;
                let spec = |dz| PlaceSpec {
                    dimension: me.dimension,
                    at: block(2, 0, dz),
                    edit: abi::EDIT_ALL,
                    ..Default::default()
                };
                let now = PlaceSpec {
                    flags: abi::PLACE_NOW,
                    ..spec(4)
                };
                api::place_structure(copy, now, PLACED)?;
                assert_eq!(api::read_block(me.dimension, block(2, 0, 4))?, stone);
                NAMES.update(|names| names.push(name.clone()))?;
                api::place_structure(copy, spec(6), PLACED)?;
                let eye = Location {
                    y: me.y + 0.5,
                    ..feet
                };
                let far = Location {
                    x: me.x + 3.,
                    z: f64::from(block(0, 0, 2).z) + 0.5,
                    ..eye
                };
                let hit = api::raycast_block(eye, far, 0)?;
                say(player, format!("built {}", hit.is_some()))?;
            }
            "wait" => {
                NAMES.update(|names| names.push(name.clone()))?;
                let (x, z) = (me.x.floor() as i32 >> 4, me.z.floor() as i32 >> 4);
                let ticket = api::when_loaded_and_hold(me.dimension, x, z, 1, 400, LOADED)?;
                TICKET.set(&ticket)?;
            }
            "hop" => {
                NAMES.update(|names| names.push(name.clone()))?;
                let to = Location {
                    x: me.x + 3.,
                    ..feet
                };
                api::teleport(body, to, 0., 0., 0, HOPPED)?;
            }
            "claim" => {
                let area = Area {
                    dimension: me.dimension,
                    min: block(1, -3, -1),
                    max: block(4, 3, 2),
                };
                api::watch_region(area, abi::WATCH_CROSSING, 77)?;
                say(player, "claimed")?;
            }
            "call" => {
                let (service, request) = rest.split_once(' ').ok_or(Status::INVALID)?;
                let answer = api::call_service(service, 2, request);
                say(player, format!("answer {answer:?}"))?;
            }
            "publish" => {
                for _ in 0..3 {
                    api::provide_call("modern.late", 2, 12)?;
                }
                say(
                    player,
                    format!("{:?}", api::call_service("modern.late", 2, "x")),
                )?;
            }
            "mark" => MARK.set(&rest.parse().map_err(|_| Status::INVALID)?)?,
            "read" => say(player, format!("mark {}", MARK.get()?))?,
            "bridge" => {
                let (x, z) = (me.x as i32 >> 4, me.z as i32 >> 4);
                let dx: i32 = rest.parse().map_err(|_| Status::INVALID)?;
                api::acquire_chunk_ticket_at(me.dimension, x + dx, z, 14, 0, false)?;
            }
            "outside" => {
                // 标准库的这些都不该让插件停下。 / None of these from std may stop the plugin.
                assert!(std::fs::read("secret.txt").is_err());
                assert!(std::fs::write("out.txt", "x").is_err());
                assert!(std::fs::read_dir("/").is_err());
                assert!(std::net::TcpStream::connect("127.0.0.1:1").is_err());
                assert!(std::env::var("HOME").is_err());
                assert!(std::io::stdin().lines().next().is_none());
                let started = std::time::Instant::now();
                std::thread::sleep(std::time::Duration::from_secs(60));
                assert!(started.elapsed().as_secs() < 5);
                let now = std::time::SystemTime::now();
                assert!(now > std::time::UNIX_EPOCH);
                let map: std::collections::HashMap<_, _> = [(1, 2)].into();
                say(player, format!("outside {}", map[&1]))?;
            }
            "nodes" => {
                for _ in 0..100 {
                    api::has_permission(player, "solo.no")?;
                }
                let ask = |node| api::has_permission(player, node);
                say(
                    player,
                    format!(
                        "nodes {} {} {}",
                        ask("solo.yes")?,
                        ask("solo.no")?,
                        ask("solo.open")?
                    ),
                )?;
            }
            _ => return Err(Status::INVALID),
        }
        Ok(())
    }
}

bamboo_wasm::export!(Modern);
