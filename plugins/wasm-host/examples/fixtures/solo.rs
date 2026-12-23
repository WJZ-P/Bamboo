//! 测试用：只有一个实例的权限提供者和服务。它自己占着实例时，别人叫不进来。
//! Test fixture: a permission provider and a service with a single instance, so nobody gets in while
//! it occupies that instance itself.
use bamboo_wasm::{Manifest, PermissionSubject, Plugin, Registrar, Status, api};

struct Solo {
    visits: u32,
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
        r.permission_node("solo.open", 0)?;
        r.permission_node("solo.closed", 4)?;
        r.permission_provider(0)?;
        api::provide_call("solo.echo", 2, 0)?;
        Ok(Self { visits: 0 })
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
            "sink" => api::message(player, &sink(0).to_string()),
            "panic" => {
                let empty: Vec<u8> = Vec::new();
                api::message(player, &empty[self.visits as usize].to_string())
            }
            _ => Err(Status::INVALID),
        }
    }
}

bamboo_wasm::export!(Solo);
