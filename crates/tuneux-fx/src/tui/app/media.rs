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
/// 窗口前移，后段专辑在被播到/接近时自然补齐。
const PREFETCH_WINDOW: usize = 300;

/// 写入元数据缓存并执行 LRU 上限：命中旧条目移到队尾（最近使用），新条目
/// 入队尾，超上限逐出队头（最久未用）；`protect`（正在播放的曲目）绝不逐出。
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
    /// 扫描结果合入时把缺失路径交给后台元数据池，不在 UI 线程读盘。
    pub(crate) fn fill_scan_metadata_cache(&mut self, items: &[tuneux_mediax::PlaylistItem]) {
        for item in items {
            // 上限守卫：避免超大目录一次性把预取队列冲爆（旧做法无守卫）；
            // 远离当前曲的条目由窗口化 request_missing_metadata 在接近时补齐。
            if self.metadata_cache.len() + self.metadata_pending.len() >= METADATA_CACHE_MAX {
                break;
            }
            // CUE 标题/表演者已在分轨引用中；同路径分轨共用一次整轨读取。
            if item.cue.is_some()
                || self.metadata_cache.contains_key(&item.path)
                || !self.metadata_pending.insert(item.path.clone())
            {
                continue;
            }
            self.metadata_pool.submit(item.path.clone());
        }
    }

    /// 按缺失补请求：把播放列表里**尚未进缓存**的条目提交给后台元数据池。
    ///
    /// `fill_scan_metadata_cache` 只覆盖「扫描合入」这一入口；启动恢复、
    /// M3U 导入、拖拽、单文件加入进来的条目不经过它，缓存里没有记录——
    /// 时长列空白，专辑组头也汇总不到它们。本函数按显示序补这些缺口。
    ///
    /// 节流：每帧最多 `budget` 条；已在队列的不重复提交；CUE 分轨共用
    /// 整轨文件，按路径只提交一次。返回本帧实际提交条数。
    pub(crate) fn request_missing_metadata(&mut self, budget: usize) -> usize {
        let order = self.playlist.display_order();
        if order.is_empty() {
            return 0;
        }
        // 从当前播放位置在显示序中的落点起、向前覆盖 PREFETCH_WINDOW 条：
        // 优先补当前曲附近，随播放推进窗口前移，后段专辑被接近时补齐。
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
            if self.metadata_cache.contains_key(&item.path)
                || !self.metadata_pending.insert(item.path.clone())
            {
                continue;
            }
            self.metadata_pool.submit(item.path.clone());
            submitted += 1;
        }
        submitted
    }

    /// 有界合入后台标签结果；热路径已提取的缓存不被旧结果覆盖。
    pub(crate) fn drain_metadata_backfill(&mut self, limit: usize) {
        let mut drained = 0;
        while drained < limit {
            let Some((path, metadata)) = self.metadata_pool.try_recv() else {
                break;
            };
            self.metadata_pending.remove(&path);
            // 只补缺失项；经 LRU 上限维护，保护当前曲（旧做法无上限，回填可无限增长）。
            if !self.metadata_cache.contains_key(&path) {
                let mut metadata = metadata;
                metadata.cover = None;
                metadata_insert_lru(
                    &mut self.metadata_cache,
                    &mut self.metadata_order,
                    path,
                    metadata,
                    self.current_path.as_deref(),
                );
            }
            drained += 1;
        }
    }

    /// 取元数据：优先从缓存读，miss 时调 from_file 并写入缓存。
    ///
    /// 容量上限：元数据缓存无限增长会持续积累内存。
    /// 超过上限时只清掉**非当前曲目**的条目——保留正在播放的元数据
    ///（封面/歌词频繁读取），避免整体清空后下一帧又得重提当前曲目。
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
        // LRU 逐出最久未用条目腾位（保护当前曲），不再「整清除当前外全部」。
        metadata_insert_lru(
            &mut self.metadata_cache,
            &mut self.metadata_order,
            path.to_path_buf(),
            cached,
            self.current_path.as_deref(),
        );
        md
    }

    /// 读取歌词（外部 .lrc 优先，其次内嵌标签）。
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
                let m = self.i18n.t("msg.cover_fail").into_owned();
                self.flash_message(&m);
                None
            }
        }
    }

    /// 确保当前曲目的封面缩略图已就绪（按路径 + 目标像素区缓存，命中则跳过 resize）。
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

    /// 取当前缩略图（只读借用）。调用前应先 `ensure_cover_thumb` 命中。
    /// 返回 (实际缩放宽, 实际缩放高, RGBA)；无封面时 None。
    pub fn cover_thumb(&self) -> Option<(u32, u32, &image::RgbaImage)> {
        self.cover_thumb
            .as_ref()
            .map(|(_, _, _, dw, dh, rgba)| (*dw, *dh, rgba))
    }

    /// 解码封面原始字节为 DynamicImage。
    /// 解码封面原始字节为 DynamicImage；走 mediax 的受限解码（单边 ≤4096，
    /// 超限拒绝并回退无封面），异常内嵌图或文件夹大图不再触发巨分配。
    fn decode_cover_bytes(bytes: &[u8], mime: &str) -> Option<image::DynamicImage> {
        // 解码失败由调用方记负缓存并经 UI 提示，不在此打日志（避免每帧刷屏）。
        tuneux_mediax::artwork::decode_dynamic(bytes, (!mime.is_empty()).then_some(mime))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 写一个最小可探测的 16 位单声道 WAV（44 字节头 + 4 个采样），
    /// 供元数据提取测试用（无标签，title 走 file_stem 兜底）。
    /// 放进独立子目录：文件夹封面回退只扫同目录，避免命中系统临时区噪声。
    fn write_minimal_wav(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
        std::fs::create_dir_all(dir).expect("建测试目录");
        let path = dir.join(name);
        let data_len: u32 = 8;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36u32 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&1u16.to_le_bytes()); // 单声道
        bytes.extend_from_slice(&44100u32.to_le_bytes());
        bytes.extend_from_slice(&88200u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 8]);
        std::fs::write(&path, bytes).expect("写测试 wav");
        path
    }

    /// 扫描合入回填——缓存缺失的普通条目入库后可被标题搜索命中；
    /// CUE 分轨跳过（标题在 cue 引用里）、封面字节剥离。
    #[test]
    fn fill_scan_metadata_cache_populates_missing_entries() {
        let dir = std::env::temp_dir().join("tuneux_fx_scan_fill");
        let wav = write_minimal_wav(&dir, "tuneux_fx_scan_fill.wav");
        let cue_path = std::path::PathBuf::from("/nonexistent/cue.flac");
        let config = crate::config::Config::default();
        let mut app = App::new_without_audio(&config);
        let batch = [
            tuneux_mediax::PlaylistItem {
                path: wav.clone(),
                album: None,
                track_number: None,
                cue: None,
            },
            tuneux_mediax::PlaylistItem {
                path: cue_path.clone(),
                album: None,
                track_number: None,
                cue: Some(tuneux_mediax::CueRef {
                    index: 1,
                    title: "第一轨".into(),
                    performer: None,
                    start_ms: 0,
                    end_ms: None,
                }),
            },
        ];
        app.fill_scan_metadata_cache(&batch);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !app.metadata_cache.contains_key(&wav) && std::time::Instant::now() < deadline {
            app.drain_metadata_backfill(64);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let md = app
            .metadata_cache
            .get(&wav)
            .expect("普通条目应后台回填缓存");
        assert_eq!(
            md.title.as_deref(),
            Some("tuneux_fx_scan_fill"),
            "无标签 wav 的标题走文件名兜底"
        );
        assert!(md.cover.is_none(), "缓存条目必须剥离封面字节");
        assert!(
            !app.metadata_cache.contains_key(&cue_path),
            "CUE 分轨不逐轨回填整轨元数据"
        );
        let _ = std::fs::remove_file(&wav);
    }

    /// 已缓存条目不被扫描回填覆盖（保留热路径/启动预填的条目）。
    #[test]
    fn fill_scan_metadata_cache_keeps_existing_entries() {
        let dir = std::env::temp_dir().join("tuneux_fx_scan_fill_keep");
        let wav = write_minimal_wav(&dir, "tuneux_fx_scan_fill_keep.wav");
        let config = crate::config::Config::default();
        let mut app = App::new_without_audio(&config);
        let existing = metadata::TrackMetadata {
            title: Some("已有标题".into()),
            ..Default::default()
        };
        app.metadata_cache.insert(wav.clone(), existing);
        app.fill_scan_metadata_cache(&[tuneux_mediax::PlaylistItem {
            path: wav.clone(),
            album: None,
            track_number: None,
            cue: None,
        }]);
        let md = app.metadata_cache.get(&wav).expect("缓存条目仍在");
        assert_eq!(md.title.as_deref(), Some("已有标题"), "已缓存条目不被覆盖");
        let _ = std::fs::remove_file(&wav);
    }
}
