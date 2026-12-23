//! 要写的文件内容，可以等到用的时候才编码。
//!
//! File contents to write, which may be encoded only once they are needed.

use std::{
    fmt, io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, LazyLock},
};

type Encoded = Result<Vec<u8>, String>;
type Encode = Box<dyn FnOnce() -> Encoded + Send>;

/// 一份文件的内容。世界线程拍下快照就交出去，第一个要用的线程把它编成字节：平常是 IO 线程的
/// 压缩帮手，玩家在那之前就重进时是他的连接任务。只编一次，克隆的几份看到的是同一份字节。
///
/// The contents of one file. The world thread hands over a snapshot, and the first thread that
/// needs it encodes it: normally a compression helper of the IO thread, or the connection task of a
/// player who rejoins before that. It is encoded once and every clone sees the same bytes.
#[derive(Clone)]
pub struct FileBytes(Arc<LazyLock<Encoded, Encode>>);

impl FileBytes {
    /// `encode` 在别的线程上跑，那时绑定的还是现在这一份世界数据。它失败或者 panic 都是
    /// [`get`](Self::get) 的 `Err`，不会牵连用它的线程。
    ///
    /// `encode` runs on another thread with the world data bound right now. A failure or a
    /// panic in it is an `Err` from [`get`](Self::get) and does not take down that thread.
    pub fn encoded_later<E: fmt::Display>(
        encode: impl FnOnce() -> Result<Vec<u8>, E> + Send + 'static,
    ) -> Self {
        let world = mc_bamboo_data::world_data::carry();
        Self(Arc::new(LazyLock::new(Box::new(move || {
            let _bound = world.bind();
            catch_unwind(AssertUnwindSafe(encode))
                .map_err(|_| "encoding panicked".to_owned())?
                .map_err(|error| error.to_string())
        }))))
    }

    /// 编好的字节，还没编的话现在编。
    /// The encoded bytes, encoding them now if that has not happened.
    pub fn get(&self) -> io::Result<&[u8]> {
        match &**self.0 {
            Ok(bytes) => Ok(bytes),
            Err(error) => Err(io::Error::new(io::ErrorKind::InvalidData, error.clone())),
        }
    }
}

impl From<Vec<u8>> for FileBytes {
    fn from(bytes: Vec<u8>) -> Self {
        let lock = LazyLock::new(Box::new(move || Ok(bytes)) as Encode);
        LazyLock::force(&lock);
        Self(Arc::new(lock))
    }
}

impl From<String> for FileBytes {
    fn from(text: String) -> Self {
        text.into_bytes().into()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn contents_are_encoded_once_by_whoever_needs_them_first() {
        let runs = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&runs);
        let bytes = FileBytes::encoded_later(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok::<_, io::Error>(b"text".to_vec())
        });
        assert_eq!(runs.load(Ordering::SeqCst), 0);
        let other = bytes.clone();
        std::thread::spawn(move || assert_eq!(other.get().unwrap(), b"text"))
            .join()
            .unwrap();
        assert_eq!(bytes.get().unwrap(), b"text");
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_failing_or_panicking_encoder_is_an_error_for_everyone() {
        let failing = FileBytes::encoded_later(|| Err::<Vec<u8>, _>("too large"));
        assert_eq!(failing.get().unwrap_err().to_string(), "too large");
        let panicking = FileBytes::encoded_later(|| -> io::Result<Vec<u8>> { panic!("测试") });
        assert!(panicking.get().is_err());
        assert!(panicking.clone().get().is_err());
    }
}
