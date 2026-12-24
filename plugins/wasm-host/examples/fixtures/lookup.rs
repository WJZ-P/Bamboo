//! 测试用：每个实例都在 `load` 里查表，查到的要一样，也和世界里用的对得上。
//! Test fixture: every instance looks names up in `load`. All must see the same, and it must be
//! what the world uses.
use bamboo_wasm::{
    Event, EventData, Manifest, Plugin, Registrar, Status, api, kind, priority, registry,
};

struct Lookup {
    stone: u64,
    planks: i32,
}

impl Plugin for Lookup {
    const MANIFEST: Manifest = Manifest::new("lookup", "1.0.0").pooled();

    fn load(_: &str, registrar: &Registrar) -> Result<Self, Status> {
        registrar.event(kind::USE_BLOCK, priority::NORMAL, false, 0)?;
        let log = api::parse_state("oak_log[axis=x]")?;
        assert_eq!(api::format_state(log)?, "minecraft:oak_log[axis=x]");
        assert_eq!(api::block_name(log)?, "minecraft:oak_log");
        let planks = api::registry_id(registry::ITEM, "oak_planks")?;
        assert_eq!(
            api::registry_key(registry::ITEM, planks)?,
            "minecraft:oak_planks"
        );

        // 后来的实例在回调里才创建，那时世界早有了，照样查不到随数据包的。
        // Later instances are created inside a callback, with a world around; they still get
        // nothing from data packs.
        const NOT_YET: Status = Status::UNAVAILABLE;
        for kind in [registry::BIOME, registry::DAMAGE_TYPE] {
            assert_eq!(api::registry_id(kind, "plains"), Err(NOT_YET));
            assert_eq!(api::registry_key(kind, 0), Err(NOT_YET));
        }
        assert_eq!(api::in_tag(registry::ITEM, planks, "planks"), Err(NOT_YET));
        assert_eq!(api::game_tick(), Err(Status::NO_CONTEXT));
        Ok(Self {
            stone: api::find_block("stone")?,
            planks,
        })
    }

    fn on_event(&mut self, event: &mut Event, _: u64) -> Result<(), Status> {
        if let EventData::UseBlock(click) = &event.data {
            assert_eq!(api::read_block(0, click.pos)?, self.stone);
            assert!(api::in_tag(registry::ITEM, self.planks, "planks")?);
            api::registry_id(registry::BIOME, "plains")?;
            event.set_cancelled(true);
        }
        Ok(())
    }
}

bamboo_wasm::export!(Lookup);
