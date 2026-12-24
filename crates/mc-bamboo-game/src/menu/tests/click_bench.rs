//! 没有插件时点击、开关和每刻同步的计时。平时不跑，改动点击路径以后拿前后两棵树交替跑：
//! Timings of clicks, opening and per-tick sync without plugins, run by hand on alternating trees:
//!
//! ```text
//! cargo test --release -p mc-bamboo-game --lib -- --ignored --nocapture --test-threads 1 click_bench
//! ```
use super::*;

/// 每轮的次数和轮数；报各轮每次调用线程 CPU 纳秒的中位数。
/// Calls per round and rounds; the median thread CPU nanoseconds per call is reported.
fn report(name: &str, calls: u32, fixture: &mut Fixture, mut call: impl FnMut(&mut Fixture)) {
    let mut rounds: Vec<(u128, u128)> = (0..21)
        .map(|_| {
            let (cpu, wall) = (crate::lag::thread_cpu().unwrap(), std::time::Instant::now());
            for _ in 0..calls {
                call(fixture);
            }
            let spent = crate::lag::thread_cpu().unwrap() - cpu;
            let calls = u128::from(calls);
            let round = (spent.as_nanos() / calls, wall.elapsed().as_nanos() / calls);
            fixture.region.links.flush();
            fixture.sink.0.lock().unwrap().bytes.clear();
            round
        })
        .collect();
    rounds.sort_unstable();
    let cpu = rounds[rounds.len() / 2].0;
    rounds.sort_unstable_by_key(|round| round.1);
    println!(
        "{name}: cpu {cpu} ns, wall {} ns",
        rounds[rounds.len() / 2].1
    );
}

fn survival() -> Fixture {
    let mut fixture = Fixture::new();
    let id = fixture.id;
    fixture.region.players.get_mut(&id).unwrap().game_mode = GameMode::Survival;
    fixture
}

#[test]
#[ignore = "timing loop, run by hand"]
fn click_bench() {
    use ContainerInput::{Pickup, QuickMove};
    let pos = Fixture::chest_pos();
    let mut chest = survival();
    chest.place(pos, blocks::CHEST);
    chest.open(pos);
    *chest.inventory_slot(9) = ItemStack::new(items::DIAMOND, 20);
    report("chest pickup and place", 2_000, &mut chest, |f| {
        f.click(27, 0, Pickup);
        f.click(27, 0, Pickup);
    });
    report("chest shift in and out", 2_000, &mut chest, |f| {
        f.click(27, 0, QuickMove);
        f.click(0, 0, QuickMove);
        let id = f.id;
        let slots = &mut f.region.players.get_mut(&id).unwrap().inventory.slots;
        slots[44] = ItemStack::empty();
        slots[9] = ItemStack::new(items::DIAMOND, 20);
    });
    report("menu tick", 2_000, &mut chest, |f| tick(&mut f.region));
    report("chest close and open", 500, &mut chest, |f| {
        let id = f.id;
        on_close_request(&mut f.region, id);
        f.open(pos);
    });
    let mut table = survival();
    table.place(pos, blocks::CRAFTING_TABLE);
    table.open(pos);
    report("table craft one", 500, &mut table, |f| {
        *f.inventory_slot(36) = ItemStack::new(items::OAK_LOG, 1);
        *f.inventory_slot(37) = ItemStack::empty();
        f.click(37, 0, Pickup);
        f.click(1, 0, Pickup);
        f.click(0, 0, Pickup);
        f.click(38, 0, Pickup);
    });
    let mut own = survival();
    report("inventory pickup and place", 2_000, &mut own, |f| {
        *f.inventory_slot(20) = ItemStack::new(items::DIAMOND, 5);
        click_inventory(f, 20, 0, Pickup);
        click_inventory(f, 20, 0, Pickup);
    });
}
