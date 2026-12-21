//! # 并行扫描池（三端共享）
//!
//! 目录遍历 + 标签读取并行化：1 walker 线程（递归 + 分类 + 同名整轨
//! 去重）+ N 标签工人线程（并行读标签 / 展开 CUE），结果流式回传。
//! 多核 SSD 下标签阶段近线性加速；HDD 受随机 IO 限制收益有限。
//!
//! 三端共用（tuneux / fx / max）：submit() 投递路径 → 主循环 try_recv()
//! 逐帧排空 → pending() > 0 表示扫描中。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crossbeam_channel::{unbounded, Receiver, Sender};

use crate::metadata::TrackMetadata;
use crate::playlist_item::PlaylistItem;

// =============================================================================
// 公共类型
// =============================================================================

/// 扫描池回传给 UI 的事件。
#[derive(Debug)]
pub enum ScanEvent {
    /// 一个文件展开出的可加入条目（CUE 可包含多轨）。
    Items(Vec<PlaylistItem>),
    /// CUE 无法展开，必须保留诊断，不能让同名整轨被跳过后无声消失。
    CueError {
        /// 无法解析或找不到音频的 CUE 路径。
        path: PathBuf,
        /// 供 UI 显示的错误说明。
        message: String,
    },
}

/// 并行扫描池（walker + N 工人）。
pub struct ScanPool {
    /// 扫描请求发送端（UI → walker；随消息携带 RAII 计数票据）。
    req_tx: Sender<(PathBuf, PendingTicket)>,
    /// 事件接收端（工人 → UI；每项一批）。
    res_rx: Receiver<ScanEvent>,
    /// 在途扫描条目数（>0 = 扫描中）。
    pending: Arc<AtomicUsize>,
}

impl Default for ScanPool {
    fn default() -> Self {
        Self::new()
    }
}

impl ScanPool {
    /// 创建扫描池（workers = min(CPU 核数, 8)，至少 1 个工人）。
    pub fn new() -> Self {
        let n_workers = std::thread::available_parallelism()
            .map(|v| v.get())
            .unwrap_or(4)
            .clamp(1, 8);
        Self::with_workers(n_workers)
    }

    /// 创建指定工人数的扫描池；0 按 1 处理，确保任务可完成。
    pub fn with_workers(n_workers: usize) -> Self {
        let (req_tx, req_rx) = unbounded::<(PathBuf, PendingTicket)>();
        let (work_tx, work_rx) = crossbeam_channel::bounded::<(PathBuf, PendingTicket)>(64);
        let (res_tx, res_rx) = crossbeam_channel::bounded(64);
        let pending = Arc::new(AtomicUsize::new(0));

        // —— 先启动标签工人：全部 spawn 失败时不启动 walker，避免无工人可消费却白白遍历 ——
        //
        // pending 计数规则（全程由 PendingTicket RAII 守恒，无手配 fetch_sub）：
        // · 根请求在 submit 时获取票据随消息入 req_tx；
        // · 子目录 push 进 stack 时获取票据随路径入栈；
        // · 文件发往 work_tx 时获取票据随路径入队；
        // · 无论 spawn 失败、send 失败、通道断开、提前退出还是 panic，
        //   票据 Drop 时必然归还计数，不可能永久卡在「扫描中」。
        let mut spawned_workers = 0usize;
        for wid in 0..n_workers.max(1) {
            let work_rx = work_rx.clone();
            let res_tx = res_tx.clone();
            if std::thread::Builder::new()
                .name(format!("scan-tag-{wid}"))
                .spawn(move || {
                    while let Ok((fp, _ticket)) = work_rx.recv() {
                        // panic 隔离：单个坏文件崩溃不得杀死工人线程。
                        let fp_error = fp.clone();
                        let outcome =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                let is_m3u =
                                    fp.extension().and_then(|x| x.to_str()).is_some_and(|x| {
                                        x.eq_ignore_ascii_case("m3u")
                                            || x.eq_ignore_ascii_case("m3u8")
                                    });
                                if is_m3u {
                                    match load_m3u_items(&fp) {
                                        Ok(items) => ScanEvent::Items(items),
                                        Err(message) => ScanEvent::CueError {
                                            path: fp.clone(),
                                            message,
                                        },
                                    }
                                } else {
                                    let is_cue = fp
                                        .extension()
                                        .and_then(|x| x.to_str())
                                        .is_some_and(|x| x.eq_ignore_ascii_case("cue"));
                                    if is_cue {
                                        match crate::cue::cue_items_from_cue_file(&fp) {
                                            Some((items, _, _)) => ScanEvent::Items(items),
                                            None => ScanEvent::CueError {
                                                path: fp.clone(),
                                                message: "CUE 解析失败、音频文件缺失或没有可播音轨"
                                                    .into(),
                                            },
                                        }
                                    } else {
                                        let md = TrackMetadata::from_file_without_cover(&fp);
                                        ScanEvent::Items(vec![PlaylistItem {
                                            path: fp,
                                            album: md.album,
                                            track_number: md.track_number,
                                            cue: None,
                                        }])
                                    }
                                }
                            }));
                        let event = outcome.unwrap_or(ScanEvent::CueError {
                            path: fp_error,
                            message: "内部错误：处理文件时异常退出（已跳过该文件）".into(),
                        });
                        if res_tx.send(event).is_err() {
                            break;
                        }
                    }
                })
                .inspect_err(|error| eprintln!("scan-pool: worker spawn failed: {error}"))
                .is_ok()
            {
                spawned_workers += 1;
            }
        }
        drop(work_rx);
        drop(res_tx);

        // —— walker：仅在至少 1 名工人就绪时启动；spawn 失败时 req_rx 自动关闭 ——
        if spawned_workers > 0 {
            let pend = pending.clone();
            let _ = std::thread::Builder::new()
                .name("scan-walker".into())
                .spawn(move || {
                    while let Ok((root, root_ticket)) = req_rx.recv() {
                        // 符号链接环防护：按 canonicalize 规范化路径建 visited 集合，
                        // 同一物理目录只遍历一次。
                        let mut visited: std::collections::HashSet<PathBuf> =
                            std::collections::HashSet::new();
                        let mut stack = vec![(root, root_ticket)];
                        while let Some((dir, _dir_ticket)) = stack.pop() {
                            if dir.is_file() {
                                // 单文件根请求同样受播放来源准入约束，不能绕过
                                // 目录遍历分支把封面、说明或校验文件交给标签工人。
                                if !crate::m3u::is_playlist_source_path(&dir) {
                                    continue;
                                }
                                let ticket = PendingTicket::acquire(&pend);
                                if work_tx.send((dir, ticket)).is_err() {
                                    break;
                                }
                                continue;
                            }
                            let canon = std::fs::canonicalize(&dir).unwrap_or(dir.clone());
                            if !visited.insert(canon) {
                                continue;
                            }
                            let Ok(rd) = std::fs::read_dir(&dir) else {
                                continue;
                            };
                            let mut audios: Vec<PathBuf> = Vec::new();
                            let mut cue_stems: Vec<String> = Vec::new();
                            let mut channel_closed = false;
                            for e in rd.flatten() {
                                let fp = e.path();
                                if fp.is_dir() {
                                    stack.push((fp, PendingTicket::acquire(&pend)));
                                    continue;
                                }
                                // 准入：只收音频 / .cue / .m3u（与 m3u::read_paths、
                                // 各产品单文件入口同一判据）。
                                if !crate::m3u::is_playlist_source_path(&fp) {
                                    continue;
                                }
                                let ext = fp
                                    .extension()
                                    .and_then(|x| x.to_str())
                                    .unwrap_or_default()
                                    .to_ascii_lowercase();
                                if ext == "cue" {
                                    if let Some(st) = fp.file_stem().and_then(|x| x.to_str()) {
                                        cue_stems.push(st.to_string());
                                    }
                                    let ticket = PendingTicket::acquire(&pend);
                                    if work_tx.send((fp, ticket)).is_err() {
                                        channel_closed = true;
                                        break;
                                    }
                                } else {
                                    audios.push(fp);
                                }
                            }
                            if channel_closed {
                                break;
                            }
                            // 有同名 .cue 的整轨镜像跳过（防与分轨重复）
                            for fp in audios {
                                let shadowed =
                                    fp.file_stem().and_then(|x| x.to_str()).is_some_and(|st| {
                                        cue_stems.iter().any(|c| c.eq_ignore_ascii_case(st))
                                    });
                                if !shadowed {
                                    let ticket = PendingTicket::acquire(&pend);
                                    if work_tx.send((fp, ticket)).is_err() {
                                        channel_closed = true;
                                        break;
                                    }
                                }
                            }
                            if channel_closed {
                                break;
                            }
                        }
                    }
                })
                .inspect_err(|error| eprintln!("scan-pool: walker spawn failed: {error}"));
        } else {
            drop(req_rx);
            drop(work_tx);
        }

        Self {
            req_tx,
            res_rx,
            pending,
        }
    }

    /// 投递扫描请求（目录或文件路径）。
    pub fn submit(&self, path: PathBuf) {
        let ticket = PendingTicket::acquire(&self.pending);
        let _ = self.req_tx.send((path, ticket));
    }

    /// 放弃当前全部扫描及未消费结果。旧工人可能在后台完成正在读取的文件，
    /// 但其结果通道已断开，不会再合入 UI；新请求由新池独立处理。
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// 非阻塞取一个事件（无事件返回 None）。
    pub fn try_recv(&self) -> Option<ScanEvent> {
        self.res_rx.try_recv().ok()
    }

    /// 在途扫描条目数（>0 = 扫描中）。
    pub fn pending(&self) -> usize {
        self.pending.load(Ordering::Relaxed)
    }

    /// 是否可宣告本轮完成：工人完成且 UI 已排空全部结果。
    pub fn is_idle(&self) -> bool {
        self.pending() == 0 && self.res_rx.is_empty()
    }
}

/// 把 M3U 中的本地媒体展开为普通条目或 CUE 分轨。
fn load_m3u_items(path: &Path) -> Result<Vec<PlaylistItem>, String> {
    let paths = crate::m3u::read_paths(path)?;
    let mut items = Vec::new();
    for path in paths {
        let is_cue = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cue"));
        if is_cue {
            let Some((expanded, _, _)) = crate::cue::cue_items_from_cue_file(&path) else {
                return Err(format!("CUE 解析失败：{}", path.display()));
            };
            items.extend(expanded);
        } else {
            // 扫描/导入路径只需专辑与轨号；封面由展示层按需加载，不在此全量解码。
            let md = TrackMetadata::from_file_without_cover(&path);
            items.push(PlaylistItem {
                path,
                album: md.album,
                track_number: md.track_number,
                cue: None,
            });
        }
    }
    Ok(items)
}

/// pending 计数的 RAII 票据：构造时加 1、Drop 时归还。
/// 随路径沿通道和栈传递，确保 spawn 失败、发送失败、通道关闭或 panic 均不泄漏计数。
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

    /// 目录扫描只产出播放来源：专辑目录里的 .nfo / 封面图 / .txt / 无扩展名
    /// 文件不得成为条目。回归真实缺陷：walker 此前除 .cue 外一律入队，
    /// 真实曲库一张 34 轨专辑混入 nfo + 两张 jpg（38 条）。
    #[test]
    fn directory_scan_skips_non_audio_companions() {
        let dir = std::env::temp_dir().join(format!("tuneux_scan_nonaudio_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for name in [
            "01.flac",
            "02.flac",
            "sub/03.flac",
            "00.Info.nfo",
            "Cover.jpg",
            "Front.png",
            "notes.txt",
            "noext",
        ] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let pool = ScanPool::new();
        pool.submit(dir.clone());
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut names: Vec<String> = Vec::new();
        while Instant::now() < deadline {
            match pool.try_recv() {
                Some(ScanEvent::Items(items)) => names.extend(
                    items
                        .iter()
                        .map(|i| i.path.file_name().unwrap().to_string_lossy().into_owned()),
                ),
                Some(_) => {}
                None => {
                    if pool.is_idle() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        names.sort();
        assert_eq!(
            names,
            vec![
                "01.flac".to_string(),
                "02.flac".to_string(),
                "03.flac".to_string()
            ],
            "只应产出 3 个音频，实际：{names:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn next_event(pool: &ScanPool) -> ScanEvent {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(event) = pool.try_recv() {
                return event;
            }
            assert!(Instant::now() < deadline, "扫描结果超时");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn zero_workers_still_processes_and_releases_count() {
        let path = std::env::temp_dir().join(format!(
            "tuneux_scan_zero_workers_{}.mp3",
            std::process::id()
        ));
        std::fs::write(&path, b"test").unwrap();
        let pool = ScanPool::with_workers(0);
        pool.submit(path.clone());
        assert!(
            (1..=2).contains(&pool.pending()),
            "根票据与工人票据允许短暂并存，不能出现假完成"
        );
        match next_event(&pool) {
            ScanEvent::Items(items) => assert_eq!(items[0].path, path),
            _ => panic!("普通文件应产生条目"),
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while pool.pending() != 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(pool.pending(), 0);
        assert!(pool.is_idle());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn single_non_audio_root_is_rejected() {
        let path = std::env::temp_dir().join(format!(
            "tuneux_scan_root_nonaudio_{}.jpg",
            std::process::id()
        ));
        std::fs::write(&path, b"not audio").unwrap();
        let pool = ScanPool::with_workers(1);
        pool.submit(path.clone());
        let deadline = Instant::now() + Duration::from_secs(2);
        while !pool.is_idle() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(pool.is_idle());
        assert!(pool.try_recv().is_none(), "非音频根文件不得产出条目");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn m3u_items_resolve_relative_paths() {
        let dir = std::env::temp_dir().join(format!("tuneux_scan_m3u_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let song = dir.join("song.mp3");
        std::fs::write(&song, b"test").unwrap();
        let list = dir.join("list.m3u");
        std::fs::write(&list, b"song.mp3\nmissing.mp3\nnested.m3u8\n").unwrap();
        let items = load_m3u_items(&list).expect("应导入有效条目");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].path, song);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reset_discards_old_scan_results() {
        let root = std::env::temp_dir().join(format!("tuneux_scan_reset_{}", std::process::id()));
        let old = root.join("old");
        let new = root.join("new");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        for index in 0..128 {
            std::fs::write(old.join(format!("old-{index}.mp3")), b"old").unwrap();
        }
        let expected = new.join("new.mp3");
        std::fs::write(&expected, b"new").unwrap();
        let mut pool = ScanPool::with_workers(1);
        pool.submit(old.clone());
        pool.reset();
        pool.submit(new.clone());
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut found = false;
        while Instant::now() < deadline {
            if let Some(ScanEvent::Items(items)) = pool.try_recv() {
                for item in items {
                    assert!(!item.path.starts_with(&old), "旧扫描结果不得回流");
                    found |= item.path == expected;
                }
            }
            if found && pool.is_idle() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(found, "重置后的新扫描应正常完成");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_cue_reports_error_instead_of_empty_batch() {
        let path = std::env::temp_dir().join(format!(
            "tuneux_scan_invalid_cue_{}.cue",
            std::process::id()
        ));
        std::fs::write(&path, b"not a cue").unwrap();
        let pool = ScanPool::with_workers(1);
        pool.submit(path.clone());
        match next_event(&pool) {
            ScanEvent::CueError {
                path: error_path, ..
            } => assert_eq!(error_path, path),
            _ => panic!("损坏的 CUE 应报告错误"),
        }
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn disconnected_pool_releases_pending_immediately() {
        let (req_tx, req_rx) = unbounded::<(PathBuf, PendingTicket)>();
        let (_res_tx, res_rx) = crossbeam_channel::bounded(64);
        drop(req_rx);
        let pool = ScanPool {
            req_tx,
            res_rx,
            pending: Arc::new(AtomicUsize::new(0)),
        };
        pool.submit(PathBuf::from("/nonexistent/dir"));
        assert_eq!(pool.pending(), 0, "通道断开时提交不得泄漏 pending");
        assert!(pool.is_idle());
    }
}
