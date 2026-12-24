//! 玩家看见和听见的。都从他收到的包推出来，推进过才会变。
//! What players see and hear, derived from the packets they received; ticking changes it.

use crate::{
    BossBar, Menu, Output, Player, Received, Sidebar, Target, World,
    wire::{plain, tag},
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::packet::{dialog::CustomClickAction, play::PlayRequest};
use serde_json::Value;

/// [`World::expect_line`] 最多等这么多刻。 / Ticks [`World::expect_line`] waits at most.
const PATIENCE: usize = 200;

impl World {
    /// 取走收到的系统消息、标题和副标题。要看声音、粒子、Boss 栏这些用 [`Self::received`]。
    /// Drain received system messages, titles and subtitles. [`Self::received`] has sounds,
    /// particles, boss bars and the rest.
    pub fn take_output(&mut self, player: Player) -> Vec<Output> {
        if !self.owns(player) {
            return Vec::new();
        }
        std::mem::take(&mut self.core_mut().connected(player).output)
    }

    /// 取走上次以来收到的全部东西，按先后。先调一次扔掉进服时那一堆，再做要看的动作。
    ///
    /// Drain everything received since the last call, in order. Call it once to discard what
    /// joining produced, then do what is to be observed.
    ///
    /// ```
    /// # use bamboo_plugin_test::{Received, World};
    /// # let mut world = World::builder().build().unwrap();
    /// # let player = world.join("Alice").unwrap();
    /// world.received(player);
    /// world.console("playsound minecraft:entity.pig.ambient master Alice 8 -60 8");
    /// let received = world.received(player);
    /// assert!(received.iter().any(|packet| matches!(
    ///     packet,
    ///     Received::Sound { name, .. } if name == "minecraft:entity.pig.ambient"
    /// )));
    /// ```
    #[track_caller]
    pub fn received(&mut self, player: Player) -> Vec<Received> {
        drop(self.player(player));
        self.core_mut().connected(player).take_received()
    }

    /// 取走聊天栏里新出现的行，写法和玩家看到的一样：`<Alice> hi`。
    /// Take the new lines of the chat box, worded as the player sees them: `<Alice> hi`.
    #[track_caller]
    pub fn lines(&mut self, player: Player) -> Vec<String> {
        drop(self.player(player));
        let mut core = self.core_mut();
        let connected = core.connected(player);
        let new = connected.lines[connected.read..].to_vec();
        connected.read = connected.lines.len();
        new
    }

    /// 还没取走的行里有没有这一段。 / Whether a line not taken yet contains this.
    #[track_caller]
    pub fn heard(&self, player: Player, what: &str) -> bool {
        let connected = self.player(player);
        connected.lines[connected.read..]
            .iter()
            .any(|line| line.contains(what))
    }

    /// 推进到玩家看到含有这一段的一行，返回整行，把它和更早的都算作取走了。最多等 200 刻，
    /// 等不到就让测试失败，列出他实际看到的。
    ///
    /// Tick until the player sees a line containing this, return the line, and take it with all
    /// before it. Waits at most 200 ticks, then fails the test listing what they did see.
    #[track_caller]
    pub fn expect_line(&mut self, player: Player, what: &str) -> String {
        for _ in 0..=PATIENCE {
            {
                drop(self.player(player));
                let mut core = self.core_mut();
                let connected = core.connected(player);
                let mut new = connected.lines[connected.read..].iter();
                if let Some(index) = new.position(|line| line.contains(what)) {
                    let index = connected.read + index;
                    connected.read = index + 1;
                    return connected.lines[index].clone();
                }
            }
            self.tick(1);
        }
        let name = self.name(player);
        let gone = self
            .kicked(player)
            .map(|reason| format!("; {name} was kicked: {reason}"));
        panic!(
            "{name} saw no line with {what:?} within {PATIENCE} ticks, only {:?}{}{}",
            self.lines(player),
            gone.unwrap_or_default(),
            self.trouble()
        );
    }

    /// 开着的菜单，插件开的和箱子都算。 / The open menu, whether a plugin's or a chest.
    #[track_caller]
    pub fn menu(&self, player: Player) -> Option<Menu> {
        self.player(player).screen.menu.clone()
    }

    /// 开着的对话框。 / The open dialog.
    #[track_caller]
    pub fn dialog(&self, player: Player) -> Option<Value> {
        self.player(player).screen.dialog.clone()
    }

    /// 屏幕上的 Boss 栏，从上到下。 / Boss bars on screen, from top to bottom.
    #[track_caller]
    pub fn boss_bars(&self, player: Player) -> Vec<BossBar> {
        self.player(player).screen.bars.clone()
    }

    /// 右侧的任务栏。 / The sidebar.
    #[track_caller]
    pub fn sidebar(&self, player: Player) -> Option<Sidebar> {
        let connected = self.player(player);
        connected.screen.sidebar(&connected.name)
    }

    /// 这名玩家的 Tab 列表里有谁，按字母排。 / Names in this player's player list, sorted.
    #[track_caller]
    pub fn listed(&self, player: Player) -> Vec<String> {
        self.player(player).screen.listed()
    }

    /// `viewer` 的客户端里有没有这个人或实体。太远、被插件藏起来都是没有。
    /// Whether `viewer`'s client has this player or entity. It does not when too far away or
    /// hidden by a plugin.
    #[track_caller]
    pub fn sees(&self, viewer: Player, target: impl Into<Target>) -> bool {
        let id = self.network_id(target.into());
        self.player(viewer).screen.visible.contains(&id)
    }

    /// 点对话框里写着 `label` 的按钮，`inputs` 是先填好的框：键和内容，没写的用缺省值。勾选框填
    /// `true` 或 `false`，滑条填数，单选填选项的 id。
    ///
    /// Click the dialog button labelled `label` after filling in `inputs` by key; those left out
    /// keep their initial value. Checkboxes take `true` or `false`, sliders a number, single
    /// options the id of the choice.
    #[track_caller]
    pub fn click_dialog(&self, player: Player, label: &str, inputs: &[(&str, &str)]) {
        let dialog = self
            .dialog(player)
            .unwrap_or_else(|| panic!("no dialog is open{}", self.trouble()));
        let buttons = buttons(&dialog);
        let Some(button) = buttons
            .iter()
            .find(|button| plain(&button["label"]) == label)
        else {
            let labels: Vec<_> = buttons
                .iter()
                .map(|button| plain(&button["label"]))
                .collect();
            panic!("the dialog has no button {label:?}, only {labels:?}");
        };
        let fields = filled(&dialog, inputs);
        if let Some(request) = reaction(&button["action"], &fields) {
            self.must(player, request);
        }
        // 缺省点了就关。 / By default a click closes it.
        let stays = matches!(dialog["after_action"].as_str(), Some("none"));
        if !stays {
            self.core_mut().connected(player).screen.dialog = None;
        }
    }
}

/// 点下按钮以后客户端发什么；没有动作的只关对话框，什么都不发。
/// What the client sends for a button; one without an action only closes the dialog.
#[track_caller]
fn reaction(action: &Value, fields: &[Field]) -> Option<PlayRequest> {
    let kind = action["type"].as_str()?;
    let text = |key: &str| action[key].as_str().unwrap_or_default().to_owned();
    let command =
        |line: &str| PlayRequest::unsigned_command(line.strip_prefix('/').unwrap_or(line));
    let custom = |payload| {
        PlayRequest::CustomClickAction(CustomClickAction {
            id: text("id"),
            payload,
        })
    };
    Some(match kind.strip_prefix("minecraft:").unwrap_or(kind) {
        "run_command" => command(&text("command")),
        "dynamic/run_command" => {
            let fill = |line: String, field: &Field| {
                line.replace(&format!("$({})", field.key), &field.written)
            };
            command(&fields.iter().fold(text("template"), fill))
        }
        "custom" => custom(action.get("payload").map(tag)),
        "dynamic/custom" => {
            let mut entries = match action.get("additions").map(tag) {
                Some(Tag::Compound(entries)) => entries,
                _ => Vec::new(),
            };
            let filled = |field: &Field| (field.key.clone(), field.value.clone());
            entries.extend(fields.iter().map(filled));
            custom(Some(Tag::Compound(entries)))
        }
        other => panic!("this button does `{other}`, which only the client carries out"),
    })
}

/// 一个填好的框：写进命令模板的样子，和放进自定义数据的样子。
/// A filled-in field: as written into a command template, and as put into custom data.
struct Field {
    key: String,
    written: String,
    value: Tag,
}

/// 各种对话框把按钮放在不同的地方。 / Each kind of dialog keeps its buttons elsewhere.
fn buttons(dialog: &Value) -> Vec<&Value> {
    let listed = dialog["actions"].as_array().into_iter().flatten();
    let single = ["action", "yes", "no", "exit_action"];
    let single = single.iter().filter_map(|key| dialog.get(key));
    listed.chain(single).collect()
}

#[track_caller]
fn filled(dialog: &Value, given: &[(&str, &str)]) -> Vec<Field> {
    let inputs: Vec<_> = dialog["inputs"].as_array().into_iter().flatten().collect();
    let keys: Vec<_> = inputs
        .iter()
        .filter_map(|input| input["key"].as_str())
        .collect();
    for (key, _) in given {
        assert!(
            keys.contains(key),
            "the dialog has no field {key:?}, only {keys:?}"
        );
    }
    inputs
        .iter()
        .filter_map(|input| {
            let key = input["key"].as_str()?;
            let given = given
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| *value);
            let kind = input["type"].as_str().unwrap_or_default();
            let (written, value) = match kind.strip_prefix("minecraft:").unwrap_or(kind) {
                "boolean" => {
                    let initial = input["initial"].as_bool() == Some(true) || input["initial"] == 1;
                    let on = match given {
                        Some("true") => true,
                        Some("false") => false,
                        None => initial,
                        Some(other) => panic!("{key} is a checkbox: true or false, not {other:?}"),
                    };
                    let word = if on { "on_true" } else { "on_false" };
                    let word = input[word].as_str().map(str::to_owned);
                    (word.unwrap_or_else(|| on.to_string()), Tag::Byte(on.into()))
                }
                "number_range" => {
                    let edge = |key: &str| input[key].as_f64().unwrap_or_default();
                    let (start, end) = (edge("start"), edge("end"));
                    let initial = input["initial"].as_f64().unwrap_or((start + end) / 2.0);
                    let number = given.map_or(initial, |text| {
                        text.parse()
                            .unwrap_or_else(|_| panic!("{key} is a number, not {text:?}"))
                    });
                    let within = (start.min(end)..=start.max(end)).contains(&number);
                    assert!(within, "{key} goes from {start} to {end}, not {number}");
                    // `f64` 的写法本来就不带多余的小数点。 / `f64` prints no needless point.
                    (number.to_string(), Tag::Float(number as f32))
                }
                "single_option" => {
                    let options: Vec<_> =
                        input["options"].as_array().into_iter().flatten().collect();
                    let id = |option: &Value| {
                        let id = option.as_str().or_else(|| option["id"].as_str());
                        id.unwrap_or_default().to_owned()
                    };
                    let ids: Vec<_> = options.iter().map(|option| id(option)).collect();
                    let chosen = given.map(str::to_owned).unwrap_or_else(|| {
                        let marked =
                            |o: &&&Value| o["initial"].as_bool() == Some(true) || o["initial"] == 1;
                        let first = options.iter().find(marked).or(options.first());
                        first.map(|option| id(option)).unwrap_or_default()
                    });
                    assert!(
                        ids.contains(&chosen),
                        "{key} is one of {ids:?}, not {chosen:?}"
                    );
                    (chosen.clone(), Tag::String(chosen))
                }
                _ => {
                    let initial = input["initial"].as_str().unwrap_or_default();
                    let text = given.unwrap_or(initial);
                    let most = input["max_length"].as_u64().unwrap_or(32);
                    let long = text.encode_utf16().count() as u64;
                    assert!(long <= most, "{key} takes {most} characters, not {long}");
                    (text.to_owned(), Tag::String(text.to_owned()))
                }
            };
            Some(Field {
                key: key.to_owned(),
                written,
                value,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 游戏还没把自定义点击交给插件，这里只核对发出去的内容。
    /// The game does not hand custom clicks to plugins yet, so only what is sent is checked.
    #[test]
    fn custom_buttons_send_additions_and_every_field() {
        let dialog = json!({
            "inputs": [
                {"type": "minecraft:text", "key": "name"},
                {"type": "minecraft:boolean", "key": "gift", "initial": true},
                {"type": "minecraft:number_range", "key": "count", "start": 1, "end": 4}
            ],
            "action": {"label": {"text": "Send"}, "action": {
                "type": "dynamic/custom", "id": "shop:order", "additions": {"page": 2}
            }}
        });
        let fields = filled(&dialog, &[("name", "Bob")]);
        let sent = reaction(&buttons(&dialog)[0]["action"], &fields).unwrap();
        let PlayRequest::CustomClickAction(click) = sent else {
            panic!("{sent:?}");
        };
        assert_eq!(click.id, "shop:order");
        let payload = mc_bamboo_nbt::json::tag_to_json(&click.payload.unwrap());
        assert_eq!(
            payload,
            json!({"page": 2, "name": "Bob", "gift": 1, "count": 2.5})
        );
        assert!(reaction(&Value::Null, &[]).is_none());
    }
}
