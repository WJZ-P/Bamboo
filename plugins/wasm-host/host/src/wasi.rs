//! guest 能用到的那一点系统接口：空的环境变量、时钟和随机数。其余的系统导入（文件、网络、
//! 标准输入输出、退出进程等）一律定义成一调用就 trap。
//!
//! The little system interface guests get: an empty environment, clocks and random numbers.
//! Every other system import (files, sockets, standard streams, exiting and so on) is
//! defined to trap when called.
use crate::state::State;
use std::{
    hash::{BuildHasher, Hasher, RandomState},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use wasmtime::{
    Engine, Result,
    component::{Component, Linker, Val},
};

/// 不是密码学随机数：进程内随机种子的散列序列。
/// Not cryptographic: a hash sequence keyed by a per-process random seed.
fn random() -> u64 {
    static SEED: OnceLock<RandomState> = OnceLock::new();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut hasher = SEED.get_or_init(RandomState::new).build_hasher();
    hasher.write_u64(NEXT.fetch_add(1, Ordering::Relaxed));
    hasher.finish()
}

fn random_bytes(len: u64) -> Result<Vec<u8>> {
    if len > 1 << 16 {
        return Err(wasmtime::Error::msg("too many random bytes requested"));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    while bytes.len() < len as usize {
        let word = random().to_le_bytes();
        let take = word.len().min(len as usize - bytes.len());
        bytes.extend_from_slice(&word[..take]);
    }
    Ok(bytes)
}

fn monotonic() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

fn datetime(seconds: u64, nanoseconds: u32) -> Val {
    Val::Record(vec![
        ("seconds".into(), Val::U64(seconds)),
        ("nanoseconds".into(), Val::U32(nanoseconds)),
    ])
}

/// 按组件实际导入的接口名（带它自己的版本号）定义能用的那几个，再把剩下的都定义成 trap。
/// Define the usable interfaces under the exact versioned names the component imports,
/// then make everything left trap.
pub(crate) fn define(
    linker: &mut Linker<State>,
    component: &Component,
    engine: &Engine,
) -> Result<()> {
    let names: Vec<String> = component
        .component_type()
        .imports(engine)
        .map(|(name, _)| name.to_owned())
        .collect();
    for name in &names {
        let interface = name.split('@').next().unwrap_or(name);
        match interface {
            "wasi:cli/environment" => {
                let mut instance = linker.instance(name)?;
                instance.func_wrap("get-environment", |_, ()| {
                    Ok((Vec::<(String, String)>::new(),))
                })?;
                instance.func_wrap("get-arguments", |_, ()| Ok((Vec::<String>::new(),)))?;
                instance.func_wrap("initial-cwd", |_, ()| Ok((None::<String>,)))?;
            }
            "wasi:random/random" => {
                let mut instance = linker.instance(name)?;
                instance.func_wrap("get-random-u64", |_, ()| Ok((random(),)))?;
                instance.func_wrap("get-random-bytes", |_, (len,): (u64,)| {
                    Ok((random_bytes(len)?,))
                })?;
            }
            "wasi:random/insecure" => {
                let mut instance = linker.instance(name)?;
                instance.func_wrap("get-insecure-random-u64", |_, ()| Ok((random(),)))?;
                instance.func_wrap("get-insecure-random-bytes", |_, (len,): (u64,)| {
                    Ok((random_bytes(len)?,))
                })?;
            }
            "wasi:random/insecure-seed" => {
                linker
                    .instance(name)?
                    .func_wrap("insecure-seed", |_, ()| Ok(((random(), random()),)))?;
            }
            "wasi:clocks/monotonic-clock" => {
                let mut instance = linker.instance(name)?;
                instance.func_wrap("now", |_, ()| Ok((monotonic(),)))?;
                instance.func_wrap("resolution", |_, ()| Ok((1u64,)))?;
            }
            "wasi:clocks/wall-clock" => {
                let mut instance = linker.instance(name)?;
                instance.func_new("now", |_, _, _, results| {
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default();
                    results[0] = datetime(now.as_secs(), now.subsec_nanos());
                    Ok(())
                })?;
                instance.func_new("resolution", |_, _, _, results| {
                    results[0] = datetime(0, 1);
                    Ok(())
                })?;
            }
            _ => {}
        }
    }
    linker.define_unknown_imports_as_traps(component)
}
