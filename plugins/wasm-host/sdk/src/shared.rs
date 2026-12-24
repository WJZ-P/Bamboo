//! 所有实例共用的数据。宿主保管一张键值表，实例的内存各是各的。
//! Data every instance shares: one key-value table kept by the host, unlike the instances' memories.
use crate::{Status, bindings};
use serde::{Serialize, de::DeserializeOwned};
use std::marker::PhantomData;

/// 键值表本身。键最多 128 字节，值最多 256 KiB，每个插件一共 16 MiB。`keep` 的存进世界目录，约一秒内
/// 落盘，关服时写完；其余的重启就没了。写只能在 `enable` 以后，读在 `load` 里也行。
///
/// The key-value table itself. Keys take 128 bytes, values 256 KiB and one plugin 16 MiB in all.
/// Entries set with `keep` go to the world directory within about a second and at shutdown; the rest
/// is gone after a restart. Writing works from `enable` on, reading in `load` too.
pub mod kv {
    use super::*;

    fn ok<T>(result: Result<T, i32>) -> Result<T, Status> {
        result.map_err(Status)
    }
    /// 读一项。 / Read an entry.
    pub fn get(key: &str) -> Result<Option<Vec<u8>>, Status> {
        ok(bindings::kv_get(key))
    }
    /// 写一项。 / Write an entry.
    pub fn set(key: &str, value: &[u8], keep: bool) -> Result<(), Status> {
        ok(bindings::kv_set(key, value, keep))
    }
    /// 删一项，返回有没有。 / Remove an entry, telling whether there was one.
    pub fn remove(key: &str) -> Result<bool, Status> {
        ok(bindings::kv_remove(key))
    }
    /// 给一个八字节小端整数加上 `delta`，没有就从零起，返回加完的值；溢出 `REFUSED`。
    /// Add to an eight-byte little-endian integer, starting from zero, and return the sum; an
    /// overflow is `REFUSED`.
    pub fn add(key: &str, delta: i64, keep: bool) -> Result<i64, Status> {
        ok(bindings::kv_add(key, delta, keep))
    }
    /// 现在正好是 `old` 才换成 `new`，返回换了没有；`None` 是还没有这一项。
    /// Write `new` only if the entry is exactly `old`, `None` for no entry, and tell whether it was.
    pub fn swap(key: &str, old: Option<&[u8]>, new: &[u8], keep: bool) -> Result<bool, Status> {
        ok(bindings::kv_swap(key, old, new, keep))
    }
    /// 按键的顺序列出带 `prefix` 的，从 `after` 后面开始，一次最多 1024 项、约 1 MiB。空的就是没有了，
    /// 不然拿最后一个键再问。
    ///
    /// Entries starting with `prefix` in key order after `after`, up to 1024 or about 1 MiB at a
    /// time. An empty answer is the end; otherwise ask again after the last key.
    pub fn list(prefix: &str, after: &str, limit: u32) -> Result<Vec<(String, Vec<u8>)>, Status> {
        let rows = ok(bindings::kv_list(prefix, after, limit))?;
        Ok(rows.into_iter().map(|row| (row.key, row.value)).collect())
    }
}

/// 所有实例共用的一个值，存成 JSON。`Mutex`、`static` 这些只在一个实例里有效，要全服一份的放这里。
/// 每次读写都要解码编码，大的拆成几个键。
///
/// One value shared by every instance, stored as JSON. A `Mutex` or `static` holds for one instance
/// only; what the whole server has one of belongs here. Every access decodes or encodes it, so split
/// large data over several keys.
///
/// ```no_run
/// # use bamboo_wasm::{Shared, Status};
/// const BANNED: Shared<Vec<String>> = Shared::saved("banned");
/// fn ban(name: &str) -> Result<(), Status> {
///     BANNED.update(|names| names.push(name.to_owned()))
/// }
/// ```
pub struct Shared<T> {
    key: &'static str,
    keep: bool,
    ty: PhantomData<fn() -> T>,
}

impl<T> Shared<T> {
    /// 重启就没了的。 / Gone after a restart.
    pub const fn new(key: &'static str) -> Self {
        Self {
            key,
            keep: false,
            ty: PhantomData,
        }
    }
    /// 存进世界目录的。 / Kept in the world directory.
    pub const fn saved(key: &'static str) -> Self {
        Self {
            keep: true,
            ..Self::new(key)
        }
    }
    /// 删掉。 / Remove it.
    pub fn clear(&self) -> Result<(), Status> {
        kv::remove(self.key).map(|_| ())
    }
}

impl<T: Serialize + DeserializeOwned> Shared<T> {
    /// 读出来，没写过是 `None`；读不懂的内容是 `INVALID`。
    /// Read it, `None` when never written; content that does not fit the type is `INVALID`.
    pub fn get(&self) -> Result<Option<T>, Status> {
        kv::get(self.key)?.as_deref().map(decode).transpose()
    }
    /// 整个换掉。 / Replace it.
    pub fn set(&self, value: &T) -> Result<(), Status> {
        kv::set(self.key, &encode(value)?, self.keep)
    }
    /// 读、改、写一步做完：别的实例中途改过就拿新值再来一次，所以 `edit` 可能跑几次，里面别做别的事。
    /// Read, change and write as one step: when another instance got in between, it starts over from
    /// the new value, so `edit` may run several times and should do nothing else.
    pub fn update<R>(&self, mut edit: impl FnMut(&mut T) -> R) -> Result<R, Status>
    where
        T: Default,
    {
        loop {
            let old = kv::get(self.key)?;
            let mut value = old.as_deref().map(decode).transpose()?.unwrap_or_default();
            let result = edit(&mut value);
            if kv::swap(self.key, old.as_deref(), &encode(&value)?, self.keep)? {
                return Ok(result);
            }
        }
    }
}

fn decode<T: DeserializeOwned>(data: &[u8]) -> Result<T, Status> {
    serde_json::from_slice(data).map_err(|_| Status::INVALID)
}
fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, Status> {
    serde_json::to_vec(value).map_err(|_| Status::INVALID)
}

/// 所有实例共用的计数，加减一步做完。 / A count shared by every instance, changed in one step.
pub struct Counter {
    key: &'static str,
    keep: bool,
}

impl Counter {
    /// 重启从零开始。 / Starts from zero after a restart.
    pub const fn new(key: &'static str) -> Self {
        Self { key, keep: false }
    }
    /// 存进世界目录的。 / Kept in the world directory.
    pub const fn saved(key: &'static str) -> Self {
        Self { key, keep: true }
    }
    /// 加上 `delta`，返回加完的值。 / Add `delta` and return the sum.
    pub fn add(&self, delta: i64) -> Result<i64, Status> {
        kv::add(self.key, delta, self.keep)
    }
    /// 现在是多少。 / The current value.
    pub fn get(&self) -> Result<i64, Status> {
        let Some(data) = kv::get(self.key)? else {
            return Ok(0);
        };
        let data = data.try_into().map_err(|_| Status::INVALID)?;
        Ok(i64::from_le_bytes(data))
    }
    /// 归零。 / Back to zero.
    pub fn reset(&self) -> Result<(), Status> {
        kv::remove(self.key).map(|_| ())
    }
}
