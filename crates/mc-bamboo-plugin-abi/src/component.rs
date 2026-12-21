//! Private bridge between the server loader and its Wasmtime adapter. The extension is
//! passed only to wasm_host. No native function pointer is exposed to component memory.
use super::{LoadInfo, Status, Str};
use core::ffi::c_void;

#[repr(C)]
pub struct Bridge {
    pub base: LoadInfo,
    pub register: unsafe extern "C" fn(Str, Instance, *mut c_void) -> Status,
    pub current: extern "C" fn() -> u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Instance {
    pub index: u32,
    pub load: unsafe extern "C" fn(*mut c_void) -> Status,
    pub lifecycle: unsafe extern "C" fn(u32, u8) -> Status,
    pub failed: extern "C" fn(u32) -> u8,
}
