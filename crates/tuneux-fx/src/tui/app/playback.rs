//! 播放控制：播放/暂停、音量、seek、切曲全流程、引擎错误轮询。
//!
//! 与 tuneux 同一引擎命令模型（[`audio::AudioCmd`]）。已接入 ReplayGain
//! （查缓存应用整曲增益；引擎测量结果由主循环回读缓存）与 CUE 分轨。

use crate::config::Config;
use crate::playlist;
use tuneux_corex as audio;

use super::App;

/// 由条目构造预载目标：CUE 分轨按区间预载（起点/终点毫秒换算秒），
/// 普通曲目整文件预载。
pub(crate) fn preload_target_of(item: &playlist::PlaylistItem) -> audio::PreloadTarget {
    match &item.cue {
        Some(cue) => audio::PreloadTarget::range(
            item.path.clone(),
            cue.start_ms as f64 / 1000.0,
            cue.end_ms.map(|e| e as f64 / 1000.0),
        ),
        None => audio::PreloadTarget::whole(item.path.clone()),
    }
}

impl App {
    /// 当前条目的 CUE 引用（克隆；普通曲目为 None）。
    pub(crate) fn current_cue(&self) -> Option<playlist::CueRef> {
        self.playlist
            .current_index()
            .and_then(|i| self.playlist.items().get(i))
            .and_then(|it| it.cue.clone())
    }

    /// 当前条目是否为 CUE 分轨（断点保存等场景的守卫）。
    pub(crate) fn current_item_is_cue(&self) -> bool {
        self.playlist
            .current_index()
            .and_then(|i| self.playlist.items().get(i))
            .is_some_and(|it| it.cue.is_some())
    }

    /// 拉取 engine 的最新错误，并清理过期的错误显示（主循环每帧调用）。
    pub fn refresh_last_error(&mut self) {
        if let Some(engine) = &self.engine {
            if let Some(err) = engine.take_last_error() {
                self.last_error = Some(err);
                self.last_error_at = Some(std::time::Instant::now());
            }
        }
        if let Some(at) = self.last_error_at {
            if at.elapsed() > std::time::Duration::from_secs(5) {
                self.last_error = None;
                self.last_error_at = None;
            }
        }
    }

    /// 切曲前清理：取走引擎滞留的测量增益（旧曲结果，不能滞留被新曲错领），
    /// 并排空残留的切曲 / 结束 / 失败事件（防旧事件触发额外自动切曲）。
    /// 返回旧曲滞留的测量增益（dB）；调用方负责归档到旧曲路径。
    fn drain_residual_events(&self) -> Option<f64> {
        let engine = self.engine.as_ref()?;
        let gain = engine.take_measured_gain_db();
        while engine.poll_track_switched().is_some() {}
        while engine.poll_finished().is_some() {}
        while engine.poll_failed().is_some() {}
        gain
    }

    /// 切到列表指定项，触发播放 + 更新元数据（断点续播）。
    pub fn play_and_update_current(&mut self, index: usize, config: &Config) {
        // 切曲前：存旧位置（供下次接着听）。CUE 分轨不写断点——断点表以文件
        // 路径为键，整轨位置会覆盖该文件作为普通曲目播放时的续播点。
        let old_is_cue = self.current_item_is_cue();
        if !old_is_cue {
            if let Some(old_path) = &self.current_path {
                if let Some(engine) = &self.engine {
                    let pos = engine.position();
                    self.playlist_state.save_position(old_path, pos);
                }
            }
        }
        // 只设置 current（不 push history）：history 由 next/prev/jump_to 维护。
        if !self.playlist.set_current(index) {
            return;
        }
        self.playlist.set_selected(index);

        let Some(item) = self.playlist.items().get(index) else {
            return;
        };
        // 先克隆出需要的字段，断开对 items() 的不可变借用，随后才能可变操作。
        let album_opt = item.album.clone();
        let path = item.path.clone();
        // CUE 引用提前克隆：避免与下方可变借用冲突。
        let cue_override = item.cue.clone();
        // 书签跳转 CUE 分轨时的分轨内偏移（秒，用后即清）；无则 0（分轨头起播）。
        let cue_offset = self.pending_cue_offset.take().unwrap_or(0.0);
        // 展开当前曲目所在专辑，保证 ByAlbum 视图下选中曲目可见。
        if let Some(album) = album_opt {
            self.playlist.expand_album(&album);
        }
        // 记住切换前的路径：同一整轨文件的 CUE 分轨切换走文件内 Seek（不重开）。
        let prev_path = self.current_path.clone();
        let same_file = prev_path.as_ref() == Some(&path);
        let prev_cover =
            tuneux_mediax::metadata::preserved_cover(same_file, self.current_metadata.as_ref());
        self.current_metadata = Some(self.get_or_extract_metadata(&path));
        // CUE 分轨：标题/表演者优先取 .cue 内的曲目信息——与列表口径一致，
        // 状态栏与系统媒体面板显示分轨名而非整轨专辑名。
        if let Some(cue) = cue_override.as_ref() {
            if let Some(md) = self.current_metadata.as_mut() {
                md.title = Some(cue.title.clone());
                if let Some(performer) = cue.performer.clone() {
                    md.artist = Some(performer);
                }
            }
        }
        // 元数据缓存不带封面字节（省内存）；命中缓存切回时封面缺失，
        // 为当前曲目补提取一次，保证封面面板正常显示。已确认无封面的
        // 文件记负标记，不再重复整文件标签探测。
        if let Some(md) = self.current_metadata.as_mut() {
            if md.cover.is_none() {
                // 同文件分轨切换：缓存命中的元数据不带封面字节，整体覆盖
                // 会把旧封面清成 None——从旧元数据搬移封面，封面面板不断片。
                if let Some(prev) = prev_cover {
                    md.cover = Some(prev);
                } else if !same_file && !self.coverless_files.contains(&path) {
                    md.cover = tuneux_mediax::metadata::TrackMetadata::from_file(&path).cover;
                    if md.cover.is_none() {
                        self.coverless_files.insert(path.clone());
                    }
                }
            }
        }
        self.current_path = Some(path.clone());
        // 切曲：清空频谱白帽和波形包络，避免上一曲残留到新区间。
        self.spectrum_peaks.borrow_mut().reset();
        self.track_envelope.fill(0.0);
        if same_file {
            // 同一整轨文件的分轨切换：path 未变，封面/歌词复用，
            // 避免每个分轨边界多一次封面解码 + 磁盘读。
        } else {
            self.cover_cache = None;
            // 加载歌词（统一入口：.lrc 优先，内嵌兜底）。
            self.current_lyrics = self.load_lyrics_for(&path);
        }

        // 切曲前清理：取走旧曲滞留的测量增益并排空残留事件，稍后归档到旧曲路径。
        let stale_gain = self.drain_residual_events();
        if let Some(engine) = &self.engine {
            if let Some(cue) = cue_override.as_ref() {
                // CUE 分轨：按区间播放（引擎侧终点判定 + 尾巴播完；相邻分轨
                // 经区间预载无缝衔接，不再依赖前端轮询 position）；
                // 书签跳转时叠加分轨内偏移（cue_offset），普通切分轨为 0。
                let start_secs = cue.start_ms as f64 / 1000.0 + cue_offset;
                engine.send(audio::AudioCmd::PlayRange {
                    path: path.clone(),
                    start_secs,
                    end_secs: cue.end_ms.map(|e| e as f64 / 1000.0),
                });
            } else {
                // 断点续播：距结尾 5 秒内视为已听完，从头播；否则接着上次。
                // 判定为纯函数（mediax::resume_secs），双端共用、可单测。
                let saved_secs = self.playlist_state.get_position(&path);
                let duration = self.current_metadata.as_ref().and_then(|m| m.duration);
                let resume_secs = tuneux_mediax::resume_secs(saved_secs, duration);
                match resume_secs {
                    Some(secs) => engine.send(audio::AudioCmd::PlayResume {
                        path: path.clone(),
                        secs,
                    }),
                    None => engine.send(audio::AudioCmd::Play(path.clone())),
                }
            }
            // ReplayGain：普通文件复用缓存；CUE 分轨不读写整轨缓存，
            // 防止分轨之间或分轨与整轨之间错误套用增益。
            let rg_gain = tuneux_mediax::replay_gain_for_item(
                &self.replay_gain_cache,
                &path,
                cue_override.is_some(),
            );
            engine.set_replay_gain(rg_gain);
            // 预载下一曲（顺序播放的无缝衔接准备；CUE 分轨按区间预载——
            // 同文件相邻分轨无缝衔接）。
            let next = self.playlist.peek_next_item(config.repeat);
            engine.send(audio::AudioCmd::PreloadNext(next.map(preload_target_of)));
        }
        // 普通旧曲归档测量结果；CUE 分轨不写入整轨缓存。
        if !old_is_cue {
            if let (Some(db), Some(old)) = (stale_gain, prev_path) {
                self.replay_gain_cache.insert(old, db);
            }
        }
    }

    /// 用户主动点播时恢复失败计数，自动跳曲继续走原有播放流程。
    pub fn play_manually_and_update_current(&mut self, index: usize, config: &Config) {
        self.consecutive_failures = 0;
        self.play_and_update_current(index, config);
    }

    /// 手动切曲恢复自动跳曲能力；曲终和失败驱动的推进不得调用此入口。
    fn handle_manual_nav_outcome(&mut self, outcome: playlist::NavOutcome, config: &Config) {
        if matches!(outcome, playlist::NavOutcome::Switch(_)) {
            self.consecutive_failures = 0;
        }
        self.handle_nav_outcome(outcome, config);
    }

    /// 切到下一首（按 repeat + shuffle 策略）。
    pub fn advance_to_next_track(&mut self, config: &Config) {
        let outcome = self.playlist.next(config.repeat);
        self.handle_manual_nav_outcome(outcome, config);
    }

    /// 切到上一首（按 repeat + shuffle 策略）。
    pub fn advance_to_prev_track(&mut self, config: &Config) {
        let outcome = self.playlist.prev(config.repeat);
        self.handle_manual_nav_outcome(outcome, config);
    }

    /// 把 [`playlist::NavOutcome`] 翻译成实际的播放操作。
    pub fn handle_nav_outcome(&mut self, outcome: playlist::NavOutcome, config: &Config) {
        match outcome {
            playlist::NavOutcome::Switch(idx) => {
                self.play_and_update_current(idx, config);
            }
            playlist::NavOutcome::Repeat => {
                self.track_envelope.fill(0.0);
                self.spectrum_peaks.borrow_mut().reset();
                // 单曲循环：重新发 Play 让流再起（CUE 分轨从片段起点起播）。
                // 决策在 mediax 纯函数 single_repeat_decision，副作用在此执行。
                let path_cue = self.playlist.current_index().and_then(|curr| {
                    self.playlist
                        .items()
                        .get(curr)
                        .map(|it| (it.path.clone(), it.cue.clone()))
                });
                if let Some((path, cue)) = path_cue {
                    // 清残留事件并取走滞留的测量增益（稍后归档到本曲）。
                    let stale_gain = self.drain_residual_events();
                    if let Some(engine) = &self.engine {
                        let decision = tuneux_mediax::single_repeat_decision(
                            engine.is_playing(),
                            cue.as_ref(),
                        );
                        match decision {
                            tuneux_mediax::PlaybackDecision::Seek { secs } => {
                                // 播放中的 CUE 单曲循环：回片段起点走文件内 Seek
                                //——不重开文件（免周期性卡顿），响度分析器连续。
                                engine.send(audio::AudioCmd::Seek(secs));
                            }
                            tuneux_mediax::PlaybackDecision::PlayRange {
                                start_secs,
                                end_secs,
                            } => {
                                engine.send(audio::AudioCmd::PlayRange {
                                    path: path.clone(),
                                    start_secs,
                                    end_secs,
                                });
                            }
                            tuneux_mediax::PlaybackDecision::Play => {
                                engine.send(audio::AudioCmd::Play(path.clone()));
                            }
                            _ => {}
                        }
                        // 单曲循环无"下一曲"：显式取消残留预载。
                        engine.send(audio::AudioCmd::PreloadNext(None));
                        // 普通曲目循环复用缓存；分轨不沿用整轨或其它分轨的测量值。
                        let rg_gain = tuneux_mediax::replay_gain_for_item(
                            &self.replay_gain_cache,
                            &path,
                            self.current_item_is_cue(),
                        );
                        engine.set_replay_gain(rg_gain);
                    }
                    if cue.is_none() {
                        if let Some(db) = stale_gain {
                            self.replay_gain_cache.insert(path, db);
                        }
                    }
                }
            }
            playlist::NavOutcome::End => {}
        }
    }

    /// Gapless 无缝切曲后的前端状态同步。
    ///
    /// 解码线程已无缝切换到预载曲目（`Engine::poll_track_switched` 事件触发）。
    /// 这里**只更新 UI 状态**（当前索引/元数据/进度基准），绝不重发 Play，
    /// 以免打断无缝衔接。随后按新 current 补发预载，维持无缝链。
    pub fn advance_ui_on_gapless(&mut self, config: &Config) {
        let outcome = self.playlist.next(config.repeat);
        let playlist::NavOutcome::Switch(idx) = outcome else {
            return;
        };
        if !self.playlist.set_current(idx) {
            return;
        }
        self.playlist.set_selected(idx);
        self.track_envelope.fill(0.0);
        self.spectrum_peaks.borrow_mut().reset();
        if let Some(item) = self.playlist.items().get(idx) {
            let album_opt = item.album.clone();
            let path = item.path.clone();
            let cue = item.cue.clone();
            let same_file = self.current_path.as_ref() == Some(&path);
            self.current_metadata = Some(self.get_or_extract_metadata(&path));
            // CUE 分轨：标题/表演者优先取分轨信息，与列表及状态栏口径一致
            //（系统媒体面板也显示分轨名而非整轨专辑名）。
            if let Some(cue) = cue.as_ref() {
                if let Some(md) = self.current_metadata.as_mut() {
                    md.title = Some(cue.title.clone());
                    if let Some(performer) = cue.performer.clone() {
                        md.artist = Some(performer);
                    }
                }
            }
            self.current_path = Some(path.clone());
            if same_file {
                // 同一整轨文件：封面/歌词复用，不重复解码与读盘。
            } else {
                self.cover_cache = None;
                // 命中缓存切回时封面缺失则补提取；已确认无封面的文件有
                // 负标记，不再重复整文件标签探测。
                if let Some(md) = self.current_metadata.as_mut() {
                    if md.cover.is_none() && !self.coverless_files.contains(&path) {
                        md.cover = tuneux_mediax::metadata::TrackMetadata::from_file(&path).cover;
                        if md.cover.is_none() {
                            self.coverless_files.insert(path.clone());
                        }
                    }
                }
                self.current_lyrics = self.load_lyrics_for(&path);
            }
            // 展开所在专辑，保证 ByAlbum 视图下当前曲可见。
            if let Some(album) = album_opt {
                self.playlist.expand_album(&album);
            }
        }
        // 无缝切换同样遵守分轨缓存边界：CUE 不套用同文件其它分轨的测量值。
        if let Some(path) = &self.current_path {
            let rg_gain = tuneux_mediax::replay_gain_for_item(
                &self.replay_gain_cache,
                path,
                self.current_item_is_cue(),
            );
            if let Some(engine) = &self.engine {
                engine.set_replay_gain(rg_gain);
            }
        }
        // 续发预载再下一曲（顺序播放预测；单曲/随机返回 None 自动取消）。
        if let Some(engine) = &self.engine {
            let next = self.playlist.peek_next_item(config.repeat);
            engine.send(audio::AudioCmd::PreloadNext(next.map(preload_target_of)));
        }
    }

    /// 播放/暂停切换：正在播放则暂停（暂停前保存进度），否则恢复。
    pub(crate) fn toggle_play(&mut self) {
        // 无曲目时忽略：避免向空闲引擎发 Resume 造成"playing=true 却无流"的脏状态。
        if self.current_path.is_none() {
            return;
        }
        // 提前取好当前条目信息（引擎借用期间不能再调 self 方法）。
        let is_cue = self.current_item_is_cue();
        let cue = self.current_cue();
        if let Some(engine) = &self.engine {
            let is_playing = engine.is_playing();
            // 无 end_ms 的末轨用「分轨起点 + 引擎区间时长」折算绝对终点：
            // engine.duration() 是区间相对长度，与绝对坐标的 position() 量纲不同
            //（基础版同函数已修此坑；误用相对时长会让「已到末尾」提前为真，
            // 末轨按空格变从头重播而非暂停）。
            let start = cue
                .as_ref()
                .map(|c| c.start_ms as f64 / 1000.0)
                .unwrap_or(0.0);
            let end_secs = match cue.as_ref().and_then(|c| c.end_ms) {
                Some(ms) => ms as f64 / 1000.0,
                None => start + engine.duration(),
            };
            // 末尾态双判据：进度判定（有时长曲目）∪ 引擎末尾标志——
            // 无时长曲目（Opus 后端 duration=0；FFmpeg 探测失败亦无时长）
            // 进度判定永假，EOF 后靠标志重播，而非无效 Resume（只解暂停、不出声）。
            let at_end = engine.at_eof() || (end_secs > 0.0 && engine.position() >= end_secs - 0.1);
            // 决策在 mediax 纯函数，副作用在此执行（FCIS）。
            let decision = tuneux_mediax::toggle_decision(is_playing, at_end, cue.as_ref());
            match decision {
                tuneux_mediax::PlaybackDecision::Pause => {
                    // CUE 分轨不写断点：整轨位置会覆盖该文件普通播放的续播点。
                    if !is_cue {
                        if let Some(path) = &self.current_path {
                            let pos = engine.position();
                            self.playlist_state.save_position(path, pos);
                        }
                    }
                    engine.send(audio::AudioCmd::Pause);
                }
                tuneux_mediax::PlaybackDecision::Resume => {
                    engine.send(audio::AudioCmd::Resume);
                }
                tuneux_mediax::PlaybackDecision::Play => {
                    let stale_gain = self.drain_residual_events();
                    if let Some(path) = &self.current_path {
                        engine.send(audio::AudioCmd::Play(path.clone()));
                    }
                    if !is_cue {
                        if let (Some(db), Some(path)) = (stale_gain, self.current_path.clone()) {
                            self.replay_gain_cache.insert(path, db);
                        }
                    }
                }
                tuneux_mediax::PlaybackDecision::PlayRange {
                    start_secs,
                    end_secs,
                } => {
                    let stale_gain = self.drain_residual_events();
                    if let Some(path) = &self.current_path {
                        engine.send(audio::AudioCmd::PlayRange {
                            path: path.clone(),
                            start_secs,
                            end_secs,
                        });
                    }
                    if !is_cue {
                        if let (Some(db), Some(path)) = (stale_gain, self.current_path.clone()) {
                            self.replay_gain_cache.insert(path, db);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// 重新下发预载（切换循环/随机模式后调用，保证预载目标与新策略一致）。
    ///
    /// 顺序模式预载显示序下一曲；单曲循环/随机时 `Playlist::peek_next_item`
    /// 返回 `None`，等效于取消残留预载。
    pub(crate) fn refresh_preload(&mut self, config: &Config) {
        if let Some(engine) = &self.engine {
            let next = self.playlist.peek_next_item(config.repeat);
            engine.send(audio::AudioCmd::PreloadNext(next.map(preload_target_of)));
        }
    }

    /// 相对当前位置 seek（秒）；CUE 分轨钳到本曲区间，其他曲目钳到 [0, 时长]。
    pub(crate) fn seek_by(&mut self, delta: f64) {
        let (cur_pos, dur) = match &self.engine {
            Some(e) => (e.position(), e.duration()),
            None => return,
        };
        let new_pos = if self.current_item_is_cue() {
            // CUE 的进度是整文件绝对秒数，不能用分轨时长钳制它。
            self.clamp_cue_seek((cur_pos + delta).max(0.0))
        } else {
            let new_pos = (cur_pos + delta).max(0.0);
            if dur > 0.0 {
                new_pos.min(dur)
            } else {
                new_pos
            }
        };
        if let Some(engine) = &self.engine {
            engine.send(audio::AudioCmd::Seek(new_pos));
        }
    }

    /// CUE 分轨曲目：把 seek 目标钳制在本曲区间 [start, end] 内，
    /// 防止快进/快退越界到整轨的其他曲目。
    /// 普通曲目（cue 为 None）原样返回；end_ms 为 None（末曲）只钳下限。
    pub(crate) fn clamp_cue_seek(&self, pos: f64) -> f64 {
        let cue = self
            .playlist
            .current_index()
            .and_then(|i| self.playlist.items().get(i))
            .and_then(|it| it.cue.as_ref());
        playlist::clamp_seek_to_cue(pos, cue)
    }

    /// 音量 +5%（钳制到 1.0 满音量）。
    pub(crate) fn volume_up(&mut self) {
        if let Some(engine) = &self.engine {
            let v = (engine.volume() + 0.05).min(1.0);
            engine.send(audio::AudioCmd::SetVolume(v));
        }
    }

    /// 音量 -5%（钳制到 0.0 静音）。
    pub(crate) fn volume_down(&mut self) {
        if let Some(engine) = &self.engine {
            let v = (engine.volume() - 0.05).max(0.0);
            engine.send(audio::AudioCmd::SetVolume(v));
        }
    }
}
