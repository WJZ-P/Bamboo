//! 冻结表跨原生入口的开销；release 下手动运行。 / Measure frozen native dispatch in release.
use super::*;
use std::{hint::black_box, time::Instant};

#[test]
#[ignore = "release 微基准 / release microbenchmark"]
fn dispatch_bench() {
    let table = mc_bamboo_plugin::noop();
    let lease = Lease::default();
    let rounds = 2_000_000;
    macro_rules! measure {
        ($ty:ty) => {{
            let make = || {
                let mut record = <$ty>::default();
                record.header = header::<$ty>();
                record
            };
            let start = Instant::now();
            for _ in 0..rounds {
                black_box(make());
            }
            let construction = start.elapsed().as_nanos() as f64 / f64::from(rounds);
            let mut event = make();
            let start = Instant::now();
            for _ in 0..rounds {
                black_box(unsafe {
                    table.dispatch(black_box(&mut event), &mut (), Some(black_box(&lease)))
                });
            }
            let dispatch = start.elapsed().as_nanos() as f64 / f64::from(rounds);
            println!(
                "{} construct={construction:.2} ns dispatch={dispatch:.2} ns",
                stringify!($ty)
            );
        }};
    }
    measure!(abi::PlayerJoin);
    measure!(abi::PlayerQuit);
    measure!(abi::PlayerChat);
    measure!(abi::PlayerCommand);
    measure!(abi::BlockBreak);
    measure!(abi::BlockPlace);
}
