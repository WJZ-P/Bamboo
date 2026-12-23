use super::super::{
    PlayRequest,
    tests::{D6TempDir, Harness},
};
use bamboo_plugin::{
    Api, Compound, DataTarget, ItemCopy, PersistentKey, PersistentValue, Plugin, Registrar, Status,
    Tag, abi,
};
use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::{blocks, items};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

static STEPS: AtomicUsize = AtomicUsize::new(0);
static OLD: Mutex<Option<(Api, ItemCopy)>> = Mutex::new(None);
const NUMBER: PersistentKey<i32> = PersistentKey::new("number");
const BYTES: PersistentKey<Vec<u8>> = PersistentKey::new("stack");
const CHEST: abi::BlockPos = abi::BlockPos { x: 4, y: -60, z: 4 };

/// 插件能存的最深一层，加上外面区块、箱子、物品那几层，读档时也还读得回来。
/// The deepest value plugins may store; with the chunk, chest and item around it, it still loads.
const DEEPEST: usize = 447;
const DEEP: PersistentKey<Compound> = PersistentKey::new("deep");
const KINDS: PersistentKey<Compound> = PersistentKey::new("kinds");
const LIST: PersistentKey<Vec<Tag>> = PersistentKey::new("list");
const PIECE: usize = 480 << 10;
const FILL: [PersistentKey<Vec<u8>>; 9] = [
    PersistentKey::new("fill0"),
    PersistentKey::new("fill1"),
    PersistentKey::new("fill2"),
    PersistentKey::new("fill3"),
    PersistentKey::new("fill4"),
    PersistentKey::new("fill5"),
    PersistentKey::new("fill6"),
    PersistentKey::new("fill7"),
    PersistentKey::new("fill8"),
];

fn nested(levels: usize) -> Compound {
    (1..levels).fold(Vec::new(), |inner, _| {
        vec![("in".to_owned(), Tag::Compound(inner))]
    })
}

/// 官方有的每一种标签。 / Every kind of tag there is.
fn every_kind() -> Compound {
    let named = |id: &str, amount| {
        Tag::Compound(vec![
            ("id".into(), Tag::String(id.into())),
            ("amount".into(), Tag::Float(amount)),
        ])
    };
    vec![
        ("byte".into(), Tag::Byte(-1)),
        ("short".into(), Tag::Short(i16::MIN)),
        ("int".into(), Tag::Int(i32::MIN)),
        ("long".into(), Tag::Long(i64::MIN)),
        ("float".into(), Tag::Float(-0.1)),
        ("double".into(), Tag::Double(1e300)),
        ("bytes".into(), Tag::ByteArray(vec![-128, 0, 127])),
        ("text".into(), Tag::String("竹子 \u{1f38b}\0".into())),
        ("ints".into(), Tag::IntArray(vec![-1, 2])),
        ("longs".into(), Tag::LongArray(vec![-1, i64::MAX])),
        ("empty".into(), Tag::List(Vec::new())),
        ("nothing".into(), Tag::Compound(Vec::new())),
        (
            "mixed".into(),
            Tag::List(vec![
                Tag::Byte(1),
                Tag::String("two".into()),
                Tag::Float(3.),
            ]),
        ),
        (
            "effects".into(),
            Tag::List(vec![named("speed", 1.5), named("poison", 2.)]),
        ),
        (
            "lists".into(),
            Tag::List(vec![Tag::List(vec![Tag::Short(1)]), Tag::List(Vec::new())]),
        ),
    ]
}
/// 声明成某个类型存一遍再读，声明成别的类型读不出来。
/// Stores and reads a value as one type, which no other type reads.
fn typed<T: PersistentValue + PartialEq + std::fmt::Debug>(
    api: Api,
    target: DataTarget,
    value: T,
) -> Result<(), Status> {
    let key = PersistentKey::<T>::new("typed");
    key.set(api, target, &value)?;
    assert_eq!(key.get(api, target)?.as_ref(), Some(&value));
    assert_eq!(
        PersistentKey::<i32>::new("typed").get(api, target),
        Err(Status::INVALID)
    );
    key.remove(api, target)
}

/// 存得下的都读得回来；太深的、太多的当场就被拒，已经存好的不受影响。
/// Whatever is accepted loads again; what is too deep or too much is refused on the spot and
/// leaves what was stored alone.
fn fill_to_the_brim(api: Api, owners: [DataTarget; 4]) -> Result<(), Status> {
    for target in owners {
        DEEP.set(api, target, &nested(DEEPEST))?;
        assert_eq!(
            DEEP.set(api, target, &nested(DEEPEST + 2)),
            Err(Status::INVALID)
        );
        let fits = if target.kind == abi::DATA_CHUNK { 8 } else { 2 };
        for (i, key) in FILL.iter().enumerate() {
            let stored = key.set(api, target, &vec![0; PIECE]);
            if i < fits {
                stored?;
            } else {
                assert_eq!(stored, Err(Status::REFUSED));
                assert!(!key.has(api, target)?);
            }
        }
        // 满了以后还能改小、改别的键的值，也能删。
        // Once full, values still shrink, other keys still change, and removal works.
        NUMBER.set(api, target, &(NUMBER.get(api, target)?.unwrap()))?;
        FILL[1].set(api, target, &Vec::new())?;
        FILL[1].remove(api, target)?;
    }
    Ok(())
}

struct Archive(Api);
impl Plugin for Archive {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("archivecheck", 0, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_command(&self, who: u64, args: &str, _: u64) -> Result<(), Status> {
        let api = self.0;
        let (verb, uid) = args.split_once(' ').unwrap();
        let entity = api.entity_by_id(uid.parse().unwrap())?;
        let player = DataTarget::player(who);
        let dim = api.player(who)?.dimension;
        let owners = [
            player,
            DataTarget::entity(entity),
            DataTarget::chunk(dim, 0, 0),
            DataTarget::block_entity(dim, CHEST),
        ];
        if verb == "arrived" {
            assert_eq!(NUMBER.get(api, DataTarget::entity(entity))?, Some(31));
            STEPS.fetch_add(1, Ordering::SeqCst);
            return Ok(());
        }
        if verb == "write" {
            let bundle = api.copy_slot(player, 1)?;
            api.write_slot(player, 2, bundle)?;
            let restored = api.decode_item(&bundle.encode(api)?)?;
            api.write_slot(player, 3, restored)?;
            for (i, target) in owners.into_iter().enumerate() {
                assert!(!NUMBER.has(api, target)?);
                NUMBER.set(api, target, &(30 + i as i32))?;
                assert_eq!(api.persistent_keys(target)?, ["archivecheck:number"]);
                assert_eq!(
                    PersistentKey::<i64>::new("number").get(api, target),
                    Err(Status::INVALID)
                );
                assert_eq!(
                    PersistentKey::<i32>::new("another:number").set(api, target, &1),
                    Err(Status::INVALID)
                );
            }
            let nested = PersistentKey::<Compound>::new("details");
            let fields = vec![(
                "child".into(),
                Tag::Compound(vec![
                    ("string".into(), Tag::String("hé".into())),
                    ("double".into(), Tag::Double(1.25)),
                    ("bytes".into(), Tag::ByteArray(vec![-1, 0])),
                ]),
            )];
            nested.set(api, player, &fields)?;
            assert_eq!(nested.get(api, player)?, Some(fields));
            nested.remove(api, player)?;
            assert!(!nested.has(api, player)?);
            typed(api, player, 7i8)?;
            typed(api, player, -7i16)?;
            typed(api, player, 7i64)?;
            typed(api, player, 0.1f32)?;
            typed(api, player, -0.1f64)?;
            typed(api, player, "seven".to_owned())?;
            typed(api, player, vec![7u8, 200])?;
            typed(api, player, vec![7i32, -7])?;
            typed(api, player, vec![7i64, -7])?;
            typed(api, player, Vec::<i64>::new())?;
            typed(api, player, vec![Tag::Int(7), Tag::Short(7)])?;
            typed(api, player, Vec::<Tag>::new())?;
            typed(api, player, every_kind())?;
            // 太长的字、重复的键，都不会悄悄存成别的样子。
            // Overlong text and repeated keys are never quietly stored as something else.
            let long = "x".repeat(65_536);
            for bad in [
                Tag::String(long.clone()),
                Tag::Compound(vec![(long, Tag::Byte(1))]),
                Tag::Compound(vec![("a".into(), Tag::Byte(1)), ("a".into(), Tag::Byte(2))]),
            ] {
                assert_eq!(LIST.set(api, player, &vec![bad]), Err(Status::INVALID));
                assert!(!LIST.has(api, player)?);
            }
            for target in owners {
                KINDS.set(api, target, &every_kind())?;
                LIST.set(
                    api,
                    target,
                    &every_kind().into_iter().map(|(_, tag)| tag).collect(),
                )?;
            }
            fill_to_the_brim(api, owners)?;
            assert_eq!(
                NUMBER.get(api, DataTarget::chunk(dim ^ 1, 0, 0)),
                Err(Status::NOT_OWNED)
            );
            assert_eq!(
                NUMBER.set(api, DataTarget::player(u64::MAX), &1),
                Err(Status::NOT_OWNED)
            );

            let original = api.new_item(items::DIAMOND_SWORD, 1)?;
            api.write_slot(player, 0, original)?;
            let sword = api.copy_slot(player, 0)?;
            api.set_inventory_slot(
                who,
                0,
                abi::Item {
                    id: items::STONE,
                    count: 3,
                },
            )?;
            sword.set_custom_name(api, r#"{"text":"Prize","bold":true}"#)?;
            sword.set_lore(api, r#"["First",{"text":"Second","italic":false}]"#)?;
            sword.set_damage(api, 4)?;
            sword.set_enchantments(
                api,
                std::collections::BTreeMap::from([("minecraft:sharpness".into(), 2)]),
            )?;
            sword.set_custom_data(api, vec![("kept".into(), Tag::Byte(7))])?;
            NUMBER.set(api, sword.target(), &34)?;
            KINDS.set(api, sword.target(), &every_kind())?;
            sword.set_component(api, "repair_cost", &Tag::Int(9))?;
            assert_eq!(
                sword.set_component(api, "repair_cost", &Tag::Int(-1)),
                Err(Status::INVALID)
            );
            assert_eq!(sword.set_custom_name(api, "{}"), Err(Status::INVALID));
            assert_eq!(sword.set_damage(api, -1), Err(Status::INVALID));
            assert_eq!(api.inventory_slot(who, 0)?.id, items::STONE);
            sword.set_count(api, 2)?;
            assert_eq!(api.write_slot(player, 0, sword), Err(Status::INVALID));
            assert_eq!(api.inventory_slot(who, 0)?.count, 3);
            sword.set_count(api, 1)?;
            api.write_slot(player, 0, sword)?;
            BYTES.set(api, player, &sword.encode(api)?)?;
            *OLD.lock().unwrap() = Some((api, sword));
        } else {
            let (_, old) = OLD.lock().unwrap().unwrap();
            assert!(matches!(old.info(api), Err(Status::NO_CONTEXT)));
            for (i, target) in owners.into_iter().enumerate() {
                assert_eq!(NUMBER.get(api, target)?, Some(30 + i as i32));
                assert_eq!(KINDS.get(api, target)?, Some(every_kind()));
                assert_eq!(
                    LIST.get(api, target)?,
                    Some(every_kind().into_iter().map(|(_, tag)| tag).collect())
                );
                assert_eq!(DEEP.get(api, target)?, Some(nested(DEEPEST)));
                assert_eq!(FILL[0].get(api, target)?, Some(vec![0; PIECE]));
            }
            for sword in [
                api.copy_slot(player, 0)?,
                api.decode_item(&BYTES.get(api, player)?.unwrap())?,
            ] {
                assert_eq!(sword.info(api)?.id, items::DIAMOND_SWORD);
                assert_eq!(sword.damage(api)?, 4);
                assert_eq!(sword.enchantments(api)?["minecraft:sharpness"], 2);
                assert_eq!(sword.component(api, "repair_cost")?, Tag::Int(9));
                assert_eq!(NUMBER.get(api, sword.target())?, Some(34));
                assert_eq!(KINDS.get(api, sword.target())?, Some(every_kind()));
                assert!(
                    sword
                        .custom_data(api)?
                        .contains(&("kept".into(), Tag::Byte(7)))
                );
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&sword.custom_name(api)?).unwrap()["bold"],
                    true
                );
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&sword.lore(api)?).unwrap()[1]["italic"],
                    false
                );
            }
        }
        STEPS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Archive, static_when = test);

fn install(h: &mut Harness) {
    if let Some(s) = h.world.plugins.take() {
        s.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register(
                "archivecheck",
                std::path::Path::new("."),
                bamboo_plugin_v1(),
            )
            .unwrap();
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
}

#[test]
fn plugin_data_for_five_owners_survives_shutdown_and_restart() {
    let tmp = D6TempDir::new("plugin-persistent");
    STEPS.store(0, Ordering::SeqCst);
    let (player, vessel) = {
        let mut h = Harness::new_loaded_with_save(2, &tmp.0);
        install(&mut h);
        let client = h.join_and_settle("Keeper");
        h.ensure_loaded(&[ChunkPos::new(0, 0)]);
        use mc_bamboo_data::registries::data_component_type as kinds;
        use mc_bamboo_protocol::{components::ComponentValue, item::ItemStack};
        let mut bundle = ItemStack::new(items::BUNDLE, 1);
        bundle.bundle_selected = Some(0);
        for (kind, value) in [
            (kinds::CREATIVE_SLOT_LOCK, ComponentValue::CreativeSlotLock),
            (
                kinds::MAP_POST_PROCESSING,
                ComponentValue::MapPostProcessing(0),
            ),
            (
                kinds::ADDITIONAL_TRADE_COST,
                ComponentValue::AdditionalTradeCost(2),
            ),
        ] {
            let mut bytes = Vec::new();
            value.write(&mut bytes);
            bundle.added.push((kind, bytes));
        }
        h.player_region(&client)
            .players
            .get_mut(&client.id)
            .unwrap()
            .inventory
            .slots[crate::inventory::menu_slot(1)] = bundle.clone();
        let pos = BlockPos::new(CHEST.x, CHEST.y, CHEST.z);
        h.set_block(pos, blocks::CHEST);
        h.region().touch(pos);
        let uid = h.spawn_entity(Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            Vec3::new(6.5, -60.0, 6.5),
        ));
        let vessel = h.region().entities.public_at(uid).unwrap().uuid;
        h.request(
            &client,
            PlayRequest::unsigned_command(format!("archivecheck write {uid}")),
        );
        h.tick();
        assert_eq!(STEPS.load(Ordering::SeqCst), 1);
        let native = &h.player(&client).inventory.slots[crate::inventory::menu_slot(2)];
        assert_eq!(native, &bundle);
        assert_eq!(native.bundle_selected, Some(0));
        let decoded = &h.player(&client).inventory.slots[crate::inventory::menu_slot(3)];
        assert_eq!(decoded, &ItemStack::new(items::BUNDLE, 1));
        assert_eq!(decoded.bundle_selected, None);
        let (api, old) = OLD.lock().unwrap().unwrap();
        assert!(matches!(old.info(api), Err(Status::NO_CONTEXT)));
        h.shut_down();
        (client.uuid, vessel)
    };
    let dir = mc_bamboo_storage::world_dir::WorldDir::new(&tmp.0);
    let bytes = std::fs::read(dir.player_dat(&player.to_string())).unwrap();
    let mut h = Harness::new_islands_with_save(2, &tmp.0, 0);
    install(&mut h);
    let client = h.join_uuid_with_data("Keeper", player, Some(bytes));
    h.confirm_teleport(&client);
    h.load_player(&client);
    h.receive_all_chunks(&client);
    h.ensure_loaded(&[ChunkPos::new(0, 0)]);
    let uid = h.region().entities.uid_by_uuid(&vessel).unwrap();
    h.request(
        &client,
        PlayRequest::unsigned_command(format!("archivecheck read {uid}")),
    );
    h.tick();
    assert_eq!(STEPS.load(Ordering::SeqCst), 2);
    let away = h.join_and_settle("AwayKeeper");
    h.move_to(&away, 408.5, 8.5);
    h.receive_all_chunks(&away);
    assert_ne!(
        h.world.islands.island_of_player(client.id),
        h.world.islands.island_of_player(away.id)
    );
    h.player_region(&client)
        .players
        .get_mut(&client.id)
        .unwrap()
        .permission_level = 4;
    h.player_region(&away)
        .players
        .get_mut(&away.id)
        .unwrap()
        .permission_level = 4;
    let away_at = h.player(&away).position();
    h.player_region(&away).entities.spawn(Entity::by_mob_type(
        mc_bamboo_blocks::entity::mob::MobType::Pig,
        away_at,
    ));
    crate::riding::mount(h.player_region(&client), client.id, uid);
    for _ in 0..2 {
        h.tick();
    }
    h.request(
        &client,
        PlayRequest::unsigned_command("tp @e[type=minecraft:oak_boat,limit=1] AwayKeeper"),
    );
    for _ in 0..8 {
        h.tick();
    }
    assert!(h.player_region(&away).entities.public_at(uid).is_some());
    crate::riding::dismount(h.player_region(&client), client.id);
    h.request(
        &away,
        PlayRequest::unsigned_command(format!("archivecheck arrived {uid}")),
    );
    h.tick();
    assert_eq!(STEPS.load(Ordering::SeqCst), 3);

    h.request(
        &away,
        PlayRequest::unsigned_command(
            "execute in minecraft:the_nether run tp @e[type=minecraft:oak_boat,limit=1] 24.5 70 24.5",
        ),
    );
    for _ in 0..8 {
        h.tick();
    }
    h.request(
        &away,
        PlayRequest::unsigned_command("execute in minecraft:the_nether run tp @s 24.5 70 24.5"),
    );
    for _ in 0..8 {
        h.tick();
    }
    assert_eq!(h.player_region(&away).dim, mc_bamboo_core::DimId::Nether);
    h.request(
        &away,
        PlayRequest::unsigned_command(format!("archivecheck arrived {uid}")),
    );
    h.tick();
    assert_eq!(STEPS.load(Ordering::SeqCst), 4);
    h.shut_down();
    OLD.lock().unwrap().take();
}
