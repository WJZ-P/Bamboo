//! 数据包格式号和它的校验（官方 `PackFormat`、`PackCompatibility`）。
//!
//! The data pack format number and its validation (official `PackFormat` and
//! `PackCompatibility`).

use serde_json::{Map, Value};

/// 官方 `PackFormat`：主版本和次版本，先比主版本。
///
/// Official `PackFormat`: a major and a minor number, compared major first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PackFormat {
    pub major: i32,
    pub minor: i32,
}

impl PackFormat {
    pub const fn of(major: i32) -> Self {
        Self { major, minor: 0 }
    }
}

/// 26.3 的数据包格式：`SharedConstants.DATA_PACK_FORMAT_MAJOR` / `_MINOR`，也就是
/// `version.json` 的 `pack_version.data_major` / `data_minor`。
///
/// The 26.3 data pack format: `SharedConstants.DATA_PACK_FORMAT_MAJOR` / `_MINOR`, the
/// `pack_version.data_major` / `data_minor` of `version.json`.
pub const DATA_PACK_FORMAT: PackFormat = PackFormat {
    major: 121,
    minor: 0,
};

/// 官方 `PackFormat.lastPreMinorVersion(SERVER_DATA)`：最后一个没有次版本号的格式。
///
/// Official `PackFormat.lastPreMinorVersion(SERVER_DATA)`: the last format without a
/// minor number.
pub const LAST_PRE_MINOR: i32 = 81;

/// 一个包声明支持的格式范围（两端都包含）。
///
/// The inclusive format range a pack declares.
pub type Range = (PackFormat, PackFormat);

/// 官方 `PackCompatibility`。
///
/// Official `PackCompatibility`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compatibility {
    TooOld,
    TooNew,
    Unknown,
    Compatible,
}

impl Compatibility {
    /// 官方 `PackCompatibility.forVersion`。
    ///
    /// Official `PackCompatibility.forVersion`.
    pub fn for_version(declared: Range, game: PackFormat) -> Self {
        if declared.0.major == i32::MAX {
            Self::Unknown
        } else if declared.1 < game {
            Self::TooOld
        } else if game < declared.0 {
            Self::TooNew
        } else {
            Self::Compatible
        }
    }

    pub fn is_compatible(self) -> bool {
        self == Self::Compatible
    }
}

/// 官方 `PackFormat.IntermediaryFormat`：还没校验的四个键。
///
/// Official `PackFormat.IntermediaryFormat`: the four keys before validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Intermediary {
    pub min: Option<PackFormat>,
    pub max: Option<PackFormat>,
    pub format: Option<i32>,
    pub supported: Option<(i32, i32)>,
}

/// 官方 `Codec.INT` 读 JSON：数字按 `Number.intValue()` 截断。
///
/// Official `Codec.INT` on JSON: numbers are truncated like `Number.intValue()`.
fn read_int(value: &Value) -> Result<i32, String> {
    let number = value
        .as_number()
        .ok_or_else(|| format!("Not a number: {value}"))?;
    if let Some(integer) = number.as_i64() {
        return Ok(integer as i32);
    }
    number
        .as_f64()
        .map(|float| float as i32)
        .ok_or_else(|| format!("Not a number: {value}"))
}

fn read_non_negative(value: &Value) -> Result<i32, String> {
    let integer = read_int(value)?;
    if integer < 0 {
        return Err(format!("Value must be non-negative: {integer}"));
    }
    Ok(integer)
}

/// 官方 `PackFormat.fullCodec`：一个非负整数，或者 1 到 256 个非负整数的列表
/// （第二个是次版本）。
///
/// Official `PackFormat.fullCodec`: one non-negative integer, or a list of 1 to 256 of
/// them (the second is the minor number).
fn read_format(value: &Value, default_minor: i32) -> Result<PackFormat, String> {
    let Value::Array(items) = value else {
        let major = read_non_negative(value)?;
        return Ok(PackFormat {
            major,
            minor: default_minor,
        });
    };
    if items.is_empty() || items.len() > 256 {
        return Err(format!("Format list has {} entries", items.len()));
    }
    let numbers = items
        .iter()
        .map(read_non_negative)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PackFormat {
        major: numbers[0],
        minor: numbers.get(1).copied().unwrap_or(default_minor),
    })
}

/// 官方 `InclusiveRange.codec(Codec.INT)`（`ExtraCodecs.intervalCodec`）：一个整数、
/// `[min, max]`，或者 `{min_inclusive, max_inclusive}`。
///
/// Official `InclusiveRange.codec(Codec.INT)` (`ExtraCodecs.intervalCodec`): one integer,
/// `[min, max]`, or `{min_inclusive, max_inclusive}`.
fn read_int_range(value: &Value) -> Result<(i32, i32), String> {
    let (min, max) = match value {
        Value::Array(items) if items.len() == 2 => (read_int(&items[0])?, read_int(&items[1])?),
        Value::Array(items) => {
            return Err(format!(
                "Input is not a list of 2 elements: {}",
                items.len()
            ));
        }
        Value::Object(fields) => {
            let bound = |name: &str| {
                fields
                    .get(name)
                    .ok_or_else(|| format!("No key {name}"))
                    .and_then(read_int)
            };
            (bound("min_inclusive")?, bound("max_inclusive")?)
        }
        single => {
            let value = read_int(single)?;
            (value, value)
        }
    };
    if min > max {
        return Err("min_inclusive must be less than or equal to max_inclusive".to_owned());
    }
    Ok((min, max))
}

fn optional<T>(
    section: &Map<String, Value>,
    key: &str,
    read: impl FnOnce(&Value) -> Result<T, String>,
) -> Result<Option<T>, String> {
    section.get(key).map(read).transpose()
}

impl Intermediary {
    /// 官方 `IntermediaryFormat.PACK_CODEC`。
    ///
    /// Official `IntermediaryFormat.PACK_CODEC`.
    pub fn read_pack(section: &Map<String, Value>) -> Result<Self, String> {
        Ok(Self {
            min: optional(section, "min_format", |value| read_format(value, 0))?,
            max: optional(section, "max_format", |value| read_format(value, i32::MAX))?,
            format: optional(section, "pack_format", read_int)?,
            supported: optional(section, "supported_formats", read_int_range)?,
        })
    }

    /// 官方 `IntermediaryFormat.OVERLAY_CODEC`：`format` 取 `min_format` 的主版本。
    ///
    /// Official `IntermediaryFormat.OVERLAY_CODEC`: `format` is the major of `min_format`.
    pub fn read_overlay(entry: &Map<String, Value>) -> Result<Self, String> {
        let min = optional(entry, "min_format", |value| read_format(value, 0))?;
        Ok(Self {
            min,
            max: optional(entry, "max_format", |value| read_format(value, i32::MAX))?,
            format: min.map(|format| format.major),
            supported: optional(entry, "formats", read_int_range)?,
        })
    }

    /// 官方 `effectiveMinMajorVersion`。
    ///
    /// Official `effectiveMinMajorVersion`.
    pub fn effective_min_major(&self) -> i32 {
        match (self.min, self.supported) {
            (Some(min), Some(supported)) => min.major.min(supported.0),
            (Some(min), None) => min.major,
            (None, Some(supported)) => supported.0,
            (None, None) => i32::MAX,
        }
    }

    /// 官方 `IntermediaryFormat.validate`。
    ///
    /// Official `IntermediaryFormat.validate`.
    pub fn validate(
        &self,
        has_pack_format_field: bool,
        require_old_field: bool,
        context: &str,
        old_field: &str,
    ) -> Result<Range, String> {
        if self.min.is_some() != self.max.is_some() {
            return Err(format!(
                "{context} missing field, must declare both min_format and max_format"
            ));
        }
        if require_old_field && self.supported.is_none() {
            return Err(format!(
                "{context} missing required field {old_field}, must be present in all overlays for any overlays to work across game versions"
            ));
        }
        if let (Some(min), Some(max)) = (self.min, self.max) {
            let fields = Fields {
                has_pack_format_field,
                require_old_field,
                context,
                old_field,
            };
            return self.validate_new(min, max, &fields);
        }
        if let Some(supported) = self.supported {
            return self.validate_old(supported, has_pack_format_field, context);
        }
        match self.format {
            Some(main) if has_pack_format_field && main > LAST_PRE_MINOR => Err(format!(
                "{context} declares support for version newer than {LAST_PRE_MINOR}, but is missing mandatory fields min_format and max_format"
            )),
            Some(main) if has_pack_format_field => Ok((PackFormat::of(main), PackFormat::of(main))),
            _ => Err(format!(
                "{context} could not be parsed, missing format version information"
            )),
        }
    }

    fn validate_new(
        &self,
        min: PackFormat,
        max: PackFormat,
        fields: &Fields<'_>,
    ) -> Result<Range, String> {
        let (context, old_field) = (fields.context, fields.old_field);
        if min > max {
            return Err(format!("{context} min_format is greater than max_format"));
        }
        if min.major > LAST_PRE_MINOR && !fields.require_old_field {
            if self.supported.is_some() {
                return Err(format!(
                    "{context} key {old_field} is deprecated starting from pack format {}. Remove {old_field} from your pack.mcmeta.",
                    LAST_PRE_MINOR + 1
                ));
            }
            if fields.has_pack_format_field
                && let Some(main) = self.format
            {
                check_main_format(main, min.major, max.major)?;
            }
            return Ok((min, max));
        }
        let Some(old) = self.supported else {
            return Err(format!(
                "{context} declares support for format {}, but game versions supporting formats 15 to {LAST_PRE_MINOR} require a {old_field} field",
                min.major
            ));
        };
        if old.0 != min.major {
            return Err(format!(
                "{context} version declaration mismatch between {old_field} (from {}) and min_format",
                old.0
            ));
        }
        if old.1 != max.major && old.1 != LAST_PRE_MINOR {
            return Err(format!(
                "{context} version declaration mismatch between {old_field} (up to {}) and max_format",
                old.1
            ));
        }
        if fields.has_pack_format_field {
            let main = self.format.ok_or_else(|| missing_pack_format(context))?;
            check_main_format(main, min.major, max.major)?;
        }
        Ok((min, max))
    }

    fn validate_old(
        &self,
        (min, max): (i32, i32),
        has_pack_format_field: bool,
        context: &str,
    ) -> Result<Range, String> {
        if max > LAST_PRE_MINOR {
            return Err(format!(
                "{context} declares support for version newer than {LAST_PRE_MINOR}, but is missing mandatory fields min_format and max_format"
            ));
        }
        if has_pack_format_field {
            let main = self.format.ok_or_else(|| missing_pack_format(context))?;
            check_main_format(main, min, max)?;
        }
        Ok((PackFormat::of(min), PackFormat::of(max)))
    }
}

/// `validate` 传给两条分支的四个参数。
///
/// The four parameters `validate` hands to its branches.
struct Fields<'a> {
    has_pack_format_field: bool,
    require_old_field: bool,
    context: &'a str,
    old_field: &'a str,
}

fn missing_pack_format(context: &str) -> String {
    format!(
        "{context} declares support for formats up to {LAST_PRE_MINOR}, but game versions supporting formats 15 to {LAST_PRE_MINOR} require a pack_format field"
    )
}

/// 官方 `validatePackFormatForRange`。
///
/// Official `validatePackFormatForRange`.
fn check_main_format(main: i32, min: i32, max: i32) -> Result<(), String> {
    if main < min || main > max {
        return Err(format!(
            "Pack declared support for versions {min} to {max} but declared main format is {main}"
        ));
    }
    if main < 15 {
        return Err(
            "Multi-version packs cannot support minimum version of less than 15, since this will leave versions in range unable to load pack."
                .to_owned(),
        );
    }
    Ok(())
}

/// 官方 `PackFormat.packCodec(SERVER_DATA)`：读 `pack` 段的格式范围。
///
/// Official `PackFormat.packCodec(SERVER_DATA)`: the format range of the `pack` section.
pub fn pack_range(section: &Map<String, Value>) -> Result<Range, String> {
    Intermediary::read_pack(section)?.validate(true, false, "Pack", "supported_formats")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn range(value: Value) -> Result<Range, String> {
        pack_range(value.as_object().expect("测试输入是对象"))
    }

    fn compatibility(value: Value) -> Compatibility {
        Compatibility::for_version(range(value).expect("格式有效"), DATA_PACK_FORMAT)
    }

    #[test]
    fn new_packs_declare_min_and_max_only() {
        let current = json!({"min_format": 121, "max_format": 121});
        assert_eq!(
            range(current.clone()),
            Ok((
                PackFormat::of(121),
                PackFormat {
                    major: 121,
                    minor: i32::MAX
                }
            ))
        );
        assert_eq!(compatibility(current), Compatibility::Compatible);
        assert_eq!(
            compatibility(json!({"min_format": [121, 1], "max_format": 130})),
            Compatibility::TooNew
        );
        assert_eq!(
            compatibility(json!({"min_format": 90, "max_format": [120, 5]})),
            Compatibility::TooOld
        );
        // 新格式不许再带旧键。
        // New formats must not carry the old key.
        assert!(
            range(json!({"min_format": 121, "max_format": 121, "supported_formats": 121})).is_err()
        );
        assert!(range(json!({"min_format": 121})).is_err());
        assert!(range(json!({"min_format": 122, "max_format": 121})).is_err());
        // `pack_format` 可以有，但要落在范围里。
        // `pack_format` may be present but must lie inside the range.
        assert!(range(json!({"min_format": 121, "max_format": 122, "pack_format": 121})).is_ok());
        assert!(range(json!({"min_format": 121, "max_format": 122, "pack_format": 99})).is_err());
    }

    #[test]
    fn old_packs_need_pack_format() {
        assert_eq!(
            range(json!({"pack_format": 48})),
            Ok((PackFormat::of(48), PackFormat::of(48)))
        );
        assert_eq!(
            compatibility(json!({"pack_format": 48})),
            Compatibility::TooOld
        );
        // 81 之后只写 `pack_format` 不够。
        // After 81 a bare `pack_format` is not enough.
        assert!(range(json!({"pack_format": 121})).is_err());
        assert_eq!(
            range(json!({"pack_format": 48, "supported_formats": [48, 81]})),
            Ok((PackFormat::of(48), PackFormat::of(81)))
        );
        assert_eq!(
            range(json!({
                "pack_format": 48,
                "supported_formats": {"min_inclusive": 48, "max_inclusive": 60}
            })),
            Ok((PackFormat::of(48), PackFormat::of(60)))
        );
        assert!(range(json!({"supported_formats": [48, 81]})).is_err());
        assert!(range(json!({"pack_format": 48, "supported_formats": [48, 90]})).is_err());
        assert!(range(json!({"pack_format": 10, "supported_formats": [10, 20]})).is_err());
        assert!(range(json!({})).is_err());
    }

    #[test]
    fn packs_spanning_the_minor_boundary_need_both_styles() {
        let spanning = json!({
            "pack_format": 61, "supported_formats": [61, 81],
            "min_format": 61, "max_format": 121
        });
        assert_eq!(compatibility(spanning), Compatibility::Compatible);
        assert!(range(json!({"min_format": 61, "max_format": 121})).is_err());
        assert!(
            range(json!({
                "pack_format": 61, "supported_formats": [60, 81],
                "min_format": 61, "max_format": 121
            }))
            .is_err()
        );
        assert!(
            range(json!({
                "pack_format": 61, "supported_formats": [61, 70],
                "min_format": 61, "max_format": 121
            }))
            .is_err()
        );
        assert!(
            range(json!({"supported_formats": [61, 81], "min_format": 61, "max_format": 121}))
                .is_err()
        );
    }
}
