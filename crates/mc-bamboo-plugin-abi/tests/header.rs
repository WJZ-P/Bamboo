include!("../src/contract.rs");

use std::fmt::Write;

/// 同一份声明展开成 C11 声明，类型映射在这里集中校验。
/// Expand the same declarations as C11, with one mapping for all field and callback types.
fn c_type(ty: &str) -> String {
    let ty = ty.replace(' ', "");
    if let Some(inner) = ty.strip_prefix("Option<").and_then(|s| s.strip_suffix('>')) {
        return c_type(inner);
    }
    if let Some(inner) = ty.strip_prefix("*const") {
        return format!("const {} *", c_type(inner));
    }
    if let Some(inner) = ty.strip_prefix("*mut") {
        return format!("{} *", c_type(inner));
    }
    match ty.as_str() {
        "()" => "void",
        "usize" => "size_t",
        "u8" => "uint8_t",
        "u16" => "uint16_t",
        "u32" => "uint32_t",
        "u64" => "uint64_t",
        "i32" => "int32_t",
        "i64" => "int64_t",
        "f32" => "float",
        "f64" => "double",
        other => return format!("Bamboo{other}"),
    }
    .into()
}

#[test]
fn generated_header_matches_contract() {
    let mut out = String::from(
        "#ifndef BAMBOO_PLUGIN_H\n#define BAMBOO_PLUGIN_H\n\n#include <stddef.h>\n#include <stdint.h>\n\n#ifdef __cplusplus\nextern \"C\" {\n#endif\n\n",
    );
    declarations(&mut out);
    out.push_str("\nconst BambooPluginDescriptor *bamboo_plugin_v1(void);\n\n#ifdef __cplusplus\n}\n#endif\n#endif\n");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("include/bamboo_plugin.h");
    if std::env::var_os("BAMBOO_GENERATE_PLUGIN_HEADER").is_some() {
        std::fs::write(&path, out.as_bytes()).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), out);
}

#[test]
fn callback_typedefs_precede_struct_fields() {
    let mut text = String::new();
    declarations(&mut text);
    let mut declared = std::collections::BTreeSet::new();
    for line in text.lines() {
        if let Some((_, tail)) = line.split_once("(*Bamboo") {
            declared.insert(tail.split_once(')').unwrap().0);
        } else if let Some(name) = line
            .trim_start()
            .strip_prefix("Bamboo")
            .and_then(|s| s.split_whitespace().next())
            && name.ends_with("Fn")
        {
            assert!(
                declared.contains(name),
                "undeclared callback type in {line}"
            );
        }
    }
}

fn declarations(out: &mut String) {
    macro_rules! number {
        ($(#[$d:meta])* $name:ident: $ty:ty = $value:expr) => {
            writeln!(
                out,
                "#define BAMBOO_{} (({}){})",
                stringify!($name),
                c_type(stringify!($ty)),
                $value as $ty
            )
            .unwrap()
        };
    }
    macro_rules! status {
        ($($name:ident = $value:literal),* $(,)?) => {{
            out.push_str("typedef int32_t BambooStatus;\n");
            $(writeln!(out, "#define BAMBOO_{} ((BambooStatus){})", stringify!($name), $value).unwrap(); )*
        }};
    }
    macro_rules! alias {
        ($(#[$d:meta])* $name:ident = $ty:ty) => {
            writeln!(
                out,
                "typedef {} Bamboo{};",
                c_type(stringify!($ty)),
                stringify!($name)
            )
            .unwrap()
        };
    }
    macro_rules! callback {
        ($(#[$d:meta])* $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty) => {{
            let args: &[String] = &[$(format!("{} {}", c_type(stringify!($ty)), stringify!($arg))),*];
            writeln!(out, "typedef {} (*Bamboo{})({});", c_type(stringify!($ret)), stringify!($name),
                if args.is_empty() { "void".to_owned() } else { args.join(", ") }).unwrap();
        }};
    }
    macro_rules! record {
        ($(#[$d:meta])* $name:ident { $($(#[$f:meta])* $field:ident: $ty:ty),* $(,)? }) => {{
            writeln!(out, "typedef struct Bamboo{} {{", stringify!($name)).unwrap();
            $(writeln!(out, "    {} {};", c_type(stringify!($ty)), stringify!($field)).unwrap();)*
            writeln!(out, "}} Bamboo{};", stringify!($name)).unwrap();
        }};
    }
    records!();
}

// 先核对字段声明，再用前缀本身的最大对齐还原旧大小。新字段可能提高整条记录的对齐。
// Check declarations first. A new field may raise alignment, so use only the prefix to recover its size.
fn assert_append_offset(name: &str, prefix_len: usize) {
    use mc_bamboo_plugin_abi::*;
    use std::mem::{align_of, offset_of, size_of};

    macro_rules! number {
        ($($t:tt)*) => {};
    }
    macro_rules! status {
        ($($t:tt)*) => {};
    }
    macro_rules! alias {
        ($($t:tt)*) => {};
    }
    macro_rules! callback {
        ($($t:tt)*) => {};
    }
    macro_rules! record {
        ($(#[$d:meta])* $record:ident { $($(#[$f:meta])* $field:ident: $ty:ty),* $(,)? }) => {
            if name == concat!("Bamboo", stringify!($record)) {
                let fields = [$( (offset_of!($record, $field), size_of::<$ty>(), align_of::<$ty>()) ),*];
                return check_prefix(name, &fields, prefix_len);
            }
        };
    }
    fn check_prefix(name: &str, fields: &[(usize, usize, usize)], prefix_len: usize) {
        let (prefix, added) = fields.split_at(prefix_len);
        let alignment = prefix.iter().map(|&(_, _, align)| align).max().unwrap();
        let &(offset, size, _) = prefix.last().unwrap();
        let old_size = (offset + size).next_multiple_of(alignment);
        assert!(
            added[0].0 >= old_size,
            "reused tail padding of {name}: offset {} < {old_size}",
            added[0].0
        );
    }
    records!();
    panic!("missing layout for {name}");
}

/// 当前契约必须原样包含一份已冻结的小版本快照。
/// The current contract must keep a frozen minor-version snapshot intact.
fn assert_extends_frozen(version: &str, frozen_header: &str) {
    use std::collections::BTreeMap;

    // 单行声明逐字保留。只有带尺寸的独立记录能长大，内嵌类型的大小也是契约。
    // Preserve declarations verbatim. Embedded values also freeze their size.
    fn records(header: &str) -> BTreeMap<&str, Vec<&str>> {
        let mut result = BTreeMap::new();
        let mut lines = header.lines();
        while let Some(line) = lines.next() {
            if let Some(name) = line
                .strip_prefix("typedef struct ")
                .and_then(|s| s.strip_suffix(" {"))
            {
                let fields = lines.by_ref().take_while(|s| !s.starts_with('}')).collect();
                assert!(result.insert(name, fields).is_none());
            } else if (line.starts_with("typedef ")
                || line.starts_with("#define BAMBOO_")
                || line.starts_with("const BambooPluginDescriptor *"))
                && !line.starts_with("#define BAMBOO_ABI_MINOR ")
            {
                assert!(result.insert(line, Vec::new()).is_none());
            }
        }
        result
    }
    let frozen = records(frozen_header);
    let current = records(include_str!("../include/bamboo_plugin.h"));
    for (name, fields) in frozen {
        let actual = current
            .get(name)
            .unwrap_or_else(|| panic!("missing {version} declaration {name}"));
        let extensible = name != "BambooEventHeader"
            && fields.first().is_some_and(|field| {
                matches!(field.trim(), "uint32_t size;" | "BambooEventHeader header;")
            });
        if extensible {
            assert!(
                actual.starts_with(&fields),
                "changed {version} prefix of {name}: {actual:?}"
            );
            if actual.len() > fields.len() {
                assert_append_offset(name, fields.len());
            }
        } else {
            assert_eq!(
                actual, &fields,
                "changed fixed {version} declaration {name}"
            );
        }
    }
}

#[test]
fn current_contract_extends_the_frozen_1_0_prefix() {
    assert_extends_frozen("1.0", include_str!("snapshots/bamboo_plugin_1_0.h"));
    assert!(mc_bamboo_plugin_abi::supports_minor(2, 0));
    assert!(!mc_bamboo_plugin_abi::supports_minor(0, 2));
}

#[test]
fn current_contract_extends_the_frozen_1_1_prefix() {
    assert_extends_frozen("1.1", include_str!("snapshots/bamboo_plugin_1_1.h"));
    assert!(mc_bamboo_plugin_abi::supports_minor(2, 1));
    assert!(!mc_bamboo_plugin_abi::supports_minor(1, 2));
}

#[test]
fn current_contract_extends_the_frozen_1_2_prefix() {
    assert_extends_frozen("1.2", include_str!("snapshots/bamboo_plugin_1_2.h"));
    assert!(mc_bamboo_plugin_abi::supports_minor(
        mc_bamboo_plugin_abi::ABI_MINOR,
        2
    ));
    assert!(!mc_bamboo_plugin_abi::supports_minor(1, 2));
}

#[test]
fn current_contract_extends_the_frozen_1_3_prefix() {
    assert_extends_frozen("1.3", include_str!("snapshots/bamboo_plugin_1_3.h"));
    assert!(mc_bamboo_plugin_abi::supports_minor(
        mc_bamboo_plugin_abi::ABI_MINOR,
        3
    ));
    assert!(!mc_bamboo_plugin_abi::supports_minor(2, 3));
}

#[test]
#[should_panic(expected = "reused tail padding of BambooPlayerChangedMainHand")]
fn adding_a_field_in_frozen_tail_padding_is_rejected() {
    assert_extends_frozen(
        "test",
        "typedef struct BambooPlayerChangedMainHand {
    BambooEventHeader header;
    BambooHandle player;
    uint8_t previous;
} BambooPlayerChangedMainHand;",
    );
}
