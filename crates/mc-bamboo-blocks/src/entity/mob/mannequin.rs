//! 人偶的外观和姿态。 / Mannequin appearance and pose.

use crate::archive::tag::{self, Error, Result, put};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::{archive, value::ResolvableProfile},
    packet::play::Pose,
    text::Component,
};

const LAYERS: [&str; 7] = [
    "cape",
    "jacket",
    "left_sleeve",
    "right_sleeve",
    "left_pants_leg",
    "right_pants_leg",
    "hat",
];

/// 人偶专有的同步数据。 / Synchronized mannequin state.
#[derive(Debug, Clone, PartialEq)]
pub struct Mannequin {
    /// 玩家外观档案。 / Player appearance profile.
    pub profile: ResolvableProfile,
    /// 可见模型层的位掩码。 / Visible model-part mask.
    pub layers: u8,
    /// 是否惯用左手。 / Whether the main arm is left.
    pub left_hand: bool,
    /// 当前姿态。 / Current pose.
    pub pose: Pose,
    /// 禁止主动运动。 / Disable voluntary movement.
    pub immovable: bool,
    /// 名牌第二行，隐藏时为空。 / Nameplate subtitle, absent when hidden.
    pub description: Option<Component>,
}

impl Default for Mannequin {
    fn default() -> Self {
        Self {
            profile: ResolvableProfile::empty(),
            layers: 127,
            left_hand: false,
            pose: Pose::Standing,
            immovable: false,
            description: Some(Self::label().clone()),
        }
    }
}

impl Mannequin {
    /// 缺省的名牌第二行。 / Default second line of the nameplate.
    pub fn label() -> &'static Component {
        static LABEL: std::sync::LazyLock<Component> = std::sync::LazyLock::new(|| {
            Component::translate("entity.minecraft.mannequin.label", [])
        });
        &LABEL
    }

    pub(super) fn read(nbt: &Tag) -> Self {
        let layers = match tag::field(nbt, "hidden_layers") {
            Some(Tag::List(hidden)) => hidden.iter().fold(127, |mask, v| {
                if let Tag::String(name) = v
                    && let Some(i) = LAYERS.iter().position(|s| s == name)
                {
                    mask & !(1 << i)
                } else {
                    mask
                }
            }),
            _ => 127,
        };
        let pose = match tag::string_or(nbt, "pose") {
            Some("crouching") => Pose::Crouching,
            Some("fall_flying") => Pose::FallFlying,
            Some("swimming") => Pose::Swimming,
            Some("sleeping") => Pose::Sleeping,
            _ => Pose::Standing,
        };
        Self {
            profile: tag::field(nbt, "profile")
                .and_then(|t| archive::decode_profile_tag(t).ok())
                .unwrap_or_else(ResolvableProfile::empty),
            layers,
            pose,
            left_hand: tag::string_or(nbt, "main_hand") == Some("left"),
            immovable: tag::bool_or(nbt, "immovable", false),
            description: (!tag::bool_or(nbt, "hide_description", false)).then(|| {
                tag::field(nbt, "description")
                    .and_then(|t| archive::text::decode(t).ok())
                    .unwrap_or_else(|| Self::label().clone())
            }),
        }
    }

    pub(super) fn write(&self, out: &mut Vec<(String, Tag)>) -> Result<()> {
        put(
            out,
            "profile",
            archive::encode_profile_tag(&self.profile).map_err(|e| Error::new(e.to_string()))?,
        );
        put(
            out,
            "hidden_layers",
            Tag::List(
                LAYERS
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.layers & (1 << i) == 0)
                    .map(|(_, name)| Tag::String((*name).into()))
                    .collect(),
            ),
        );
        put(
            out,
            "main_hand",
            Tag::String(if self.left_hand { "left" } else { "right" }.into()),
        );
        put(
            out,
            "pose",
            Tag::String(
                match self.pose {
                    Pose::Swimming => "swimming",
                    Pose::FallFlying => "fall_flying",
                    Pose::Crouching => "crouching",
                    Pose::Sleeping => "sleeping",
                    _ => "standing",
                }
                .into(),
            ),
        );
        put(out, "immovable", Tag::Byte(self.immovable.into()));
        match &self.description {
            Some(desc) if desc != Self::label() => put(
                out,
                "description",
                archive::text::encode(desc, 0)
                    .map_err(|e| Error::new(e.to_string()))?
                    .to_tag(),
            ),
            None => put(out, "hide_description", Tag::Byte(1)),
            _ => {}
        }
        Ok(())
    }

    /// 对应姿态的宽、高、视线高度。 / Width, height and eye height for the pose.
    pub fn dimensions(&self) -> (f32, f32, f32) {
        match self.pose {
            Pose::FallFlying | Pose::Swimming => (0.6, 0.6, 0.4),
            Pose::Crouching => (0.6, 1.5, 1.27),
            Pose::Sleeping => (0.2, 0.2, 0.2),
            _ => (0.6, 1.8, 1.62),
        }
    }
}
