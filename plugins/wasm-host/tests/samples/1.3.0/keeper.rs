//! 用已发布的 1.3 SDK（v0.1.0-beta.2）编的权限提供者，`keeper.wasm` 是它的产物，规矩同
//! `veteran.rs`。1.3 的提供者只答得出是和否，收到的也是没有维度的旧记录。
//!
//! A permission provider built with the released 1.3 SDK (v0.1.0-beta.2) into `keeper.wasm`, kept
//! under the same rules as `veteran.rs`. A provider of 1.3 only answers yes or no and takes the old
//! record without a dimension.
use bamboo_wasm::{Manifest, PermissionSubject, Plugin, Registrar, Status, api};

struct Keeper;

impl Plugin for Keeper {
    const MANIFEST: Manifest = Manifest::new("keeper", "1.0.0");

    fn load(_: &str, r: &Registrar) -> Result<Self, Status> {
        r.permission_node("keeper.yes", 4)?;
        r.permission_node("keeper.no", 0)?;
        r.permission_provider(3)?;
        r.command("keeper", 0, 0)?;
        Ok(Self)
    }

    fn on_permission(
        &mut self,
        who: &PermissionSubject,
        node: &str,
        user: u64,
    ) -> Result<bool, Status> {
        Ok(user == 3 && who.name == "Alice" && node == "keeper.yes")
    }

    fn on_command(&mut self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        let ask = |node| api::has_permission(player, node);
        let (yes, no) = (ask("keeper.yes")?, ask("keeper.no")?);
        api::message(player, &format!("yes {yes} no {no}"))
    }
}

bamboo_wasm::export!(Keeper);
