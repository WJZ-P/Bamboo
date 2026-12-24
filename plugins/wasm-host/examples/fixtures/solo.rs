//! 测试用：只有一个实例的权限提供者和服务。它自己占着实例时，别人叫不进来。
//! Test fixture: a permission provider and a service with a single instance, so nobody gets in while
//! it occupies that instance itself.
use bamboo_wasm::{
    Area, BlockPos, DataTarget, Event, Manifest, PermissionSubject, Plugin, Registrar, Status, abi,
    api, kind, priority,
};

struct Solo {
    visits: u32,
    structures: Vec<u64>,
    holding: u64,
}

/// 在宿主函数里待很久，自己几乎不花 CPU。 / Long inside host calls with hardly any CPU of its own.
fn hold(player: u64) -> Result<(), Status> {
    let me = api::player(player)?;
    let (x, z) = (me.x.floor() as i32 & !15, me.z.floor() as i32 & !15);
    let area = Area {
        dimension: me.dimension,
        min: BlockPos { x, y: 100, z },
        max: BlockPos {
            x: x + 16,
            y: 228,
            z: z + 16,
        },
    };
    let states = [api::find_block("stone")?, api::find_block("air")?];
    let started = std::time::Instant::now();
    for turn in 0..64 {
        if started.elapsed().as_millis() > 60 {
            break;
        }
        api::fill_blocks(area, states[turn % 2], &[], abi::EDIT_ALL)?;
    }
    api::message(player, "held")
}

/// 用别的组件打开的存档，每条路都试一遍。 / Try the save another component opened every way there is.
fn peek(player: u64, save: u64) -> Result<(), Status> {
    let target = DataTarget::player_file(save);
    let diamond = api::registry_id(abi::REGISTRY_ITEM, "minecraft:diamond")?;
    let tried = [
        api::count_items(target, api::new_item(diamond, 1)?).err(),
        api::give_item(target, api::new_item(diamond, 1)?, 1, 0).err(),
        api::capture_player(save, abi::PART_INVENTORY).err(),
        api::close_player(save, true).err(),
    ];
    let tried = tried.map(|status| status.map_or(0, |status| status.0));
    api::message(player, &format!("peeked {tried:?}"))
}

fn sink(depth: u64) -> u64 {
    if std::hint::black_box(depth) == u64::MAX {
        return 0;
    }
    depth + sink(depth + 1)
}

impl Plugin for Solo {
    const MANIFEST: Manifest = Manifest::new("solo", "1.0.0").single();

    fn load(_: &str, r: &Registrar) -> Result<Self, Status> {
        r.command("solo", 0, 0)?;
        r.event(kind::USE_BLOCK, priority::NORMAL, false, 0)?;
        r.permission_node("solo.open", 0)?;
        r.permission_node("solo.closed", 4)?;
        r.permission_provider(0)?;
        api::provide_call("solo.echo", 2, 0)?;
        Ok(Self {
            visits: 0,
            structures: Vec::new(),
            holding: 0,
        })
    }

    fn on_event(&mut self, event: &mut Event, _: u64) -> Result<(), Status> {
        if self.holding == 0 || self.holding != event.player {
            return Ok(());
        }
        self.holding = 0;
        hold(event.player)
    }

    fn on_permission_query(
        &mut self,
        _: &PermissionSubject,
        node: &str,
        _: u64,
    ) -> Result<Option<bool>, Status> {
        Ok(match node {
            "solo.yes" => Some(true),
            "solo.no" => Some(false),
            _ => None,
        })
    }

    fn on_service_call(&mut self, _: &str, request: &str, _: u64) -> Result<String, Status> {
        Ok(format!("solo {request}"))
    }

    // 测试要在出错的那行日志里看到它的名字。 / A test looks for its name in the log of a failure.
    #[inline(never)]
    fn on_command(&mut self, player: u64, args: &str, _: u64) -> Result<(), Status> {
        match args {
            "visit" => {
                self.visits += 1;
                api::message(player, &format!("visit {}", self.visits))
            }
            // 自己正占着唯一的实例。 / Occupying the only instance.
            "self" => {
                let called = api::call_service("solo.echo", 2, "hi");
                let open = api::has_permission(player, "solo.open")?;
                let closed = api::has_permission(player, "solo.closed")?;
                api::message(player, &format!("{called:?} {open} {closed}"))
            }
            // 下一次右键方块时占着实例不放。 / Occupies the instance at the next block use.
            "hold" => {
                self.holding = player;
                Ok(())
            }
            // 抓四十份模板，只有自己的内存记得。 / Captures 40 structures only its memory knows.
            "hoard" => {
                let me = api::player(player)?;
                let (x, y, z) = (me.x as i32, me.y as i32, me.z as i32);
                let area = Area {
                    dimension: me.dimension,
                    min: BlockPos { x, y, z },
                    max: BlockPos {
                        x: x + 1,
                        y: y + 1,
                        z: z + 1,
                    },
                };
                for _ in 0..40 {
                    self.structures.push(api::capture_structure(area, false)?);
                }
                // 放掉的不再算。 / What is freed no longer counts.
                api::free_structure(self.structures.pop().unwrap_or_default())?;
                api::message(player, &format!("holding {}", self.structures.len()))
            }
            // 主动要求停用。 / Asks to be disabled.
            "quit" => Err(Status::PANICKED),
            "sink" => api::message(player, &sink(0).to_string()),
            "panic" => {
                let empty: Vec<u8> = Vec::new();
                api::message(player, &empty[self.visits as usize].to_string())
            }
            _ => {
                let save = args.strip_prefix("peek ").ok_or(Status::INVALID)?;
                peek(player, save.parse().map_err(|_| Status::INVALID)?)
            }
        }
    }
}

bamboo_wasm::export!(Solo);
