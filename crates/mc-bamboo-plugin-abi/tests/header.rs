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
