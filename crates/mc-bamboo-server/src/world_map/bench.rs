//! 拿真的存档量画一遍要多久、缓存多大、开着不动花多少。`BAMBOO_REGIONS` 是一个 `region` 目录。
//!
//! What drawing a real save costs, how large its cache is, and what a map left open takes.
//! `BAMBOO_REGIONS` is a `region` folder.
//!
//! ```text
//! BAMBOO_REGIONS=... cargo test --release -p mc-bamboo-server world_map::bench -- --ignored --nocapture
//! ```

use std::os::unix::fs::symlink;

use super::*;

const OVERWORLD: &str = "minecraft:overworld";

/// 整个进程用掉的处理器秒数。 / CPU seconds taken by the whole process.
fn cpu() -> f64 {
    // SAFETY: 全零是合法的 `rusage`，系统只往里面写。
    // SAFETY: all zeros is a valid `rusage`, which the system only writes into.
    let usage = unsafe {
        let mut usage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    };
    [usage.ru_utime, usage.ru_stime]
        .map(|time| time.tv_sec as f64 + time.tv_usec as f64 / 1e6)
        .iter()
        .sum()
}

#[test]
#[ignore = "要给一个真的存档"]
fn drawing_a_real_save() {
    let regions = std::env::var_os("BAMBOO_REGIONS").expect("BAMBOO_REGIONS");
    let dir = tempfile::tempdir().unwrap();
    let world = dir.path().join("world");
    let folder = region_folder(&world, OVERWORLD);
    fs::create_dir_all(folder.parent().unwrap()).unwrap();
    symlink(fs::canonicalize(regions).unwrap(), &folder).unwrap();
    let map = WorldMap::default();
    let place = Place {
        server_dir: dir.path(),
        world_dir: &world,
        running: false,
    };
    let (start, before) = (Instant::now(), cpu());
    let index = loop {
        let index = map.index(place, OVERWORLD).unwrap();
        if index.pending == 0 {
            break index;
        }
        thread::sleep(Duration::from_millis(500));
    };
    let count = index.regions.len();
    let (wall, used) = (start.elapsed().as_secs_f64(), cpu() - before);
    let cached = files(&cache_root(dir.path()), usize::MAX);
    let size: u64 = cached.iter().map(|(_, meta)| meta.len()).sum();
    println!(
        "{count} regions: {wall:.1} s, {used:.2} CPU s, {:.1} MB of cache",
        size as f64 / 1e6
    );
    for level in 0..LEVELS {
        let start = Instant::now();
        let bytes: usize = index
            .regions
            .iter()
            .map(|&(x, z, _)| map.tile(place, OVERWORLD, level, x, z).unwrap())
            .map(|png| png.expect("都画好了").len())
            .sum();
        println!(
            "level {level}: {:.1} KB and {:.2} ms a tile",
            bytes as f64 / 1e3 / count as f64,
            start.elapsed().as_secs_f64() * 1e3 / count as f64
        );
        // 要看成什么样时留下来。 / Kept for a look at the result.
        if let Some(out) = std::env::var_os("BAMBOO_TILES") {
            for &(x, z, _) in &index.regions {
                let png = map.tile(place, OVERWORLD, level, x, z).unwrap().unwrap();
                fs::write(Path::new(&out).join(format!("{level}.{x}.{z}.png")), png).unwrap();
            }
        }
    }
    let before = cpu();
    for _ in 0..12 {
        thread::sleep(LOOK_EVERY);
        map.index(place, OVERWORLD).unwrap();
    }
    let idle = (cpu() - before) * 1e3 / 12.0;
    let (start, before) = (Instant::now(), cpu());
    let again = WorldMap::default().index(place, OVERWORLD).unwrap();
    println!(
        "asked again with nothing changed: {idle:.2} CPU ms; opened anew: {:.1} ms, {:.1} CPU ms",
        start.elapsed().as_secs_f64() * 1e3,
        (cpu() - before) * 1e3
    );
    assert_eq!((again.regions, again.pending), (index.regions, 0));
}
