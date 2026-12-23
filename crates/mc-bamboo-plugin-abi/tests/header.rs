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

/// 入口和两个小工具。Windows 不标导出，DLL 里就一个符号都没有，服务端找不到入口。
/// The entry point and two helpers. Without an export mark a Windows DLL exposes no symbol at all
/// and the server cannot find the entry point.
const ENTRY: &str = r#"
/* Marks what the server looks up. On Windows a DLL exports nothing without it. */
#ifndef BAMBOO_EXPORT
#if defined(_WIN32)
#define BAMBOO_EXPORT __declspec(dllexport)
#else
#define BAMBOO_EXPORT __attribute__((visibility("default")))
#endif
#endif

/* Define this one function; it is all the server looks for. The descriptor must stay valid, so make
 * it static. Set its abi_minor to the lowest version that has every function you call. */
BAMBOO_EXPORT const BambooPluginDescriptor *bamboo_plugin_v1(void);

/* A null-terminated UTF-8 string as the host takes it. It borrows the text. */
static inline BambooStr bamboo_str(const char *text) {
    BambooStr str;
    str.ptr = (const uint8_t *)text;
    str.len = 0;
    while (text[str.len] != 0) str.len++;
    return str;
}
"#;

/// 契约里的说明，写成 C 注释。只要英文的一半：头文件全是 ASCII，中文 Windows 的 MSVC 不加
/// `/utf-8` 才不会报编码警告。
/// The contract's description as a C comment. Only the English half: an all-ASCII header gives no
/// encoding warning from MSVC on a Chinese Windows without `/utf-8`.
fn note(out: &mut String, indent: &str, docs: &[&str], since: Option<u16>) {
    let text: Vec<_> = docs
        .iter()
        .filter_map(|meta| {
            let (_, text) = meta.split_once('"')?;
            let (text, _) = text.rsplit_once('"')?;
            Some(text.trim().replace("\\\"", "\"").replace("\\\\", "\\"))
        })
        .collect();
    let text = text
        .join(" ")
        .replace(['’', '‘'], "'")
        .replace('–', "-")
        .replace('×', "x");
    let chinese =
        |c: char| ('\u{3000}'..='\u{9fff}').contains(&c) || ('\u{ff00}'..='\u{ffef}').contains(&c);
    let english = text.rfind(chinese).map_or(&*text, |at| {
        let rest = &text[at..];
        rest.split_once(" / ").map_or("", |(_, rest)| rest)
    });
    let mut words: Vec<_> = english.split_whitespace().map(str::to_owned).collect();
    if let Some(minor) = since {
        words.insert(0, format!("Since 1.{minor}."));
    }
    if words.is_empty() || !english.is_ascii() || english.contains("*/") {
        assert!(
            since.is_none() && english.is_empty(),
            "not a plain comment: {text}"
        );
        return;
    }
    let mut line = format!("{indent}/*");
    for word in words {
        if line.len() + word.len() > 96 {
            writeln!(out, "{line}").unwrap();
            line = format!("{indent} *");
        }
        write!(line, " {word}").unwrap();
    }
    writeln!(out, "{line} */").unwrap();
}

/// 函数表里的这一项从哪个小版本起有。 / The minor version a host table field came with.
fn came_with(record: &str, field: &str) -> Option<u16> {
    let snapshots = [
        include_str!("snapshots/bamboo_plugin_1_0.h"),
        include_str!("snapshots/bamboo_plugin_1_1.h"),
        include_str!("snapshots/bamboo_plugin_1_2.h"),
        include_str!("snapshots/bamboo_plugin_1_3.h"),
    ];
    let has = |header: &str| {
        let (_, table) = header
            .split_once("typedef struct BambooHostTable {")
            .unwrap();
        let (table, _) = table.split_once('}').unwrap();
        table.contains(&format!(" {field};"))
    };
    let first = snapshots.iter().position(|header| has(header));
    let minor = first.unwrap_or(snapshots.len()) as u16;
    (record == "HostTable" && minor != 0).then_some(minor)
}

#[test]
fn generated_header_matches_contract() {
    let mut out = String::from(
        "#ifndef BAMBOO_PLUGIN_H\n#define BAMBOO_PLUGIN_H\n\n#include <stddef.h>\n#include <stdint.h>\n\n#ifdef __cplusplus\nextern \"C\" {\n#endif\n\n",
    );
    declarations(&mut out);
    out.push_str(ENTRY);
    out.push_str("\n#ifdef __cplusplus\n}\n#endif\n#endif\n");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("include/bamboo_plugin.h");
    if std::env::var_os("BAMBOO_GENERATE_PLUGIN_HEADER").is_some() {
        std::fs::write(&path, out.as_bytes()).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), out);
}

/// C 里类型要先声明再用，字段和参数都算。 / C needs every type declared before a field or argument uses it.
#[test]
fn types_are_declared_before_they_are_used() {
    let mut text = String::new();
    declarations(&mut text);
    let mut declared = std::collections::BTreeSet::from(["BambooStatus"]);
    let is_code =
        |line: &&str| !line.starts_with("#define") && !line.trim_start().starts_with(['/', '*']);
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    for line in text.lines().filter(is_code) {
        // 一行的最后一个名字是它声明的，记录在右括号那一行才算声明完。
        // The last name of a line is what it declares; a record is complete at its closing brace.
        let names: Vec<_> = line
            .split(|c| !is_name(c))
            .filter(|name| name.starts_with("Bamboo"))
            .collect();
        let new = if let Some((_, tail)) = line.split_once("(*") {
            tail.split_once(')').map(|(name, _)| name)
        } else if line.starts_with("typedef struct") {
            continue;
        } else if line.starts_with(['t', '}']) {
            names.last().copied()
        } else {
            None
        };
        for name in names.iter().filter(|name| Some(**name) != new) {
            assert!(
                declared.contains(name),
                "{name} used before it is declared: {line}"
            );
        }
        declared.extend(new);
    }
    assert!(declared.len() > 300);
}

fn declarations(out: &mut String) {
    macro_rules! number {
        ($(#[$d:meta])* $name:ident: $ty:ty = $value:expr) => {{
            note(out, "", &[$(stringify!($d)),*], None);
            writeln!(
                out,
                "#define BAMBOO_{} (({}){}{})",
                stringify!($name),
                c_type(stringify!($ty)),
                $value as $ty,
                // 超出有符号范围的常量不加后缀，C 编译器会警告。
                // C compilers warn about unsuffixed constants beyond the signed range.
                if i64::try_from($value as $ty).is_err() {
                    "ULL"
                } else {
                    ""
                }
            )
            .unwrap()
        }};
    }
    macro_rules! status {
        ($($name:ident = $value:literal),* $(,)?) => {{
            out.push_str("typedef int32_t BambooStatus;\n");
            $(writeln!(out, "#define BAMBOO_{} ((BambooStatus){})", stringify!($name), $value).unwrap(); )*
        }};
    }
    macro_rules! alias {
        ($(#[$d:meta])* $name:ident = $ty:ty) => {{
            note(out, "", &[$(stringify!($d)),*], None);
            writeln!(
                out,
                "typedef {} Bamboo{};",
                c_type(stringify!($ty)),
                stringify!($name)
            )
            .unwrap()
        }};
    }
    macro_rules! callback {
        ($(#[$d:meta])* $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty) => {{
            note(out, "", &[$(stringify!($d)),*], None);
            let args: &[String] = &[$(format!("{} {}", c_type(stringify!($ty)), stringify!($arg))),*];
            writeln!(out, "typedef {} (*Bamboo{})({});", c_type(stringify!($ret)), stringify!($name),
                if args.is_empty() { "void".to_owned() } else { args.join(", ") }).unwrap();
        }};
    }
    macro_rules! record {
        ($(#[$d:meta])* $name:ident { $($(#[$f:meta])* $field:ident: $ty:ty),* $(,)? }) => {{
            note(out, "", &[$(stringify!($d)),*], None);
            writeln!(out, "typedef struct Bamboo{} {{", stringify!($name)).unwrap();
            $(
                let since = came_with(stringify!($name), stringify!($field));
                note(out, "    ", &[$(stringify!($f)),*], since);
                writeln!(out, "    {} {};", c_type(stringify!($ty)), stringify!($field)).unwrap();
            )*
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
        let is_comment = |line: &&str| line.trim_start().starts_with(['/', '*']);
        let lines = header.lines().filter(|line| !is_comment(line));
        // 导出标记不改变声明。 / The export mark does not change the declaration.
        let mut lines = lines.map(|line| line.strip_prefix("BAMBOO_EXPORT ").unwrap_or(line));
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
        // 宿主自己分配、按指针交给插件的，长在末尾也不碍旧插件读前面。
        // Allocated by the host and lent by pointer, so older plugins still read its prefix.
        let lent = name == "BambooPermissionSubject";
        let extensible = name != "BambooEventHeader"
            && (lent
                || fields.first().is_some_and(|field| {
                    matches!(field.trim(), "uint32_t size;" | "BambooEventHeader header;")
                }));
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

/// 1.4 起的记录不留看不见的空洞：C 和别的语言的绑定照字段抄就对，日后也不会有人往空洞里塞字段。
/// Records since 1.4 have no hidden padding: other bindings can copy the fields as listed, and no
/// later field can slip into a hole.
#[test]
#[cfg(target_pointer_width = "64")]
fn records_since_1_4_spell_out_their_padding() {
    use mc_bamboo_plugin_abi::*;
    use std::mem::{offset_of, size_of};
    const FROZEN: &str = include_str!("snapshots/bamboo_plugin_1_3.h");
    // 老记录里只看新加的那一段。 / Only the appended part of older records counts.
    let mut checked = 0;
    let mut check = |name: &str, fields: &[(usize, usize)], size: usize| {
        let old = FROZEN
            .split_once(&format!("typedef struct Bamboo{name} {{\n"))
            .map_or(0, |(_, rest)| {
                rest.split_once('}').unwrap().0.lines().count()
            });
        if old == fields.len() || name == "HostTable" {
            return;
        }
        checked += 1;
        let ends = fields[1..].iter().map(|field| field.0).chain([size]);
        for (index, (&(offset, bytes), end)) in fields.iter().zip(ends).enumerate().skip(old) {
            assert_eq!(offset + bytes, end, "hole in {name} after field {index}");
        }
    };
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
            check(
                stringify!($record),
                &[$( (offset_of!($record, $field), size_of::<$ty>()) ),*],
                size_of::<$record>(),
            );
        };
    }
    records!();
    assert!(checked >= 42, "{checked}");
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
