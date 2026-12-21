//! # 封面图解码：原始字节 → RGBA 像素（三产品共用）
//!
//! 原三份重复实现（tuneux / fx / max 各一份）收口于此。
//! 公开面不泄露 image crate 类型（返回自有 CoverImage 结构）。
//!
//! 解码回退链：MIME 提示 → 魔术字节探测 → JPEG / PNG / BMP 暴力尝试
//! （与 workspace image features = jpeg + png + bmp 对齐）。

/// 解码后的封面图（RGBA 像素，非 image crate 类型）。
#[derive(Debug, Clone)]
pub struct CoverImage {
    /// 宽（像素）。
    pub width: u32,
    /// 高（像素）。
    pub height: u32,
    /// RGBA 像素数据（长度 = width × height × 4，行主序）。
    pub rgba: Vec<u8>,
}

impl CoverImage {
    /// 取 (x, y) 像素 RGBA；越界返回全透明 `[0, 0, 0, 0]`
    ///（与渲染侧越界口径一致，调用方不必再单独判边界）。
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0, 0];
        }
        let idx = ((y as usize) * (self.width as usize) + x as usize) * 4;
        self.rgba
            .get(idx..idx + 4)
            .map_or([0, 0, 0, 0], |p| [p[0], p[1], p[2], p[3]])
    }
}

/// 解码封面原始字节（回退链见模块文档）。
pub fn decode(bytes: &[u8], mime_hint: Option<&str>) -> Option<CoverImage> {
    let img = decode_dynamic(bytes, mime_hint)?;
    to_cover(img)
}

/// 解码并缩放到指定尺寸内（保持宽高比，Triangle 滤波）。
pub fn decode_thumb(
    bytes: &[u8],
    mime_hint: Option<&str>,
    max_w: u32,
    max_h: u32,
) -> Option<CoverImage> {
    // 目标尺寸为 0 会算出 0 尺寸 resize 输入（debug 构建 panic）：按无效参数处理。
    if max_w == 0 || max_h == 0 {
        return None;
    }
    let img = decode_dynamic(bytes, mime_hint)?;
    let (sw, sh) = (img.width().max(1), img.height().max(1));
    let scale = (max_w as f32 / sw as f32).min(max_h as f32 / sh as f32);
    let dw = ((sw as f32 * scale).round() as u32).max(1).min(max_w);
    let dh = ((sh as f32 * scale).round() as u32).max(1).min(max_h);
    let resized = img
        .resize_exact(dw, dh, image::imageops::FilterType::Triangle)
        .to_rgba8();
    let (w, h) = resized.dimensions();
    Some(CoverImage {
        width: w,
        height: h,
        rgba: resized.into_raw(),
    })
}

/// DynamicImage → CoverImage（内部转换，不外泄 image 类型）。
fn to_cover(img: image::DynamicImage) -> Option<CoverImage> {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some(CoverImage {
        width: w,
        height: h,
        rgba: rgba.into_raw(),
    })
}

/// 单边像素上限（输出上限）：4096×4096 RGBA 最多约 64MB 分配，
/// 对封面展示与缩略场景绰绰有余；单边超过 4096 的合法封面会被拒绝，
/// 这是防解压炸弹的有意取舍（封面用途不需要超过 4K 的分辨率）。
const DECODE_MAX_DIM: u32 = 4096;

/// 解码资源上限：单边像素 ≤ DECODE_MAX_DIM，其余沿用 image 默认。
///
/// max_image_width/height 是 image 的严格上限（头部解析后即校验，
/// 巨像素缓冲不会分配）；max_alloc 沿用默认 512MiB 兜底。
fn decode_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(DECODE_MAX_DIM);
    limits.max_image_height = Some(DECODE_MAX_DIM);
    limits
}

/// 按指定格式解码并套用输出上限（超限声明在头部校验即被拒绝，不做巨分配）。
fn load_limited(bytes: &[u8], fmt: image::ImageFormat) -> Option<image::DynamicImage> {
    let mut reader =
        image::ImageReader::with_format(std::io::BufReader::new(std::io::Cursor::new(bytes)), fmt);
    reader.limits(decode_limits());
    reader.decode().ok()
}

/// 三层回退解码为 DynamicImage；单边像素 ≤ 4096，声明超限即拒绝
///（供单曲封面、封面墙等场景共用，调用方走无封面路径，不做巨分配）。
pub fn decode_dynamic(bytes: &[u8], mime_hint: Option<&str>) -> Option<image::DynamicImage> {
    // 压缩文件字节数不设上限；声明像素和分配额度仍受限，防止小文件
    // 声明巨大尺寸后触发不可控分配（纯色 PNG 几 KB 就能声明 10000×10000）。
    // 超限时调用方走无封面路径，不冒险分配。

    // 1) MIME 提示（来自容器标签的 media_type 字段）
    if let Some(mime) = mime_hint {
        if let Some(fmt) = image::ImageFormat::from_mime_type(mime) {
            if let Some(img) = load_limited(bytes, fmt) {
                return Some(img);
            }
        }
    }
    // 2) 魔术字节探测
    if let Ok(fmt) = image::guess_format(bytes) {
        if let Some(img) = load_limited(bytes, fmt) {
            return Some(img);
        }
    }
    // 3) JPEG / PNG / BMP 暴力尝试（标签声明 MIME 但实际是另一种格式的情况）
    for fmt in [
        image::ImageFormat::Jpeg,
        image::ImageFormat::Png,
        image::ImageFormat::Bmp,
    ] {
        if let Some(img) = load_limited(bytes, fmt) {
            return Some(img);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// clear 之后到达的旧在途结果不得写回；clear 之后提交的结果正常合入。
    #[test]
    fn clear_drops_stale_inflight_results_and_accepts_new_ones() {
        let mut store = CoverThumbStore::new();
        let request = |name: &str| CoverThumbRequest {
            path: std::path::PathBuf::from(name),
            max_w: 8,
            max_h: 8,
        };
        // 模拟一个在途请求（与 thumb() 的登记方式一致）。
        let old = request("/music/old.flac");
        store
            .pending
            .insert((old.path.clone(), 8, 8), store.generation);
        store.clear();
        store.merge_result(CoverThumbResult {
            request: old,
            thumb: None,
        });
        assert!(store.cache.is_empty(), "旧代次的结果不得写回");

        let fresh = request("/music/new.flac");
        store
            .pending
            .insert((fresh.path.clone(), 8, 8), store.generation);
        store.merge_result(CoverThumbResult {
            request: fresh,
            thumb: None,
        });
        assert_eq!(store.cache.len(), 1, "清空后的新结果应正常合入");
        assert!(store.pending.is_empty());
    }

    /// 等待池把一条结果送回来（最多 5 秒）。
    fn recv_result(pool: &CoverThumbPool) -> CoverThumbResult {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(r) = pool.try_recv() {
                return r;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "封面池 5 秒内未返回结果"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// 后台池产出的缩略图 == 各产品原同步实现的算法（逐字节）。
    ///
    /// **真验证**，不是把同一个函数调两遍：左侧走池（后台工人经
    /// `build_thumb`），右侧在本线程按原同步实现的步骤手写一遍
    ///（`from_file().cover` → 解码 → 同样的等比缩放取整 → Triangle）。
    /// 需要本机曲库里有带封面的真实文件；找不到则跳过。
    ///
    /// 这是用后台池替换渲染线程同步建图的前提——替换后封面像素不变。
    #[test]
    fn cover_thumb_pool_matches_sync_implementation_on_real_file() {
        let root = std::path::PathBuf::from("/media/zhanzhang/zhanzhang/zhanzhang/Music");
        let Some(file) = std::fs::read_dir(&root)
            .ok()
            .and_then(|rd| {
                rd.flatten().map(|e| e.path()).find(|album| {
                    album.is_dir()
                        && std::fs::read_dir(album)
                            .ok()
                            .and_then(|sub| {
                                sub.flatten().map(|x| x.path()).find(|p| {
                                    p.extension()
                                        .is_some_and(|e| e.eq_ignore_ascii_case("flac"))
                                        && crate::metadata::TrackMetadata::from_file(p)
                                            .cover
                                            .is_some()
                                })
                            })
                            .is_some()
                })
            })
            .and_then(|album| {
                std::fs::read_dir(album).ok().and_then(|sub| {
                    sub.flatten().map(|x| x.path()).find(|p| {
                        p.extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("flac"))
                    })
                })
            })
        else {
            eprintln!("跳过：曲库未挂载或无带封面的文件");
            return;
        };
        let (w, h) = (30u32, 30u32);
        // 左：池。
        let pool = CoverThumbPool::with_workers(1);
        pool.submit(CoverThumbRequest {
            path: file.clone(),
            max_w: w,
            max_h: h,
        });
        let from_pool = recv_result(&pool).thumb.expect("池应产出缩略图");
        // 右：原同步实现（tuneux / fx 的 build_cover_thumb 的步骤）。
        let cover = crate::metadata::TrackMetadata::from_file(&file)
            .cover
            .expect("文件应有封面");
        let img = image::load_from_memory(&cover.bytes).expect("解码封面");
        let (sw, sh) = (img.width().max(1), img.height().max(1));
        let scale = (w as f32 / sw as f32).min(h as f32 / sh as f32);
        let dw = ((sw as f32 * scale).round() as u32).max(1).min(w);
        let dh = ((sh as f32 * scale).round() as u32).max(1).min(h);
        let expected = img
            .resize_exact(dw, dh, image::imageops::FilterType::Triangle)
            .to_rgba8();
        assert_eq!(from_pool.width, expected.width());
        assert_eq!(from_pool.height, expected.height());
        assert_eq!(
            from_pool.rgba,
            expected.into_raw(),
            "池产出的缩略图必须与原同步实现逐字节一致"
        );
    }

    /// 不存在的文件：结果为 None 且**照样回传**（调用方据此缓存负结果，
    /// 不会对同一文件反复请求），在途计数归还。
    #[test]
    fn cover_thumb_pool_reports_missing_file_and_releases_pending() {
        let pool = CoverThumbPool::with_workers(1);
        let request = CoverThumbRequest {
            path: std::path::PathBuf::from("/nonexistent/cover-test/file.flac"),
            max_w: 30,
            max_h: 30,
        };
        pool.submit(request.clone());
        let result = recv_result(&pool);
        assert_eq!(result.request, request);
        assert!(result.thumb.is_none(), "不存在的文件应无封面");
        // 在途计数归零（票据已 drop）。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while pool.pending() != 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(pool.pending(), 0, "结果取走后在途计数应归零");
        assert!(pool.is_idle(), "应进入空闲态");
    }

    /// 多个请求全部返回，且结果与请求一一对应（路径不串）。
    #[test]
    fn cover_thumb_pool_returns_every_request() {
        let pool = CoverThumbPool::with_workers(2);
        let n = 8;
        for i in 0..n {
            pool.submit(CoverThumbRequest {
                path: std::path::PathBuf::from(format!("/nonexistent/cover-test/{i}.flac")),
                max_w: 30,
                max_h: 30,
            });
        }
        let mut seen = std::collections::HashSet::new();
        for _ in 0..n {
            let r = recv_result(&pool);
            // 路径末尾的编号解析回来，确认一一对应。
            let num: String = r
                .request
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            assert!(seen.insert(num), "同一请求不应返回两次");
        }
        assert_eq!(seen.len(), n);
        assert!(pool.is_idle());
    }

    /// 工人全部 spawn 失败（请求通道断开）：submit 返回 false 且在途计数
    /// 立即归还；store 回滚在途键，is_idle 不会恒 false。
    #[test]
    fn submit_failure_rolls_back_store_pending() {
        let (req_tx, req_rx) = crossbeam_channel::unbounded::<(CoverThumbRequest, PendingTicket)>();
        let (_res_tx, res_rx) = crossbeam_channel::bounded(COVER_RESULT_QUEUE_CAPACITY);
        drop(req_rx);
        let pool = CoverThumbPool {
            req_tx,
            res_rx,
            pending: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        };
        let request = CoverThumbRequest {
            path: std::path::PathBuf::from("/nonexistent/cover-test/spawn-failed.flac"),
            max_w: 30,
            max_h: 30,
        };
        assert!(!pool.submit(request.clone()), "通道断开时提交应失败");
        assert_eq!(pool.pending(), 0, "提交失败不得泄漏在途计数");
        let mut store = CoverThumbStore {
            pool,
            cache: std::collections::HashMap::new(),
            pending: std::collections::HashMap::new(),
            generation: 0,
        };
        assert!(store.thumb(&request.path, 30, 30).is_none());
        assert_eq!(store.pending(), 0, "提交失败不得泄漏在途键");
        assert!(store.is_idle(), "提交失败后应回到空闲态");
    }

    /// 生成 2×2 纯红 PNG 字节（最小合法 PNG，无需外部文件）。
    fn tiny_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png)
            .expect("应能编码 PNG");
        buf.into_inner()
    }

    #[test]
    fn decode_png_basic() {
        let png = tiny_png();
        let cover = decode(&png, None).expect("PNG 应可解码");
        assert_eq!(cover.width, 2);
        assert_eq!(cover.height, 2);
        assert_eq!(cover.rgba.len(), 2 * 2 * 4);
        // 左上角像素 = 红色
        assert_eq!(&cover.rgba[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn decode_bmp_basic() {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 128, 255, 255]));
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Bmp)
            .expect("应能编码 BMP");
        let cover = decode(buf.get_ref(), Some("image/bmp")).expect("BMP 应可解码");
        assert_eq!((cover.width, cover.height), (2, 2));
        assert_eq!(&cover.rgba[..4], &[0, 128, 255, 255]);
    }

    /// 合法图片超过旧 1.2 MB 输入上限后仍应解码。
    #[test]
    fn decode_accepts_bytes_above_former_input_limit() {
        let mut png = tiny_png();
        png.resize(png.len() + 1_200_001, 0);
        assert!(png.len() > 1_200_000);
        let cover = decode(&png, None).expect("大文件封面不应再按压缩字节数拒绝");
        assert_eq!((cover.width, cover.height), (2, 2));
    }

    #[test]
    fn decode_with_wrong_mime_still_works_via_fallback() {
        let png = tiny_png();
        // 故意给错 MIME：回退链应通过魔术字节或暴力尝试命中
        let cover = decode(&png, Some("image/jpeg")).expect("错误 MIME 应回退解码");
        assert_eq!(cover.width, 2);
    }

    #[test]
    fn decode_thumb_scales_down() {
        let png = tiny_png();
        let cover = decode_thumb(&png, None, 1, 1).expect("缩略图应可解码");
        assert_eq!(cover.width, 1);
        assert_eq!(cover.height, 1);
    }

    #[test]
    fn decode_garbage_returns_none() {
        assert!(decode(&[0xFF; 64], None).is_none());
        assert!(decode(b"", None).is_none());
    }

    /// 构造声明 (w, h) 尺寸的全零 RGBA PNG（纯色像素压缩后极小，
    /// 模拟「几 KB 声明巨尺寸」的解压炸弹形态）。
    fn zeros_png(w: u32, h: u32) -> Vec<u8> {
        use image::ImageEncoder;
        let raw = vec![0u8; w as usize * h as usize * 4];
        let mut buf = Vec::new();
        image::codecs::png::PngEncoder::new_with_quality(
            &mut buf,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::NoFilter,
        )
        .write_image(&raw, w, h, image::ExtendedColorType::Rgba8)
        .expect("应能编码 PNG");
        buf
    }

    /// 输出上限回归：压缩后很小的 PNG 声明超过 4096 的宽/高时必须拒绝——
    /// 此类声明若按默认 512MiB 分配额度放行会产生巨像素分配（解压炸弹）；
    /// 受限解码在头部校验即拒，且不误伤限内图。
    #[test]
    fn decode_rejects_dimensions_over_output_limit() {
        let w_over = zeros_png(DECODE_MAX_DIM + 1, 4);
        assert!(w_over.len() < 1_000_000, "炸弹前提：纯色 PNG 压缩后很小");
        assert!(decode(&w_over, None).is_none(), "超宽声明应拒绝");
        assert!(
            decode_thumb(&w_over, None, 32, 32).is_none(),
            "缩略路径同样拒绝"
        );

        let h_over = zeros_png(4, DECODE_MAX_DIM + 1);
        assert!(decode(&h_over, None).is_none(), "超高声明应拒绝");

        // 输出上限内的正常图不受影响。
        assert!(
            decode(&zeros_png(64, 64), None).is_some(),
            "限内图应正常解码"
        );
    }
}

// =============================================================================
// 后台封面缩略图池
// =============================================================================

/// 结果队列容量：UI 每帧有界合入，积压超过即阻塞工人（背压），
/// 避免快速滚动时无限堆积缩略图。
const COVER_RESULT_QUEUE_CAPACITY: usize = 64;

/// 后台封面缩略图池：封面墙专用。
///
/// 封面缩略图要「读标签取封面字节 → 解码 → 缩放」，每张约一两百毫秒
///（封面大或磁盘抖动时更久）。此前两款 TUI 在**渲染线程里同步建图**：
/// 封面墙 3 行高时一屏只有两三张、卡顿不明显；封面放大到一屏 9 张后，
/// 首次打开会卡 1–2 秒，磁盘抖动时可达十几秒。
///
/// 本池把建图挪到少量后台工人；渲染侧只读已就绪的缓存，未就绪的格子
/// 先留空、结果回来后下一帧补上。与 [`crate::metadata_pool::MetadataPool`]
/// 同构：工人 panic 隔离、在途计数、有界结果队列。
pub struct CoverThumbPool {
    req_tx: crossbeam_channel::Sender<(CoverThumbRequest, PendingTicket)>,
    res_rx: crossbeam_channel::Receiver<CoverThumbResult>,
    pending: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

/// 一次缩略图请求：文件路径 + 目标尺寸（像素）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CoverThumbRequest {
    /// 音频文件路径（从其标签里取封面）。
    pub path: std::path::PathBuf,
    /// 目标最大宽（像素）。
    pub max_w: u32,
    /// 目标最大高（像素）。
    pub max_h: u32,
}

/// 缩略图结果：`thumb` 为 `None` 表示无封面或解码失败（同样要回传，
/// 调用方据此缓存负结果，不再重复请求）。
#[derive(Debug, Clone)]
pub struct CoverThumbResult {
    /// 对应的请求。
    pub request: CoverThumbRequest,
    /// 缩略图；无封面 / 解码失败为 `None`。
    pub thumb: Option<CoverImage>,
}

impl Default for CoverThumbPool {
    fn default() -> Self {
        Self::new()
    }
}

impl CoverThumbPool {
    /// 创建封面池。封面解码是 CPU 与 I/O 混合型任务，工人多了只会让磁盘
    /// 磁头来回跳；固定 2 个工人（与 CPU 核数无关），兼顾吞吐与磁盘友好。
    pub fn new() -> Self {
        Self::with_workers(2)
    }

    /// 创建指定工人数的封面池；0 按 1 处理。
    pub fn with_workers(workers: usize) -> Self {
        use crossbeam_channel::{bounded, unbounded};
        let (req_tx, req_rx) = unbounded::<(CoverThumbRequest, PendingTicket)>();
        let (res_tx, res_rx) = bounded(COVER_RESULT_QUEUE_CAPACITY);
        let pending = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for worker in 0..workers.max(1) {
            let req_rx = req_rx.clone();
            let res_tx = res_tx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("cover-thumb-{worker}"))
                .spawn(move || {
                    while let Ok((request, _ticket)) = req_rx.recv() {
                        let thumb = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            build_thumb(&request)
                        }))
                        .unwrap_or(None);
                        if res_tx.send(CoverThumbResult { request, thumb }).is_err() {
                            break;
                        }
                    }
                })
                .inspect_err(|error| eprintln!("cover-thumb-pool: worker spawn failed: {error}"));
        }
        // 丢弃构造期本地副本：若全部工人 spawn 失败，req_rx 立刻断开，
        // submit() 发送失败即自动归还 pending，不出现永久「加载中」。
        drop(req_rx);
        drop(res_tx);
        Self {
            req_tx,
            res_rx,
            pending,
        }
    }

    /// 提交一个缩略图请求；调用方负责去重（同一请求不要重复提交）。
    /// 返回是否提交成功：失败（如工人全部 spawn 失败、通道断开）时在途
    /// 计数立即归还，调用方须同步回滚自己的在途记录。
    pub fn submit(&self, request: CoverThumbRequest) -> bool {
        let ticket = PendingTicket::acquire(&self.pending);
        // 发送失败：ticket 在 send 的参数里被 drop，计数随之归还。
        self.req_tx.send((request, ticket)).is_ok()
    }

    /// 非阻塞取回一条结果。
    pub fn try_recv(&self) -> Option<CoverThumbResult> {
        self.res_rx.try_recv().ok()
    }

    /// 正在排队或处理的请求数。
    pub fn pending(&self) -> usize {
        self.pending.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 是否已全部处理完且 UI 已取走全部结果。
    pub fn is_idle(&self) -> bool {
        self.pending() == 0 && self.res_rx.is_empty()
    }
}

/// 在途计数票据：创建时 +1，drop 时 −1（无论请求成功、失败还是工人 panic，
/// 票据都会被 drop，计数不会泄漏）。
struct PendingTicket(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl PendingTicket {
    fn acquire(counter: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> Self {
        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self(std::sync::Arc::clone(counter))
    }
}

impl Drop for PendingTicket {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// 封面墙缩略图缓存 + 后台池（三产品共用）。
///
/// 产品侧只需持有一个 `CoverThumbStore`：
/// - [`Self::thumb`] 取图——命中缓存直接返回；未命中提交给后台池并返回
///   `None`（渲染线程绝不建图）；
/// - [`Self::drain`] 每帧有界合入后台结果；
/// - [`Self::is_idle`] 是否仍有在途请求（主循环据此决定是否持续重绘）。
///
/// 负结果（无封面 / 解码失败）同样缓存，避免对同一文件反复请求。
/// 缓存键为 `(路径, 目标宽, 目标高)`，换尺寸不会读到旧小图。
pub struct CoverThumbStore {
    pool: CoverThumbPool,
    cache: std::collections::HashMap<(std::path::PathBuf, u32, u32), Option<CoverImage>>,
    /// 在途键及其提交代次；清空缓存时递增代次，旧代次的结果不再写回。
    pending: std::collections::HashMap<(std::path::PathBuf, u32, u32), u64>,
    generation: u64,
}

impl Default for CoverThumbStore {
    fn default() -> Self {
        Self::new()
    }
}

impl CoverThumbStore {
    /// 创建空缓存 + 一个后台封面池。
    pub fn new() -> Self {
        Self {
            pool: CoverThumbPool::new(),
            cache: std::collections::HashMap::new(),
            pending: std::collections::HashMap::new(),
            generation: 0,
        }
    }

    /// 按路径 + 目标尺寸取缩略图。未命中且未在途 → 提交后台请求并返回
    /// `None`（下一帧起结果经 `drain` 合入后可取）。`None` 也可能是已确认
    /// 的无封面（负缓存）。
    pub fn thumb(&mut self, path: &std::path::Path, max_w: u32, max_h: u32) -> Option<&CoverImage> {
        let key = (path.to_path_buf(), max_w, max_h);
        if !self.cache.contains_key(&key)
            && self.pending.insert(key.clone(), self.generation).is_none()
        {
            let submitted = self.pool.submit(CoverThumbRequest {
                path: path.to_path_buf(),
                max_w,
                max_h,
            });
            if !submitted {
                // 提交失败（如工人全部 spawn 失败）：不会有结果回来，
                // 回滚在途键，避免 is_idle 恒 false、主循环永久重绘。
                self.pending.remove(&key);
            }
        }
        self.cache.get(&key).and_then(|entry| entry.as_ref())
    }

    /// 有界合入后台结果（每帧最多 `limit` 张）；只填尚未缓存的键。
    /// 返回本帧合入张数；仍有在途时主循环应继续重绘。
    pub fn drain(&mut self, limit: usize) -> usize {
        let mut drained = 0usize;
        while drained < limit {
            let Some(result) = self.pool.try_recv() else {
                break;
            };
            self.merge_result(result);
            drained += 1;
        }
        drained
    }

    /// 合入一条后台结果：只接受当前代次的在途键，旧代次（clear 之前提交的）
    /// 结果直接丢弃——清空后旧结果不得把缓存重新填上。
    fn merge_result(&mut self, result: CoverThumbResult) {
        let key = (
            result.request.path.clone(),
            result.request.max_w,
            result.request.max_h,
        );
        let current = self
            .pending
            .remove(&key)
            .is_some_and(|generation| generation == self.generation);
        if current {
            self.cache.entry(key).or_insert(result.thumb);
        }
    }

    /// 是否仍有请求在途（结果尚未合入）。主循环据此保持轮询重绘。
    pub fn is_idle(&self) -> bool {
        self.pending.is_empty()
    }

    /// 在途请求数（诊断 / 测试用）。
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// 已缓存条目数（含负缓存；诊断 / 测试用）。
    pub fn cached(&self) -> usize {
        self.cache.len()
    }

    /// 清空缓存：递增代次，之后到达的旧在途结果不再写回（在途键保留，
    /// 主循环继续 drain 把它们排空，不取消后台任务）。
    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.cache.clear();
    }
}

/// 建一张缩略图：读标签取封面字节 → 解码 → 等比缩放到目标尺寸内。
///
/// 缩放算法与各产品原有的同步实现逐行一致（Triangle 滤波、同样的
/// 取整），因此后台产出的缩略图与原先字节相同，封面观感不变。
///
/// 内嵌封面直接 decode_thumb（一次解码即出图），不再经 from_file 的
/// 全分辨率校验解码（此前每张封面要解码两次）；内嵌缺失或解码失败时
/// 回退文件夹封面，与 from_file 的封面口径一致。
fn build_thumb(request: &CoverThumbRequest) -> Option<CoverImage> {
    let (_, tags) = tuneux_corex::probe_metadata(&request.path)?;
    if let Some((bytes, mime)) = &tags.cover {
        if let Some(thumb) = decode_thumb(bytes, Some(mime), request.max_w, request.max_h) {
            return Some(thumb);
        }
    }
    let cover = crate::metadata::TrackMetadata::folder_cover(&request.path, tags.album.as_deref())?;
    decode_thumb(
        &cover.bytes,
        Some(&cover.mime),
        request.max_w,
        request.max_h,
    )
}
