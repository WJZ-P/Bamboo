//! 测试用：想登记别的 guest 已经占用的命令 `hello`，被拒绝后照常工作；另外演示按 guest
//! 隔离的持久数据和岛内状态。
//! Test fixture: tries to register the command `hello` another guest holds and carries on
//! after the refusal; also exercises per-guest persistent data and island state.
use bamboo_wasm::{
    Compound, DataTarget, IslandLocal, Manifest, PersistentKey, Plugin, Registrar, Status, Tag, api,
};

const VISITS: PersistentKey<i64> = PersistentKey::new("visits");
const NOTE: PersistentKey<String> = PersistentKey::new("note");
const SEEN: IslandLocal<u64> = IslandLocal::new(0);

struct Rival {
    hello: Result<(), Status>,
}

impl Plugin for Rival {
    const MANIFEST: Manifest = Manifest::new("rival", "1.0.0").pooled();

    fn load(_: &str, registrar: &Registrar) -> Result<Self, Status> {
        let hello = registrar.command("hello", 0, 0);
        registrar.command("rival", 0, 1)?;
        Ok(Self { hello })
    }

    fn on_command(&mut self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        let target = DataTarget::player(player);
        let visits = VISITS.get(target)?.unwrap_or(0) + 1;
        VISITS.set(target, &visits)?;
        NOTE.set(target, &format!("visit {visits} ✓"))?;
        // 数组和小数原样读回来。 / Arrays and fractions read back unchanged.
        let ranks = PersistentKey::<Vec<i32>>::new("ranks");
        ranks.set(target, &vec![3, -4])?;
        let rate = PersistentKey::<f32>::new("rate");
        rate.set(target, &0.1)?;
        // 嵌套的也一样，元素种类不同也行。 / So do nested values, even lists of mixed kinds.
        let saved = PersistentKey::<Compound>::new("saved");
        let effects = vec![
            Tag::Int(1),
            Tag::Compound(vec![("id".into(), Tag::String("é".into()))]),
        ];
        let state = vec![("effects".to_owned(), Tag::List(effects))];
        saved.set(target, &state)?;
        if ranks.get(target)? != Some(vec![3, -4])
            || rate.get(target)? != Some(0.1)
            || saved.get(target)? != Some(state)
        {
            return Err(Status::INVALID);
        }
        SEEN.set(&(SEEN.get()? + 1))?;
        let reward = api::new_item(1, 2)?;
        reward.set_lore(r#"["From the rival"]"#)?;
        api::write_slot(target, 1, reward)?;
        api::message(
            player,
            &format!(
                "hello {:?}, visits {visits}, note {:?}, seen {}, kills {}",
                self.hello,
                NOTE.get(target)?,
                SEEN.get()?,
                // 别的 guest 的同名键读不到。 / Another guest's key of the same name is invisible.
                PersistentKey::<i64>::new("kills").has(target)?,
            ),
        )
    }
}

bamboo_wasm::export!(Rival);
