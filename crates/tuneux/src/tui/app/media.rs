//! 媒体信息：元数据缓存、歌词加载、封面解码。
//!
//! 本模块是 App 的媒体信息域（叶子模块，不依赖其他子模块）。

use image;
use tuneux_mediax::lyrics;
use tuneux_mediax::metadata;

use super::App;

/// 元数据缓存上限（条目已剥离封面字节，单条很小；上限防大库无限积累）。
const METADATA_CACHE_MAX: usize = 500;
/// 预取窗口：从当前播放位置向前覆盖的显示序条目数。小于缓存上限，使窗口内
/// 条目加上近期历史可常驻缓存，避免「预取→逐出→再预取」抖动；随播放推进
/// 窗口前移，后段专辑在被播到/接近时自然补齐（不再永久停在头部 500 条）。
const PREFETCH_WINDOW: usize = 300;

/// 写入元数据缓存并执行 LRU 上限：命中旧条目移到队尾（最近使用），新条目
/// 入队尾，超上限逐出队头（最久未用）；`protect`（正在播放的曲目）绝不逐出。
/// 与 `replay_gain_insert_lru` 同范式，缓存表与使用序同步维护。
fn metadata_insert_lru(
    cache: &mut std::collections::HashMap<std::path::PathBuf, metadata::TrackMetadata>,
    order: &mut std::collections::VecDeque<std::path::PathBuf>,
    path: std::path::PathBuf,
    md: metadata::TrackMetadata,
    protect: Option<&std::path::Path>,
) {
    if let Some(pos) = order.iter().position(|p| *p == path) {
        order.remove(pos);
    }
    order.push_back(path.clone());
    cache.insert(path, md);
    while order.len() > METADATA_CACHE_MAX {
        let Some(old) = order.pop_front() else { break };
        if protect.is_some_and(|p| p == old.as_path()) {
            // 当前曲不逐出：移到队尾保留，继续逐出其余最久未用条目。
            order.push_back(old);
            continue;
        }
        cache.remove(&old);
    }
}

/// 命中缓存时把路径标记为最近使用（移到使用序队尾）。
fn metadata_touch(
    order: &mut std::collections::VecDeque<std::path::PathBuf>,
    path: &std::path::Path,
) {
    if let Some(pos) = order.iter().position(|p| p == path) {
        order.remove(pos);
    }
    order.push_back(path.to_path_buf());
}

impl App {
    /// 加载当前曲目的歌词（统一入口，消除两处重复逻辑）。
    ///
    /// 优先级：
    /// 1. 同目录同名 `.lrc`（如 稻香.mp3 → 稻香.lrc）——外部文件优先，方便用户自行替换；
    /// 2. 内嵌歌词标签（ID3v2 USLT / Vorbis LYRICS / MP4 ©lyr）——metadata
    ///    提取后复用 LRC 解析；纯文本（无时间戳）内嵌歌词视为无歌词。
    ///
    /// 注意：`.lrc` 存在但解析出 0 行（空文件/纯元数据）时同样落到内嵌兜底。
    pub(crate) fn load_lyrics_for(&mut self, path: &std::path::Path) -> Option<lyrics::Lyrics> {
        let lrc_path = path.with_extension("lrc");
        let lrc = lyrics::Lyrics::load_from_file(&lrc_path).filter(|l| !l.is_empty());
        lrc.or_else(|| {
            self.current_metadata
                .as_ref()
                .and_then(|m| m.lyrics.as_deref())
                .and_then(lyrics::Lyrics::from_embedded)
        })
    }

    /// 取元数据：优先从缓存读，miss 时调 from_file 并写入缓存。
    pub fn get_or_extract_metadata(&mut self, path: &std::path::Path) -> metadata::TrackMetadata {
        if let Some(cached) = self.metadata_cache.get(path).cloned() {
            // 命中即标记最近使用，LRU 逐出时优先保留近期看过的曲目。
            metadata_touch(&mut self.metadata_order, path);
            return cached;
        }
        let md = metadata::TrackMetadata::from_file(path);
        // 缓存不保留封面原始字节（封面可达数百 KB，500 条缓存会积累大量内存）：
        // 封面只随当前曲目保留在 current_metadata；命中缓存切回时按需补提取。
        let mut cached = md.clone();
        cached.cover = None;
        // LRU 逐出最久未用条目腾位（保护当前曲），不再「整清除当前外全部」——
        // 旧做法每次播未缓存曲都清空近 500 条再重读，造成大库反复读盘抖动。
        metadata_insert_lru(
            &mut self.metadata_cache,
            &mut self.metadata_order,
            path.to_path_buf(),
            cached,
            self.current_path.as_deref(),
        );
        md
    }

    /// 排空恢复期元数据回填事件（每帧上限 limit 条）：只补缺失项，
    /// 不覆盖热路径已提取的缓存。返回本帧合入条数。
    pub(crate) fn drain_restore_metadata(&mut self, limit: usize) -> usize {
        let mut drained = 0;
        while drained < limit {
            match self.restore_meta_rx.try_recv() {
                Ok((path, md)) => {
                    drained += 1;
                    // 只补缺失项；经 LRU 上限维护，保护当前曲。
                    if !self.metadata_cache.contains_key(&path) {
                        metadata_insert_lru(
                            &mut self.metadata_cache,
                            &mut self.metadata_order,
                            path,
                            md,
                            self.current_path.as_deref(),
                        );
                    }
                }
                Err(_) => break,
            }
        }
        drained
    }

    /// 封面浏览的专辑列表：去重的 (专辑名, 代表曲目路径)。
    /// 去重口径统一在 `tuneux_mediax::cover_album_list`（三产品共用）。
    pub fn cover_browser_albums(&self) -> Vec<(String, std::path::PathBuf)> {
        let unknown = self.i18n.t("msg.bm_unknown_album").into_owned().to_string();
        tuneux_mediax::cover_album_list(self.playlist.items(), &unknown)
    }

    /// 取当前曲目的封面（已解码），触发缓存填充。
    pub fn current_decoded_cover(&mut self) -> Option<&image::DynamicImage> {
        let (path, cover) = match (&self.current_path, self.current_metadata.as_ref()) {
            (Some(p), Some(md)) => (p.clone(), md.cover.as_ref()?),
            _ => return None,
        };
        // 负缓存：该曲目封面解码已失败过，直接跳过——避免每帧重试解码 + 刷日志。
        if self.cover_failed_path.as_ref() == Some(&path) {
            return None;
        }
        if let Some((cached_path, _)) = &self.cover_cache {
            if cached_path == &path {
                return self.cover_cache.as_ref().map(|(_, img)| img);
            }
        }
        // 缓存未命中——解码（慢路径，仅第一次）。
        // 统一走 mediax 受限解码：MIME → 魔术字节 → JPEG/PNG/BMP，单边 ≤4096。
        match Self::decode_cover_bytes(&cover.bytes, &cover.mime) {
            Some(img) => {
                self.cover_cache = Some((path, img));
                self.cover_cache.as_ref().map(|(_, img)| img)
            }
            None => {
                // 解码失败：记入负缓存（本曲不再重试），并经 UI 提示一次（自动过期）。
                self.cover_failed_path = Some(path);
                let msg = self.i18n.t("msg.cover_fail").into_owned();
                self.flash_message(&msg);
                None
            }
        }
    }

    /// 确保当前曲目封面面板缩略图已就绪（按路径 + 目标像素区缓存，命中跳过 resize）。
    /// 每帧只做一次键比较，不再逐帧 resize_exact + to_rgba8。
    pub fn ensure_cover_thumb(&mut self, pixel_w: u32, pixel_h: u32) {
        let Some(path) = self.current_path.clone() else {
            return;
        };
        // 命中缓存（路径 + 目标像素区一致）：无需重算。
        if let Some((cp, pw, ph, _, _, _)) = &self.cover_thumb {
            if cp == &path && *pw == pixel_w && *ph == pixel_h {
                return;
            }
        }
        // 未命中：清旧条目，解码原图 + 按比例缩放，写入缓存。
        self.cover_thumb = None;
        let Some(img) = self.current_decoded_cover() else {
            return;
        };
        let (sw, sh) = (img.width().max(1), img.height().max(1));
        let scale = (pixel_w as f32 / sw as f32).min(pixel_h as f32 / sh as f32);
        let w = ((sw as f32 * scale).round() as u32).max(1).min(pixel_w);
        let h = ((sh as f32 * scale).round() as u32).max(1).min(pixel_h);
        let rgba = img
            .resize_exact(w, h, image::imageops::FilterType::Triangle)
            .to_rgba8();
        self.cover_thumb = Some((path, pixel_w, pixel_h, w, h, rgba));
    }

    /// 取当前封面面板缩略图（只读借用）。调用前应先 `ensure_cover_thumb` 命中。
    /// 返回 (实际缩放宽, 实际缩放高, RGBA)；无封面时 None。
    pub fn cover_thumb(&self) -> Option<(u32, u32, &image::RgbaImage)> {
        self.cover_thumb
            .as_ref()
            .map(|(_, _, _, dw, dh, rgba)| (*dw, *dh, rgba))
    }

    /// 解码封面原始字节为 DynamicImage；走 mediax 的受限解码（单边 ≤4096，
    /// 超限拒绝并回退无封面），异常内嵌图或文件夹大图不再触发巨分配。
    fn decode_cover_bytes(bytes: &[u8], mime: &str) -> Option<image::DynamicImage> {
        // 解码失败不在此打日志：调用方已记负缓存并经 UI last_error 提示一次。
        tuneux_mediax::artwork::decode_dynamic(bytes, (!mime.is_empty()).then_some(mime))
    }
}

impl App {
    /// 后台元数据预取：把播放列表里**尚未读到时长**的条目提交给预取池。
    ///
    /// 元数据缓存按需填充——只有光标选中的曲目才经 `get_or_extract_metadata`
    /// 读盘。未被看过的曲目在缓存里没有记录，时长列空白，专辑组头的总时长
    /// 只能累加「光标掠过的那几首」、随光标移动不断变大。
    ///
    /// 节流口径（不节流会把缓存冲满、被上限逐出、再预取，形成抖动）：
    /// - **每帧最多提交 `budget` 条**；
    /// - **从当前播放位置在显示序中的落点起、向前覆盖 `PREFETCH_WINDOW` 条**：
    ///   优先补当前曲附近的组头，随播放推进窗口前移，后段专辑在被接近时补齐
    ///   （旧做法总从头部补且到上限即永久停提交，>500 曲库后段组头永远占位）；
    /// - 窗口小于缓存上限，窗口内条目可常驻，容量由 LRU 逐出兜底，不再永久停提交；
    /// - CUE 分轨共用整轨文件，只按路径提交一次。
    ///
    /// 返回本帧实际提交的条数。
    pub(crate) fn request_missing_metadata(&mut self, budget: usize) -> usize {
        let order = self.playlist.display_order();
        if order.is_empty() {
            return 0;
        }
        // 当前播放曲在显示序中的落点（无当前曲则从头部起）。
        let start = self
            .playlist
            .current_index()
            .and_then(|ci| order.iter().position(|&i| i == ci))
            .unwrap_or(0);
        let window = order.len().min(PREFETCH_WINDOW);
        let mut submitted = 0usize;
        for off in 0..window {
            if submitted >= budget {
                break;
            }
            let index = order[(start + off) % order.len()];
            let Some(item) = self.playlist.items().get(index) else {
                continue;
            };
            if self.metadata_cache.contains_key(&item.path) {
                continue;
            }
            if !self.metadata_pending.insert(item.path.clone()) {
                continue; // 已在预取队列里
            }
            self.metadata_pool.submit(item.path.clone());
            submitted += 1;
        }
        submitted
    }

    /// 有界合入后台元数据结果（每帧最多 `limit` 条），只补缺失项，
    /// 不覆盖热路径已提取的缓存。返回本帧合入条数。
    pub(crate) fn drain_metadata_backfill(&mut self, limit: usize) -> usize {
        let mut drained = 0usize;
        while drained < limit {
            let Some((path, md)) = self.metadata_pool.try_recv() else {
                break;
            };
            self.metadata_pending.remove(&path);
            let mut md = md;
            // 与热路径同口径：缓存不保留封面原始字节。
            md.cover = None;
            // 只补缺失项：热路径已提取的缓存不被后台结果覆盖；经 LRU 上限维护。
            if !self.metadata_cache.contains_key(&path) {
                metadata_insert_lru(
                    &mut self.metadata_cache,
                    &mut self.metadata_order,
                    path,
                    md,
                    self.current_path.as_deref(),
                );
            }
            drained += 1;
        }
        drained
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, VecDeque};
    use std::path::PathBuf;

    /// 受限解码：声明单边超过 4096 的封面被拒绝（不做巨分配），正常小图照常。
    #[test]
    fn cover_decode_rejects_oversized_image_and_accepts_small_one() {
        let huge = image::DynamicImage::ImageRgba8(image::RgbaImage::new(4097, 1));
        let mut cursor = std::io::Cursor::new(Vec::new());
        huge.write_to(&mut cursor, image::ImageFormat::Png)
            .expect("编码超大 PNG");
        assert!(App::decode_cover_bytes(cursor.get_ref(), "image/png").is_none());

        let small = image::DynamicImage::ImageRgba8(image::RgbaImage::new(2, 2));
        let mut cursor = std::io::Cursor::new(Vec::new());
        small
            .write_to(&mut cursor, image::ImageFormat::Png)
            .expect("编码小图 PNG");
        assert!(App::decode_cover_bytes(cursor.get_ref(), "image/png").is_some());
    }

    fn md() -> metadata::TrackMetadata {
        metadata::TrackMetadata::default()
    }

    /// LRU 超上限逐出最久未用条目，而非整清。
    #[test]
    fn metadata_lru_evicts_oldest_not_all() {
        let mut cache: HashMap<PathBuf, metadata::TrackMetadata> = HashMap::new();
        let mut order: VecDeque<PathBuf> = VecDeque::new();
        // 填满上限 + 1 条，触发逐出。
        for i in 0..=METADATA_CACHE_MAX {
            metadata_insert_lru(
                &mut cache,
                &mut order,
                PathBuf::from(format!("/t/{i}.mp3")),
                md(),
                None,
            );
        }
        assert_eq!(
            cache.len(),
            METADATA_CACHE_MAX,
            "应只逐出最旧一条，而非整清"
        );
        assert!(
            !cache.contains_key(&PathBuf::from("/t/0.mp3")),
            "最久未用的第 0 条被逐出"
        );
        assert!(
            cache.contains_key(&PathBuf::from(format!("/t/{METADATA_CACHE_MAX}.mp3"))),
            "最新条目保留"
        );
    }

    /// 正在播放的曲目绝不逐出，即使它最久未用。
    #[test]
    fn metadata_lru_protects_current() {
        let mut cache: HashMap<PathBuf, metadata::TrackMetadata> = HashMap::new();
        let mut order: VecDeque<PathBuf> = VecDeque::new();
        let current = PathBuf::from("/t/current.mp3");
        // 当前曲最先入（最久未用），随后填满上限。
        metadata_insert_lru(
            &mut cache,
            &mut order,
            current.clone(),
            md(),
            Some(&current),
        );
        for i in 0..METADATA_CACHE_MAX {
            metadata_insert_lru(
                &mut cache,
                &mut order,
                PathBuf::from(format!("/t/{i}.mp3")),
                md(),
                Some(&current),
            );
        }
        assert!(cache.contains_key(&current), "当前曲即使最久未用也不得逐出");
        assert!(
            cache.len() <= METADATA_CACHE_MAX + 1,
            "保护当前曲时至多多留一条"
        );
    }

    /// 命中缓存把条目标记为最近使用，后续逐出先逐其它。
    #[test]
    fn metadata_touch_marks_recent() {
        let mut cache: HashMap<PathBuf, metadata::TrackMetadata> = HashMap::new();
        let mut order: VecDeque<PathBuf> = VecDeque::new();
        let a = PathBuf::from("/t/a.mp3");
        metadata_insert_lru(&mut cache, &mut order, a.clone(), md(), None);
        for i in 0..METADATA_CACHE_MAX {
            metadata_insert_lru(
                &mut cache,
                &mut order,
                PathBuf::from(format!("/t/{i}.mp3")),
                md(),
                None,
            );
        }
        // a 本应被逐出；先 touch 再插入一条，a 因最近使用而保留。
        metadata_touch(&mut order, &a);
        cache.insert(a.clone(), md());
        metadata_insert_lru(
            &mut cache,
            &mut order,
            PathBuf::from("/t/new.mp3"),
            md(),
            None,
        );
        assert!(
            cache.contains_key(&a),
            "touch 后 a 成为最近使用，不应被逐出"
        );
    }
}
