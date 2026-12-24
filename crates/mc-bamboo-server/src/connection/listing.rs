//! 让插件改服务器列表：官方的状态拆平成一段 JSON 给监听器，写回的并进去，再拼回官方的样子。
//!
//! Lets plugins edit the server list: the vanilla status is flattened into one JSON object for
//! listeners; what they write back is merged into it and put together again.

use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use mc_bamboo_plugin::{HookTable, Lease};
use mc_bamboo_protocol::{
    codec::Reader,
    components::text::checked_component,
    frame::{MAX_FRAME_LEN, append_frame, find_frame},
    packet::{handshake::Handshake, status::StatusResponse},
    text::append_string,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// 官方 `ClientboundStatusResponsePacket` 收的文字上限。
/// The text limit of vanilla `ClientboundStatusResponsePacket`.
const MAX_STATUS_CHARS: usize = 32767;

/// 给监听器看的列表，写回的内容也并在这里。 / The listing shown to listeners and merged into.
#[derive(Serialize, Deserialize)]
struct Listing {
    /// `description` 压平以后的文字。 / The plain text of `description`.
    motd: String,
    description: Value,
    online: i32,
    max: i32,
    sample: Vec<Sample>,
    version: String,
    protocol: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    favicon: Option<String>,
    #[serde(flatten)]
    asker: Asker,
}

#[derive(Serialize, Deserialize)]
struct Sample {
    id: String,
    name: String,
}

/// 谁在问。插件只能看，写回来的不算。 / Who is asking. Plugins only read this.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Asker {
    client_protocol: i32,
    host: String,
    address: String,
}

/// 监听器写回的内容。没写的和写成 `null` 的不改。
/// What a listener writes back. A missing or `null` field stays as it was.
#[derive(Deserialize)]
struct Reply {
    motd: Option<String>,
    description: Option<Value>,
    online: Option<i32>,
    max: Option<i32>,
    sample: Option<Vec<Sample>>,
    version: Option<String>,
    protocol: Option<i32>,
    favicon: Option<String>,
}

impl Asker {
    /// `address` 和登录检查里的一样，是客户端的 IP。 / `address` is the IP, as in login checks.
    pub(super) fn new(handshake: &Handshake<'_>, address: &str) -> Self {
        // 模组客户端在域名后面跟 `\0` 和自己的记号，走 SRV 记录的末尾多一个点。
        // Modded clients append `\0` and a marker to the host; an SRV target ends in a dot.
        let host = handshake.server_address.split('\0').next().unwrap_or("");
        Self {
            client_protocol: handshake.protocol_version,
            host: host.strip_suffix('.').unwrap_or(host).to_owned(),
            address: address.to_owned(),
        }
    }
}

impl Listing {
    fn new(status: &Value, asker: Asker) -> Option<Self> {
        let players = &status["players"];
        let number = |value: &Value| Some(i32::try_from(value.as_i64()?).unwrap_or(i32::MAX));
        Some(Self {
            motd: plain_text(&status["description"])?,
            description: status["description"].clone(),
            online: number(&players["online"])?,
            max: number(&players["max"])?,
            sample: match players.get("sample") {
                Some(sample) => Vec::deserialize(sample).ok()?,
                None => Vec::new(),
            },
            version: status["version"]["name"].as_str()?.to_owned(),
            protocol: number(&status["version"]["protocol"])?,
            favicon: status["favicon"].as_str().map(str::to_owned),
            asker,
        })
    }

    /// 并进一份回复，`shown` 是监听器看到的那一份。有一项不合格就整份不收。
    /// Merge a reply to the listing `shown`. One bad field refuses the whole reply.
    fn merge(&mut self, shown: &Self, reply: Reply) -> Option<()> {
        // 两种写法指的是同一行字。读出来整份写回的监听器两样都会带上，所以看它改了哪一样。
        // Two ways to write the same line. A listener that writes back all it read sends both,
        // so the one it changed counts.
        let description = match (reply.description, reply.motd) {
            (None, None) => None,
            (Some(component), _) if component != shown.description => Some(component),
            (_, Some(motd)) if motd != shown.motd => Some(json!({ "text": motd })),
            _ => Some(shown.description.clone()),
        };
        if let Some(description) = description {
            self.motd = plain_text(&description)?;
            self.description = description;
        }
        for (field, value) in [(&mut self.online, reply.online), (&mut self.max, reply.max)] {
            if let Some(value) = value {
                *field = u32::try_from(value).ok()?.cast_signed();
            }
        }
        if let Some(mut sample) = reply.sample {
            for player in &mut sample {
                player.id = uuid::Uuid::parse_str(&player.id).ok()?.to_string();
            }
            self.sample = sample;
        }
        if let Some(version) = reply.version {
            self.version = version;
        }
        if let Some(protocol) = reply.protocol {
            self.protocol = protocol;
        }
        if let Some(icon) = reply.favicon {
            self.favicon = match icon.as_str() {
                "" => None,
                text if Some(text) == shown.favicon.as_deref() || is_icon(text) => Some(icon),
                _ => return None,
            };
        }
        Some(())
    }

    /// 写回官方的状态。客户端收不下那么长时返回空。
    /// Put the listing back into a vanilla status; `None` when it is too long for the client.
    fn render(self, mut status: Value) -> Option<String> {
        status["description"] = self.description;
        status["version"] = json!({ "name": self.version, "protocol": self.protocol });
        status["players"] = json!({ "max": self.max, "online": self.online });
        if !self.sample.is_empty() {
            status["players"]["sample"] = serde_json::to_value(self.sample).ok()?;
        }
        if let Some(icon) = self.favicon {
            status["favicon"] = icon.into();
        } else if let Some(status) = status.as_object_mut() {
            status.remove("favicon");
        }
        let json = status.to_string();
        (json.encode_utf16().count() <= MAX_STATUS_CHARS).then_some(json)
    }
}

/// 组件的纯文字；不是官方认得的组件时返回空。
/// The plain text of a component, or `None` when vanilla would not accept it.
fn plain_text(component: &Value) -> Option<String> {
    let tag = mc_bamboo_loot::json_to_tag(component);
    checked_component(&tag)?;
    let mut text = String::new();
    append_string(&tag, &mut text);
    Some(text)
}

/// 和 `server-icon.png` 一样的要求：64×64 的 PNG。 / The same demands as `server-icon.png`.
fn is_icon(text: &str) -> bool {
    text.strip_prefix("data:image/png;base64,")
        .and_then(|data| STANDARD.decode(data).ok())
        .and_then(|bytes| crate::server::png_size(&bytes))
        == Some((64, 64))
}

/// 依次问过监听器以后的列表。没有改动时还是原来那一帧，取消时返回空。
/// The listing after every listener. The same frame when unchanged and `None` when cancelled.
pub(super) fn edit(
    frame: Arc<[u8]>,
    asker: Asker,
    hooks: &HookTable,
    lease: &Lease,
) -> Option<Arc<[u8]>> {
    let decode = || {
        let bounds = find_frame(&frame, MAX_FRAME_LEN).ok()??;
        let mut reader = Reader::new(&frame[bounds.header_len..]);
        reader.varint().ok()?;
        let status = serde_json::from_str(reader.string(MAX_STATUS_CHARS).ok()?).ok()?;
        let listing = serde_json::to_string(&Listing::new(&status, asker)?).ok()?;
        Some((status, listing))
    };
    let Some((status, original)) = decode() else {
        return Some(frame);
    };
    let accept = |shown: &str, written: &str, reply: &str| {
        let reply = serde_json::from_str(reply).ok()?;
        let mut listing: Listing = serde_json::from_str(written).ok()?;
        listing.merge(&serde_json::from_str(shown).ok()?, reply)?;
        let text = serde_json::to_string(&listing).ok()?;
        listing.render(status.clone())?;
        Some(text)
    };
    let edited = hooks.server_list(original.clone(), &accept, lease)?;
    if edited == original {
        return Some(frame);
    }
    let encode = || {
        let json = serde_json::from_str::<Listing>(&edited)
            .ok()?
            .render(status)?;
        let mut output = Vec::new();
        append_frame(&mut output, &StatusResponse { json: &json }).ok()?;
        Some(output.into())
    };
    Some(encode().unwrap_or(frame))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 64×64 的黑白 PNG。 / A 64x64 monochrome PNG.
    const ICON: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEAAAABAAQAAAACCEkxzAAAAD0lEQVR4nGNgGAWjgHwAAAJAAAFZNqEDAAAAAElFTkSuQmCC";
    const PLAYER: &str = "00000000-0000-0000-0000-000000000001";

    fn status() -> Value {
        json!({
            "version": { "name": "Bamboo 26.3", "protocol": 777 },
            "players": { "max": 20, "online": 3, "sample": [{ "id": PLAYER, "name": "Alex" }] },
            "description": { "text": "Hello" },
            "enforcesSecureChat": true,
        })
    }

    fn shown() -> Listing {
        let handshake = Handshake {
            protocol_version: 770,
            server_address: "play.example.net.\0FML3\0",
            server_port: 25565,
            intent: mc_bamboo_protocol::packet::handshake::Intent::Status,
        };
        Listing::new(&status(), Asker::new(&handshake, "192.0.2.7")).unwrap()
    }

    /// 一个监听器写回 `reply` 之后客户端收到的状态。
    /// The status a client receives after one listener wrote `reply`.
    fn answered(shown: &Listing, reply: &Value) -> Option<Value> {
        let copy = |listing: &Listing| serde_json::to_string(listing).unwrap();
        let mut listing: Listing = serde_json::from_str(&copy(shown)).unwrap();
        listing.merge(shown, serde_json::from_value(reply.clone()).ok()?)?;
        Some(serde_json::from_str(&listing.render(status())?).unwrap())
    }

    /// 把 `changes` 里的几项换进官方状态。 / The vanilla status with `changes` put in.
    fn changed(changes: &[(&str, Value)]) -> Value {
        let mut expected = status();
        for (pointer, value) in changes {
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            expected.pointer_mut(parent).unwrap()[key] = value.clone();
        }
        expected
    }

    #[test]
    fn listeners_see_the_whole_listing_and_who_asks() {
        assert_eq!(
            serde_json::to_value(shown()).unwrap(),
            json!({
                "motd": "Hello",
                "description": { "text": "Hello" },
                "online": 3,
                "max": 20,
                "sample": [{ "id": PLAYER, "name": "Alex" }],
                "version": "Bamboo 26.3",
                "protocol": 777,
                "client_protocol": 770,
                "host": "play.example.net",
                "address": "192.0.2.7",
            })
        );
    }

    #[test]
    fn fields_left_out_stay_and_the_rest_reaches_the_client() {
        let gold = json!({ "text": "Gold", "color": "gold", "extra": [" rush"] });
        for (reply, changes) in [
            (json!({}), vec![]),
            (
                json!({ "motd": null, "favicon": null, "max": null }),
                vec![],
            ),
            (json!({ "max": 0 }), vec![("/players/max", json!(0))]),
            (
                json!({ "motd": "Hi" }),
                vec![("/description", json!({ "text": "Hi" }))],
            ),
            (
                json!({ "description": gold }),
                vec![("/description", gold.clone())],
            ),
            (
                json!({ "description": "Plain" }),
                vec![("/description", json!("Plain"))],
            ),
            // 整份读出来只改一行的监听器两种写法都带着，改了的那个算数。
            // A listener that reads everything and changes one line sends both forms.
            (
                json!({ "motd": "Hello", "description": gold }),
                vec![("/description", gold.clone())],
            ),
            (
                json!({ "motd": "Hi", "description": { "text": "Hello" } }),
                vec![("/description", json!({ "text": "Hi" }))],
            ),
            (
                json!({ "motd": "Hi", "description": gold }),
                vec![("/description", gold.clone())],
            ),
            (
                json!({ "version": "Closed", "protocol": -1 }),
                vec![("/version", json!({ "name": "Closed", "protocol": -1 }))],
            ),
            (json!({ "favicon": ICON }), vec![("/favicon", json!(ICON))]),
            (
                json!({ "sample": [{ "id": "00000000000000000000000000000002", "name": "Line" }] }),
                vec![(
                    "/players/sample",
                    json!([{ "id": "00000000-0000-0000-0000-000000000002", "name": "Line" }]),
                )],
            ),
            // 谁在问是只读的，不认得的名字也不理会。
            // Who asks is read-only and unknown names are ignored.
            (
                json!({ "host": "x", "address": "x", "client_protocol": 1, "color": 5 }),
                vec![],
            ),
        ] {
            assert_eq!(
                answered(&shown(), &reply),
                Some(changed(&changes)),
                "{reply}"
            );
        }
        let hidden = answered(&shown(), &json!({ "sample": [] })).unwrap();
        assert_eq!(hidden["players"], json!({ "max": 20, "online": 3 }));
    }

    #[test]
    fn one_bad_field_refuses_the_whole_reply() {
        let long = "x".repeat(MAX_STATUS_CHARS);
        for reply in [
            json!([]),
            json!({ "motd": 5 }),
            json!({ "motd": long }),
            json!({ "online": -1 }),
            json!({ "online": 2_147_483_648_i64 }),
            json!({ "max": -1 }),
            json!({ "max": "20" }),
            json!({ "protocol": 1.5 }),
            json!({ "version": { "name": "x" } }),
            json!({ "description": 5 }),
            json!({ "description": { "color": "gold" } }),
            json!({ "description": { "text": "x", "color": "goldish" } }),
            json!({ "sample": [{ "name": "No id" }] }),
            json!({ "sample": [{ "id": "Alex", "name": "Alex" }] }),
            json!({ "favicon": "https://example.net/icon.png" }),
            json!({ "favicon": "data:image/png;base64,AAAA" }),
        ] {
            assert_eq!(answered(&shown(), &reply), None, "{reply}");
        }
    }

    /// 上一个监听器写了彩色组件，后面的旧插件只认识三项，写回来时不能把颜色抹掉。
    /// A coloured component from one listener survives an older plugin that knows three fields.
    #[test]
    fn a_later_listener_keeps_the_component_it_did_not_touch() {
        let gold = json!({ "text": "Gold", "color": "gold", "extra": [" rush"] });
        let mut after = shown();
        let reply = json!({ "description": gold, "favicon": ICON });
        after
            .merge(&shown(), serde_json::from_value(reply).unwrap())
            .unwrap();
        assert_eq!(after.motd, "Gold rush");
        let old = json!({ "motd": "Gold rush", "online": 9, "sample": [] });
        let status = answered(&after, &old).unwrap();
        assert_eq!(status["description"], gold);
        assert_eq!(status["favicon"], ICON);
        assert_eq!(status["players"], json!({ "max": 20, "online": 9 }));
        let bare = answered(&after, &json!({ "motd": "Bare", "favicon": "" })).unwrap();
        assert_eq!(bare["description"], json!({ "text": "Bare" }));
        assert_eq!(bare.get("favicon"), None);
    }
}
