//! # 后台元数据池
//!
//! 播放列表恢复与批量扫描共用：UI 提交路径，少量工人后台读取标签，
//! 结果经有界通道流式返回。缓存统一剥离封面字节，避免大列表重复持有封面。

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crossbeam_channel::{unbounded, Receiver, Sender};

use crate::metadata::TrackMetadata;

const RESULT_QUEUE_CAPACITY: usize = 64;

/// 后台元数据读取池。
pub struct MetadataPool {
    req_tx: Sender<(PathBuf, PendingTicket)>,
    res_rx: Receiver<(PathBuf, TrackMetadata)>,
    pending: Arc<AtomicUsize>,
}

impl Default for MetadataPool {
    fn default() -> Self {
        Self::new()
    }
}

impl MetadataPool {
    /// 创建元数据池，工人数为 min(CPU 核数, 4)，至少 1。
    pub fn new() -> Self {
        let workers = std::thread::available_parallelism()
            .map(|value| value.get())
            .unwrap_or(2)
            .clamp(1, 4);
        Self::with_workers(workers)
    }

    /// 创建指定工人数的元数据池；0 按 1 处理。
    pub fn with_workers(workers: usize) -> Self {
        let (req_tx, req_rx) = unbounded::<(PathBuf, PendingTicket)>();
        let (res_tx, res_rx) = crossbeam_channel::bounded(RESULT_QUEUE_CAPACITY);
        let pending = Arc::new(AtomicUsize::new(0));
        for worker in 0..workers.max(1) {
            let req_rx = req_rx.clone();
            let res_tx = res_tx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("metadata-read-{worker}"))
                .spawn(move || {
                    while let Ok((path, _ticket)) = req_rx.recv() {
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            TrackMetadata::from_file_without_cover(&path)
                        }));
                        let mut metadata = result.unwrap_or_default();
                        metadata.cover = None;
                        if res_tx.send((path, metadata)).is_err() {
                            break;
                        }
                    }
                })
                .inspect_err(|error| eprintln!("metadata-pool: worker spawn failed: {error}"));
        }
        // 丢弃构造期本地副本：若全部工人 spawn 失败，req_rx 立刻断开，
        // submit() 发送失败即自动归还 pending，不出现永久扫描中。
        drop(req_rx);
        drop(res_tx);
        Self {
            req_tx,
            res_rx,
            pending,
        }
    }

    /// 提交一个路径；调用方负责按路径去重。
    pub fn submit(&self, path: PathBuf) {
        let ticket = PendingTicket::acquire(&self.pending);
        let _ = self.req_tx.send((path, ticket));
    }

    /// 非阻塞取回一条结果；读取失败也返回默认元数据，避免中断整批回填。
    pub fn try_recv(&self) -> Option<(PathBuf, TrackMetadata)> {
        self.res_rx.try_recv().ok()
    }

    /// 正在排队或读取的路径数。
    pub fn pending(&self) -> usize {
        self.pending.load(Ordering::Relaxed)
    }

    /// 是否已读取完成且 UI 已取走全部结果。
    pub fn is_idle(&self) -> bool {
        self.pending() == 0 && self.res_rx.is_empty()
    }
}

struct PendingTicket(Arc<AtomicUsize>);

impl PendingTicket {
    fn acquire(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self(Arc::clone(counter))
    }
}

impl Drop for PendingTicket {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn large_backfill_drains_bounded_results() {
        let pool = MetadataPool::with_workers(2);
        let root =
            std::env::temp_dir().join(format!("tuneux-metadata-pool-{}", std::process::id()));
        let mut expected = std::collections::HashSet::new();
        for index in 0..256 {
            let path = root.join(format!("missing-{index}.mp3"));
            expected.insert(path.clone());
            pool.submit(path);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut actual = std::collections::HashSet::new();
        while Instant::now() < deadline {
            if let Some((path, metadata)) = pool.try_recv() {
                assert!(metadata.cover.is_none());
                actual.insert(path);
            } else if actual.len() == expected.len() && pool.pending() == 0 {
                break;
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        assert_eq!(actual, expected);
        assert!(pool.is_idle());
    }

    #[test]
    fn disconnected_pool_releases_pending_immediately() {
        let (req_tx, req_rx) = unbounded::<(PathBuf, PendingTicket)>();
        let (_res_tx, res_rx) = crossbeam_channel::bounded(RESULT_QUEUE_CAPACITY);
        drop(req_rx);
        let pool = MetadataPool {
            req_tx,
            res_rx,
            pending: Arc::new(AtomicUsize::new(0)),
        };
        pool.submit(PathBuf::from("/nonexistent/song.flac"));
        assert_eq!(pool.pending(), 0, "通道断开时提交不得泄漏 pending");
        assert!(pool.is_idle());
    }
}
