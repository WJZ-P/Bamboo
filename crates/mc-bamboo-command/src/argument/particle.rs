//! 粒子参数。官方 `ParticleArgument` 读一个注册名，后面可选跟一段 SNBT 选项。
//!
//! 注册表里的 128 个类型都能解析；带选项的 19 种按官方各自的 `MapCodec` 校验，
//! 再把结果写成 `ParticleTypes.STREAM_CODEC` 用的字节。没有选项的简单类型只写
//! 注册表 ID（VarInt）。
//!
//! The particle argument. All 128 registry names parse; the 19 option-bearing
//! types are validated and encoded the way `ParticleTypes.STREAM_CODEC` does.

use mc_bamboo_nbt::{Tag, parse_snbt_argument};
use mc_bamboo_protocol::particle::encode_options;
pub use mc_bamboo_protocol::particle::{encode_particle_tag, particle_id};

use crate::{
    ErrorArg, ParseError, Value, identifier::Identifier, reader::StringReader, value::ParticleInput,
};

/// `ParticleArgument.readParticle`：类型名加可选的 `{...}`。
pub fn parse_particle(reader: &mut StringReader) -> Result<Value, ParseError> {
    let id = Identifier::read(reader)?;
    let name = id.to_registry_name();
    let Some(id) = particle_id(&name) else {
        return Err(ParseError::with_args(
            "particle.notFound",
            [ErrorArg::Text(name)],
        ));
    };
    let options = if reader.can_read() && reader.peek() == '{' {
        let (tag, used) = match parse_snbt_argument(&reader.remaining()) {
            Ok(parsed) => parsed,
            Err(error) => {
                return Err(ParseError::text("particle.invalidOptions", error.message));
            }
        };
        reader.set_cursor(reader.cursor() + used);
        let Tag::Compound(entries) = tag else {
            return Err(ParseError::text(
                "particle.invalidOptions",
                "options must be a compound",
            ));
        };
        entries
    } else {
        Vec::new()
    };
    let bytes = match encode_options(id, &options) {
        Ok(bytes) => bytes,
        Err(message) => return Err(ParseError::text("particle.invalidOptions", message)),
    };
    Ok(Value::Particle(ParticleInput { id, bytes, name }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::registries::particle_type;
    use mc_bamboo_protocol::codec::write_varint;

    fn parse(input: &str) -> ParticleInput {
        match parse_particle(&mut StringReader::new(input)).unwrap() {
            Value::Particle(value) => value,
            other => panic!("不是粒子参数：{other:?}"),
        }
    }

    #[test]
    fn every_registry_name_parses() {
        for name in particle_type::NAMES {
            // 带选项的类型单独测；这里只保证简单类型都能过。
            if matches!(
                *name,
                "minecraft:block"
                    | "minecraft:block_marker"
                    | "minecraft:block_crumble"
                    | "minecraft:dust_pillar"
                    | "minecraft:falling_dust"
                    | "minecraft:item"
                    | "minecraft:dust"
                    | "minecraft:dust_color_transition"
                    | "minecraft:entity_effect"
                    | "minecraft:flash"
                    | "minecraft:tinted_leaves"
                    | "minecraft:sculk_charge"
                    | "minecraft:shriek"
                    | "minecraft:geyser"
                    | "minecraft:geyser_base"
                    | "minecraft:geyser_poof"
                    | "minecraft:geyser_plume"
                    | "minecraft:trail"
                    | "minecraft:vibration"
            ) {
                continue;
            }
            let value = parse(name);
            assert_eq!(value.name, *name);
            assert!(!value.bytes.is_empty(), "{name} 至少要写出 ID");
        }
    }

    #[test]
    fn simple_particle_writes_just_its_registry_id() {
        let flame = parse("minecraft:flame");
        assert_eq!(flame.id, 39);
        assert_eq!(flame.bytes, vec![0x27]);
        assert_eq!(parse("flame").bytes, vec![0x27]);
        assert_eq!(parse("flame{unused:1}").bytes, vec![0x27]);
    }

    /// `block_state` 走 `BlockState.CODEC`：`{ id, properties }` 的属性要带上，读不出来的
    /// 属性取默认值，整数属性按 `Integer.parseInt` 读；旧的 `Name` 键不认。
    #[test]
    fn block_state_options_keep_their_properties() {
        let state_bytes = |state: u32| {
            let mut out = vec![0x01];
            write_varint(&mut out, state as i32);
            out
        };
        let stairs = mc_bamboo_data::block_of_state(mc_bamboo_data::blocks::OAK_STAIRS).unwrap();
        // 朝东（facing 第 4 个值）、其余默认：下半、直、不含水。
        // East (the fourth facing value), the rest default: bottom, straight, not waterlogged.
        let span: u32 = stairs.properties[1..]
            .iter()
            .map(|property| property.values.len() as u32)
            .product();
        let default_offset = mc_bamboo_data::blocks::OAK_STAIRS - stairs.first_state;
        let east = stairs.first_state + 3 * span + default_offset % span;
        assert_eq!(
            parse("block{block_state:{id:oak_stairs,properties:{facing:east}}}").bytes,
            state_bytes(east)
        );
        assert_eq!(
            parse("block{block_state:{id:\"minecraft:oak_stairs\",properties:{facing:east,half:sideways,bogus:1}}}")
                .bytes,
            state_bytes(east)
        );
        assert_eq!(
            parse("falling_dust{block_state:{id:wheat,properties:{age:\"07\"}}}").bytes,
            {
                let mut out = vec![0x24];
                write_varint(&mut out, mc_bamboo_data::blocks::WHEAT as i32 + 7);
                out
            }
        );
        assert_eq!(
            parse("block{block_state:{id:oak_stairs,properties:\"facing=east\"}}").bytes,
            state_bytes(mc_bamboo_data::blocks::OAK_STAIRS)
        );
        let mut reader = StringReader::new("block{block_state:{Name:stone}}");
        assert!(parse_particle(&mut reader).is_err());
    }

    #[test]
    fn options_match_the_official_stream_codec() {
        assert_eq!(
            parse("dust{color:[1.0,0.0,0.0],scale:1.0}").bytes,
            vec![0x15, 0xff, 0xff, 0x00, 0x00, 0x3f, 0x80, 0x00, 0x00]
        );
        assert_eq!(parse("block{block_state:stone}").bytes, vec![0x01, 0x01]);
        assert_eq!(
            parse("block{block_state:{id:stone}}").bytes,
            vec![0x01, 0x01]
        );
        assert_eq!(
            parse("item{item:stone}").bytes,
            vec![0x39, 0x01, 0x01, 0x00, 0x00]
        );
        assert_eq!(parse("shriek{delay:10}").bytes, vec![0x73, 0x0a]);
        assert_eq!(
            parse("entity_effect{color:16711680}").bytes,
            vec![0x1c, 0x00, 0xff, 0x00, 0x00]
        );
    }

    #[test]
    fn color_lists_follow_their_official_arity() {
        // `entity_effect`/`flash`/`tinted_leaves` 用 ARGB（四个 float），dust/effect/trail 用 RGB（三个）。
        assert!(parse_particle(&mut StringReader::new("entity_effect{color:[1,0,0]}")).is_err());
        assert!(parse_particle(&mut StringReader::new("flash{color:[1,0,0,1]}")).is_ok());
        assert!(parse_particle(&mut StringReader::new("dust{color:[1,0,0,1],scale:1}")).is_err());
        assert!(parse_particle(&mut StringReader::new("effect{color:[1,0,0,1]}")).is_err());
    }

    #[test]
    fn unknown_particles_and_missing_options_report_the_official_keys() {
        let error = parse_particle(&mut StringReader::new("not_a_particle")).unwrap_err();
        assert_eq!(error.key, "particle.notFound");
        let error = parse_particle(&mut StringReader::new("dust")).unwrap_err();
        assert_eq!(error.key, "particle.invalidOptions");
        let error = parse_particle(&mut StringReader::new("dust{scale:1}")).unwrap_err();
        assert_eq!(error.key, "particle.invalidOptions");
    }

    #[test]
    fn item_option_components_follow_the_official_patch_codec() {
        // 官方 `ItemStackTemplate.STREAM_CODEC` 的 `components` 是一份 `DataComponentPatch`：
        // 先两个计数（增加 / 移除），再每项的组件类型 ID 和值。`damage` 的类型 ID 是 3，
        // 值是 VarInt。以下字节按官方 codec 结构推出，注册表 ID 由生成器从官方导出。
        // In the official `ItemStackTemplate.STREAM_CODEC`, `components` is a
        // `DataComponentPatch`: two counts (added / removed), then each type id and value.
        // `damage` is type 3 with a VarInt value; the ids come from the generated registry.
        assert_eq!(
            parse("item{item:{id:stone,count:1,components:{\"minecraft:damage\":5}}}").bytes,
            vec![0x39, 1, 1, 1, 0, 3, 5]
        );
        // `!` 前缀表示移除，值必须是空复合标签，写出时只占 removed 那一段。
        // A `!` prefix removes the component; the value is a unit and only the type id
        // is written in the removed section.
        assert_eq!(
            parse("item{item:{id:stone,components:{\"!minecraft:damage\":{}}}}").bytes,
            vec![0x39, 1, 1, 0, 1, 3]
        );
        // 没有 `components` 时仍是空补丁。
        // Without `components` the patch stays empty.
        assert_eq!(parse("item{item:stone}").bytes, vec![0x39, 1, 1, 0, 0]);
    }

    #[test]
    fn item_option_rejects_bad_components() {
        // 瞬态组件没有存档 codec，官方 `DataComponentPatch.CODEC` 也拒绝。
        // A transient component has no archive codec and official code rejects it too.
        assert!(
            parse_particle(&mut StringReader::new(
                "item{item:{id:stone,components:{\"minecraft:creative_slot_lock\":{}}}}"
            ))
            .is_err()
        );
        // 不认识的组件名。
        // An unknown component name.
        assert!(
            parse_particle(&mut StringReader::new(
                "item{item:{id:stone,components:{\"minecraft:no_such_component\":1}}}"
            ))
            .is_err()
        );
    }
}

#[cfg(test)]
mod oracle_tests {
    use super::*;

    fn parse(input: &str) -> ParticleInput {
        match parse_particle(&mut StringReader::new(input)).unwrap() {
            Value::Particle(value) => value,
            other => panic!("不是粒子参数：{other:?}"),
        }
    }

    /// 官方 `ParticleArgument` 加 `ParticleTypes.STREAM_CODEC` 写出的字节，见工作笔记。
    const CASES: &[(&str, &[u8])] = &[
        (
            "dust{color:16711680,scale:2.0}",
            &[0x15, 0, 0xff, 0, 0, 0x40, 0, 0, 0],
        ),
        (
            "dust_color_transition{from_color:[1,0,0],to_color:[0,1,0],scale:1.0}",
            &[0x16, 0xff, 0xff, 0, 0, 0xff, 0, 0xff, 0, 0x3f, 0x80, 0, 0],
        ),
        ("block_marker{block_state:stone}", &[0x02, 0x01]),
        ("block_crumble{block_state:stone}", &[0x7d, 0x01]),
        ("dust_pillar{block_state:stone}", &[0x79, 0x01]),
        ("falling_dust{block_state:stone}", &[0x24, 0x01]),
        ("item{item:{id:stone,count:2}}", &[0x39, 1, 2, 0, 0]),
        ("effect", &[0x17, 0xff, 0xff, 0xff, 0xff, 0x3f, 0x80, 0, 0]),
        (
            "effect{color:[1,0,0],power:2.0}",
            &[0x17, 0xff, 0xff, 0, 0, 0x40, 0, 0, 0],
        ),
        (
            "instant_effect",
            &[0x38, 0xff, 0xff, 0xff, 0xff, 0x3f, 0x80, 0, 0],
        ),
        ("flash{color:0}", &[0x34, 0, 0, 0, 0]),
        ("entity_effect{color:[1,0,0,1]}", &[0x1c, 0xff, 0xff, 0, 0]),
        (
            "entity_effect{color:[0.5,1,0,1]}",
            &[0x1c, 0xff, 0x7f, 0xff, 0],
        ),
        ("flash{color:[1,0,0,0.5]}", &[0x34, 0x7f, 0xff, 0, 0]),
        ("tinted_leaves{color:[1,0,0,1]}", &[0x2e, 0xff, 0xff, 0, 0]),
        ("tinted_leaves{color:16711680}", &[0x2e, 0, 0xff, 0, 0]),
        ("sculk_charge{roll:0.25}", &[0x30, 0x3e, 0x80, 0, 0]),
        ("shriek{delay:255}", &[0x73, 0xff, 0x01]),
        ("geyser{water_blocks:3}", &[0x07, 0, 0, 0, 3]),
        (
            "geyser_base{water_blocks:3,burst_impulse_base:0.5}",
            &[0x08, 0, 0, 0, 3, 0x3f, 0, 0, 0],
        ),
        (
            "geyser_poof{water_blocks:3,burst_impulse_base:0.5}",
            &[0x09, 0, 0, 0, 3, 0x3f, 0, 0, 0],
        ),
        ("geyser_plume{water_blocks:3}", &[0x0a, 0, 0, 0, 3]),
        (
            "trail{target:[1,2,3],color:16711680,duration:40}",
            &[
                0x3b, 0x3f, 0xf0, 0, 0, 0, 0, 0, 0, 0x40, 0, 0, 0, 0, 0, 0, 0, 0x40, 0x08, 0, 0, 0,
                0, 0, 0, 0, 0xff, 0, 0, 0x28,
            ],
        ),
        (
            "vibration{destination:{type:block,pos:[4,5,6]},arrival_in_ticks:10}",
            &[0x3a, 0, 0, 0, 1, 0, 0, 0, 0x60, 0x05, 0x0a],
        ),
    ];

    #[test]
    fn option_bytes_match_the_official_encoder() {
        for (input, expected) in CASES {
            let value = parse(input);
            assert_eq!(value.bytes, *expected, "{input}");
        }
    }
}
