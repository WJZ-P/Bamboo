//! 交给真的 C 和 C++ 编译器：头文件编得过，每个字段的位置都和 Rust 这边一样。
//! Hands the header to real C and C++ compilers: it compiles, and every field sits where Rust
//! puts it.
include!("../src/contract.rs");

use mc_bamboo_plugin_abi::*;
use std::fmt::Write;

/// 数字在 C 里的写法，超出有符号 64 位的要带后缀，不然编译器会警告。
/// A number as C spells it. One beyond signed 64 bits needs a suffix or compilers warn.
fn literal(value: impl std::fmt::Display) -> String {
    let text = value.to_string();
    let unsigned = text.parse::<u64>().is_ok_and(|n| i64::try_from(n).is_err());
    text + if unsigned { "ULL" } else { "" }
}

/// 每条布局写成一个数组类型，条件不成立时长度是负数，哪种标准的编译器都会报错，报错里带名字。
/// One array type per fact; its length is negative when the fact is false, which every standard
/// of C and C++ rejects while naming the field.
fn assertions() -> (String, usize) {
    let mut out = String::new();
    // 量对齐用的结构，每个记录一个。 / One struct per record, to measure its alignment.
    let mut structs = String::from("#include \"bamboo_plugin.h\"\n");
    let mut facts = 0;
    let mut check = |name: &str, fact: String| {
        facts += 1;
        writeln!(out, "typedef char {name}[({fact}) ? 1 : -1];").unwrap();
    };
    macro_rules! number {
        ($(#[$d:meta])* $name:ident: $ty:ty = $value:expr) => {
            check(
                concat!("value_of_", stringify!($name)),
                format!("BAMBOO_{} == {}", stringify!($name), literal($name)),
            );
        };
    }
    macro_rules! status {
        ($($name:ident = $value:literal),* $(,)?) => {$(
            check(
                concat!("value_of_", stringify!($name)),
                format!("BAMBOO_{} == {}", stringify!($name), Status::$name.0),
            );
        )*};
    }
    macro_rules! alias {
        ($(#[$d:meta])* $name:ident = $ty:ty) => {
            check(
                concat!("size_of_", stringify!($name)),
                format!(
                    "sizeof(Bamboo{}) == {}",
                    stringify!($name),
                    size_of::<$name>()
                ),
            );
        };
    }
    macro_rules! callback {
        ($(#[$d:meta])* $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty) => {
            check(
                concat!("size_of_", stringify!($name)),
                format!(
                    "sizeof(Bamboo{}) == {}",
                    stringify!($name),
                    size_of::<$name>()
                ),
            );
        };
    }
    macro_rules! record {
        ($(#[$d:meta])* $name:ident { $($(#[$f:meta])* $field:ident: $ty:ty),* $(,)? }) => {
            check(
                concat!("size_of_", stringify!($name)),
                format!("sizeof(Bamboo{}) == {}", stringify!($name), size_of::<$name>()),
            );
            writeln!(
                structs,
                "struct after_byte_{0} {{ char byte; Bamboo{0} value; }};",
                stringify!($name)
            )
            .unwrap();
            // 排在一个字节后面的位置就是对齐。 / The offset after one byte is the alignment.
            check(
                concat!("align_of_", stringify!($name)),
                format!(
                    "offsetof(struct after_byte_{}, value) == {}",
                    stringify!($name),
                    align_of::<$name>()
                ),
            );
            $(check(
                concat!(stringify!($name), "_", stringify!($field)),
                format!(
                    "offsetof(Bamboo{}, {}) == {} && sizeof(((Bamboo{} *)0)->{}) == {}",
                    stringify!($name),
                    stringify!($field),
                    std::mem::offset_of!($name, $field),
                    stringify!($name),
                    stringify!($field),
                    size_of::<$ty>()
                ),
            );)*
        };
    }
    records!();
    (structs + &out, facts)
}

/// 本机的编译器，没装时是 `None`。 / The compiler of this machine, or `None` without one.
fn compiler(cpp: bool, out: &std::path::Path) -> Option<cc::Tool> {
    let (arch, os) = (std::env::consts::ARCH, std::env::consts::OS);
    let target = match os {
        "macos" => format!("{arch}-apple-darwin"),
        "windows" if cfg!(target_env = "gnu") => format!("{arch}-pc-windows-gnu"),
        "windows" => format!("{arch}-pc-windows-msvc"),
        _ => format!("{arch}-unknown-linux-gnu"),
    };
    let tool = cc::Build::new()
        .cpp(cpp)
        .cargo_metadata(false)
        .target(&target)
        .host(&target)
        .opt_level(0)
        .out_dir(out)
        .try_get_compiler()
        .ok()?;
    // 找到名字不等于装了，问得出话才算。 / A name is not an installation; it has to answer.
    tool.to_command()
        .arg(if tool.is_like_msvc() {
            "/?"
        } else {
            "--version"
        })
        .output()
        .ok()
        .filter(|answer| answer.status.success())?;
    Some(tool)
}

fn compile(tool: &cc::Tool, dir: &std::path::Path, source: &std::path::Path) -> Result<(), String> {
    let include = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("include");
    let mut command = tool.to_command();
    command.current_dir(dir);
    if tool.is_like_msvc() {
        // 报错要带上那一行源码，字段名才看得到。 / Errors quote the line, which names the field.
        command.args(["/nologo", "/WX", "/Zs", "/utf-8", "/diagnostics:caret"]);
    } else {
        command.args(["-Wall", "-Wextra", "-Werror", "-fsyntax-only"]);
    }
    let answer = command
        .arg("-I")
        .arg(include)
        .arg(source)
        .output()
        .map_err(|e| e.to_string())?;
    if answer.status.success() {
        return Ok(());
    }
    Err([answer.stdout, answer.stderr]
        .map(|text| String::from_utf8_lossy(&text).into_owned())
        .concat())
}

#[test]
fn a_real_compiler_agrees_on_every_field() {
    let (source, count) = assertions();
    assert!(count > 2000, "only {count} facts");
    let dir = tempfile::tempdir().unwrap();
    for (cpp, name) in [(false, "layout.c"), (true, "layout.cpp")] {
        let Some(tool) = compiler(cpp, dir.path()) else {
            // CI 在 Linux 和 Windows 上跑这一项，都有编译器，不许悄悄跳过；macOS 只在开发机上跑。
            // CI runs this on Linux and Windows, which have compilers, so never skip there.
            // macOS is only covered on development machines.
            assert!(std::env::var_os("CI").is_none(), "no compiler for {name}");
            eprintln!("skipped {name}: no C or C++ compiler found, set CC or CXX to use one");
            continue;
        };
        let path = dir.path().join(name);
        std::fs::write(&path, &source).unwrap();
        compile(&tool, dir.path(), &path).unwrap();
        // 错一个字节也得报出是哪个字段。 / One byte off is reported by field name.
        let wrong = source.replacen(
            "offsetof(BambooPlayerInfo, dimension) == 16",
            "offsetof(BambooPlayerInfo, dimension) == 17",
            1,
        );
        assert_ne!(wrong, source);
        std::fs::write(&path, wrong).unwrap();
        let told = compile(&tool, dir.path(), &path).unwrap_err();
        assert!(told.contains("PlayerInfo_dimension"), "{told}");
        println!("{name}: {count} facts agree");
    }
}
