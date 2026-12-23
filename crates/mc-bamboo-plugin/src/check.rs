//! 不加载，只看文件就知道一个动态库能不能用：哪个系统、哪种 CPU、有没有插件入口、要多新的 glibc。
//! 只读传进来的字节，每次取数都先看够不够长，坏文件不会 panic。
//!
//! Tells from the bytes alone whether a library can work here: its system, CPU, plugin entry and
//! the glibc it needs. Nothing is loaded and every read is bounds-checked, so damaged files are
//! only refused.

use crate::{TARGET, facts::BadLibrary};

const ENTRY: &str = "bamboo_plugin_v1";

struct Library {
    system: &'static str,
    /// 目标三元组的第一段，不认识的是空的。 / First part of the target triple, empty if unknown.
    cpu: &'static str,
    entry: bool,
    glibc: Option<(u32, u32)>,
}

/// 这个库在本机上装不了的原因和看到的东西；看不出毛病是空的。
/// Why this library cannot load on this machine and what was found; none when it looks fine.
pub(crate) fn problem(data: &[u8]) -> Option<(BadLibrary, String)> {
    problem_on(data, TARGET, host_glibc())
}

fn problem_on(data: &[u8], target: &str, host: Option<(u32, u32)>) -> Option<(BadLibrary, String)> {
    let Some(library) = inspect(data) else {
        return Some((BadLibrary::System, String::new()));
    };
    if !target.contains(library.system) {
        return Some((BadLibrary::System, library.system.to_owned()));
    }
    if !target.starts_with(library.cpu) || library.cpu.is_empty() {
        return Some((BadLibrary::Cpu, library.cpu.to_owned()));
    }
    if !library.entry {
        return Some((BadLibrary::Entry, String::new()));
    }
    let (needs, has) = library.glibc.zip(host)?;
    (needs > has).then(|| (BadLibrary::Glibc, format!("{}.{}", needs.0, needs.1)))
}

/// 本机的 glibc。 / The glibc of this machine.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn host_glibc() -> Option<(u32, u32)> {
    unsafe extern "C" {
        fn gnu_get_libc_version() -> *const std::ffi::c_char;
    }
    let version = unsafe { std::ffi::CStr::from_ptr(gnu_get_libc_version()) };
    version_of(version.to_bytes())
}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn host_glibc() -> Option<(u32, u32)> {
    None
}

fn inspect(data: &[u8]) -> Option<Library> {
    let (system, cpu, entry, glibc);
    if data.starts_with(b"\x7fELF\x02\x01") {
        system = "linux";
        cpu = cpu_of(u16_at(data, 0, 18), [62, 183]);
        let symbols = elf_symbols(data);
        entry = symbols.as_ref().is_some_and(|symbols| symbols.entry);
        glibc = symbols.and_then(|symbols| newest_glibc(symbols.names));
    } else if data.starts_with(b"MZ") {
        let pe = u32_at(data, 0, 60)? as usize;
        if bytes(data, pe, 0) != Some(*b"PE\0\0") {
            return None;
        }
        system = "windows";
        cpu = cpu_of(u16_at(data, pe, 4), [0x8664, 0xAA64]);
        entry = pe_exports(data, pe).unwrap_or(false);
        glibc = None;
    } else if data.starts_with(&0xFEED_FACF_u32.to_le_bytes()) {
        system = "apple";
        // CPU 编号的低 16 位就够分辨，高位是「64 位」的标志。
        // The low half tells the CPUs apart; the high half only says 64-bit.
        cpu = cpu_of(u16_at(data, 0, 4), [7, 12]);
        entry = mac_exports(data).unwrap_or(false);
        glibc = None;
    } else {
        return None;
    }
    Some(Library {
        system,
        cpu,
        entry,
        glibc,
    })
}

fn cpu_of(machine: Option<u16>, [x86, arm]: [u16; 2]) -> &'static str {
    match machine {
        Some(m) if m == x86 => "x86_64",
        Some(m) if m == arm => "aarch64",
        _ => "",
    }
}

// 下面几个从 `base + field` 处取数；`base` 是文件里写的，可能大得离谱。
// These read at `base + field`, where `base` comes from the file and may be absurd.
fn bytes<const N: usize>(data: &[u8], base: usize, field: usize) -> Option<[u8; N]> {
    let at = base.checked_add(field)?;
    data.get(at..at.checked_add(N)?)?.try_into().ok()
}
fn u16_at(data: &[u8], base: usize, field: usize) -> Option<u16> {
    bytes(data, base, field).map(u16::from_le_bytes)
}
fn u32_at(data: &[u8], base: usize, field: usize) -> Option<u32> {
    bytes(data, base, field).map(u32::from_le_bytes)
}
fn u64_at(data: &[u8], base: usize, field: usize) -> Option<usize> {
    bytes(data, base, field).and_then(|b| u64::from_le_bytes(b).try_into().ok())
}
fn named(data: &[u8], at: usize, name: &str) -> bool {
    let end = at.saturating_add(name.len());
    data.get(at..end) == Some(name.as_bytes()) && data.get(end) == Some(&0)
}

struct Symbols<'a> {
    entry: bool,
    names: &'a [u8],
}

fn elf_symbols(data: &[u8]) -> Option<Symbols<'_>> {
    const DYNSYM: u32 = 11;
    let (table, size) = (u64_at(data, 0, 40)?, usize::from(u16_at(data, 0, 58)?));
    let section = |i: usize| table.checked_add(i.checked_mul(size)?);
    let content = |at: usize| {
        let (start, len) = (u64_at(data, at, 24)?, u64_at(data, at, 32)?);
        data.get(start..start.checked_add(len)?)
    };
    for i in 0..usize::from(u16_at(data, 0, 60)?) {
        let at = section(i)?;
        if u32_at(data, at, 4)? != DYNSYM {
            continue;
        }
        let names = content(section(u32_at(data, at, 40)? as usize)?)?;
        let entry = content(at)?.as_chunks::<24>().0.iter().any(|s| {
            let defined = s[6..8] != [0, 0];
            defined && named(names, u32_at(s, 0, 0).unwrap_or(0) as usize, ENTRY)
        });
        return Some(Symbols { entry, names });
    }
    None
}

fn pe_exports(data: &[u8], pe: usize) -> Option<bool> {
    let header = pe.checked_add(24)?;
    let sections = header.checked_add(u16_at(data, pe, 20)?.into())?;
    let count = usize::from(u16_at(data, pe, 6)?);
    // 表里写的是装进内存以后的地址，换成文件里的位置。
    // Addresses are those in memory; turn them into places in the file.
    let locate = |address: u32| {
        (0..count).find_map(|i| {
            let at = i * 40;
            let start = u32_at(data, sections, at + 12)?;
            let inside = address.checked_sub(start)?;
            let here = inside < u32_at(data, sections, at + 16)?;
            let raw = u32_at(data, sections, at + 20)?;
            here.then(|| raw.checked_add(inside))?.map(|n| n as usize)
        })
    };
    let table = u32_at(data, header, 112)?;
    if table == 0 {
        return Some(false);
    }
    let table = locate(table)?;
    let names = locate(u32_at(data, table, 32)?)?;
    // 坏文件能写四十亿个名字；真的导出表最多 65,536 个。
    // A damaged file may claim billions of names; a real table holds at most 65,536.
    let total = (u32_at(data, table, 24)? as usize).min(1 << 16);
    Some((0..total).any(|i| {
        let name = u32_at(data, names, i * 4).and_then(locate);
        name.is_some_and(|at| named(data, at, ENTRY))
    }))
}

fn mac_exports(data: &[u8]) -> Option<bool> {
    const SYMTAB: u32 = 2;
    let mut at = 32usize;
    for _ in 0..u32_at(data, 0, 16)? {
        if u32_at(data, at, 0)? == SYMTAB {
            let start = u32_at(data, at, 8)? as usize;
            let len = (u32_at(data, at, 12)? as usize).checked_mul(16)?;
            let names = u32_at(data, at, 16)? as usize;
            let symbols = data.get(start..start.checked_add(len)?)?;
            return Some(symbols.as_chunks::<16>().0.iter().any(|s| {
                // 对外可见、不是私有外部符号、有定义。 / External, not private, defined.
                let shown = s[4] & 0x01 != 0 && s[4] & 0x10 == 0 && s[4] & 0x0e != 0;
                let name = names.saturating_add(u32_at(s, 0, 0).unwrap_or(0) as usize);
                // 这里的名字前面多一个下划线。 / Names here have a leading underscore.
                shown && data.get(name) == Some(&b'_') && named(data, name + 1, ENTRY)
            }));
        }
        at = at.checked_add(u32_at(data, at, 4)?.max(8) as usize)?;
    }
    Some(false)
}

/// 符号名字表里要的最高的 glibc。 / The newest glibc asked for among the symbol names.
fn newest_glibc(names: &[u8]) -> Option<(u32, u32)> {
    names
        .split(|&byte| byte == 0)
        .filter_map(|name| version_of(name.strip_prefix(b"GLIBC_")?))
        .max()
}

fn version_of(text: &[u8]) -> Option<(u32, u32)> {
    let mut parts = std::str::from_utf8(text).ok()?.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// 手拼的最小的库，够这里看的。 / Minimal libraries put together by hand, enough to be read here.
#[cfg(test)]
pub(crate) mod samples {
    /// 在本机上看起来没毛病的库，`salt` 让内容不同。
    /// A library that looks fine on this machine; `salt` makes its content differ.
    pub(crate) fn native(salt: &str) -> Vec<u8> {
        let arm = cfg!(target_arch = "aarch64");
        let mut library = if cfg!(windows) {
            pe(if arm { 0xAA64 } else { 0x8664 }, b"bamboo_plugin_v1\0")
        } else if cfg!(target_vendor = "apple") {
            mac(if arm { 12 } else { 7 }, b"_bamboo_plugin_v1\0")
        } else {
            elf(if arm { 183 } else { 62 }, b"bamboo_plugin_v1\0", true)
        };
        library.extend(salt.as_bytes());
        library
    }

    fn put(file: &mut Vec<u8>, at: usize, bytes: &[u8]) {
        if file.len() < at + bytes.len() {
            file.resize(at + bytes.len(), 0);
        }
        file[at..at + bytes.len()].copy_from_slice(bytes);
    }

    pub(super) fn elf(machine: u16, names: &[u8], defined: bool) -> Vec<u8> {
        let mut file = b"\x7fELF\x02\x01".to_vec();
        put(&mut file, 18, &machine.to_le_bytes());
        put(&mut file, 40, &64u64.to_le_bytes());
        put(&mut file, 58, &64u16.to_le_bytes());
        put(&mut file, 60, &2u16.to_le_bytes());
        let sections = [(11u32, 1u32, 192u64, 24), (3, 0, 216, names.len() as u64)];
        for (index, (kind, link, start, len)) in sections.into_iter().enumerate() {
            let at = 64 * (index + 1);
            put(&mut file, at + 4, &kind.to_le_bytes());
            put(&mut file, at + 24, &start.to_le_bytes());
            put(&mut file, at + 32, &len.to_le_bytes());
            put(&mut file, at + 40, &link.to_le_bytes());
        }
        put(&mut file, 192 + 6, &[defined.into()]);
        put(&mut file, 216, names);
        file
    }

    pub(super) fn mac(cpu: u32, name: &[u8]) -> Vec<u8> {
        let mut file = 0xFEED_FACF_u32.to_le_bytes().to_vec();
        put(&mut file, 4, &(0x0100_0000 | cpu).to_le_bytes());
        put(&mut file, 16, &1u32.to_le_bytes());
        for (index, word) in [2u32, 24, 56, 1, 72, name.len() as u32].iter().enumerate() {
            put(&mut file, 32 + 4 * index, &word.to_le_bytes());
        }
        put(&mut file, 56 + 4, &[0x0f]);
        put(&mut file, 72, name);
        file
    }

    pub(super) fn pe(machine: u16, name: &[u8]) -> Vec<u8> {
        const RVA: u32 = 0x1000;
        let mut file = b"MZ".to_vec();
        put(&mut file, 60, &64u32.to_le_bytes());
        put(&mut file, 64, b"PE\0\0");
        put(&mut file, 68, &machine.to_le_bytes());
        put(&mut file, 70, &1u16.to_le_bytes());
        put(&mut file, 84, &240u16.to_le_bytes());
        put(&mut file, 88 + 112, &RVA.to_le_bytes());
        put(&mut file, 328 + 12, &RVA.to_le_bytes());
        put(&mut file, 328 + 16, &512u32.to_le_bytes());
        put(&mut file, 328 + 20, &400u32.to_le_bytes());
        put(&mut file, 400 + 24, &1u32.to_le_bytes());
        put(&mut file, 400 + 32, &(RVA + 40).to_le_bytes());
        put(&mut file, 400 + 40, &(RVA + 44).to_le_bytes());
        put(&mut file, 400 + 44, name);
        file
    }
}

#[cfg(test)]
mod tests {
    use super::{samples::*, *};

    #[test]
    fn broken_files_are_refused_without_panicking() {
        assert_eq!(problem(b"hello"), Some((BadLibrary::System, String::new())));
        for start in [
            &b"\x7fELF\x02\x01"[..],
            b"MZ",
            &0xFEED_FACF_u32.to_le_bytes(),
        ] {
            for fill in [0, 1, 0x40, 0x7f, 0xff] {
                for len in 0..300 {
                    let mut data = start.to_vec();
                    data.resize(start.len() + len, fill);
                    let _ = inspect(&data);
                }
            }
        }
    }

    /// 截断和改坏一个真的库，哪里坏都不会 panic。 / Damage to a real library never panics.
    #[test]
    fn a_real_library_may_be_cut_or_damaged_anywhere() {
        let program = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        // 测试程序是给这台机器的，只是没有入口。 / The test program fits but has no entry.
        assert_eq!(problem(&program), Some((BadLibrary::Entry, String::new())));
        for len in (0..4096).step_by(7) {
            let _ = inspect(&program[..len.min(program.len())]);
        }
        let mut damaged = program;
        for at in (0..1024.min(damaged.len())).step_by(3) {
            let was = std::mem::replace(&mut damaged[at], 0xff);
            let _ = inspect(&damaged);
            damaged[at] = was;
        }
    }

    #[test]
    fn each_reason_is_told_apart() {
        const LINUX: &str = "x86_64-unknown-linux-gnu";
        let names = b"bamboo_plugin_v1\0GLIBC_2.17\0GLIBC_2.4\0GLIBC_PRIVATE\0GLIBC_2.35\0";
        let good = elf(62, names, true);
        let on = |data: &[u8], target, glibc| problem_on(data, target, glibc);
        assert_eq!(on(&good, LINUX, Some((2, 35))), None);
        assert_eq!(on(&good, LINUX, None), None);
        assert_eq!(
            on(&good, LINUX, Some((2, 31))),
            Some((BadLibrary::Glibc, "2.35".into()))
        );
        assert_eq!(
            on(&good, "x86_64-pc-windows-msvc", None),
            Some((BadLibrary::System, "linux".into()))
        );
        assert_eq!(
            on(&elf(183, names, true), LINUX, None),
            Some((BadLibrary::Cpu, "aarch64".into()))
        );
        assert_eq!(
            on(&elf(62, names, false), LINUX, None),
            Some((BadLibrary::Entry, String::new()))
        );
        let entry = b"bamboo_plugin_v1\0";
        for (file, target, other) in [
            (pe(0x8664, entry), "x86_64-pc-windows-msvc", false),
            (
                pe(0x8664, b"something_else\0"),
                "x86_64-pc-windows-msvc",
                true,
            ),
            (
                mac(12, b"_bamboo_plugin_v1\0"),
                "aarch64-apple-darwin",
                false,
            ),
            (mac(12, b"_something_else\0"), "aarch64-apple-darwin", true),
        ] {
            let found = on(&file, target, None).map(|(why, _)| why);
            assert_eq!(found, other.then_some(BadLibrary::Entry), "{target}");
        }
        assert_eq!(problem(&native("")), None);
    }
}
