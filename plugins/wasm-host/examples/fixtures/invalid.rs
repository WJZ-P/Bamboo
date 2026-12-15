//! 测试用：听到 `invalid` 就返回带未定义位的事件标志。
//! Test fixture: returns event flags with undefined bits on hearing `invalid`.
const ID: &str = "invalid";

fn fail(event: &mut Event) -> Result<(), Status> {
    event.set_flags(0x8001);
    Ok(())
}

include!("faulty.rs");
