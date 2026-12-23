//! guest 能用到的那一点系统接口，安全但什么都没有：空的环境变量和目录、时钟、随机数，标准输出进
//! 日志，标准输入立刻读完，睡眠立刻醒来。网络和文件的操作都回答「不支持」。于是 `println!`、
//! `File::open` 和别的语言的运行时都照常工作，而 guest 碰不到服务器。剩下的（退出进程等）一调用
//! 就 trap。
//!
//! The little system interface guests get, safe but empty: no environment variables or directories,
//! clocks, random numbers, standard output into the log, standard input at its end and sleeps that
//! wake at once. Network and file operations answer "not supported". So `println!`, `File::open`
//! and the runtimes of other languages work while a guest reaches nothing of the server. What is
//! left, such as exiting the process, traps when called.
use crate::{limits, state::State};
use mc_bamboo_plugin_abi as abi;
use std::{
    hash::{BuildHasher, Hasher, RandomState},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use wasmtime::{
    Engine, Result, StoreContextMut,
    component::{
        Component, ComponentType, Lift, Linker, LinkerInstance, Lower, Resource, ResourceType, Val,
        types::{ComponentFunc, ComponentItem, Type},
    },
};

struct Input;
struct Output;
struct IoError;
struct Pollable;
struct Descriptor;
struct TerminalInput;
struct TerminalOutput;

#[derive(ComponentType, Lift, Lower)]
#[component(variant)]
enum StreamError {
    #[component(name = "last-operation-failed")]
    #[allow(dead_code)]
    Failed(Resource<IoError>),
    #[component(name = "closed")]
    Closed,
}

/// 一次写入收多少字节，`check-write` 也这么答。超过的按 WASI 的规定 trap：宿主函数跑着的时候打断不了，
/// 一次塞几十兆会一直占着岛的线程。
/// Bytes accepted by one write, as `check-write` answers. More traps, as WASI prescribes: nothing
/// interrupts a host function, and tens of megabytes at once would hold the island's thread.
const WRITE: u64 = 4096;

/// 标准输出按行写进日志，和 `log` 共用每秒的行数上限。标准输出是 INFO，标准错误是 WARN。
/// Log standard output line by line under the same rate limit as `log`: INFO for standard output,
/// WARN for standard error.
fn print(state: &mut State, stream: usize, bytes: &[u8]) {
    let level = [abi::LOG_INFO, abi::LOG_WARN][stream];
    let mut pending = std::mem::take(&mut state.lines[stream]);
    pending.extend_from_slice(bytes);
    let mut rest = &pending[..];
    while let Some(end) = rest.iter().position(|&byte| byte == b'\n').or_else(|| {
        // 一直不换行也不能一直攒着。 / A line that never ends must not pile up.
        (rest.len() >= limits::LOG_LINE_BYTES).then_some(limits::LOG_LINE_BYTES - 1)
    }) {
        let line = String::from_utf8_lossy(&rest[..=end]);
        let _ = state.log_line(level, line.trim_end());
        rest = &rest[end + 1..];
    }
    state.lines[stream] = rest.to_vec();
}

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

/// 资源类型按名字统一登记：同一种资源在别的接口里还有别名（`streams` 里的 `error`、`stdin` 里的
/// `input-stream`……），登记成两种就对不上。
/// Register resource types by name: one resource has aliases in other interfaces (`error` in
/// `streams`, `input-stream` in `stdin` and so on), and two types for it would not match.
fn resources(linker: &mut Linker<State>, component: &Component, engine: &Engine) -> Result<()> {
    let mut others: Vec<String> = Vec::new();
    for (name, item) in component.component_type().imports(engine) {
        let ComponentItem::ComponentInstance(types) = item.ty else {
            continue;
        };
        if !name.starts_with("wasi:") {
            continue;
        }
        for (export, item) in types.exports(engine) {
            if !matches!(item.ty, ComponentItem::Resource(_)) {
                continue;
            }
            let ty = match export {
                "error" => ResourceType::host::<IoError>(),
                "input-stream" => ResourceType::host::<Input>(),
                "output-stream" => ResourceType::host::<Output>(),
                "pollable" => ResourceType::host::<Pollable>(),
                "descriptor" => ResourceType::host::<Descriptor>(),
                "terminal-input" => ResourceType::host::<TerminalInput>(),
                "terminal-output" => ResourceType::host::<TerminalOutput>(),
                other => {
                    let at = others.iter().position(|seen| seen == other);
                    let at = at.unwrap_or_else(|| {
                        others.push(other.to_owned());
                        others.len() - 1
                    });
                    ResourceType::host_dynamic(at as u32)
                }
            };
            linker.instance(name)?.resource(export, ty, |_, _| Ok(()))?;
        }
    }
    Ok(())
}

/// 返回 `result<_, error-code>` 的函数没做成时怎么说「不支持」。
/// How a function returning `result<_, error-code>` says that something is not supported.
fn refusal(ty: &ComponentFunc) -> Option<Val> {
    let mut results = ty.results();
    let (Some(Type::Result(result)), None) = (results.next(), results.next()) else {
        return None;
    };
    let Some(Type::Enum(codes)) = result.err() else {
        return None;
    };
    ["not-supported", "unsupported"]
        .into_iter()
        .find(|code| codes.names().any(|name| name == *code))
        .map(|code| Val::Result(Err(Some(Box::new(Val::Enum(code.into()))))))
}

/// 文件和网络：会报错的都答「不支持」。 / Files and sockets: whatever can fail answers "not supported".
fn refuse(
    linker: &mut Linker<State>,
    name: &str,
    component: &Component,
    engine: &Engine,
) -> Result<()> {
    let Some(ComponentItem::ComponentInstance(types)) = component
        .component_type()
        .get_import(engine, name)
        .map(|item| item.ty)
    else {
        return Ok(());
    };
    for (export, item) in types.exports(engine) {
        if let ComponentItem::ComponentFunc(ty) = item.ty
            && let Some(answer) = refusal(&ty)
        {
            linker
                .instance(name)?
                .func_new(export, move |_, _, _, results| {
                    results[0] = answer.clone();
                    Ok(())
                })?;
        }
    }
    Ok(())
}

fn streams(instance: &mut LinkerInstance<'_, State>) -> Result<()> {
    for read in [
        "[method]input-stream.read",
        "[method]input-stream.blocking-read",
    ] {
        instance.func_wrap(read, |_, (_, _): (Resource<Input>, u64)| {
            Ok((Err::<Vec<u8>, _>(StreamError::Closed),))
        })?;
    }
    for skip in [
        "[method]input-stream.skip",
        "[method]input-stream.blocking-skip",
    ] {
        instance.func_wrap(skip, |_, (_, _): (Resource<Input>, u64)| {
            Ok((Err::<u64, _>(StreamError::Closed),))
        })?;
    }
    instance.func_wrap(
        "[method]input-stream.subscribe",
        |_, (_,): (Resource<Input>,)| Ok((Resource::<Pollable>::new_own(0),)),
    )?;
    instance.func_wrap(
        "[method]output-stream.subscribe",
        |_, (_,): (Resource<Output>,)| Ok((Resource::<Pollable>::new_own(0),)),
    )?;
    instance.func_wrap(
        "[method]output-stream.check-write",
        |_, (_,): (Resource<Output>,)| Ok((Ok::<u64, StreamError>(WRITE),)),
    )?;
    for write in [
        "[method]output-stream.write",
        "[method]output-stream.blocking-write-and-flush",
    ] {
        instance.func_wrap(
            write,
            |mut store: StoreContextMut<'_, State>,
             (stream, bytes): (Resource<Output>, Vec<u8>)| {
                if bytes.len() as u64 > WRITE {
                    return Err(wasmtime::Error::msg("more than 4096 bytes in one write"));
                }
                print(store.data_mut(), (stream.rep() & 1) as usize, &bytes);
                Ok((Ok::<(), StreamError>(()),))
            },
        )?;
    }
    for flush in [
        "[method]output-stream.flush",
        "[method]output-stream.blocking-flush",
    ] {
        instance.func_wrap(flush, |_, (_,): (Resource<Output>,)| {
            Ok((Ok::<(), StreamError>(()),))
        })?;
    }
    Ok(())
}

/// 按组件实际导入的接口名（带它自己的版本号）定义能用的那几个，再把剩下的都定义成 trap。
/// Define the usable interfaces under the exact versioned names the component imports,
/// then make everything left trap.
pub(crate) fn define(
    linker: &mut Linker<State>,
    component: &Component,
    engine: &Engine,
) -> Result<()> {
    resources(linker, component, engine)?;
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
                // 立刻就绪：回调占着岛的线程，不许睡。
                // Ready at once: a callback holds an island's thread and must not sleep.
                for subscribe in ["subscribe-duration", "subscribe-instant"] {
                    instance.func_wrap(subscribe, |_, (_,): (u64,)| {
                        Ok((Resource::<Pollable>::new_own(0),))
                    })?;
                }
            }
            "wasi:io/poll" => {
                let mut instance = linker.instance(name)?;
                instance.func_wrap(
                    "[method]pollable.ready",
                    |_, (_,): (Resource<Pollable>,)| Ok((true,)),
                )?;
                instance.func_wrap(
                    "[method]pollable.block",
                    |_, (_,): (Resource<Pollable>,)| Ok(()),
                )?;
                instance.func_wrap("poll", |_, (list,): (Vec<Resource<Pollable>>,)| {
                    Ok(((0..list.len() as u32).collect::<Vec<u32>>(),))
                })?;
            }
            "wasi:io/streams" => streams(&mut linker.instance(name)?)?,
            "wasi:cli/stdin" => {
                linker
                    .instance(name)?
                    .func_wrap("get-stdin", |_, ()| Ok((Resource::<Input>::new_own(0),)))?;
            }
            "wasi:cli/stdout" => {
                linker
                    .instance(name)?
                    .func_wrap("get-stdout", |_, ()| Ok((Resource::<Output>::new_own(0),)))?;
            }
            "wasi:cli/stderr" => {
                linker
                    .instance(name)?
                    .func_wrap("get-stderr", |_, ()| Ok((Resource::<Output>::new_own(1),)))?;
            }
            "wasi:cli/terminal-stdin" => {
                linker
                    .instance(name)?
                    .func_wrap("get-terminal-stdin", |_, ()| {
                        Ok((None::<Resource<TerminalInput>>,))
                    })?;
            }
            "wasi:cli/terminal-stdout" => {
                linker
                    .instance(name)?
                    .func_wrap("get-terminal-stdout", |_, ()| {
                        Ok((None::<Resource<TerminalOutput>>,))
                    })?;
            }
            "wasi:cli/terminal-stderr" => {
                linker
                    .instance(name)?
                    .func_wrap("get-terminal-stderr", |_, ()| {
                        Ok((None::<Resource<TerminalOutput>>,))
                    })?;
            }
            "wasi:filesystem/preopens" => {
                linker
                    .instance(name)?
                    .func_wrap("get-directories", |_, ()| {
                        Ok((Vec::<(Resource<Descriptor>, String)>::new(),))
                    })?;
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
            _ if interface.starts_with("wasi:sockets/")
                || interface.starts_with("wasi:filesystem/") =>
            {
                refuse(linker, name, component, engine)?;
            }
            _ => {}
        }
    }
    linker.define_unknown_imports_as_traps(component)
}
