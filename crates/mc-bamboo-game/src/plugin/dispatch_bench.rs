//! 冻结表跨原生入口的开销；release 下手动运行。 / Measure frozen native dispatch in release.
use super::*;
use std::{hint::black_box, time::Instant};

#[test]
#[ignore = "release 微基准 / release microbenchmark"]
fn dispatch_bench() {
    let table = mc_bamboo_plugin::noop();
    let lease = Lease::default();
    let rounds = 2_000_000;
    let player = PlayerId(123);
    let message = "hello, world";
    let pos = BlockPos::new(-12, 64, 32);
    let dim = DimId::Overworld;
    let state = BlockState(123);
    macro_rules! measure {
        ($ty:ident $(, $field:ident: $value:expr)*) => {{
            let make = || abi::$ty {
                header: header::<abi::$ty>(),
                player: handle(black_box(player)),
                $($field: $value,)*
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
    measure!(PlayerJoin);
    measure!(PlayerQuit);
    measure!(PlayerChat, text: abi::Str::borrowed(black_box(message)));
    measure!(PlayerCommand, text: abi::Str::borrowed(black_box(message)));
    measure!(BlockBreak, dimension: black_box(dim).index() as u64, pos: position(black_box(pos)),
        previous: u64::from(black_box(state).0));
    measure!(BlockPlace, dimension: black_box(dim).index() as u64, pos: position(black_box(pos)),
        previous: u64::from(black_box(state).0), placed: u64::from(black_box(BlockState(456)).0));
    measure!(BucketFill, dimension: black_box(8), pos: position(black_box(pos)), previous: black_box(8), proposed: black_box(8), item: black_box(1), hand: black_box(1));
    measure!(BucketEmpty, dimension: black_box(8), pos: position(black_box(pos)), previous: black_box(8), proposed: black_box(8), item: black_box(1), hand: black_box(1));
    measure!(UseBlock, dimension: black_box(8), pos: position(black_box(pos)), face: black_box(1), hand: black_box(1), item: black_box(1));
    measure!(UseAir, dimension: black_box(8), pos: position(black_box(pos)), hand: black_box(1), item: black_box(1));
    measure!(UseEntity, dimension: black_box(8), pos: position(black_box(pos)), entity: black_box(1), hand: black_box(1), item: black_box(1));
    measure!(SignEdit, dimension: black_box(8), pos: position(black_box(pos)), side: black_box(1), first: abi::Str::borrowed(black_box(message)), second: abi::Str::borrowed(black_box(message)), third: abi::Str::borrowed(black_box(message)), fourth: abi::Str::borrowed(black_box(message)));
}
