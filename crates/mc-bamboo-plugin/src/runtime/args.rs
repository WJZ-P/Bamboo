//! 1.4 入口共用的参数检查和写回。先查参数再借上下文，出参为空时什么都不做。
//! Argument checks and write-back shared by the 1.4 entry points. Arguments are checked before
//! the context is borrowed, and a null output fails before any side effect.
use super::{Context, NAMES, Scheduled, Target, abi, context, frame};
use abi::{Handle, Status};
use mc_bamboo_data::blocks::TOTAL_STATES;
use mc_bamboo_nbt::{Tag, UNCOMPRESSED_QUOTA, json::json_to_tag};
use mc_bamboo_protocol::{components::text::checked_component, text::Component};

pub(super) type Result<T> = std::result::Result<T, Status>;

/// 数组一次最多这么多项。 / Items accepted in one array.
pub(super) const ROWS: u32 = 1024;
/// 名字、注册键这类短文本。 / Names, registry keys and other short text.
pub(super) const NAME: usize = 256;
/// 文本组件的 JSON，和官方网络上限一样。 / Component JSON, the vanilla network limit.
pub(super) const COMPONENT: usize = 262_144;
/// 坐标的边界。 / Coordinate bound.
const EDGE: i32 = 30_000_000;

pub(super) fn status(result: Result<()>) -> Status {
    result.err().unwrap_or(Status::OK)
}

/// 借用这次回调的上下文，第二个参数是插件的装载序。
/// Borrow this callback's context; the second argument is the plugin's load index.
pub(super) fn run<T>(work: impl FnOnce(&mut dyn Context, usize) -> Result<T>) -> Result<T> {
    let mut answer = Err(Status::NO_CONTEXT);
    let status = context(|ctx, plugin| {
        answer = work(ctx, plugin);
        Status::OK
    });
    if status == Status::OK {
        answer
    } else {
        Err(status)
    }
}

/// 只在这一种回调里。`kind` 是 `NAMES` 的下标。 / Only inside this kind of callback, an index of `NAMES`.
pub(super) fn kind(kind: usize) -> Result<()> {
    frame(|f| match f {
        Some(f) if f.callback == NAMES[kind] => Ok(()),
        _ => Err(Status::NO_CONTEXT),
    })
}

/// 同 [`run`]，只在这一种回调里。 / As [`run`], inside one kind of callback only.
pub(super) fn inside<T>(
    which: usize,
    work: impl FnOnce(&mut dyn Context, usize) -> Result<T>,
) -> Result<T> {
    kind(which)?;
    run(work)
}

/// 只在 `on_load` 里，给出正在登记的帧。 / Only during `on_load`, with the frame being registered.
pub(super) fn loading<T>(work: impl FnOnce(&mut crate::Frame) -> Result<T>) -> Result<T> {
    crate::CURRENT.with_borrow_mut(|frame| {
        let frame = frame.as_mut().filter(|f| f.registrations.is_some());
        work(frame.ok_or(Status::NO_CONTEXT)?)
    })
}

/// 没有出参的入口。 / An entry without outputs.
pub(super) fn act(work: impl FnOnce(&mut dyn Context, usize) -> Result<()>) -> Status {
    status(run(work))
}

pub(super) unsafe fn text<'a>(value: abi::Str, limit: usize) -> Result<&'a str> {
    if value.len > limit {
        return Err(Status::INVALID);
    }
    unsafe { value.as_str() }.ok_or(Status::INVALID)
}

/// 不能为空的短名字。 / A short name that may not be empty.
pub(super) unsafe fn name<'a>(value: abi::Str) -> Result<&'a str> {
    unsafe { text(value, NAME) }.and_then(|name| check(!name.is_empty(), name))
}

pub(super) fn check<T>(ok: bool, value: T) -> Result<T> {
    if ok { Ok(value) } else { Err(Status::INVALID) }
}

/// JSON 文本组件，按官方 `Codec` 查过。 / A JSON component accepted by the vanilla codec.
pub(super) unsafe fn component(value: abi::Str) -> Result<Component> {
    let json = unsafe { text(value, COMPONENT) }?;
    let value = serde_json::from_str(json).map_err(|_| Status::INVALID)?;
    checked_component(&json_to_tag(&value)).ok_or(Status::INVALID)
}

/// 空串是没有。 / An empty string means none.
pub(super) unsafe fn optional_component(value: abi::Str) -> Result<Option<Component>> {
    if value.len == 0 {
        return Ok(None);
    }
    unsafe { component(value) }.map(Some)
}

pub(super) unsafe fn components(values: &[abi::Str]) -> Result<Vec<Component>> {
    values
        .iter()
        .map(|value| unsafe { component(*value) })
        .collect()
}

/// 调用方的数组，个数为零时指针可以为空。 / A caller's array; null is fine when it is empty.
pub(super) unsafe fn list<'a, T: Copy>(ptr: *const T, count: u32, limit: u32) -> Result<&'a [T]> {
    if count == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() || !ptr.is_aligned() || count > limit {
        return Err(Status::INVALID);
    }
    Ok(unsafe { std::slice::from_raw_parts(ptr, count as usize) })
}

/// 空指针是没有。 / Null means none.
pub(super) unsafe fn optional<T: Copy>(ptr: *const T) -> Option<T> {
    unsafe { ptr.as_ref() }.copied()
}

pub(super) unsafe fn bytes<'a>(value: abi::Bytes, limit: usize) -> Result<&'a [u8]> {
    if value.len > limit {
        return Err(Status::INVALID);
    }
    unsafe { value.as_slice() }.ok_or(Status::INVALID)
}

/// 整个玩家或实体的 NBT 最多占这么多，字节数和展开后的内存都算，和官方读存档一样。一盒写满字的
/// 书就有几兆，单件物品的上限装不下。
/// Limit for the NBT of a whole player or entity, in bytes and once expanded, as vanilla applies to
/// saves. One box of full books takes megabytes, beyond the limit of a single item.
pub(super) const ENTITY: u64 = UNCOMPRESSED_QUOTA;

/// 无名的 NBT 复合标签，空字节串是空标签。 / An unnamed NBT compound; no bytes means an empty one.
pub(super) unsafe fn compound(value: abi::Bytes) -> Result<Tag> {
    let bytes = unsafe { bytes(value, ENTITY as usize) }?;
    if bytes.is_empty() {
        return Ok(Tag::Compound(Default::default()));
    }
    let tag = super::items::decode_within(bytes, ENTITY)?;
    check(matches!(tag, Tag::Compound(_)), tag)
}

/// 编成字节，先确认 [`compound`] 读得回来；读不回来的当场 `REFUSED`，不等到还的时候才发现。
/// Encode, making sure [`compound`] can read it back; refuse now rather than when it is restored.
pub(super) fn readable(tag: &Tag) -> Result<Vec<u8>> {
    let bytes = super::items::encode(tag);
    match unsafe { compound(abi::Bytes::borrowed(&bytes)) } {
        Ok(_) => Ok(bytes),
        Err(_) => Err(Status::REFUSED),
    }
}

pub(super) fn finite(values: &[f64]) -> Result<()> {
    check(values.iter().all(|value| value.is_finite()), ())
}

/// NaN 表示不改，别的必须是有限数。 / NaN keeps the current value; anything else must be finite.
pub(super) fn keep_or_finite(value: f32) -> Result<Option<f32>> {
    check(!value.is_infinite(), (!value.is_nan()).then_some(value))
}

pub(super) fn place(at: abi::Location) -> Result<abi::Location> {
    finite(&[at.x, at.y, at.z]).map(|()| at)
}

pub(super) fn spawn_point(at: abi::SpawnPoint) -> Result<abi::SpawnPoint> {
    place(at.at)?;
    finite(&[at.yaw.into(), at.pitch.into()]).map(|()| at)
}

pub(super) fn switch(value: u8) -> Result<bool> {
    check(value <= 1, value == 1)
}

/// 只许已知的位。 / Known bits only.
pub(super) fn bits(value: u32, known: u32) -> Result<u32> {
    check(value & !known == 0, value)
}

pub(super) fn state(value: Handle) -> Result<Handle> {
    check(value < u64::from(TOTAL_STATES), value)
}

/// 状态编号或「不动」。 / A state or the unchanged marker.
pub(super) fn state_or_unchanged(value: Handle) -> bool {
    value < u64::from(TOTAL_STATES) || value == abi::BLOCK_UNCHANGED
}

/// 查过边界的选区和格数。 / A box within bounds and its cell count.
pub(super) fn area(area: abi::Area) -> Result<(abi::Area, u64)> {
    let (min, max) = (area.min, area.max);
    let inside =
        |low: i32, high: i32, least: i32, most: i32| low >= least && low < high && high <= most;
    check(
        inside(min.x, max.x, -EDGE, EDGE + 1)
            && inside(min.z, max.z, -EDGE, EDGE + 1)
            && inside(min.y, max.y, -2048, 2048),
        (),
    )?;
    let side = |low: i32, high: i32| u64::from(high.abs_diff(low));
    let floor = side(min.x, max.x) * side(min.z, max.z);
    Ok((area, floor * side(min.y, max.y)))
}

/// 区块坐标。 / Chunk coordinates.
pub(super) fn chunk(x: i32, z: i32) -> Result<()> {
    const EDGE: std::ops::Range<i32> = -1_875_000..1_875_000;
    check(EDGE.contains(&x) && EDGE.contains(&z), ())
}

/// 带 `size` 的入参。`least` 是第一版的大小，写死，以后记录长大了也不变；调用方多出来的部分不看。
///
/// An input record led by `size`. `least` is the size it first shipped with and never changes when
/// the record grows; whatever the caller has beyond ours is ignored.
pub(super) unsafe fn sized_input<T: Copy + Default>(ptr: *const T, least: usize) -> Result<T> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(Status::INVALID);
    }
    let size = unsafe { ptr.cast::<u32>().read() } as usize;
    check(size >= least, ())?;
    let mut value = T::default();
    unsafe {
        std::ptr::copy_nonoverlapping(
            ptr.cast::<u8>(),
            (&raw mut value).cast::<u8>(),
            size.min(size_of::<T>()),
        );
    }
    Ok(value)
}

/// 出参先判空，成了才写。 / Refuse a null output first and write only on success.
pub(super) unsafe fn one<T>(out: *mut T, work: impl FnOnce() -> Result<T>) -> Status {
    if out.is_null() {
        return Status::INVALID;
    }
    match work() {
        Ok(value) => {
            unsafe { out.write(value) };
            Status::OK
        }
        Err(status) => status,
    }
}

/// 调用方说了自己的记录多大，只写这么多。 / Write no more than the caller's record holds.
pub(super) unsafe fn sized<T: Copy>(
    out: *mut T,
    size: u32,
    work: impl FnOnce() -> Result<T>,
) -> Status {
    if out.is_null() || size == 0 {
        return Status::INVALID;
    }
    match work() {
        Ok(value) => {
            let size = (size as usize).min(size_of::<T>());
            unsafe {
                std::ptr::copy_nonoverlapping((&raw const value).cast::<u8>(), out.cast(), size);
            }
            Status::OK
        }
        Err(status) => status,
    }
}

/// 写出一列，装不下时写回需要的个数并返回 `TOO_SMALL`。
/// Write rows; when they do not fit, store the needed count and return `TOO_SMALL`.
pub(super) unsafe fn rows<T: Copy>(
    out: *mut T,
    capacity: u32,
    count: *mut u32,
    work: impl FnOnce() -> Result<Vec<T>>,
) -> Status {
    if count.is_null() || capacity > 0 && out.is_null() {
        return Status::INVALID;
    }
    let values = match work() {
        Ok(values) => values,
        Err(status) => return status,
    };
    let Ok(total) = u32::try_from(values.len()) else {
        return Status::REFUSED;
    };
    unsafe { count.write(total) };
    if total > capacity {
        return Status::TOO_SMALL;
    }
    unsafe { std::ptr::copy_nonoverlapping(values.as_ptr(), out, values.len()) };
    Status::OK
}

/// 写出一段字节，装不下时写回需要的长度并返回 `TOO_SMALL`。
/// Write bytes; when they do not fit, store the needed length and return `TOO_SMALL`.
pub(super) unsafe fn blob<B: AsRef<[u8]>>(
    out: *mut abi::TextBuffer,
    work: impl FnOnce() -> Result<B>,
) -> Status {
    let Some(out) = (unsafe { out.as_mut() }) else {
        return Status::INVALID;
    };
    if out.capacity > 0 && out.ptr.is_null() {
        return Status::INVALID;
    }
    let value = match work() {
        Ok(value) => value,
        Err(status) => return status,
    };
    let value = value.as_ref();
    out.len = value.len();
    if value.len() > out.capacity {
        return Status::TOO_SMALL;
    }
    unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), out.ptr, value.len()) };
    Status::OK
}

/// 「办成了叫 `done`，办不成叫 `retired`，两个恰好来一个」的那一对回调。
/// The pair of callbacks of which exactly one arrives: `done` on success, `retired` otherwise.
#[derive(Clone, Copy, Debug)]
pub struct Receipt {
    plugin: usize,
    user: u64,
    done: abi::TaskFn,
    retired: abi::TaskFn,
}

impl Receipt {
    pub(super) fn new(
        plugin: usize,
        user: u64,
        done: Option<abi::TaskFn>,
        retired: Option<abi::TaskFn>,
    ) -> Result<Self> {
        match (done, retired) {
            (Some(done), Some(retired)) => Ok(Self {
                plugin,
                user,
                done,
                retired,
            }),
            _ => Err(Status::INVALID),
        }
    }

    /// 只要结果、没有「没办成」的那一种：在主控上调 `done(结果, user)`。
    /// The kind that only wants a result and has no failure side: `done(result, user)` on the master.
    pub(super) fn answer(plugin: usize, user: u64, done: abi::TaskFn) -> Scheduled {
        Scheduled {
            timer: 0,
            goal: false,
            plugin,
            target: Target::Global,
            delay: 1,
            task: abi::Task {
                call: Some(done),
                retired: None,
                user,
            },
            reason: 0,
            promised: false,
        }
    }

    /// 要回执的插件，装载序。 / Load index of the plugin waiting for it.
    pub fn plugin(self) -> usize {
        self.plugin
    }

    /// 变成一件任务：照平常的路排出去，到了调 `done`；经 `HookTable::task` 退役时调 `retired`。
    /// Turn it into a task: running it calls `done`, retiring it through `HookTable::task`
    /// calls `retired`.
    pub fn schedule(self, target: Target, delay: u32) -> Scheduled {
        Scheduled {
            timer: 0,
            goal: false,
            plugin: self.plugin,
            target,
            delay: delay.max(1),
            task: abi::Task {
                call: Some(self.done),
                retired: Some(self.retired),
                user: self.user,
            },
            reason: 0,
            promised: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sized_records_are_cut_to_the_smaller_side() {
        // 比宿主短的只写那么多，后面的字节不碰；比宿主长的，多出来的保持原样。
        // A shorter record receives only its part and nothing after it; the excess of a longer
        // one stays untouched.
        #[repr(C, align(8))]
        struct Buffer([u8; 64]);
        let value = abi::PlayerView {
            yaw: 1.5,
            flags: 7,
            eye_height: 1.62,
            ..Default::default()
        };
        for size in [4, 16, 48, 64] {
            let mut out = Buffer([0xaa; 64]);
            let ptr = (&raw mut out).cast::<abi::PlayerView>();
            assert_eq!(unsafe { sized(ptr, size, || Ok(value)) }, Status::OK);
            let written = (size as usize).min(size_of::<abi::PlayerView>());
            assert!(out.0[written..].iter().all(|&byte| byte == 0xaa), "{size}");
            assert_eq!(out.0[..4], 1.5f32.to_ne_bytes());
        }
        let mut out = value;
        assert_eq!(unsafe { sized(&mut out, 0, || Ok(value)) }, Status::INVALID);
        let null = std::ptr::null_mut::<abi::PlayerView>();
        assert_eq!(
            unsafe { sized(null, 48, || panic!("must not run")) },
            Status::INVALID
        );
    }

    #[test]
    fn sized_inputs_accept_longer_records_and_refuse_shorter_ones() {
        #[repr(C)]
        struct Newer {
            spec: abi::DamageSpec,
            later: u64,
        }
        let least = size_of::<abi::DamageSpec>();
        let mut newer = Newer {
            spec: abi::DamageSpec {
                size: size_of::<Newer>() as u32,
                attacker: 9,
                ..Default::default()
            },
            later: 5,
        };
        let read = |newer: &Newer| unsafe { sized_input(&raw const newer.spec, least) };
        assert_eq!(read(&newer).unwrap().attacker, 9);
        newer.spec.size = least as u32 - 1;
        assert_eq!(read(&newer).err(), Some(Status::INVALID));
        newer.spec.size = 0;
        assert_eq!(read(&newer).err(), Some(Status::INVALID));
        assert_eq!(newer.later, 5);
    }

    #[test]
    fn short_outputs_report_what_they_need() {
        let mut out = [0u32; 3];
        let mut count = 0;
        let fill = |out: &mut [u32], count: &mut u32| unsafe {
            rows(out.as_mut_ptr(), out.len() as u32, count, || {
                Ok(vec![4, 5, 6])
            })
        };
        assert_eq!(fill(&mut out[..2], &mut count), Status::TOO_SMALL);
        assert_eq!((count, out), (3, [0, 0, 0]));
        assert_eq!(fill(&mut out, &mut count), Status::OK);
        assert_eq!(out, [4, 5, 6]);
        let null = std::ptr::null_mut::<u32>();
        assert_eq!(
            unsafe { rows(null, 0, &mut count, || Ok(vec![1u32])) },
            Status::TOO_SMALL
        );
        assert_eq!(
            unsafe {
                rows(null, 1, &mut count, || -> Result<Vec<u32>> {
                    panic!("must not run")
                })
            },
            Status::INVALID
        );

        let mut bytes = [0u8; 4];
        let mut buffer = abi::TextBuffer {
            ptr: bytes.as_mut_ptr(),
            capacity: 3,
            len: 0,
        };
        assert_eq!(
            unsafe { blob(&mut buffer, || Ok("abcd")) },
            Status::TOO_SMALL
        );
        assert_eq!(buffer.len, 4);
        buffer.capacity = 4;
        assert_eq!(unsafe { blob(&mut buffer, || Ok("abcd")) }, Status::OK);
        assert_eq!(&bytes, b"abcd");
        buffer.ptr = std::ptr::null_mut();
        assert_eq!(unsafe { blob(&mut buffer, || Ok("")) }, Status::INVALID);
    }

    #[test]
    fn text_numbers_and_boxes_are_checked() {
        let parse = |text: &str| unsafe { component(abi::Str::borrowed(text)) };
        assert!(parse("\"plain\"").is_ok());
        assert!(parse(r#"{"text":"red","color":"red"}"#).is_ok());
        for bad in ["", "plain", "{", r#"{"color":"red"}"#] {
            assert_eq!(parse(bad).err(), Some(Status::INVALID), "{bad}");
        }
        let broken = abi::Str {
            ptr: [0xffu8].as_ptr(),
            len: 1,
        };
        assert_eq!(unsafe { text(broken, NAME) }, Err(Status::INVALID));
        assert_eq!(keep_or_finite(f32::NAN), Ok(None));
        assert_eq!(keep_or_finite(2.), Ok(Some(2.)));
        assert_eq!(keep_or_finite(f32::INFINITY), Err(Status::INVALID));
        let cube = |min: [i32; 3], max: [i32; 3]| {
            let pos = |[x, y, z]: [i32; 3]| abi::BlockPos { x, y, z };
            area(abi::Area {
                dimension: 0,
                min: pos(min),
                max: pos(max),
            })
            .map(|found| found.1)
        };
        assert_eq!(cube([0, 0, 0], [2, 3, 4]), Ok(24));
        assert_eq!(
            cube([-EDGE, -2048, -EDGE], [EDGE + 1, 2048, EDGE + 1]),
            Ok(60_000_001 * 60_000_001 * 4096)
        );
        for (min, max) in [
            ([0, 0, 0], [0, 1, 1]),
            ([1, 0, 0], [0, 1, 1]),
            ([i32::MIN, 0, 0], [i32::MAX, 1, 1]),
            ([0, -2049, 0], [1, 1, 1]),
        ] {
            assert_eq!(cube(min, max), Err(Status::INVALID));
        }
        assert!(state_or_unchanged(0) && state_or_unchanged(u64::MAX));
        assert_eq!(state(u64::from(TOTAL_STATES)), Err(Status::INVALID));
        assert!(!state_or_unchanged(u64::from(TOTAL_STATES)));
    }
}
