//! 测试用：听到 `trap` 就 panic。 / Test fixture: panics on hearing `trap`.
const ID: &str = "trap";

fn fail(_: &mut Event) -> Result<(), Status> {
    panic!("the trap fixture gave up");
}

include!("faulty.rs");
