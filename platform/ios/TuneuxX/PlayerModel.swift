import Foundation
import AVFoundation
import UIKit

@MainActor
final class PlayerModel: ObservableObject {
    @Published var status = "尚未初始化"
    @Published var position = 0.0
    @Published var duration = 0.0
    @Published var isPlaying = false
    @Published var trackName = "未选择曲目"
    @Published var verificationText = ""
    @Published var cueTracks: [CueTrackData] = []
    @Published var currentCueIndex: Int?
    @Published var lyricText = ""
    @Published var canRestoreSelection = false
    @Published private(set) var currentAudioURL: URL?
    @Published private(set) var albumName: String?
    @Published private(set) var artistName: String?
    @Published private(set) var coverImage: UIImage?
    @Published private(set) var sourceDescription = "尚无音频"
    @Published private(set) var spectrumLeft: [Float] = []
    @Published private(set) var spectrumRight: [Float] = []
    @Published private(set) var levelLeft: Float = 0
    @Published private(set) var levelRight: Float = 0
    @Published private(set) var volume = 0.8
    @Published private(set) var replayGainEnabled = false
    @Published private(set) var queueItems: [QueueItem] = []
    @Published private(set) var currentQueueIndex: Int?
    @Published var shuffleEnabled = false
    @Published var repeatMode = RepeatMode.off

    var hasNextTrack: Bool { nextCandidate() != nil }
    var hasPreviousTrack: Bool { previousCandidate() != nil }
    var displayArtist: String? { currentItem?.performer ?? artistName }

    private var verificationRunning = false
    private var engine: FfiEngine?
    private var timer: Timer?
    private var accessedURLs: [URL] = []
    private var lyricLines: [LyricLineData] = []
    private var cueStart = 0.0
    private let bookmarkKey = "stage0.lastSelectionBookmark"
    private let bookmarkKindKey = "stage0.lastSelectionKind"
    private let systemMedia = SystemMediaController()
    private var systemMediaConfigured = false
    private var resumeAfterInterruption = false
    private var statusOverride: String?
    private var statusNotice: String?
    private var statusNoticeUntil = Date.distantPast
    private var folderImportGeneration = 0
    private let stateStore = PlaybackStateStore()
    private var didRestoreState = false
    private var pendingResumePosition: Double?
    private var preloadedNextIndex: Int?
    private var lastStateSave = Date.distantPast
    private var consecutiveFailures = 0
    private var userStopped = false
    private var coverGeneration = 0

    private var currentItem: QueueItem? {
        guard let currentQueueIndex, queueItems.indices.contains(currentQueueIndex) else { return nil }
        return queueItems[currentQueueIndex]
    }

    func prepare() {
        guard ffiAbi() == 2 else {
            status = "内核接口版本不匹配"
            return
        }
        configureAudioSession()
        configureSystemMedia()
        if engine == nil {
            do {
                let created = try FfiEngine(initialVolume: 0.8)
                if let logs = FileManager.default.urls(for: .libraryDirectory, in: .userDomainMask).first?.appendingPathComponent("Logs") {
                    try? FileManager.default.createDirectory(at: logs, withIntermediateDirectories: true)
                    _ = created.enableDiagnosticLog(path: logs.appendingPathComponent("tuneux-x.log").path)
                }
                engine = created
                status = "引擎已就绪"
            } catch {
                status = "引擎启动失败：\(error.localizedDescription)"
                return
            }
        }
        canRestoreSelection = UserDefaults.standard.data(forKey: bookmarkKey) != nil
        if !didRestoreState {
            didRestoreState = true
            restorePlaybackState()
        }
        if timer == nil {
            timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.refresh() }
            }
        }
    }

    func playBundledSample() {
        guard let url = Bundle.main.url(forResource: "stage0", withExtension: "wav") else {
            status = "缺少内置 WAV 样本"
            return
        }
        replaceQueue(with: [makeAudioItem(url, scopeURL: nil, titleOverride: "阶段0 WAV 样本")])
    }

    func playBundledFlac() {
        guard let url = Bundle.main.url(forResource: "tuneux-flac-16-44", withExtension: "flac") else {
            status = "缺少内置 FLAC 样本"
            return
        }
        replaceQueue(with: [makeAudioItem(url, scopeURL: nil, titleOverride: "真实 FLAC 16bit / 44.1kHz")])
    }

    func playSelectedFile(_ url: URL, persist: Bool = true) {
        prepare()
        if ["cue", "m3u", "m3u8"].contains(url.pathExtension.lowercased()) {
            let message = "CUE/M3U 需要读取同目录伴生文件，请改用文件夹导入"
            statusOverride = message
            status = message
            return
        }
        guard acquireAccess(to: url) else { return }
        if persist { saveSelectionBookmark(for: url, kind: "file") }
        replaceQueue(with: [makeAudioItem(url, scopeURL: url)])
    }

    func importM3UFile(_ url: URL) {
        prepare()
        guard acquireAccess(to: url) else { return }
        guard let paths = m3uReadPaths(path: url.path) else {
            let message = "M3U 中没有可用媒体路径"
            statusOverride = message
            status = message
            return
        }
        var items: [QueueItem] = []
        for path in paths {
            let mediaURL = URL(fileURLWithPath: path)
            let scopeURL = mediaURL.deletingLastPathComponent()
            guard acquireAccess(to: scopeURL) else { continue }
            if mediaURL.pathExtension.lowercased() == "cue" {
                let cueItems = makeCueItems(url: mediaURL, scopeURL: scopeURL)
                // 跨目录 CUE（FILE ../）：音频所在目录一并申请访问，书签随条目保存供恢复。
                for audioPath in Set(cueItems.map { $0.audioPath }) {
                    _ = acquireAccess(to: URL(fileURLWithPath: audioPath).deletingLastPathComponent())
                }
                items.append(contentsOf: cueItems)
            } else {
                items.append(makeAudioItem(mediaURL, scopeURL: scopeURL))
            }
        }
        guard !items.isEmpty else {
            let message = "M3U 中没有可用媒体路径"
            statusOverride = message
            status = message
            return
        }
        replaceQueue(with: items)
        showStatus("已导入 \(items.count) 首曲目")
    }

    func exportPlaylistText() -> String {
        var seen: Set<String> = []
        let paths = queueItems.compactMap { item in
            let path = item.sourcePath ?? item.audioPath
            return seen.insert(path).inserted ? path : nil
        }
        return m3uSerialize(paths: paths)
    }

    func openSelectedFolder(_ url: URL, persist: Bool = true) {
        prepare()
        guard acquireAccess(to: url) else { return }
        if persist { saveSelectionBookmark(for: url, kind: "folder") }
        Task { await openFolder(url) }
    }

    func restoreLastSelection() {
        guard let data = UserDefaults.standard.data(forKey: bookmarkKey) else {
            status = "没有可恢复的外部文件授权"
            return
        }
        do {
            var stale = false
            let url = try URL(
                resolvingBookmarkData: data,
                options: [],
                relativeTo: nil,
                bookmarkDataIsStale: &stale
            )
            let kind = UserDefaults.standard.string(forKey: bookmarkKindKey) ?? "file"
            status = "正在恢复外部授权 · \(url.lastPathComponent)"
            if kind == "folder" {
                openSelectedFolder(url, persist: false)
            } else {
                playSelectedFile(url, persist: false)
            }
            if stale { saveSelectionBookmark(for: url, kind: kind) }
        } catch {
            status = "恢复外部授权失败：\(error.localizedDescription)"
        }
    }

    func playQueueItem(at index: Int, resumeSecs: Double? = nil, manual: Bool = true) {
        prepare()
        guard let engine, queueItems.indices.contains(index) else { return }
        let item = queueItems[index]
        guard acquireAccess(for: item) else { return }
        statusOverride = nil
        statusNotice = nil
        if manual { consecutiveFailures = 0 }
        userStopped = false
        preloadedNextIndex = nil
        presentQueueItem(at: index)
        pendingResumePosition = nil
        if item.isCue {
            engine.send(command: .playRange(
                path: item.audioPath,
                startSecs: item.startSecs,
                endSecs: item.endSecs
            ))
            if let resumeSecs, resumeSecs > 0.5 {
                pendingResumePosition = resumeSecs
            }
        } else if let resumeSecs {
            engine.send(command: .playResume(path: item.audioPath, secs: resumeSecs))
        } else {
            engine.send(command: .play(path: item.audioPath))
        }
        status = "已提交播放命令"
        savePlaybackState()
        preloadNextTrack()
    }

    func playCueTrack(at index: Int) {
        guard let currentAudioURL,
              let queueIndex = queueItems.firstIndex(where: {
                  $0.audioPath == currentAudioURL.path && $0.cueIndex == index
              }) else { return }
        playQueueItem(at: queueIndex)
    }

    func previousTrack() {
        guard let index = previousCandidate() else { return }
        playQueueItem(at: index)
    }

    func nextTrack() {
        guard let index = nextCandidate() else { return }
        playQueueItem(at: index)
    }

    func toggleShuffle() {
        shuffleEnabled.toggle()
        preloadedNextIndex = nil
        preloadNextTrack()
        savePlaybackState()
    }

    func cycleRepeatMode() {
        repeatMode = repeatMode.next()
        preloadedNextIndex = nil
        preloadNextTrack()
        savePlaybackState()
    }

    func moveQueueItems(from source: IndexSet, to destination: Int) {
        let currentID = currentItem?.id
        queueItems.move(fromOffsets: source, toOffset: destination)
        currentQueueIndex = queueItems.firstIndex(where: { $0.id == currentID })
        preloadedNextIndex = nil
        preloadNextTrack()
        savePlaybackState()
    }

    func removeQueueItems(at offsets: IndexSet) {
        let removedCurrent = offsets.contains { queueItems[$0].id == currentItem?.id }
        let firstRemoved = offsets.sorted().first ?? 0
        queueItems.remove(atOffsets: offsets)
        if queueItems.isEmpty {
            clearPlaylist()
            return
        }
        if removedCurrent {
            engine?.send(command: .stop)
            playQueueItem(at: min(firstRemoved, queueItems.count - 1), manual: false)
        } else {
            let currentID = currentItem?.id
            currentQueueIndex = queueItems.firstIndex(where: { $0.id == currentID })
            preloadedNextIndex = nil
            preloadNextTrack()
            savePlaybackState()
        }
    }

    func clearPlaylist() {
        folderImportGeneration += 1
        engine?.send(command: .stop)
        queueItems = []
        currentQueueIndex = nil
        currentCueIndex = nil
        currentAudioURL = nil
        cueTracks = []
        lyricLines = []
        lyricText = ""
        coverImage = nil
        trackName = "未选择曲目"
        albumName = nil
        artistName = nil
        position = 0
        duration = 0
        preloadedNextIndex = nil
        userStopped = true
        savePlaybackState()
    }

    func togglePlayback() {
        guard let engine else { return }
        statusOverride = nil
        if engine.snapshot().playing {
            engine.send(command: .pause)
            savePlaybackState()
        } else {
            resumePlayback()
        }
    }

    func stop() {
        statusOverride = nil
        resumeAfterInterruption = false
        userStopped = true
        engine?.send(command: .stop)
        savePlaybackState()
    }

    func setVolume(_ value: Double) {
        let clamped = min(1, max(0, value))
        volume = clamped
        engine?.send(command: .setVolume(volume: Float(clamped)))
        savePlaybackState()
    }

    func setReplayGain(enabled: Bool) {
        replayGainEnabled = enabled
        engine?.send(command: .setReplayGainEnabled(enabled: enabled))
        savePlaybackState()
    }

    func enterBackground() {
        systemMedia.enterBackground()
        guard let engine else { return }
        savePlaybackState()
        updateSystemMedia(snapshot: engine.snapshot(), force: true)
    }

    private func resumePlayback() {
        guard let engine else { return }
        statusOverride = nil
        userStopped = false
        let snapshot = engine.snapshot()
        if snapshot.atEof {
            if let currentQueueIndex {
                playQueueItem(at: currentQueueIndex)
            }
        } else if snapshot.durationS <= 0.0 {
            // 无已加载源时 Resume 无意义；媒体服务重置保留的位置随重建命令恢复。
            if let currentQueueIndex {
                let resumeSecs = pendingResumePosition
                pendingResumePosition = nil
                playQueueItem(at: currentQueueIndex, resumeSecs: resumeSecs)
            }
        } else {
            engine.send(command: .resume)
            savePlaybackState()
        }
    }

    func seek(to seconds: Double) {
        guard let engine, duration > 0 else { return }
        let target = min(max(0, seconds), duration)
        engine.send(command: .seek(secs: cueStart + target))
        savePlaybackState()
    }

    private func replaceQueue(with items: [QueueItem]) {
        folderImportGeneration += 1
        guard !items.isEmpty else {
            let message = "没有找到可播放曲目"
            statusOverride = message
            status = message
            return
        }
        queueItems = items
        currentQueueIndex = nil
        playQueueItem(at: 0)
    }

    nonisolated private func makeAudioItem(_ url: URL, scopeURL: URL?, titleOverride: String? = nil) -> QueueItem {
        let metadata = probeTrack(path: url.path)
        return QueueItem(
            id: UUID(),
            audioPath: url.path,
            cueIndex: nil,
            title: titleOverride ?? resolvedTitle(metadata?.title, url),
            performer: metadata?.artist,
            album: metadata?.album,
            albumPerformer: metadata?.artist,
            startSecs: 0,
            endSecs: nil,
            scopeBookmark: scopeURL.flatMap(bookmarkData(for:)),
            sourcePath: url.path
        )
    }

    nonisolated private func makeCueItems(url: URL, scopeURL: URL) -> [QueueItem] {
        guard let sheet = parseCueFile(path: url.path), let audioFile = sheet.audioFile else {
            return []
        }
        let audioURL = URL(fileURLWithPath: audioFile, relativeTo: url.deletingLastPathComponent())
            .standardizedFileURL
        let scope = bookmarkData(for: scopeURL)
        // FILE 可指向 CUE 所在目录之外（如 ../）：只书签 CUE 目录，恢复授权后
        // 音频仍读不到；音频目录不在授权目录内时一并书签。
        let scopePath = scopeURL.standardizedFileURL.path
        let scopePrefix = scopePath.hasSuffix("/") ? scopePath : scopePath + "/"
        let audioDir = audioURL.deletingLastPathComponent()
        let audioScope = audioDir.path == scopePath || audioDir.path.hasPrefix(scopePrefix)
            ? nil
            : bookmarkData(for: audioDir)
        return sheet.tracks.map { track in
            QueueItem(
                id: UUID(),
                audioPath: audioURL.path,
                cueIndex: sheet.tracks.firstIndex(where: { $0.title == track.title && $0.startSecs == track.startSecs }),
                title: track.title,
                performer: track.performer,
                album: sheet.albumTitle,
                albumPerformer: sheet.albumPerformer,
                startSecs: track.startSecs,
                endSecs: track.endSecs,
                scopeBookmark: scope,
                audioScopeBookmark: audioScope,
                sourcePath: url.path
            )
        }
    }

    private func openFolder(_ folder: URL) async {
        folderImportGeneration += 1
        let generation = folderImportGeneration
        statusOverride = nil
        showStatus("正在扫描授权文件夹…", for: 60)
        do {
            let result = try await Task.detached(priority: .userInitiated) { [self] in
                try importFolder(folder)
            }.value
            guard generation == folderImportGeneration else { return }
            guard !result.items.isEmpty else {
                statusOverride = "没有找到可播放曲目，或 CUE 解析失败"
                status = "没有找到可播放曲目，或 CUE 解析失败"
                return
            }
            replaceQueue(with: result.items)
            var message = "已导入 \(result.items.count) 首曲目"
            if result.truncated { message += " · 已达到 5000 个文件的扫描上限" }
            if result.skippedExternal > 0 { message += " · 跳过 \(result.skippedExternal) 个文件夹外引用" }
            showStatus(message, for: 5)
        } catch {
            guard generation == folderImportGeneration else { return }
            statusOverride = "读取授权文件夹失败：\(error.localizedDescription)"
            status = "读取授权文件夹失败：\(error.localizedDescription)"
        }
    }

    nonisolated private func importFolder(_ folder: URL) throws -> (
        items: [QueueItem], truncated: Bool, skippedExternal: Int
    ) {
        var urls: [URL] = []
        var truncated = false
        if let enumerator = FileManager.default.enumerator(
            at: folder,
            includingPropertiesForKeys: [.isRegularFileKey],
            options: [.skipsHiddenFiles]
        ) {
            for case let url as URL in enumerator {
                if urls.count >= 5000 {
                    truncated = true
                    break
                }
                let values = try url.resourceValues(forKeys: [.isRegularFileKey])
                if values.isRegularFile == true { urls.append(url) }
            }
        }
        urls.sort { $0.path.localizedStandardCompare($1.path) == .orderedAscending }

        let root = folder.standardizedFileURL.path
        let rootPrefix = root.hasSuffix("/") ? root : root + "/"
        func isInsideRoot(_ url: URL) -> Bool {
            url.standardizedFileURL.path.hasPrefix(rootPrefix)
        }
        var items: [QueueItem] = []
        var referencedAudio: Set<String> = []
        var processedCue: Set<String> = []
        var skippedExternal = 0

        for cue in urls where cue.pathExtension.lowercased() == "cue" {
            processedCue.insert(cue.standardizedFileURL.path)
            items.append(contentsOf: makeCueItems(url: cue, scopeURL: folder))
            if let audioFile = parseCueFile(path: cue.path)?.audioFile {
                referencedAudio.insert(
                    URL(fileURLWithPath: audioFile, relativeTo: cue.deletingLastPathComponent()).standardizedFileURL.path
                )
            }
        }
        for list in urls where ["m3u", "m3u8"].contains(list.pathExtension.lowercased()) {
            guard let paths = m3uReadPaths(path: list.path) else { continue }
            for path in paths {
                let mediaURL = URL(fileURLWithPath: path).standardizedFileURL
                guard isInsideRoot(mediaURL) else {
                    skippedExternal += 1
                    continue
                }
                if mediaURL.pathExtension.lowercased() == "cue" {
                    guard processedCue.insert(mediaURL.path).inserted else { continue }
                    items.append(contentsOf: makeCueItems(url: mediaURL, scopeURL: folder))
                    if let audioFile = parseCueFile(path: mediaURL.path)?.audioFile {
                        referencedAudio.insert(
                            URL(fileURLWithPath: audioFile, relativeTo: mediaURL.deletingLastPathComponent())
                                .standardizedFileURL.path
                        )
                    }
                } else if referencedAudio.insert(mediaURL.path).inserted {
                    items.append(makeAudioItem(mediaURL, scopeURL: folder))
                }
            }
        }
        let audioExtensions: Set<String> = [
            "wav", "flac", "mp3", "m4a", "aac", "ogg", "opus", "wv", "ape",
            "aif", "aiff", "dsf", "dff", "bin"
        ]
        for url in urls where audioExtensions.contains(url.pathExtension.lowercased()) {
            if !referencedAudio.contains(url.standardizedFileURL.path) {
                items.append(makeAudioItem(url, scopeURL: folder))
            }
        }
        return (items, truncated, skippedExternal)
    }

    private func presentQueueItem(at index: Int) {
        let item = queueItems[index]
        currentQueueIndex = index
        currentAudioURL = URL(fileURLWithPath: item.audioPath)
        trackName = item.title
        albumName = item.album
        artistName = item.albumPerformer
        cueStart = item.startSecs
        currentCueIndex = item.cueIndex
        cueTracks = queueItems.filter { $0.isCue && $0.audioPath == item.audioPath }
            .sorted { ($0.cueIndex ?? 0) < ($1.cueIndex ?? 0) }
            .map {
                CueTrackData(
                    title: $0.title,
                    performer: $0.performer,
                    startSecs: $0.startSecs,
                    endSecs: $0.endSecs
                )
            }
        lyricLines = probeLyricLines(path: item.audioPath)
        lyricText = ""
        loadCover(for: URL(fileURLWithPath: item.audioPath))
    }

    private func loadCover(for url: URL) {
        // 封面读取与解码移到后台线程，避免主线程同步读盘 / 探测音频标签。
        coverGeneration += 1
        let ticket = coverGeneration
        let album = albumName
        coverImage = nil
        Task.detached(priority: .userInitiated) { [weak self] in
            let image = resolveCoverImage(for: url, album: album)
            await MainActor.run {
                guard let self, self.coverGeneration == ticket else { return }
                self.coverImage = image
            }
        }
    }

    private func nextCandidate() -> Int? {
        guard !queueItems.isEmpty else { return nil }
        if let preloadedNextIndex, queueItems.indices.contains(preloadedNextIndex) {
            return preloadedNextIndex
        }
        if shuffleEnabled && queueItems.count > 1 {
            let candidates = queueItems.indices.filter { $0 != currentQueueIndex }
            return candidates.randomElement()
        }
        guard let currentQueueIndex else { return 0 }
        if currentQueueIndex + 1 < queueItems.count { return currentQueueIndex + 1 }
        return repeatMode == .list ? 0 : nil
    }

    private func previousCandidate() -> Int? {
        guard !queueItems.isEmpty else { return nil }
        if shuffleEnabled && queueItems.count > 1 {
            let candidates = queueItems.indices.filter { $0 != currentQueueIndex }
            return candidates.randomElement()
        }
        guard let currentQueueIndex else { return nil }
        if currentQueueIndex > 0 { return currentQueueIndex - 1 }
        return repeatMode == .list ? queueItems.count - 1 : nil
    }

    private func preloadNextTrack() {
        guard let engine else { return }
        preloadedNextIndex = nil
        guard repeatMode != .single, let index = nextCandidate() else {
            engine.send(command: .preloadNext(target: nil))
            return
        }
        let item = queueItems[index]
        preloadedNextIndex = index
        engine.send(command: .preloadNext(target: PreloadSpec(
            path: item.audioPath,
            startSecs: item.isCue ? item.startSecs : nil,
            endSecs: item.endSecs
        )))
    }

    private func handleTrackFinished() {
        // 自然完整播完（已实际产出样本）即成功：连续失败计数从零重新累计，
        // 不在起播命令刚排队时清零，以免掩盖打开失败。
        if let snapshot = engine?.snapshot(), snapshot.atEof, snapshot.positionS > 0 {
            consecutiveFailures = 0
        }
        if repeatMode == .single, let currentQueueIndex {
            playQueueItem(at: currentQueueIndex, manual: false)
            return
        }
        guard let index = nextCandidate() else {
            status = "播放完成"
            savePlaybackState()
            return
        }
        playQueueItem(at: index, manual: false)
    }

    private func handleTrackSwitched() {
        guard let index = preloadedNextIndex, queueItems.indices.contains(index) else { return }
        // 无缝切换成功同样视为一首成功播放，连续失败计数从零重新累计。
        consecutiveFailures = 0
        preloadedNextIndex = nil
        presentQueueItem(at: index)
        savePlaybackState()
        preloadNextTrack()
    }

    private func handleTrackFailed() {
        consecutiveFailures = min(10, consecutiveFailures + 1)
        guard consecutiveFailures < 10, let index = nextCandidate() else {
            statusOverride = "连续播放失败，已停止自动跳曲"
            status = "连续播放失败，已停止自动跳曲"
            savePlaybackState()
            return
        }
        playQueueItem(at: index, manual: false)
    }

    private func showStatus(_ text: String, for interval: TimeInterval = 3) {
        status = text
        statusNotice = text
        statusNoticeUntil = Date().addingTimeInterval(interval)
    }

    private func refresh() {
        guard let engine else { return }
        let snapshot = engine.snapshot()
        position = max(0, snapshot.positionS - cueStart)
        duration = snapshot.durationS
        isPlaying = snapshot.playing
        spectrumLeft = snapshot.spectrumLeft
        spectrumRight = snapshot.spectrumRight
        levelLeft = snapshot.levelLeft
        levelRight = snapshot.levelRight
        volume = Double(snapshot.volume)
        if let pendingResumePosition, snapshot.durationS > 0, snapshot.srcCodec != nil {
            engine.send(command: .seek(secs: cueStart + pendingResumePosition))
            self.pendingResumePosition = nil
        }
        // 歌词与界面进度 / Seek 使用同一分轨相对时间轴（引擎 position 是源文件绝对时间）。
        updateLyrics(at: max(0, snapshot.positionS - cueStart))
        let rate = snapshot.srcSampleRate.map { "\($0) Hz" } ?? "采样率未知"
        if snapshot.durationS > 0 {
            sourceDescription = [
                snapshot.srcCodec ?? "未知编码",
                rate,
                snapshot.srcChannels.map { "\($0) 声道" } ?? "声道未知",
                snapshot.srcBits.map { "\($0) bit" } ?? "位深未知"
            ].joined(separator: " · ")
        } else {
            sourceDescription = "尚无音频"
        }
        let playbackStatus: String
        if userStopped {
            playbackStatus = "已停止"
        } else if snapshot.atEof && duration > 0 {
            playbackStatus = "播放完成 · \(rate)"
        } else if isPlaying {
            playbackStatus = "播放中 · \(rate)"
        } else if duration > 0 {
            playbackStatus = "已暂停 · \(rate)"
        } else {
            playbackStatus = currentQueueIndex == nil ? "等待选择音频" : "等待继续播放"
        }
        for _ in 0..<8 {
            guard let event = engine.pollEvent() else { break }
            switch event {
            case .trackFinished:
                handleTrackFinished()
            case .trackFailed:
                handleTrackFailed()
            case .trackSwitched:
                handleTrackSwitched()
            case .error(let message):
                statusOverride = message
            }
        }
        if let statusOverride {
            status = statusOverride
        } else if let statusNotice, Date() < statusNoticeUntil {
            status = statusNotice
        } else {
            statusNotice = nil
            status = playbackStatus
        }
        updateSystemMedia(snapshot: snapshot)
        if isPlaying && Date().timeIntervalSince(lastStateSave) >= 5 {
            savePlaybackState()
        }
    }

    private func updateLyrics(at position: Double) {
        guard !lyricLines.isEmpty else {
            lyricText = ""
            return
        }
        let index = lyricLines.lastIndex(where: { $0.timestampSecs <= position }) ?? 0
        lyricText = lyricLines[index].text
    }

    private func restorePlaybackState() {
        guard let state = stateStore.load() else { return }
        queueItems = state.queue
        currentQueueIndex = queueItems.firstIndex(where: { $0.id == state.currentItemID })
        shuffleEnabled = state.shuffleEnabled
        repeatMode = state.repeatMode
        volume = state.volume
        replayGainEnabled = state.replayGainEnabled
        userStopped = state.userStopped
        engine?.send(command: .setVolume(volume: Float(state.volume)))
        engine?.send(command: .setReplayGainEnabled(enabled: state.replayGainEnabled))
        guard let currentQueueIndex else {
            showStatus("已恢复播放列表")
            return
        }
        if userStopped {
            presentQueueItem(at: currentQueueIndex)
            position = state.position
            duration = state.duration
            showStatus("已恢复播放列表，等待继续播放")
            return
        }
        let resumeSecs: Double?
        if currentItem?.isCue == true {
            let endWindow = min(5.0, max(0.25, state.duration * 0.1))
            let alreadyFinished = state.duration > 0 && state.position >= state.duration - endWindow
            resumeSecs = state.position > 0.5 && !alreadyFinished ? state.position : nil
        } else {
            resumeSecs = resumePosition(savedSecs: state.position, duration: state.duration)
        }
        playQueueItem(at: currentQueueIndex, resumeSecs: resumeSecs, manual: false)
        showStatus("已恢复队列与播放位置")
        if UserDefaults.standard.bool(forKey: "queueVerificationReady") {
            let passed = state.queue.count == 2 && trackName == "第二阶段" && (resumeSecs ?? 0) > 0.5
            verificationText = passed
                ? "重启恢复通过 · \(trackName) · \(Int((resumeSecs ?? 0) * 10) / 10) 秒"
                : "重启恢复失败 · 队列或位置不正确"
            UserDefaults.standard.set(false, forKey: "queueVerificationReady")
        }
    }

    private func savePlaybackState() {
        lastStateSave = Date()
        stateStore.save(PersistedPlaybackState(
            queue: queueItems,
            currentItemID: currentItem?.id,
            position: position,
            duration: duration,
            volume: volume,
            replayGainEnabled: replayGainEnabled,
            shuffleEnabled: shuffleEnabled,
            repeatMode: repeatMode,
            userStopped: userStopped
        ))
    }

    nonisolated private func bookmarkData(for url: URL) -> Data? {
        try? url.bookmarkData(options: [], includingResourceValuesForKeys: nil, relativeTo: nil)
    }

    private func saveSelectionBookmark(for url: URL, kind: String) {
        guard let data = bookmarkData(for: url) else {
            statusOverride = "播放已提交，但授权书签保存失败"
            status = "播放已提交，但授权书签保存失败"
            return
        }
        UserDefaults.standard.set(data, forKey: bookmarkKey)
        UserDefaults.standard.set(kind, forKey: bookmarkKindKey)
        canRestoreSelection = true
    }

    private func acquireAccess(to url: URL) -> Bool {
        if accessedURLs.contains(where: { $0.path == url.path }) { return true }
        // 非安全范围 URL 可返回 false；只有真正开始访问的 URL 才需要配对释放。
        if url.startAccessingSecurityScopedResource() {
            accessedURLs.append(url)
        }
        return true
    }

    private func acquireAccess(for item: QueueItem) -> Bool {
        // 跨目录 CUE 的音频目录书签与 CUE 目录书签都要恢复，缺一会读不到音频。
        for data in [item.scopeBookmark, item.audioScopeBookmark].compactMap({ $0 }) {
            do {
                var stale = false
                let url = try URL(
                    resolvingBookmarkData: data,
                    options: [],
                    relativeTo: nil,
                    bookmarkDataIsStale: &stale
                )
                guard acquireAccess(to: url) else { return false }
            } catch {
                statusOverride = "恢复外部授权失败：\(error.localizedDescription)"
                status = "恢复外部授权失败：\(error.localizedDescription)"
                return false
            }
        }
        return true
    }

    private func updateSystemMedia(snapshot: PlaybackSnapshot, force: Bool = false) {
        systemMedia.updateNowPlaying(
            title: trackName,
            artist: displayArtist,
            album: albumName,
            audioPath: currentAudioURL?.path,
            position: max(0, snapshot.positionS - cueStart),
            duration: snapshot.durationS,
            playing: snapshot.playing,
            hasNext: hasNextTrack,
            hasPrevious: hasPreviousTrack,
            force: force
        )
    }

    private func configureSystemMedia() {
        guard !systemMediaConfigured else { return }
        systemMediaConfigured = true
        systemMedia.configure()
        systemMedia.onPlay = { [weak self] in self?.resumePlayback() }
        systemMedia.onPause = { [weak self] in
            self?.statusOverride = nil
            self?.engine?.send(command: .pause)
            self?.savePlaybackState()
        }
        systemMedia.onTogglePlayback = { [weak self] in self?.togglePlayback() }
        systemMedia.onStop = { [weak self] in self?.stop() }
        systemMedia.onNext = { [weak self] in self?.nextTrack() }
        systemMedia.onPrevious = { [weak self] in self?.previousTrack() }
        systemMedia.onSeek = { [weak self] seconds in self?.seek(to: seconds) }
        systemMedia.onInterruptionBegan = { [weak self] in
            guard let self else { return }
            self.resumeAfterInterruption = self.engine?.snapshot().playing ?? false
            self.engine?.send(command: .pause)
            self.statusOverride = "音频被系统中断"
        }
        systemMedia.onInterruptionEnded = { [weak self] shouldResume in
            guard let self else { return }
            self.configureAudioSession()
            self.statusOverride = nil
            if shouldResume && self.resumeAfterInterruption {
                self.engine?.send(command: .resume)
            }
            self.resumeAfterInterruption = false
        }
        systemMedia.onRouteRemoved = { [weak self] in
            guard let self else { return }
            self.resumeAfterInterruption = false
            self.engine?.send(command: .pause)
            self.statusOverride = "输出设备已移除，已暂停"
        }
        systemMedia.onMediaServicesReset = { [weak self] in
            self?.handleMediaServicesReset()
        }
    }

    private func handleMediaServicesReset() {
        let savedPosition = position
        let savedDuration = duration
        let shouldResume = engine?.snapshot().playing == true && !userStopped
        let savedIndex = currentQueueIndex
        resumeAfterInterruption = false
        preloadedNextIndex = nil
        engine?.send(command: .stop)
        engine = nil
        statusOverride = nil
        prepare()
        guard engine != nil else {
            statusOverride = "音频服务已重置，但播放引擎重建失败"
            status = "音频服务已重置，但播放引擎重建失败"
            return
        }
        if let savedIndex {
            if shouldResume {
                playQueueItem(
                    at: savedIndex,
                    resumeSecs: savedPosition > 0.5 ? savedPosition : nil,
                    manual: false
                )
            } else {
                presentQueueItem(at: savedIndex)
                position = savedPosition
                duration = savedDuration
                pendingResumePosition = savedPosition > 0.5 ? savedPosition : nil
                isPlaying = false
            }
        }
        showStatus("音频服务已重置，播放引擎已重建", for: 5)
    }

    private func configureAudioSession() {
        do {
            let session = AVAudioSession.sharedInstance()
            try session.setCategory(.playback, mode: .default)
            try session.setActive(true)
        } catch {
            statusOverride = "音频会话配置失败：\(error.localizedDescription)"
            status = "音频会话配置失败：\(error.localizedDescription)"
        }
    }

    func runCompanionVerification() {
        guard let url = Bundle.main.url(forResource: "stage0", withExtension: "cue") else {
            verificationText = "验证失败：缺少 CUE 样本"
            return
        }
        runCueVerification(url: url, needsSecurityScope: false)
    }

    func runFingerprintVerification(_ url: URL) {
        prepare()
        guard acquireAccess(to: url) else {
            verificationText = "指纹计算失败：无法取得文件访问权限"
            return
        }
        verificationText = "正在计算 PCM 指纹：\(url.lastPathComponent)"
        do {
            let fingerprint = try decodeFingerprint(path: url.path)
            let text = "PCM \(fingerprint.hash) · \(fingerprint.samples) 样本 · \(fingerprint.sampleRate ?? 0) Hz · \(fingerprint.channels ?? 0) 声道"
            verificationText = text
            NSLog("TUNEUX_PCM_FINGERPRINT %@ %@", url.lastPathComponent, text)
        } catch {
            verificationText = "指纹计算失败：\(error.localizedDescription)"
            NSLog("TUNEUX_PCM_FINGERPRINT %@ 失败：%@", url.lastPathComponent, error.localizedDescription)
        }
    }

    func runExternalFolderVerification(_ url: URL) {
        runCueVerification(url: url, needsSecurityScope: true)
    }

    private func runCueVerification(url: URL, needsSecurityScope: Bool) {
        guard !verificationRunning else { return }
        prepare()
        verificationRunning = true
        repeatMode = .off
        shuffleEnabled = false
        verificationText = "CUE/LRC 验证：读取授权与伴生文件"
        if needsSecurityScope {
            guard acquireAccess(to: url) else {
                verificationText = "验证失败：无法取得外部目录授权"
                verificationRunning = false
                return
            }
            saveSelectionBookmark(for: url, kind: "folder")
        } else {
            replaceQueue(with: makeCueItems(url: url, scopeURL: url.deletingLastPathComponent()))
        }
        Task { @MainActor in
            defer { verificationRunning = false }
            if needsSecurityScope { await openFolder(url) }
            guard let engine else {
                verificationText = "验证失败：引擎不可用"
                return
            }
            guard verify(cueTracks.count == 2, "CUE 应展开为 2 轨") else { return }
            guard verify(trackName == "第一阶段", "CUE 首轨标题不正确") else { return }
            guard verify(lyricLines.count == 3, "LRC 应解析为 3 行") else { return }
            guard await waitForCueTransition(engine: engine, timeout: 5) else { return }

            playCueTrack(at: 1)
            verificationText = "CUE/LRC 验证：第二分轨与歌词定位"
            await verificationSleep(0.8)
            let snapshot = engine.snapshot()
            let relativePosition = snapshot.positionS - cueStart
            guard verify(relativePosition > 0.2 && relativePosition < 2.5, "第二分轨进度异常：\(relativePosition)") else { return }
            guard verify(abs(snapshot.durationS - 3) < 0.1, "第二分轨时长应为 3 秒") else { return }
            guard verify(trackName == "第二阶段", "第二分轨标题不正确") else { return }
            guard verify(lyricText == "第二段歌词", "分轨内 LRC 绝对时间换算失败：\(lyricText)") else { return }
            guard await waitForEof(engine: engine, expectedDuration: 3, timeout: 5, label: "第二轨") else { return }
            verificationText = needsSecurityScope
                ? "外部授权、CUE 区间播放与 LRC 验证通过 · 2 轨"
                : "内置 CUE 区间播放与 LRC 验证通过 · 2 轨"
        }
    }

    private func waitForCueTransition(engine: FfiEngine, timeout: Double) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            await verificationSleep(0.1)
            if currentQueueIndex == 1 || engine.snapshot().atEof { return true }
        }
        return verify(false, "首轨未完成且未无缝切换")
    }

    private func waitForEof(engine: FfiEngine, expectedDuration: Double, timeout: Double, label: String) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            await verificationSleep(0.1)
            let snapshot = engine.snapshot()
            if snapshot.atEof {
                return verify(abs(snapshot.durationS - expectedDuration) < 0.1, "\(label)区间时长异常")
            }
        }
        return verify(false, "\(label)未在区间终点结束")
    }

    func runQueueVerification() {
        guard !verificationRunning else { return }
        prepare()
        guard let cueURL = Bundle.main.url(forResource: "queue-verification", withExtension: "cue") else {
            verificationText = "验证失败：缺少 CUE 样本"
            return
        }
        verificationRunning = true
        verificationText = "队列验证：编辑与播放模式"
        repeatMode = .off
        shuffleEnabled = false
        replaceQueue(with: makeCueItems(url: cueURL, scopeURL: cueURL.deletingLastPathComponent()))
        Task { @MainActor in
            defer { verificationRunning = false }
            guard verify(queueItems.count == 2, "初始队列应为 2 首") else { return }
            moveQueueItems(from: [0], to: 2)
            guard verify(currentQueueIndex == 1 && trackName == "第一阶段", "拖动后当前曲定位错误") else { return }
            moveQueueItems(from: [1], to: 0)
            guard verify(currentQueueIndex == 0, "反向拖动未恢复当前曲索引") else { return }
            removeQueueItems(at: [0])
            guard verify(queueItems.count == 1 && trackName == "第二阶段", "删除当前曲后未正确续播") else { return }

            replaceQueue(with: makeCueItems(url: cueURL, scopeURL: cueURL.deletingLastPathComponent()))
            toggleShuffle()
            guard verify(shuffleEnabled, "随机开关未生效") else { return }
            toggleShuffle()
            cycleRepeatMode()
            guard verify(repeatMode == .single, "顺序→单曲切换失败") else { return }
            cycleRepeatMode()
            guard verify(repeatMode == .list, "单曲→列表循环切换失败") else { return }
            cycleRepeatMode()
            guard verify(repeatMode == .off, "列表循环→关闭切换失败") else { return }

            playQueueItem(at: 0)
            verificationText = "队列验证：预载与自然连播"
            guard await waitForQueueTrack(index: 1, timeout: 6) else { return }
            guard verify(trackName == "第二阶段", "自然连播未进入第二轨") else { return }
            playCueTrack(at: 1)
            seek(to: 1.0)
            await verificationSleep(0.3)
            engine?.send(command: .pause)
            await verificationSleep(0.2)
            savePlaybackState()
            UserDefaults.standard.set(true, forKey: "queueVerificationReady")
            verificationText = "队列与 Gapless 通过，等待重启恢复"
        }
    }

    private func waitForQueueTrack(index: Int, timeout: Double) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            await verificationSleep(0.1)
            if currentQueueIndex == index { return true }
        }
        return verify(false, "自然连播未在时限内到达第 \(index + 1) 轨")
    }

    func runFlacVerification() {
        guard !verificationRunning else { return }
        prepare()
        guard let url = Bundle.main.url(forResource: "tuneux-flac-16-44", withExtension: "flac") else {
            verificationText = "验证失败：缺少 FLAC 样本"
            return
        }
        verificationRunning = true
        verificationText = "验证中：开始播放"
        playBundledFlac()
        Task { @MainActor in
            defer { verificationRunning = false }
            guard let engine else {
                verificationText = "验证失败：引擎不可用"
                return
            }
            await verificationSleep(2)
            guard verify(engine.snapshot().positionS > 0.5, "播放进度未推进") else { return }
            engine.send(command: .pause)
            verificationText = "验证中：暂停与位置稳定"
            await verificationSleep(0.5)
            guard verify(!engine.snapshot().playing, "暂停未生效") else { return }
            let pausedPosition = engine.snapshot().positionS
            await verificationSleep(0.4)
            guard verify(abs(engine.snapshot().positionS - pausedPosition) < 0.15, "暂停后位置仍漂移") else { return }
            engine.send(command: .resume)
            verificationText = "验证中：恢复播放"
            await verificationSleep(0.8)
            guard verify(engine.snapshot().playing, "恢复播放未生效") else { return }
            engine.send(command: .seek(secs: 30))
            verificationText = "验证中：Seek 到 30 秒"
            await verificationSleep(0.8)
            let seekPosition = engine.snapshot().positionS
            guard verify((25...40).contains(seekPosition), "Seek 落点异常：\(seekPosition)") else { return }
            engine.send(command: .seek(secs: 115))
            verificationText = "验证中：检查曲终"
            await verificationSleep(7)
            guard verify(engine.snapshot().atEof, "接近末尾播放后未进入 EOF") else { return }
            verificationText = "控制验证通过，正在计算 PCM 指纹"
            do {
                let fingerprint = try decodeFingerprint(path: url.path)
                verificationText = "控制通过 · FP \(fingerprint.hash) · \(fingerprint.samples) 样本 · \(fingerprint.sampleRate ?? 0) Hz"
            } catch {
                verificationText = "指纹计算失败：\(error.localizedDescription)"
            }
        }
    }

    func runNaturalFlacVerification() {
        guard !verificationRunning else { return }
        prepare()
        verificationRunning = true
        verificationText = "自然连续播放验证：开始"
        playBundledFlac()
        Task { @MainActor in
            defer { verificationRunning = false }
            guard let engine else {
                verificationText = "验证失败：引擎不可用"
                return
            }
            var previousPosition = 0.0
            var reachedEof = false
            for elapsed in 1...130 {
                await verificationSleep(1)
                let snapshot = engine.snapshot()
                if snapshot.atEof {
                    reachedEof = true
                    verificationText = "自然连续全曲播放通过 · \(Int(snapshot.positionS))/\(Int(snapshot.durationS)) 秒"
                    break
                }
                if elapsed % 10 == 0 {
                    verificationText = "自然播放 \(elapsed) 秒 · 进度 \(Int(snapshot.positionS)) 秒"
                    guard verify(snapshot.positionS - previousPosition > 3, "连续播放进度停滞于 \(snapshot.positionS) 秒") else { return }
                    previousPosition = snapshot.positionS
                }
            }
            if !reachedEof {
                verificationText = "验证失败：130 秒内未自然到达曲终"
            }
        }
    }

    private func verificationSleep(_ seconds: Double) async {
        try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
    }

    private func verify(_ condition: Bool, _ message: String) -> Bool {
        if !condition {
            verificationText = "验证失败：\(message)"
        }
        return condition
    }

    deinit {
        timer?.invalidate()
        accessedURLs.forEach { $0.stopAccessingSecurityScopedResource() }
    }
}


/// 显示标题：文件内部标题标签优先，为空才回退文件名（去扩展名，与桌面各端一致）。
private func resolvedTitle(_ tagTitle: String?, _ url: URL) -> String {
    if let tagTitle, !tagTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
        return tagTitle
    }
    return url.deletingPathExtension().lastPathComponent
}

/// 内嵌封面优先；缺失时回退到同目录 JPG/JPEG/PNG/BMP。
/// 供正在播放页与系统媒体中心共用。
func resolveCoverImage(for url: URL, album: String?) -> UIImage? {
    if let cover = probeCover(path: url.path),
       let image = UIImage(data: Data(cover.bytes)) {
        return image
    }
    return folderCoverImage(for: url, album: album)
}

private func folderCoverImage(for url: URL, album: String?) -> UIImage? {
    let directory = url.deletingLastPathComponent()
    let extensions = ["jpg", "jpeg", "png", "bmp"]
    guard let entries = try? FileManager.default.contentsOfDirectory(
        at: directory,
        includingPropertiesForKeys: nil
    ) else { return nil }
    let candidates = entries
        .filter { extensions.contains($0.pathExtension.lowercased()) }
        .sorted { $0.lastPathComponent.lowercased() < $1.lastPathComponent.lowercased() }
    let conventional = ["cover", "folder", "front", "album"]
    for stem in conventional {
        for ext in extensions {
            if let match = candidates.first(where: {
                $0.deletingPathExtension().lastPathComponent.lowercased() == stem &&
                    $0.pathExtension.lowercased() == ext
            }), let data = try? Data(contentsOf: match),
               let image = UIImage(data: data) {
                return image
            }
        }
    }

    var aliases: [String] = []
    if let album {
        let normalized = normalizedCoverName(album)
        if !normalized.isEmpty { aliases.append(normalized) }
    }
    let folder = normalizedCoverName(directory.lastPathComponent)
    if !folder.isEmpty {
        let characters = Array(folder)
        let leading = characters.count > 4 && characters.prefix(4).allSatisfy {
            $0.isASCII && $0.isNumber
        }
        let trailing = characters.count > 4 && characters.suffix(4).allSatisfy {
            $0.isASCII && $0.isNumber
        }
        if leading { aliases.append(String(characters.dropFirst(4))) }
        if trailing { aliases.append(String(characters.dropLast(4))) }
        if leading && trailing && characters.count > 8 {
            aliases.append(String(characters.dropFirst(4).dropLast(4)))
        }
        aliases.append(folder)
    }
    for alias in aliases {
        for ext in extensions {
            if let match = candidates.first(where: {
                normalizedCoverName($0.deletingPathExtension().lastPathComponent) == alias &&
                    $0.pathExtension.lowercased() == ext
            }), let data = try? Data(contentsOf: match),
               let image = UIImage(data: data) {
                return image
            }
        }
    }
    return nil
}

private func normalizedCoverName(_ value: String) -> String {
    value.lowercased().filter { $0.isLetter || $0.isNumber }
}
