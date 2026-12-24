//! 测试用：离线存档、方块变化、在后台读区块和重新生成。
//! Test fixture: offline saves, block changes, reading chunks in the background and regenerating.
use bamboo_wasm::{
    BlockPos, ChunkCopy, DataTarget, Event, EventData, ItemCopy, Manifest, PersistentKey, Plugin,
    Registrar, Shared, Status, Tag, abi, api, kind,
};

/// 发命令的人，回调里回给他。 / Who ran the command, answered from the callbacks.
const ASKED: Shared<String> = Shared::new("asked");
/// `on_chunk` 里碰不到人，要说的话留给任务。 / `on_chunk` cannot reach players and leaves its words.
const SAID: Shared<String> = Shared::new("said");
/// 那时离线的人身上的记号。 / A mark on someone who was offline.
const NOTE: PersistentKey<'static, i32> = PersistentKey::new("note");
/// 任务的编号：加 100 的是打开以后留着。 / Task numbers; 100 more keeps the save open.
const GIVE: u64 = 1;
const COUNT: u64 = 2;
const MOVE: u64 = 3;
const TRAP: u64 = 4;
const REGENERATE: u64 = 5;
const ARRIVED: u64 = 6;
const SPEAK: u64 = 7;
const LEFT_OPEN: u64 = 100;
/// 读来的一块带着这个数就出错。 / A chunk read with this number makes it fail.
const UNLUCKY: u64 = 13;

#[derive(Default)]
struct Archive {
    /// 打开着的存档，只有这份内存知道。 / The open save, known to this memory alone.
    save: u64,
    changes: Vec<String>,
}

fn tell(text: &str) -> Result<(), Status> {
    let asked = ASKED.get()?.ok_or(Status::NOT_FOUND)?;
    api::message(api::find_player(&asked)?.player, text)
}

fn diamonds(count: i32) -> Result<ItemCopy, Status> {
    let id = api::registry_id(abi::REGISTRY_ITEM, "minecraft:diamond")?;
    api::new_item(id, count)
}

/// 给一颗钻石，返回现在有几颗，和写过几次。 / Give a diamond and return how many there are.
fn give(save: u64) -> Result<(i32, i32), Status> {
    let target = DataTarget::player_file(save);
    assert_eq!(api::give_item(target, diamonds(1)?, 1, 0)?, 0);
    NOTE.set(target, &(NOTE.get(target)?.unwrap_or(0) + 1))?;
    count(save)
}

fn count(save: u64) -> Result<(i32, i32), Status> {
    let target = DataTarget::player_file(save);
    let (held, _) = api::count_items(target, diamonds(1)?)?;
    Ok((held, NOTE.get(target)?.unwrap_or(0)))
}

impl Plugin for Archive {
    const MANIFEST: Manifest = Manifest::new("archive", "1.0.0").single();

    fn load(_: &str, r: &Registrar) -> Result<Self, Status> {
        r.command("archive", 0, 0)?;
        r.watch_blocks(1 << abi::CAUSE_PLAYER)?;
        r.watch_blocks(1 << abi::CAUSE_COMMAND)?;
        r.monitor(kind::BLOCK_CHANGES, false, 0)?;
        Ok(Self::default())
    }

    fn on_event(&mut self, event: &mut Event, _: u64) -> Result<(), Status> {
        let EventData::BlockChanges(batch) = &event.data else {
            return Ok(());
        };
        for change in &batch.changes {
            assert_ne!(change.before, change.after);
            let BlockPos { x, y, z } = change.pos;
            let who = change.actor != 0 && change.actor_type >= 0;
            let block = api::block_name(change.after)?;
            self.changes
                .push(format!("{} {who} {block} {x} {y} {z}", change.cause));
        }
        Ok(())
    }

    fn on_command(&mut self, sender: u64, args: &str, _: u64) -> Result<(), Status> {
        ASKED.set(&api::player_name(sender)?)?;
        let words: Vec<&str> = args.split(' ').collect();
        let number = |index: usize| -> Result<i32, Status> {
            let word: &str = words.get(index).ok_or(Status::INVALID)?;
            word.parse().map_err(|_| Status::INVALID)
        };
        let dim = api::player(sender)?.dimension;
        let open = |user| {
            let known = api::find_player(words[1]);
            let uuid = known.map_or(bamboo_wasm::Uuid { high: 1, low: 2 }, |who| who.uuid);
            match api::open_player(uuid, user) {
                Ok(()) => Ok(()),
                Err(status) => api::reply(&format!("not opened {}", status.0)),
            }
        };
        match words[0] {
            "give" => open(GIVE),
            "count" => open(COUNT),
            "move" => open(MOVE),
            "trap" => open(TRAP),
            "keep" => open(GIVE + LEFT_OPEN),
            "more" => {
                let (held, note) = give(self.save)?;
                api::reply(&format!("now {held} {note}"))
            }
            "drop" => {
                api::close_player(self.save, false)?;
                assert_eq!(api::close_player(self.save, true), Err(Status::NOT_FOUND));
                api::reply("dropped")
            }
            "handle" => api::reply(&format!("handle {}", self.save)),
            "panic" => panic!("asked to"),
            "quit" => Err(Status::PANICKED),
            "changes" => {
                let changes = std::mem::take(&mut self.changes);
                api::reply(&changes.join("; "))
            }
            "read" => {
                let flags = number(3)? as u32;
                api::read_chunk(dim, number(1)?, number(2)?, flags, number(4)? as u64)
            }
            "discard" => api::regenerate_chunk(dim, number(1)?, number(2)?, REGENERATE),
            // 往箱子里塞近 512 KB 的数据，再多就顶着 5 ms 的预算了。
            // Fill a chest with some 512 KB of data; more would come close to the 5 ms budget.
            "stuff" => {
                let pos = BlockPos {
                    x: number(1)?,
                    y: number(2)?,
                    z: number(3)?,
                };
                let bulk = vec![7i8; 500 << 10];
                let data = Tag::Compound(
                    [("bulk".to_owned(), Tag::ByteArray(bulk))]
                        .into_iter()
                        .collect(),
                );
                let components = Tag::Compound(
                    [("minecraft:custom_data".to_owned(), data)]
                        .into_iter()
                        .collect(),
                );
                let tag = Tag::Compound(
                    [("components".to_owned(), components)]
                        .into_iter()
                        .collect(),
                );
                api::write_block_entity(dim, pos, &tag.encode()?)?;
                api::reply("stuffed")
            }
            _ => Err(Status::INVALID),
        }
    }

    fn on_task(&mut self, save: u64, user: u64) -> Result<(), Status> {
        match user % LEFT_OPEN {
            REGENERATE => return tell("discarded"),
            ARRIVED => return Ok(()),
            SPEAK => return tell(&SAID.get()?.ok_or(Status::NOT_FOUND)?),
            MOVE => {
                let target = DataTarget::player_file(save);
                let mut at = api::world_spawn()?.at;
                (at.x, at.y, at.z) = (100.5, 90.0, 100.5);
                api::teleport(target, at, 0.0, 0.0, 0, ARRIVED)?;
            }
            TRAP => {
                give(save)?;
                panic!("with the save open");
            }
            COUNT => {}
            _ => {
                give(save)?;
            }
        }
        let (held, note) = count(save)?;
        if user >= LEFT_OPEN {
            self.save = save;
            return tell(&format!("open {held} {note}"));
        }
        api::close_player(save, true)?;
        tell(&format!("holds {held} {note}"))
    }

    fn on_retired(&mut self, _: u64) -> Result<(), Status> {
        tell(&format!("retired {}", api::retire_reason()?))
    }

    fn on_chunk(&mut self, chunk: Option<ChunkCopy>, user: u64) -> Result<(), Status> {
        assert!(api::world_stats().is_err());
        assert_ne!(user, UNLUCKY, "asked to");
        SAID.set(&match chunk {
            Some(chunk) => describe(&chunk, user)?,
            None => "no chunk".to_owned(),
        })?;
        api::run_global(1, SPEAK)
    }
}

fn describe(chunk: &ChunkCopy, user: u64) -> Result<String, Status> {
    let gold = api::find_block("minecraft:gold_block")?;
    let (cx, cz) = chunk.position();
    let mut found = Vec::new();
    if chunk.states().any(|state| state == gold) {
        for y in chunk.heights() {
            for (x, z) in (0..256).map(|cell| (cell & 15, cell >> 4)) {
                if chunk.block(x, y, z) == Some(gold) {
                    found.push(format!("{} {y} {}", cx * 16 + x, cz * 16 + z));
                }
            }
        }
    }
    let mut chests = (0, 0);
    for (_, _, nbt) in chunk.block_entities() {
        match nbt {
            Ok(Tag::Compound(_)) => chests.0 += 1,
            Err(Status::REFUSED) => chests.1 += 1,
            other => panic!("{other:?}"),
        }
    }
    let top = chunk.height(abi::HEIGHT_WORLD_SURFACE, 0, 0);
    Ok(format!(
        "chunk {cx} {cz} read {user} gold [{}] chests {} {} entities {} top {}",
        found.join(", "),
        chests.0,
        chests.1,
        chunk.entity_count(),
        top.is_some_and(|top| chunk.heights().contains(&top)),
    ))
}

bamboo_wasm::export!(Archive);
