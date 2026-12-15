//! 测试用：听到 `spin` 就死循环。 / Test fixture: loops forever on hearing `spin`.
const ID: &str = "spin";

fn fail(_: &mut Event) -> Result<(), Status> {
    let mut turns = 0u64;
    loop {
        turns = std::hint::black_box(turns.wrapping_add(1));
    }
}

include!("faulty.rs");
