//! Configuration 状态：进入世界之前同步注册表和标签。

use mc_bamboo_data::{
    KnownPack, SyncedRegistry, TagGroup,
    packets::configuration::{clientbound, serverbound},
};

use super::{ClientboundPacket, play::ClientInformation};
use crate::{
    codec::{DecodeError, Reader, write_bool, write_i64, write_string, write_uuid, write_varint},
    text::Component,
};

/// 官方允许客户端声明的内容包数量上限。
const MAX_KNOWN_PACKS: usize = 64;
const MAX_STRING_CHARS: usize = 32767;

/// 客户端在 Configuration 状态发送的数据包。
///
/// 这里只解码服务端关心的包。其他合法的包归入 `Other`，由调用方忽略。
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigurationRequest<'a> {
    /// 未请求的 Cookie 回应。 / Unsolicited cookie response.
    CookieResponse,
    /// 客户端确认了哪些内容包，内容是 (命名空间, ID, 版本)。
    SelectKnownPacks(Vec<(&'a str, &'a str, &'a str)>),
    /// 客户端的设置，进入 Play 状态后要用。
    ClientInformation(ClientInformation),
    /// 客户端已经收到全部配置，准备进入 Play 状态。
    FinishConfiguration,
    /// `ServerboundResourcePackPacket`：客户端对一个资源包推送的回应。
    ///
    /// `ServerboundResourcePackPacket`: the client's answer to a resource pack push.
    ResourcePack {
        id: uuid::Uuid,
        action: ResourcePackAction,
    },
    /// `ServerboundKeepAlivePacket`（配置阶段）：心跳回应。
    ///
    /// `ServerboundKeepAlivePacket` (configuration): a keep-alive answer.
    KeepAlive(i64),
    /// `ServerboundAcceptCodeOfConductPacket`：玩家同意了服务器行为准则，没有内容。
    ///
    /// `ServerboundAcceptCodeOfConductPacket`: the player accepted the server code of
    /// conduct; it has no body.
    AcceptCodeOfConduct,
    /// 客户端在 `minecraft:brand` 上报的品牌。 / The brand the client reports on `minecraft:brand`.
    Brand(&'a str),
    Other(i32),
    /// 对话框发来的自定义点击动作。 Custom dialog click action.
    CustomClickAction(crate::packet::dialog::CustomClickAction),
}

/// `ServerboundResourcePackPacket.Action`，按枚举序号编码。
///
/// `ServerboundResourcePackPacket.Action`, encoded by ordinal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourcePackAction {
    SuccessfullyLoaded,
    Declined,
    FailedDownload,
    Accepted,
    Downloaded,
    InvalidUrl,
    FailedReload,
    Discarded,
}

impl ResourcePackAction {
    const ALL: [Self; 8] = [
        Self::SuccessfullyLoaded,
        Self::Declined,
        Self::FailedDownload,
        Self::Accepted,
        Self::Downloaded,
        Self::InvalidUrl,
        Self::FailedReload,
        Self::Discarded,
    ];

    /// 按序号读，越界是非法包。
    ///
    /// Read by ordinal; out of range is a malformed packet.
    pub fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let ordinal = reader.varint()?;
        usize::try_from(ordinal)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
            .ok_or(DecodeError::InvalidEnum(ordinal))
    }

    /// 官方 `Action.isTerminal`：除了 `ACCEPTED` 和 `DOWNLOADED` 都是最终结果。
    ///
    /// Vanilla `Action.isTerminal`: everything but `ACCEPTED` and `DOWNLOADED` is final.
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Accepted | Self::Downloaded)
    }
}

impl<'a> ConfigurationRequest<'a> {
    /// 解码一帧的负载，负载以数据包 ID 开头。
    pub fn decode(payload: &'a [u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(payload);
        match reader.varint()? {
            serverbound::COOKIE_RESPONSE => {
                super::read_cookie_response(&mut reader)?;
                reader.finish()?;
                Ok(Self::CookieResponse)
            }
            serverbound::SELECT_KNOWN_PACKS => {
                let count = reader.count(MAX_KNOWN_PACKS)?;
                let mut packs = Vec::with_capacity(count);
                for _ in 0..count {
                    packs.push((
                        reader.string(MAX_STRING_CHARS)?,
                        reader.string(MAX_STRING_CHARS)?,
                        reader.string(MAX_STRING_CHARS)?,
                    ));
                }
                reader.finish()?;
                Ok(Self::SelectKnownPacks(packs))
            }
            serverbound::CLIENT_INFORMATION => {
                let information = ClientInformation::read(&mut reader)?;
                reader.finish()?;
                Ok(Self::ClientInformation(information))
            }
            serverbound::FINISH_CONFIGURATION => {
                reader.finish()?;
                Ok(Self::FinishConfiguration)
            }
            serverbound::RESOURCE_PACK => {
                let id = reader.uuid()?;
                let action = ResourcePackAction::read(&mut reader)?;
                reader.finish()?;
                Ok(Self::ResourcePack { id, action })
            }
            serverbound::KEEP_ALIVE => {
                let id = reader.i64()?;
                reader.finish()?;
                Ok(Self::KeepAlive(id))
            }
            serverbound::CUSTOM_CLICK_ACTION => {
                let action = super::dialog::CustomClickAction::read(&mut reader)?;
                reader.finish()?;
                Ok(Self::CustomClickAction(action))
            }
            serverbound::ACCEPT_CODE_OF_CONDUCT => {
                reader.finish()?;
                Ok(Self::AcceptCodeOfConduct)
            }
            // 读不出来的品牌照旧不管，不为它断开。 / An unreadable brand is ignored as before.
            serverbound::CUSTOM_PAYLOAD => {
                let other = Self::Other(serverbound::CUSTOM_PAYLOAD);
                if !matches!(
                    reader.string(MAX_STRING_CHARS),
                    Ok("minecraft:brand" | "brand")
                ) {
                    return Ok(other);
                }
                Ok(match reader.string(MAX_STRING_CHARS) {
                    Ok(brand) if reader.finish().is_ok() => Self::Brand(brand),
                    _ => other,
                })
            }
            other => Ok(Self::Other(other)),
        }
    }
}

/// `ClientboundServerLinksPacket` 的一项：已知链接类型（`ServerLinks.KnownLinkType` 的 ID）
/// 和链接文本。
///
/// One entry of `ClientboundServerLinksPacket`: a known link type (the
/// `ServerLinks.KnownLinkType` id) and the link text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerLink<'a> {
    pub known_type: i32,
    pub url: &'a str,
}

/// `ClientboundServerLinksPacket`：暂停菜单里的「服务器链接」。
///
/// `ClientboundServerLinksPacket`: the "server links" of the pause menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerLinks<'a> {
    pub links: &'a [ServerLink<'a>],
}

impl ClientboundPacket for ServerLinks<'_> {
    const ID: i32 = clientbound::SERVER_LINKS;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.links.len() as i32);
        for link in self.links {
            // `ByteBufCodecs.either`：先写是不是左边（已知类型）。
            // `ByteBufCodecs.either`: whether it is the left side (a known type) first.
            write_bool(out, true);
            write_varint(out, link.known_type);
            write_string(out, link.url);
        }
    }
}

/// `ClientboundResourcePackPushPacket`（配置阶段）：要客户端下载并启用一个资源包。
///
/// `ClientboundResourcePackPushPacket` (configuration): ask the client to download and
/// apply a resource pack.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResourcePackPush<'a> {
    pub id: uuid::Uuid,
    pub url: &'a str,
    pub hash: &'a str,
    pub required: bool,
    pub prompt: Option<&'a Component>,
}

impl ClientboundPacket for ResourcePackPush<'_> {
    const ID: i32 = clientbound::RESOURCE_PACK_PUSH;

    fn write_body(&self, out: &mut Vec<u8>) {
        self.write(out);
    }
}

impl ResourcePackPush<'_> {
    /// 配置和游戏两个阶段的包体一样。 / The body is the same in configuration and play.
    pub(super) fn write(&self, out: &mut Vec<u8>) {
        write_uuid(out, self.id);
        write_string(out, self.url);
        write_string(out, self.hash);
        write_bool(out, self.required);
        write_bool(out, self.prompt.is_some());
        if let Some(prompt) = self.prompt {
            prompt.write(out);
        }
    }
}

/// `ClientboundCodeOfConductPacket`：要玩家先看并同意的服务器行为准则（`STRING_UTF8`，
/// 最多 32767 个 UTF-16 码元，见 [`CodeOfConduct::MAX_CHARS`]）。
///
/// `ClientboundCodeOfConductPacket`: the server code of conduct the player has to read and
/// accept first (`STRING_UTF8`, at most 32767 UTF-16 units, see [`CodeOfConduct::MAX_CHARS`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeOfConduct<'a> {
    pub text: &'a str,
}

impl CodeOfConduct<'_> {
    /// `ByteBufCodecs.STRING_UTF8` 的上限：超过的官方编码时就失败。
    ///
    /// The limit of `ByteBufCodecs.STRING_UTF8`; vanilla fails to encode anything longer.
    pub const MAX_CHARS: usize = MAX_STRING_CHARS;
}

impl ClientboundPacket for CodeOfConduct<'_> {
    const ID: i32 = clientbound::CODE_OF_CONDUCT;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_string(out, self.text);
    }
}

/// 自定义数据通道，这里用来告诉客户端服务端的名字。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Brand<'a> {
    pub name: &'a str,
}

impl ClientboundPacket for Brand<'_> {
    const ID: i32 = clientbound::CUSTOM_PAYLOAD;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_string(out, "minecraft:brand");
        write_string(out, self.name);
    }
}

/// 告诉客户端启用了哪些功能开关。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateEnabledFeatures<'a> {
    pub features: &'a [&'a str],
}

impl ClientboundPacket for UpdateEnabledFeatures<'_> {
    const ID: i32 = clientbound::UPDATE_ENABLED_FEATURES;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.features.len() as i32);
        for feature in self.features {
            write_string(out, feature);
        }
    }
}

/// 询问客户端认识哪些内容包。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectKnownPacks<'a> {
    pub packs: &'a [KnownPack],
}

impl ClientboundPacket for SelectKnownPacks<'_> {
    const ID: i32 = clientbound::SELECT_KNOWN_PACKS;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.packs.len() as i32);
        for pack in self.packs {
            write_string(out, pack.namespace);
            write_string(out, pack.id);
            write_string(out, pack.version);
        }
    }
}

/// 同步一个注册表。
///
/// 双方都认识官方内容包时，客户端可以从本地读取内容，这里只需要发送条目名和顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistryData<'a> {
    pub registry: &'a SyncedRegistry,
}

impl ClientboundPacket for RegistryData<'_> {
    const ID: i32 = clientbound::REGISTRY_DATA;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_string(out, self.registry.name);
        write_varint(out, self.registry.entries.len() as i32);
        for entry in self.registry.entries {
            write_string(out, entry);
            // 不附带内容。
            write_bool(out, false);
        }
    }
}

/// 同步所有标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateTags<'a> {
    pub groups: &'a [TagGroup],
}

impl ClientboundPacket for UpdateTags<'_> {
    const ID: i32 = clientbound::UPDATE_TAGS;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.groups.len() as i32);
        for group in self.groups {
            write_string(out, group.registry);
            write_varint(out, group.tags.len() as i32);
            for tag in group.tags {
                write_string(out, tag.name);
                write_varint(out, tag.ids.len() as i32);
                for &id in tag.ids {
                    write_varint(out, id);
                }
            }
        }
    }
}

/// 配置完成，通知客户端进入 Play 状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FinishConfiguration;

impl ClientboundPacket for FinishConfiguration {
    const ID: i32 = clientbound::FINISH_CONFIGURATION;

    fn write_body(&self, _out: &mut Vec<u8>) {}
}

/// `ClientboundKeepAlivePacket`（配置阶段）：等资源包时保持连接。
///
/// `ClientboundKeepAlivePacket` (configuration): keeps the connection alive while the
/// resource pack loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigurationKeepAlive {
    pub id: i64,
}

impl ClientboundPacket for ConfigurationKeepAlive {
    const ID: i32 = clientbound::KEEP_ALIVE;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_i64(out, self.id);
    }
}

/// 在 Configuration 状态断开连接。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConfigurationDisconnect<'a> {
    pub reason: &'a Component,
}

impl ClientboundPacket for ConfigurationDisconnect<'_> {
    const ID: i32 = clientbound::DISCONNECT;

    fn write_body(&self, out: &mut Vec<u8>) {
        self.reason.write(out);
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::Tag;

    use super::*;
    use crate::{
        frame::{MAX_FRAME_LEN, find_frame},
        packet::{
            play::{ChatVisibility, HumanoidArm, ParticleStatus},
            test_util::{body, hex},
        },
    };

    #[test]
    fn the_brand_is_read_and_everything_else_on_the_channel_is_ignored() {
        let payload = |channel: &str, data: &[u8]| {
            let mut out = vec![serverbound::CUSTOM_PAYLOAD as u8];
            write_string(&mut out, channel);
            out.extend_from_slice(data);
            out
        };
        let other = Ok(ConfigurationRequest::Other(serverbound::CUSTOM_PAYLOAD));
        let brand = payload("minecraft:brand", b"\x06fabric");
        assert_eq!(
            ConfigurationRequest::decode(&brand),
            Ok(ConfigurationRequest::Brand("fabric"))
        );
        // 坏的、别的通道，和以前一样不断开。 / Broken or other channels are ignored as before.
        for wire in [
            payload("minecraft:brand", b"\x06fab"),
            payload("minecraft:brand", b"\x01ab"),
            payload("c:version", b"\x00"),
            vec![serverbound::CUSTOM_PAYLOAD as u8],
        ] {
            assert_eq!(ConfigurationRequest::decode(&wire), other);
        }
    }

    #[test]
    fn decodes_known_packs() {
        let mut payload = vec![serverbound::SELECT_KNOWN_PACKS as u8];
        write_varint(&mut payload, 1);
        write_string(&mut payload, "minecraft");
        write_string(&mut payload, "core");
        write_string(&mut payload, "26.3");

        assert_eq!(
            ConfigurationRequest::decode(&payload),
            Ok(ConfigurationRequest::SelectKnownPacks(vec![(
                "minecraft",
                "core",
                "26.3"
            )]))
        );
    }

    #[test]
    fn rejects_too_many_known_packs() {
        let mut payload = vec![serverbound::SELECT_KNOWN_PACKS as u8];
        write_varint(&mut payload, MAX_KNOWN_PACKS as i32 + 1);

        assert_eq!(
            ConfigurationRequest::decode(&payload),
            Err(DecodeError::InvalidCount(MAX_KNOWN_PACKS as i32 + 1))
        );
    }

    #[test]
    fn decodes_client_information() {
        let frame = hex("0f 00 05 7a 68 5f 63 6e 0c 00 01 7f 01 00 01 00");
        let bounds = find_frame(&frame, MAX_FRAME_LEN).unwrap().unwrap();
        assert_eq!(frame.len(), bounds.header_len + bounds.payload_len);

        assert_eq!(
            ConfigurationRequest::decode(&frame[bounds.header_len..]),
            Ok(ConfigurationRequest::ClientInformation(ClientInformation {
                language: "zh_cn".to_owned(),
                view_distance: 12,
                chat_visibility: ChatVisibility::Full,
                chat_colors: true,
                model_customisation: 0x7f,
                main_hand: HumanoidArm::Right,
                text_filtering_enabled: false,
                allows_listing: true,
                particle_status: ParticleStatus::All,
            }))
        );
    }

    #[test]
    fn rejects_trailing_bytes_after_client_information() {
        let payload = hex("00 05 7a 68 5f 63 6e 0c 00 01 7f 01 00 01 00 ff");
        assert_eq!(
            ConfigurationRequest::decode(&payload),
            Err(DecodeError::TrailingBytes(1))
        );
    }

    #[test]
    fn leaves_unhandled_packets_to_the_caller() {
        let payload = [serverbound::PONG as u8, 1, 2, 3];
        assert_eq!(
            ConfigurationRequest::decode(&payload),
            Ok(ConfigurationRequest::Other(serverbound::PONG))
        );
    }

    /// 行为准则：下行一个 UTF-8 字符串；同意包没有包体，多出的字节是非法包。
    ///
    /// Code of conduct: one UTF-8 string down; the accept packet has no body and extra bytes
    /// are malformed.
    #[test]
    fn code_of_conduct_text_and_acceptance_match_the_codecs() {
        assert_eq!(
            body(&CodeOfConduct { text: "Be nice" }),
            [7, b'B', b'e', b' ', b'n', b'i', b'c', b'e']
        );
        assert_eq!(CodeOfConduct::ID, 20);
        assert_eq!(
            ConfigurationRequest::decode(&[serverbound::ACCEPT_CODE_OF_CONDUCT as u8]),
            Ok(ConfigurationRequest::AcceptCodeOfConduct)
        );
        assert!(
            ConfigurationRequest::decode(&[serverbound::ACCEPT_CODE_OF_CONDUCT as u8, 0]).is_err()
        );
    }

    #[test]
    fn disconnect_reason_is_a_component() {
        let reason = Component::text("hi");
        assert_eq!(
            body(&ConfigurationDisconnect { reason: &reason }),
            [8, 0, 2, b'h', b'i']
        );
    }

    #[test]
    fn decodes_resource_pack_answers_and_keep_alives() {
        let id = uuid::Uuid::from_u128(0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10);
        let mut payload = vec![serverbound::RESOURCE_PACK as u8];
        payload.extend_from_slice(id.as_bytes());
        write_varint(&mut payload, 1);
        assert_eq!(
            ConfigurationRequest::decode(&payload),
            Ok(ConfigurationRequest::ResourcePack {
                id,
                action: ResourcePackAction::Declined,
            })
        );
        // 序号越界是非法包。
        // An out-of-range ordinal is a malformed packet.
        let last = payload.len() - 1;
        payload[last] = 8;
        assert_eq!(
            ConfigurationRequest::decode(&payload),
            Err(DecodeError::InvalidEnum(8))
        );

        let mut payload = vec![serverbound::KEEP_ALIVE as u8];
        payload.extend_from_slice(&7_i64.to_be_bytes());
        assert_eq!(
            ConfigurationRequest::decode(&payload),
            Ok(ConfigurationRequest::KeepAlive(7))
        );
        assert!(!ResourcePackAction::Accepted.is_terminal());
        assert!(!ResourcePackAction::Downloaded.is_terminal());
        assert!(ResourcePackAction::FailedDownload.is_terminal());
    }

    /// 行为准则：下行是一个 `STRING_UTF8`，上行的同意包没有内容，多一个字节就是非法包。
    ///
    /// Code of conduct: the clientbound packet is one `STRING_UTF8`; the accept packet has
    /// no body and one more byte makes it malformed.
    #[test]
    fn code_of_conduct_packets_match_the_stream_codecs() {
        assert_eq!(
            CodeOfConduct::ID,
            mc_bamboo_data::packets::configuration::clientbound::CODE_OF_CONDUCT
        );
        assert_eq!(body(&CodeOfConduct { text: "Be nice" }), b"\x07Be nice");
        let mut payload = Vec::new();
        write_varint(&mut payload, serverbound::ACCEPT_CODE_OF_CONDUCT);
        assert_eq!(
            ConfigurationRequest::decode(&payload),
            Ok(ConfigurationRequest::AcceptCodeOfConduct)
        );
        payload.push(0);
        assert!(ConfigurationRequest::decode(&payload).is_err());
    }

    #[test]
    fn resource_pack_push_and_server_links_match_the_stream_codecs() {
        let id = uuid::Uuid::from_u128(1);
        let prompt = Component::text("p");
        let mut expected = vec![0; 15];
        expected.push(1);
        expected.extend_from_slice(&[1, b'u', 1, b'h', 1, 1, 8, 0, 1, b'p']);
        assert_eq!(
            body(&ResourcePackPush {
                id,
                url: "u",
                hash: "h",
                required: true,
                prompt: Some(&prompt),
            }),
            expected
        );
        assert_eq!(
            body(&ServerLinks {
                links: &[ServerLink {
                    known_type: 0,
                    url: "x"
                }],
            }),
            [1, 1, 0, 1, b'x']
        );
        assert_eq!(
            body(&ConfigurationKeepAlive { id: 2 }),
            [0, 0, 0, 0, 0, 0, 0, 2]
        );
    }

    #[test]
    fn registry_entries_carry_no_data() {
        let registry = SyncedRegistry {
            name: "a:b",
            entries: &["c:d"],
        };
        let mut body = Vec::new();
        RegistryData {
            registry: &registry,
        }
        .write_body(&mut body);

        assert_eq!(body, [3, b'a', b':', b'b', 1, 3, b'c', b':', b'd', 0]);
    }

    #[test]
    fn tags_list_their_entry_ids() {
        let groups = [TagGroup {
            registry: "a:b",
            tags: &[Tag {
                name: "c:d",
                ids: &[1, 300],
            }],
        }];
        let mut body = Vec::new();
        UpdateTags { groups: &groups }.write_body(&mut body);

        assert_eq!(
            body,
            [
                1, 3, b'a', b':', b'b', 1, 3, b'c', b':', b'd', 2, 1, 0xac, 0x02
            ]
        );
    }
}
