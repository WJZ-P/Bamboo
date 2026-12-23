//! Menu layout and behavior live here. The host only owns the read-only window.
use bamboo_plugin::{
    Api, Event, EventData, Logger, Plugin, Registrar, Status, abi, export_plugin, settings,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, io, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default)]
    permissions: BTreeMap<String, u8>,
    menus: BTreeMap<String, Menu>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Menu {
    title: String,
    columns: Option<u8>,
    rows: Option<u8>,
    permission: Option<String>,
    buttons: Vec<Button>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Button {
    slot: Option<usize>,
    icon: Option<String>,
    count: Option<i32>,
    #[serde(default)]
    lore: Vec<String>,
    right_command: Option<String>,
    #[serde(default)]
    close: bool,
    label: String,
    tooltip: Option<String>,
    permission: Option<String>,
    command: Option<String>,
    suggest: Option<String>,
    open: Option<String>,
}

impl Button {
    fn action(&self) -> Option<(&'static str, String)> {
        if self.close {
            return (self.command.is_none() && self.suggest.is_none() && self.open.is_none())
                .then(|| ("close", String::new()));
        }
        match (&self.command, &self.suggest, &self.open) {
            (Some(cmd), None, None) => Some(("minecraft:run_command", cmd.clone())),
            (None, Some(cmd), None) => Some(("minecraft:suggest_command", cmd.clone())),
            (None, None, Some(id)) => {
                Some(("minecraft:run_command", format!("/bamboo_menus:menu {id}")))
            }
            _ => None,
        }
    }
}

fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

fn command(s: &str) -> bool {
    text(s, 256) && s.starts_with('/') && s.trim().len() > 1 && !s.contains('§')
}

impl Config {
    /// 读配置，连同要写进日志给服主看的几句。 / Reads the settings, with what the owner's log should say.
    fn load(dir: &Path) -> io::Result<(Self, Vec<String>)> {
        let path = dir.join("config.toml");
        let loaded = settings::load::<Self>(&path, include_str!("../default.toml"))?;
        let notes = loaded.notes();
        // 写错名字的选项被略过，往往正是检查不过的原因。
        // A misspelt option is left out, which is often why the check fails.
        loaded.value.validate().map_err(|e| {
            let why = [vec![e.to_string()], notes.clone()].concat().join("; ");
            io::Error::new(e.kind(), why)
        })?;
        Ok((loaded.value, notes))
    }

    fn validate(&self) -> io::Result<()> {
        let bad = |why: String| io::Error::new(io::ErrorKind::InvalidData, why);
        let known = |key: &Option<String>| {
            key.as_ref()
                .is_none_or(|k| self.permissions.contains_key(k))
        };
        if !self.menus.contains_key("main") || self.permissions.values().any(|level| *level > 4) {
            return Err(bad("expected menus.main and permission levels 0–4".into()));
        }
        for (id, menu) in &self.menus {
            if !(1..=32).contains(&id.len())
                || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || !text(&menu.title, 128)
                || !matches!(
                    (menu.columns, menu.rows),
                    (Some(1..=4), None) | (None, Some(1..=6))
                )
                || !(1..=menu.rows.map_or(32, |r| usize::from(r) * 9)).contains(&menu.buttons.len())
                || !known(&menu.permission)
            {
                return Err(bad(format!(
                    "invalid menu {id}: use either rows (1–6) or columns (1–4), and a nonempty button list"
                )));
            }
            let mut used = [false; 54];
            for (i, b) in menu.buttons.iter().enumerate() {
                let valid_layout = match (menu.rows, b.slot, b.icon.as_deref()) {
                    (Some(rows), Some(slot), Some(icon)) => {
                        slot < usize::from(rows) * 9
                            && !std::mem::replace(&mut used[slot], true)
                            && text(icon, 128)
                            && icon != "minecraft:air"
                            && (1..=99).contains(&b.count.unwrap_or(1))
                            && b.lore.len() <= 8
                            && b.lore.iter().all(|line| text(line, 256))
                            && b.right_command.as_deref().is_none_or(command)
                    }
                    (None, None, None) => {
                        b.count.is_none()
                            && b.right_command.is_none()
                            && b.lore.is_empty()
                            && !b.close
                    }
                    _ => false,
                };
                if !text(&b.label, 96)
                    || !valid_layout
                    || b.tooltip.as_ref().is_some_and(|s| !text(s, 256))
                    || !known(&b.permission)
                    || b.open
                        .as_ref()
                        .is_some_and(|key| !self.menus.contains_key(key))
                    || !b.action().is_some_and(|(_, cmd)| b.close || command(&cmd))
                {
                    return Err(bad(format!(
                        "invalid button {} in {id}: check slot, icon, text, permission and exactly one action",
                        i + 1
                    )));
                }
            }
        }
        Ok(())
    }
}

impl Menus {
    fn allowed(&self, player: u64, node: &Option<String>) -> bool {
        node.as_ref()
            .is_none_or(|n| self.api.has_permission(player, n).unwrap_or(false))
    }

    fn visible(&self, player: u64, button: &Button) -> bool {
        self.allowed(player, &button.permission)
            && button
                .open
                .as_ref()
                .is_none_or(|key| self.allowed(player, &self.config.menus[key].permission))
    }

    fn dialog(&self, player: u64, menu: &Menu, name: &str) -> Option<Value> {
        let expand = |s: &str| s.replace("{player}", name);
        let mut actions = Vec::new();
        for button in &menu.buttons {
            if !self.visible(player, button) {
                continue;
            }
            let (kind, command) = button.action()?;
            let mut action = json!({
                "label": expand(&button.label),
                "action": { "type": kind, "command": command }
            });
            if let Some(tip) = &button.tooltip {
                action["tooltip"] = json!(expand(tip));
            }
            actions.push(action);
        }
        if actions.is_empty() {
            return None;
        }
        Some(json!({
            "type": "minecraft:multi_action", "title": expand(&menu.title),
            "pause": false, "columns": menu.columns, "actions": actions,
            "exit_action": { "label": "关闭" }
        }))
    }
    fn chest(
        &self,
        player: u64,
        menu: &Menu,
        name: &str,
        rows: u8,
        page: u64,
    ) -> Result<bool, Status> {
        let expand = |s: &str| s.replace("{player}", name);
        let mut slots = vec![None; usize::from(rows) * 9];
        for b in &menu.buttons {
            if !self.visible(player, b) {
                continue;
            }
            let slot = b.slot.ok_or(Status::INVALID)?;
            let key = b.icon.as_deref().ok_or(Status::INVALID)?;
            let item = self
                .api
                .registry_id(abi::REGISTRY_ITEM, key)
                .and_then(|id| self.api.new_item(id, b.count.unwrap_or(1)))
                .inspect_err(|_| {
                    self.log.log(
                        abi::LOG_ERROR,
                        &format!("config.toml: check icon {key} and count at slot {slot}"),
                    );
                })?;
            item.set_custom_name(
                self.api,
                &json!({"text":expand(&b.label),"italic":false,"color":"green"}).to_string(),
            )?;
            let lore: Vec<_> = b
                .tooltip
                .iter()
                .chain(&b.lore)
                .map(|s| json!({"text":expand(s),"italic":false,"color":"gray"}))
                .collect();
            if !lore.is_empty() {
                item.set_lore(self.api, &json!(lore).to_string())?;
            }
            slots[slot] = Some(item);
        }
        if slots.iter().all(Option::is_none) {
            return Ok(false);
        }
        self.api
            .open_chest(player, &expand(&menu.title), &slots, page)?;
        Ok(true)
    }
}

struct Menus {
    api: Api,
    log: Logger,
    config: Config,
}

impl Plugin for Menus {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        let log = reg.logger();
        let (config, notes) = Config::load(reg.plugin_dir()).map_err(|e| {
            log.log(abi::LOG_ERROR, &format!("配置读取失败 / settings: {e}"));
            Status::INVALID
        })?;
        for note in notes {
            log.log(abi::LOG_WARN, &note);
        }
        for (node, &level) in &config.permissions {
            reg.permission_node(node, level)?;
        }
        reg.command("menu", 0, 0)?;
        reg.event(abi::INVENTORY_CLICK, abi::HIGHEST, true, 0)?;
        Ok(Self {
            api: reg.api(),
            log: reg.logger(),
            config,
        })
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_command(&self, player: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
        if player == 0 {
            return Ok(());
        }
        let id = match args.trim() {
            "" => "main",
            other => other,
        };
        let Ok(name) = self.api.player_name(player) else {
            return Ok(());
        };
        let unavailable = || {
            self.api.message(
                player,
                "菜单不存在或没有可用的选项。输入 /menu 返回主菜单。",
            )
        };
        let Some((page, (_, menu))) = self
            .config
            .menus
            .iter()
            .enumerate()
            .find(|(_, (key, _))| key.as_str() == id)
        else {
            return unavailable();
        };
        if !self.allowed(player, &menu.permission) {
            return unavailable();
        }
        let opened = if let Some(rows) = menu.rows {
            self.chest(player, menu, &name, rows, page as u64)
        } else if let Some(dialog) = self.dialog(player, menu, &name) {
            self.api
                .show_dialog(player, &dialog.to_string())
                .map(|_| true)
        } else {
            return unavailable();
        };
        match opened {
            Ok(true) => Ok(()),
            Ok(false) => unavailable(),
            Err(Status::REFUSED) => self
                .api
                .message(player, "请先放下光标物品，关闭现有容器后重试。"),
            Err(error) => {
                self.log
                    .log(abi::LOG_ERROR, &format!("menu {id}: {error:?}"));
                self.api
                    .message(player, "菜单打开失败，请联系服主检查菜单配置。")
            }
        }
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::InventoryClick(click) = event.data else {
            return Ok(());
        };
        let player = event.player;
        let Ok(page) = self.api.chest_user(player, click.container) else {
            return Ok(());
        };
        let Some(menu) = self.config.menus.values().nth(page as usize) else {
            return Ok(());
        };
        let Some(button) = menu
            .buttons
            .iter()
            .find(|b| b.slot == Some(click.slot as usize))
        else {
            return Ok(());
        };
        // Recheck the live permission view even if the icon was visible at open time.
        if !self.allowed(player, &menu.permission) || !self.visible(player, button) {
            return self.api.finish_chest(player, click.container, "");
        }
        if click.button == 1
            && let Some(command) = &button.right_command
        {
            return self.api.finish_chest(player, click.container, command);
        }
        let (action, command) = button.action().ok_or(Status::INVALID)?;
        if action == "minecraft:suggest_command" {
            self.api.finish_chest(player, click.container, "")?;
            let text = json!({"text":format!("点击填写：{command}"),"color":"green",
                "click_event":{"action":"suggest_command","command":command}});
            return self.api.message_json(player, &text.to_string());
        }
        self.api.finish_chest(player, click.container, &command)
    }
}

export_plugin!(Menus, static_when = test);

#[cfg(test)]
mod tests {
    use super::*;
    use bamboo_plugin_test::{ContainerInput, Mode, Output, Player, World};
    use std::fs;
    use std::sync::Mutex;

    static ONE_WORLD: Mutex<()> = Mutex::new(());

    #[test]
    fn menu_is_private_and_checks_direct_navigation() {
        let _guard = ONE_WORLD.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("config.toml"),r#"
            [permissions]
            "menus.admin"=2
            [menus.main]
            title="{player}"
            columns=2
            buttons=[{label="List",command="/list"},{label="Help",command="/help"},{label="More",open="shortcuts"},{label="Admin",open="admin"}]
            [menus.shortcuts]
            title="More"
            columns=2
            buttons=[{label="Back",open="main"},{label="Home",command="/home"},{label="TP",suggest="/tpa "}]
            [menus.admin]
            title="Admin"
            permission="menus.admin"
            columns=1
            buttons=[{label="Back",open="main"}]
        "#).unwrap();
        let mut builder = World::builder();
        unsafe { builder.register("bamboo_menus", dir.path(), bamboo_plugin_v1) };
        let mut world = builder.build().unwrap();
        let player = world.join("Ari").unwrap();
        let other = world.join("Sam").unwrap();
        world.take_output(player);
        world.take_output(other);
        assert!(world.command(player, "/menu"));
        world.tick(2);
        let packets = world.take_output(player);
        let [Output::Dialog(main)] = packets.as_slice() else {
            panic!("{packets:?}")
        };
        assert!(main["title"].to_string().contains("Ari"));
        let buttons = main["actions"].as_array().unwrap();
        assert_eq!(buttons.len(), 3);
        assert_eq!(buttons[0]["action"]["command"], "/list");
        assert!(
            world
                .take_output(other)
                .iter()
                .all(|p| !matches!(p, Output::Dialog(_)))
        );
        assert!(world.command(player, buttons[2]["action"]["command"].as_str().unwrap()));
        world.tick(2);
        let packets = world.take_output(player);
        let [Output::Dialog(page)] = packets.as_slice() else {
            panic!("{packets:?}")
        };
        assert_eq!(
            page["actions"][2]["action"]["type"],
            "minecraft:suggest_command"
        );
        assert_eq!(page["actions"][2]["action"]["command"], "/tpa ");
        assert!(world.command(player, "/menu admin"));
        world.tick(2);
        assert!(matches!(
            world.take_output(player).as_slice(),
            [Output::SystemMessage { .. }]
        ));
    }

    fn content(
        world: &mut World,
        player: Player,
    ) -> (i32, i32, Vec<Option<bamboo_plugin_test::Item>>) {
        let packets = world.take_output(player);
        packets
            .iter()
            .rev()
            .find_map(|p| match p {
                Output::MenuContent {
                    container,
                    state,
                    slots,
                    carried: None,
                } => Some((*container, *state, slots.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected chest and empty cursor, received {packets:?}"))
    }

    #[test]
    fn chest_is_read_only_and_private_across_pages_and_islands() {
        let _guard = ONE_WORLD.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let mut builder = World::builder().mode(Mode::ParallelIslands(2));
        unsafe { builder.register("bamboo_menus", dir.path(), bamboo_plugin_v1) };
        let mut world = builder.build().unwrap();
        let a = world.join("Ari").unwrap();
        let b = world.join("Sam").unwrap();
        let inventory = |w: &World| (0..=40).map(|i| w.inventory_slot(a, i)).collect::<Vec<_>>();
        let before = inventory(&world);
        for p in [a, b] {
            assert!(world.command(p, "/menu"));
        }
        world.tick(3);
        let (first, mut state, icons) = content(&mut world, a);
        let (other, other_state, _) = content(&mut world, b);
        assert_ne!(first, other);
        assert_eq!(icons.len(), 63);
        assert_eq!(icons[14].unwrap().name, "minecraft:compass");
        assert!(icons[16].is_none(), "hidden admin slot");
        for (slot, key, input) in [
            (14, 0, ContainerInput::QuickMove),
            (14, 1, ContainerInput::Swap),
            (14, 2, ContainerInput::Clone),
            (14, 1, ContainerInput::Throw),
            (-999, 0, ContainerInput::QuickCraft),
            (14, 1, ContainerInput::QuickCraft),
            (-999, 2, ContainerInput::QuickCraft),
            (14, 0, ContainerInput::PickupAll),
            (14, 2, ContainerInput::Pickup),
            (16, 0, ContainerInput::Pickup),
            (27, 0, ContainerInput::Pickup),
            (-999, 0, ContainerInput::Pickup),
        ] {
            assert!(world.click_slot(a, first, state, slot, key, input));
            world.tick(2);
            let (window, new_state, new_icons) = content(&mut world, a);
            assert_eq!(window, first);
            assert_eq!(new_icons, icons);
            assert_ne!(new_state, state);
            state = new_state;
        }
        assert!(world.click_slot(a, other, other_state, 14, 0, ContainerInput::Pickup));
        // 连点时第二下带的是旧版本号，照样算。 / The second of two quick clicks carries an old state.
        assert!(world.click_slot(a, first, state - 1, 14, 0, ContainerInput::Pickup));
        world.tick(3);
        let (next, state, icons) = content(&mut world, a);
        assert_ne!(next, first);
        assert_eq!(icons[22].unwrap().name, "minecraft:arrow");
        assert!(world.close_menu(a, first));
        assert!(world.click_slot(a, first, state, 10, 0, ContainerInput::Pickup));
        assert!(world.click_slot(a, next, state, 22, 0, ContainerInput::Pickup));
        world.tick(3);
        let (last, state, icons) = content(&mut world, a);
        assert_ne!(last, next);
        assert_eq!(icons[22].unwrap().name, "minecraft:barrier");
        assert!(world.click_slot(a, last, state, 22, 0, ContainerInput::Pickup));
        world.tick(2);
        assert!(world.take_output(a).contains(&Output::CloseScreen(last)));
        assert_eq!(inventory(&world), before);
        assert!(world.take_output(b).is_empty());
        assert!(world.leave(b));
        world.tick(2);
    }

    #[test]
    fn invalid_actions_and_broken_links_are_rejected_without_overwriting_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for action in [
            "open='absent'",
            "command='/help',open='main'",
            "command='no slash'",
            "command='/help',permission='unknown'",
        ] {
            let src =
                format!("[menus.main]\ntitle='Hi'\ncolumns=2\nbuttons=[{{label='Help',{action}}}]");
            fs::write(&path, &src).unwrap();
            assert!(Config::load(dir.path()).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), src);
        }
        let button = "{slot=0,icon='minecraft:stone',label='Back',open='main'}";
        for (rows, buttons) in [
            (7, button.to_owned()),
            (1, format!("{button},{button}")),
            (1, button.replace("slot=0", "slot=9")),
            (1, button.replace("stone", "air")),
            (1, button.replace("slot=0", "slot=0,count=0")),
            (1, button.replace("slot=0", "slot=0,right_command='bad'")),
        ] {
            let src = format!("[menus.main]\ntitle='Test'\nrows={rows}\nbuttons=[{buttons}]");
            fs::write(&path, &src).unwrap();
            assert!(Config::load(dir.path()).is_err(), "{src}");
        }
        // 写错的名字指到行。 / A misspelt name is given with its line.
        let src = "[menus.main]\ntitle='Hi'\ncolumns=2\nbuttons=[\n{label='Help',comand='/help'}]";
        fs::write(&path, src).unwrap();
        let why = Config::load(dir.path()).err().unwrap().to_string();
        assert!(
            why.contains("config.toml:5 ") && why.contains("command"),
            "{why}"
        );
    }

    mod policy {
        use super::*;
        struct Policy(Api);
        impl Plugin for Policy {
            fn on_load(reg: &Registrar) -> Result<Self, Status> {
                reg.event(abi::INVENTORY_CLICK, abi::HIGHEST, false, 0)?;
                Ok(Self(reg.api()))
            }
            fn on_enable(&self) -> Status {
                Status::OK
            }
            fn on_disable(&self) -> Status {
                Status::OK
            }
            fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
                if let EventData::InventoryClick(c) = event.data {
                    assert_eq!(
                        self.0.chest_user(event.player, c.container),
                        Err(Status::NOT_FOUND)
                    );
                    assert_eq!(
                        self.0.finish_chest(event.player, c.container, "/help"),
                        Err(Status::NOT_FOUND)
                    );
                    if c.slot == 0 {
                        event.set_cancelled(true);
                    }
                }
                Ok(())
            }
        }
        export_plugin!(Policy, static_when = test);
    }

    #[test]
    fn later_veto_wins_and_right_click_is_consumed_only_once() {
        let _guard = ONE_WORLD.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("config.toml"),r#"
            [menus.main]
            title="Main"
            rows=6
            buttons=[
              {slot=0, icon="minecraft:diamond", label="Blocked", command="/menu more"},
              {slot=53, icon="minecraft:emerald", count=3, label="Click", close=true, right_command="/menu more"}
            ]
            [menus.more]
            title="More"
            columns=1
            buttons=[{label="Help",command="/help"}]
        "#).unwrap();
        let mut builder = World::builder();
        unsafe {
            builder.register("bamboo_menus", dir.path(), bamboo_plugin_v1);
            builder.register("policy", dir.path(), policy::bamboo_plugin_v1);
        }
        let mut world = builder.build().unwrap();
        let player = world.join("Sam").unwrap();
        assert!(world.command(player, "/menu"));
        world.tick(2);
        let (id, state, slots) = content(&mut world, player);
        assert_eq!(slots.len(), 90);
        assert_eq!(slots[53].unwrap().count, 3);
        assert!(world.click_slot(player, id, state, 0, 0, ContainerInput::Pickup));
        world.tick(2);
        let (after, state, _) = content(&mut world, player);
        assert_eq!(id, after);
        for _ in 0..2 {
            assert!(world.click_slot(player, id, state, 53, 1, ContainerInput::Pickup));
        }
        world.tick(3);
        let output = world.take_output(player);
        assert_eq!(
            output
                .iter()
                .filter(|p| matches!(p, Output::Dialog(_)))
                .count(),
            1,
            "{output:?}"
        );
        assert!(output.contains(&Output::CloseScreen(id)));
        let clicks: Vec<_> = world
            .take_events()
            .into_iter()
            .filter(|event| event.kind == abi::INVENTORY_CLICK)
            .map(|event| event.cancelled)
            .collect();
        assert_eq!(clicks, [true, false]);
    }
}
