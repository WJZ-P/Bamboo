//! 单线程固定区块的生成分账。每组单独起进程，避免缓存跨组命中。
//! Single-threaded generation totals. Run each case in a fresh process to isolate caches.
//!
//! 作用域各自独占计数，total 行按阶段求和。进程指令数只在支持的平台记录。
//! Exclusive scopes roll up into per-stage totals. Process instructions are platform-specific.
//!
//! 用 `pipeline-bench` 特性构建，再运行 `worldgen_alloc overworld on`。
//! 在工作树根目录运行 `worldgen_alloc runtime` 测量固定放挖与读盘。
//! Run `worldgen_alloc runtime` at the workspace root for fixed edits and disk loads.
//! 用 flight 测实际航线的独占开销，flight-cpu 关闭内部计数，只量整个任务。
//! Use flight for exclusive scopes, flight-cpu for whole jobs with inner counters off.
//! Build with `pipeline-bench` and run `worldgen_alloc overworld on`.

#[path = "support/counting_alloc.rs"]
mod counting_alloc;
#[path = "support/flight.rs"]
mod flight;
#[path = "support/runtime_columns.rs"]
mod runtime_columns;

use mc_bamboo_core::{DimId, scope_profile};
use mc_bamboo_game::{
    pipeline_bench::generate_column,
    world_options::{LevelType, WorldGenConfig},
};

#[cfg(target_os = "macos")]
fn instructions() -> u64 {
    // SAFETY: 全零是有效初值，内核按指定版本填充整个结构。
    // SAFETY: Zero is valid and the buffer matches the requested kernel ABI.
    unsafe {
        let mut info: libc::rusage_info_v4 = std::mem::zeroed();
        let status = libc::proc_pid_rusage(
            std::process::id() as libc::c_int,
            libc::RUSAGE_INFO_V4,
            (&raw mut info).cast(),
        );
        assert_eq!(status, 0);
        info.ri_instructions
    }
}

fn stage(name: &str) -> &'static str {
    match name {
        "surface" => "surface",
        "carver_mask" | "carver_apply" => "carvers",
        "features.structures" | "features.processor_lists_clone" => "structures",
        _ if name.starts_with("structures.")
            || name.starts_with("start:")
            || name.starts_with("place:") =>
        {
            "structures"
        }
        _ if name.starts_with("feature") || name.starts_with("placement.") => "features",
        _ if name.starts_with("light.") => "light",
        "column.build" | "batch" => "column",
        _ => "terrain",
    }
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mode = args.next();
    let flight = matches!(mode.as_deref(), Some("flight" | "flight-cpu"));
    let (dimension, offset) = match mode.as_deref() {
        Some("flight" | "flight-cpu") => (DimId::Overworld, 0),
        Some("runtime") => return runtime_columns::run(),
        Some("overworld") => (DimId::Overworld, 0),
        Some("nether") => (DimId::Nether, 0),
        Some("end") => (DimId::End, 100),
        _ => return Err("expected overworld, nether, end, runtime, flight or flight-cpu".into()),
    };
    let generate_structures = flight
        || match args.next().as_deref() {
            Some("on") => true,
            Some("off") => false,
            _ => return Err("expected on or off".into()),
        };
    let config = WorldGenConfig {
        seed: if flight { 0 } else { 20261116 },
        level_type: LevelType::Normal,
        dimension,
        generate_structures,
        ..Default::default()
    };
    scope_profile::reset();
    generate_column(&config, 1000, -1000)?;
    if mode.as_deref() == Some("flight-cpu") {
        scope_profile::disable();
        return flight::replay(&config, true);
    }
    #[cfg(target_os = "macos")]
    scope_profile::set_instruction_counter(Some(instructions));
    scope_profile::reset();
    {
        let _batch = scope_profile::scope("batch");
        if flight {
            flight::replay(&config, false)?;
        } else {
            for x in -2..2 {
                for z in -2..2 {
                    generate_column(&config, offset + x, z)?;
                }
            }
        }
    }
    scope_profile::disable();
    let mut rows = scope_profile::snapshot();
    rows.retain(|row| row.name != "(no scope)");
    assert!(
        rows.iter().any(|r| r.name == "surface"),
        "build without worldgen/perf"
    );
    rows.sort_by_key(|r| std::cmp::Reverse(r.allocs));
    println!("stage,scope,calls,allocs,bytes,instructions,nanos");
    let print = |stage: &str, name: &str, [calls, allocs, bytes, instructions, nanos]: [u64; 5]| {
        let retired = if cfg!(target_os = "macos") {
            instructions.to_string()
        } else {
            "NA".into()
        };
        println!("{stage},{name},{calls},{allocs},{bytes},{retired},{nanos}");
    };
    // 关闭结构时仍输出零行，便于按阶段直接对照。
    // Keep a zero total when structures are disabled so the stages line up.
    let mut totals = std::collections::BTreeMap::from([("structures", [0_u64; 5])]);
    for row in &rows {
        let name = stage(&row.name);
        let counts = [
            row.calls,
            row.allocs,
            row.bytes,
            row.instructions,
            row.nanos,
        ];
        print(name, &row.name, counts);
        let total = totals.entry(name).or_insert([0; 5]);
        for (sum, count) in total.iter_mut().zip(counts) {
            *sum += count;
        }
    }
    for (name, total) in totals {
        print(name, "total", total);
    }
    Ok(())
}
