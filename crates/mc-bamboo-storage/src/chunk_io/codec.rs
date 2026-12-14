//! 文件只交给 IO 线程，帮手只拿到拥有的字节。队列长度由读窗口和写组限制。
//! Only the IO thread owns files. Helpers get owned bytes, bounded by the
//! read window and write group size.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc::{self, Receiver, Sender, SyncSender},
    thread::{self, JoinHandle},
};

use super::{READ_LIMIT, ZIP_THREADS};
use crate::anvil::{CompressedCell, RegionCompression};

type Output = Result<Vec<u8>, String>;

/// 交给后台的单份文件内容。 / One file cell sent to a helper.
/// 压缩带上区域文件打开时用的方式（`region-file-compression`）。
/// Compression carries the method the region files are opened with (`region-file-compression`).
pub(super) enum Job {
    Compress(Vec<u8>, RegionCompression),
    Decompress(CompressedCell),
}

impl Job {
    fn run(self) -> Output {
        match self {
            Self::Compress(bytes, compression) => compression.compress(&bytes),
            Self::Decompress(cell) => cell.decompress(READ_LIMIT),
        }
        .map_err(|error| error.to_string())
    }
}

/// 单次请求独享回执，丢弃一个请求不影响后续配对。
/// A private reply per job keeps later results paired even if one is dropped.
pub(super) struct Pending(Receiver<Output>);

impl Pending {
    /// 按提交顺序取回字节。 / Collect bytes in submission order.
    pub(super) fn finish(self) -> Output {
        self.0.recv().map_err(|_| "codec stopped".to_owned())?
    }
}

struct Helper {
    tx: Sender<(Job, SyncSender<Output>)>,
    thread: JoinHandle<()>,
}

/// 每个维度按需启动帮手，读写共用原有的并发上限。
/// Start helpers on demand per dimension, sharing the write limit across reads and writes.
#[derive(Default)]
pub(super) struct Codecs {
    helpers: Vec<Helper>,
    next: usize,
}

impl Codecs {
    /// 同一批任务轮转分配，孤立请求只需一个帮手。
    /// Round-robin a batch. An isolated request needs just one helper.
    pub(super) fn submit(&mut self, job: Job, width: usize) -> Result<Pending, String> {
        if self.helpers.len() < width.clamp(1, ZIP_THREADS) {
            let (tx, rx) = mpsc::channel::<(Job, SyncSender<Output>)>();
            let thread = thread::Builder::new()
                .name("bamboo-region-codec".into())
                .spawn(move || {
                    while let Ok((job, reply)) = rx.recv() {
                        let result = catch_unwind(AssertUnwindSafe(|| job.run()))
                            .unwrap_or_else(|_| Err("codec panicked".to_owned()));
                        let _ = reply.send(result);
                    }
                })
                .map_err(|error| error.to_string())?;
            self.helpers.push(Helper { tx, thread });
        }
        let index = self.next % self.helpers.len();
        self.next = self.next.wrapping_add(1);
        let (tx, rx) = mpsc::sync_channel(1);
        self.helpers[index]
            .tx
            .send((job, tx))
            .map_err(|_| "codec stopped".to_owned())?;
        Ok(Pending(rx))
    }
}

impl Drop for Codecs {
    fn drop(&mut self) {
        for Helper { tx, thread } in self.helpers.drain(..) {
            drop(tx);
            let _ = thread.join();
        }
    }
}
