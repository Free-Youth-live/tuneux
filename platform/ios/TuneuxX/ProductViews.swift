import SwiftUI
import UIKit

enum AppPage: String, CaseIterable, Identifiable {
    case library
    case nowPlaying
    case playlist
    case visual
    case browse
    case settings
    /// 平板 / 大折叠横屏的同骨架布局；只在宽屏侧栏出现，不进 iPhone 的标签栏。
    case player

    static let primaryPages: [AppPage] = [.library, .nowPlaying, .playlist, .visual, .settings]

    var id: String { rawValue }

    var title: String {
        switch self {
        case .library: "媒体库"
        case .nowPlaying: "正在播放"
        case .playlist: "播放列表"
        case .visual: "可视化"
        case .browse: "浏览"
        case .settings: "设置"
        case .player: "播放器"
        }
    }

    var symbol: String {
        switch self {
        case .library: "music.note.list"
        case .nowPlaying: "play.circle"
        case .playlist: "list.bullet"
        case .visual: "chart.bar.fill"
        case .browse: "folder"
        case .settings: "gearshape"
        case .player: "rectangle.split.2x1"
        }
    }
}

struct NowPlayingView: View {
    @ObservedObject var model: PlayerModel
    let onShowPlaylist: () -> Void
    let onShowVisual: () -> Void
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @State private var seekPreview: Double?
    @State private var showTracks = false
    @State private var showInfo = false
    @State private var viewWidth = 0.0

    private var wideLayout: Bool {
        viewWidth >= 700 || verticalSizeClass == .compact
    }

    @Environment(\.brandPalette) private var palette

    var body: some View {
        NavigationStack {
            ScrollView {
                Group {
                    if wideLayout {
                        HStack(alignment: .center, spacing: 44) {
                            ArtworkView(image: model.coverImage)
                                .frame(maxWidth: 420)
                            playbackControls
                                .frame(maxWidth: 560)
                        }
                        .frame(maxWidth: 1080)
                    } else {
                        VStack(spacing: 24) {
                            ArtworkView(image: model.coverImage)
                                .padding(.horizontal, 12)
                            playbackControls
                        }
                        .frame(maxWidth: 560)
                    }
                }
                .frame(maxWidth: .infinity)
                .padding(.horizontal, 24)
                .padding(.vertical, 20)
                .padding(.bottom, 90)
            }
            .background {
                ZStack {
                    palette.windowBackground
                    GeometryReader { proxy in
                        Color.clear
                            .onAppear { viewWidth = proxy.size.width }
                            .onChange(of: proxy.size.width) { viewWidth = $0 }
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(palette.windowBackground)
            .navigationTitle("正在播放")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .navigationBarTrailing) {
                    Button {
                        model.stop()
                    } label: {
                        Image(systemName: "stop.fill")
                            .accessibilityLabel("停止")
                    }
                    .disabled(model.currentAudioURL == nil)
                }
            }
            .sheet(isPresented: $showTracks) {
                CueTracksView(model: model)
            }
            .sheet(isPresented: $showInfo) {
                TrackInfoView(model: model)
            }
        }
    }

    private var playbackControls: some View {
        VStack(spacing: 18) {
            VStack(spacing: 6) {
                Text(model.trackName)
                    .font(.title2.weight(.semibold))
                    .multilineTextAlignment(.center)
                    .lineLimit(2)
                if let artist = model.displayArtist {
                    Text(artist)
                        .font(.body)
                        .foregroundStyle(palette.accent)
                }
                if let album = model.albumName {
                    Text(album)
                        .font(.subheadline)
                        .foregroundStyle(palette.secondary)
                        .lineLimit(1)
                }
            }

            if !model.lyricText.isEmpty {
                Text(model.lyricText)
                    .font(.headline)
                    .foregroundStyle(palette.accent)
                    .multilineTextAlignment(.center)
                    .padding(.vertical, 4)
            }

            VStack(spacing: 6) {
                Slider(
                    value: Binding(
                        get: { seekPreview ?? model.position },
                        set: { seekPreview = $0 }
                    ),
                    in: 0...max(model.duration, 1),
                    onEditingChanged: { editing in
                        if !editing, let seekPreview {
                            model.seek(to: seekPreview)
                            self.seekPreview = nil
                        }
                    }
                )
                .disabled(model.currentAudioURL == nil || model.duration <= 0)
                .accessibilityLabel("播放进度")
                .tint(palette.accent)
                HStack {
                    Text(formatTime(seekPreview ?? model.position))
                    Spacer()
                    Text(formatTime(model.duration))
                }
                .font(.caption.monospacedDigit())
                .foregroundStyle(palette.secondary)
            }

            HStack(spacing: 42) {
                Button {
                    model.previousTrack()
                } label: {
                    Image(systemName: "backward.fill")
                        .font(.system(size: 28))
                        .frame(width: 48, height: 48)
                }
                .disabled(!model.hasPreviousTrack)
                .accessibilityLabel("上一首")

                Button {
                    model.togglePlayback()
                } label: {
                    Image(systemName: model.isPlaying ? "pause.circle.fill" : "play.circle.fill")
                        .font(.system(size: 66))
                        .foregroundStyle(palette.accent)
                }
                .disabled(model.currentAudioURL == nil)
                .accessibilityLabel(model.isPlaying ? "暂停" : "播放")

                Button {
                    model.nextTrack()
                } label: {
                    Image(systemName: "forward.fill")
                        .font(.system(size: 28))
                        .frame(width: 48, height: 48)
                }
                .disabled(!model.hasNextTrack)
                .accessibilityLabel("下一首")
            }
            .tint(.primary)

            Text(model.status)
                .font(.caption)
                .foregroundStyle(palette.secondary)
                .multilineTextAlignment(.center)

            HStack(spacing: 12) {
                Button(action: model.toggleShuffle) {
                    Image(systemName: "shuffle")
                        .foregroundStyle(model.shuffleEnabled ? palette.accent : .secondary)
                        .frame(minWidth: 32, minHeight: 44)
                        .accessibilityLabel(model.shuffleEnabled ? "关闭随机" : "开启随机")
                }
                Button(action: model.cycleRepeatMode) {
                    Image(systemName: model.repeatMode == .single ? "repeat.1" : "repeat")
                        .frame(minWidth: 32, minHeight: 44)
                        .accessibilityLabel("循环模式：\(model.repeatMode.title)")
                }
                Button(action: onShowVisual) {
                    Label("可视化", systemImage: "chart.bar.fill")
                        .frame(minHeight: 44)
                }
                Button(action: onShowPlaylist) {
                    Label("播放列表", systemImage: "list.bullet")
                        .frame(minHeight: 44)
                }
                if !model.cueTracks.isEmpty {
                    Button {
                        showTracks = true
                    } label: {
                        Label("分轨", systemImage: "list.number")
                            .frame(minHeight: 44)
                    }
                }
                Button {
                    showInfo = true
                } label: {
                    Label("信息", systemImage: "info.circle")
                        .frame(minHeight: 44)
                }
                .disabled(model.currentAudioURL == nil)
            }
            .font(.subheadline)
            .tint(palette.accent)
        }
    }
}

struct ArtworkView: View {
    let image: UIImage?

    @Environment(\.brandPalette) private var palette

    var body: some View {
        ZStack {
            if let image {
                Image(uiImage: image)
                    .resizable()
                    .scaledToFill()
            } else {
                LinearGradient(
                    colors: [palette.accent.opacity(0.28), palette.accent.opacity(0.08)],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                )
                Image(systemName: "waveform")
                    .font(.system(size: 76, weight: .light))
                    .foregroundStyle(palette.accent)
            }
        }
        .frame(maxWidth: .infinity)
        .aspectRatio(1, contentMode: .fit)
        .background(palette.contentBackground)
        .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
        .shadow(color: .black.opacity(0.12), radius: 16, y: 8)
        .accessibilityLabel(image == nil ? "无封面" : "专辑封面")
    }
}

struct MediaLibraryView: View {
    @ObservedObject var model: PlayerModel
    let onAdd: () -> Void
    let onShowPlayer: () -> Void
    @State private var searchText = ""

    private var filteredItems: [(index: Int, item: QueueItem)] {
        let items = model.queueItems.enumerated().map { (index: $0.offset, item: $0.element) }
        guard !searchText.isEmpty else { return items }
        let query = searchText.lowercased()
        return items.filter { _, item in
            item.title.lowercased().contains(query)
                || (item.performer?.lowercased().contains(query) ?? false)
                || (item.album?.lowercased().contains(query) ?? false)
                || item.audioPath.lowercased().contains(query)
        }
    }

    @Environment(\.brandPalette) private var palette

    var body: some View {
        NavigationStack {
            Group {
                if model.queueItems.isEmpty {
                    EmptyStateView(
                        title: "媒体库为空",
                        message: "添加音频文件后，本次会话中的音乐会显示在这里。",
                        symbol: "music.note.list",
                        actionTitle: "添加音频",
                        action: onAdd
                    )
                } else {
                    List {
                        Section("本次会话 · \(filteredItems.count) 首") {
                            ForEach(filteredItems, id: \.item.id) { entry in
                                Button {
                                    model.playQueueItem(at: entry.index)
                                    onShowPlayer()
                                } label: {
                                    TrackRow(
                                        title: entry.item.title,
                                        subtitle: entry.item.performer ?? entry.item.albumPerformer ?? entry.item.album ?? "音频",
                                        playing: model.currentQueueIndex == entry.index && model.isPlaying
                                    )
                                }
                            }
                        }
                    }
                }
            }
            .background(palette.windowBackground)
            .scrollContentBackground(.hidden)
            .background(palette.windowBackground)
            .navigationTitle("媒体库")
            .searchable(
                text: $searchText,
                placement: .navigationBarDrawer(displayMode: .always),
                prompt: "搜索标题、表演者、专辑或路径"
            )
            .toolbar {
                ToolbarItem(placement: .navigationBarTrailing) {
                    Button(action: onAdd) {
                        Image(systemName: "plus")
                            .accessibilityLabel("添加音频")
                    }
                }
            }
        }
    }
}

struct TrackRow: View {
    let title: String
    let subtitle: String
    let playing: Bool

    @Environment(\.brandPalette) private var palette

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: playing ? "speaker.wave.2.fill" : "music.note")
                .foregroundStyle(palette.accent)
                .frame(width: 28)
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .foregroundStyle(palette.foreground)
                    .lineLimit(1)
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(palette.secondary)
                    .lineLimit(1)
            }
        }
        .frame(minHeight: 44)
    }
}

struct BrowseView: View {
    @ObservedObject var model: PlayerModel
    let onAddFile: () -> Void
    let onAddFolder: () -> Void

    @Environment(\.brandPalette) private var palette

    var body: some View {
        NavigationStack {
            List {
                Section("添加音乐") {
                    Button(action: onAddFile) {
                        Label("选择音频或 CUE 文件", systemImage: "doc")
                    }
                    Button(action: onAddFolder) {
                        Label("选择音频文件夹", systemImage: "folder")
                    }
                }
                Section("授权") {
                    Button {
                        model.restoreLastSelection()
                    } label: {
                        Label("恢复上次外部授权", systemImage: "arrow.clockwise")
                    }
                    .disabled(!model.canRestoreSelection)
                    Text("包含 CUE 和 LRC 时，建议选择整个文件夹。")
                        .font(.footnote)
                        .foregroundStyle(palette.secondary)
                }
                if let url = model.currentAudioURL {
                    Section("当前来源") {
                        LabeledContent("文件", value: url.lastPathComponent)
                        Text(url.path)
                            .font(.caption)
                            .foregroundStyle(palette.secondary)
                            .textSelection(.enabled)
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(palette.windowBackground)
            .navigationTitle("浏览")
        }
    }
}

struct SettingsView: View {
    @ObservedObject var model: PlayerModel
    let colorMode: Binding<String>
    let themeID: Binding<String>
    let barStyle: Binding<String>
    let onAddFile: () -> Void
    let onAddFolder: () -> Void
    @State private var volumePreview: Double?
    @State private var showFFmpegLicenses = false

    @Environment(\.brandPalette) private var palette

    private var theme: BrandTheme {
        BrandTheme(rawValue: themeID.wrappedValue) ?? .terminal
    }

    var body: some View {
        NavigationStack {
            Form {
                Section("播放") {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Text("音量")
                            Spacer()
                            Text("\(Int((volumePreview ?? model.volume) * 100))%")
                                .foregroundStyle(palette.secondary)
                        }
                        Slider(
                            value: Binding(
                                get: { volumePreview ?? model.volume },
                                set: { volumePreview = $0 }
                            ),
                            in: 0...1,
                            onEditingChanged: { editing in
                                if !editing, let volumePreview {
                                    model.setVolume(volumePreview)
                                    self.volumePreview = nil
                                }
                            }
                        )
                        .accessibilityLabel("音量")
                    }
                    Toggle(
                        "ReplayGain 响度归一",
                        isOn: Binding(
                            get: { model.replayGainEnabled },
                            set: { model.setReplayGain(enabled: $0) }
                        )
                    )
                }
                Section("界面") {
                    Picker("皮肤 / 配色", selection: themeID) {
                        ForEach(BrandTheme.allCases) { theme in
                            Text(theme.name).tag(theme.rawValue)
                        }
                    }
                    if theme.followsSystemAppearance {
                        Picker("外观", selection: colorMode) {
                            Text("深色").tag("dark")
                            Text("浅色").tag("light")
                            Text("跟随系统").tag("system")
                        }
                    }
                    Picker("频谱字符", selection: barStyle) {
                        ForEach(SpectrumCharacterStyle.allCases) { style in
                            Text(style.name).tag(style.rawValue)
                        }
                    }
                }
                Section("文件与授权") {
                    Button("选择音频或 CUE 文件", action: onAddFile)
                    Button("选择音频文件夹", action: onAddFolder)
                    Button("恢复上次外部授权") { model.restoreLastSelection() }
                        .disabled(!model.canRestoreSelection)
                }
                Section("当前音频") {
                    LabeledContent("状态", value: model.status)
                    LabeledContent("参数", value: model.sourceDescription)
                }
                Section("系统能力") {
                    LabeledContent("后台音频", value: "已启用")
                    LabeledContent("系统媒体控制", value: "已接入")
                }
                Section("开源许可") {
                    Button("FFmpeg 开源许可（LGPL）") { showFFmpegLicenses = true }
                }
                Section("内置样本") {
                    Button("播放 WAV 样本") { model.playBundledSample() }
                    Button("播放 FLAC 样本") { model.playBundledFlac() }
                }
                Section("开发与验证") {
                    Button("FLAC 控制与指纹验证") { model.runFlacVerification() }
                    Button("FLAC 自然连续全曲验证") { model.runNaturalFlacVerification() }
                    Button("CUE 分轨与 LRC 验证") { model.runCompanionVerification() }
                    Button("队列、Gapless 与断点恢复验证") { model.runQueueVerification() }
                    if !model.verificationText.isEmpty {
                        Text(model.verificationText)
                            .font(.caption)
                            .foregroundStyle(palette.secondary)
                    }
                }
                Section {
                    LabeledContent("应用", value: "tuneux-x")
                    LabeledContent("阶段", value: "iOS/iPadOS 纵向验证")
                }
            }
            .scrollContentBackground(.hidden)
            .background(palette.windowBackground)
            .navigationTitle("设置")
            .sheet(isPresented: $showFFmpegLicenses) {
                FFmpegLicenseView()
            }
        }
    }
}

private struct FFmpegLicenseView: View {
    @Environment(\.brandPalette) private var palette

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    licenseSection("说明", resource: "NOTICE.txt")
                    licenseSection("版本与构建", resource: "VERSIONS.txt")
                    licenseSection("替换、重链与重签", resource: "RELINK.txt")
                    licenseSection("GNU LGPL-2.1", resource: "licenses/COPYING.LGPLv2.1")
                    licenseSection("GNU GPL-2.0（参考文本）", resource: "licenses/COPYING.GPLv2")
                }
                .padding(20)
            }
            .background(palette.windowBackground)
            .navigationTitle("FFmpeg 许可")
            .navigationBarTitleDisplayMode(.inline)
        }
    }

    private func licenseSection(_ title: String, resource: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(.headline)
            Text(readFFmpegResource(resource))
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(palette.secondary)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func readFFmpegResource(_ path: String) -> String {
        guard let url = Bundle.main.url(forResource: path, withExtension: nil, subdirectory: "ffmpeg"),
              let text = try? String(contentsOf: url, encoding: .utf8) else {
            return "缺少许可资源：\(path)"
        }
        return text
    }
}

struct MiniPlayerView: View {
    @ObservedObject var model: PlayerModel
    let onTap: () -> Void

    @Environment(\.brandPalette) private var palette

    var body: some View {
        HStack(spacing: 10) {
            Button(action: onTap) {
                HStack(spacing: 10) {
                    ZStack {
                        if let image = model.coverImage {
                            Image(uiImage: image)
                                .resizable()
                                .scaledToFill()
                        } else {
                            Image(systemName: "music.note")
                                .foregroundStyle(palette.accent)
                        }
                    }
                    .frame(width: 42, height: 42)
                    .background(palette.raisedBackground)
                    .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    VStack(alignment: .leading, spacing: 2) {
                        Text(model.trackName)
                            .font(.subheadline)
                            .foregroundStyle(palette.foreground)
                            .lineLimit(1)
                        Text(model.isPlaying ? "正在播放" : "已暂停")
                            .font(.caption2)
                            .foregroundStyle(palette.secondary)
                    }
                }
            }
            .buttonStyle(.plain)
            Spacer(minLength: 4)
            Button {
                model.togglePlayback()
            } label: {
                Image(systemName: model.isPlaying ? "pause.fill" : "play.fill")
                    .frame(width: 40, height: 44)
            }
            .accessibilityLabel(model.isPlaying ? "暂停" : "播放")
            Button {
                model.nextTrack()
            } label: {
                Image(systemName: "forward.fill")
                    .frame(width: 36, height: 44)
            }
            .disabled(!model.hasNextTrack)
            .accessibilityLabel("下一首")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .padding(.horizontal, 10)
        .padding(.bottom, 4)
        .tint(palette.accent)
    }
}

struct EmptyStateView: View {
    let title: String
    let message: String
    let symbol: String
    let actionTitle: String
    let action: () -> Void

    @Environment(\.brandPalette) private var palette

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: symbol)
                .font(.system(size: 48, weight: .light))
                .foregroundStyle(palette.accent)
            Text(title)
                .font(.title2.weight(.semibold))
            Text(message)
                .font(.body)
                .foregroundStyle(palette.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 320)
            Button(actionTitle, action: action)
                .buttonStyle(.borderedProminent)
                .tint(palette.accent)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(32)
        .background(palette.windowBackground)
    }
}

struct CueTracksView: View {
    @ObservedObject var model: PlayerModel
    @Environment(\.dismiss) private var dismiss

    @Environment(\.brandPalette) private var palette

    var body: some View {
        NavigationStack {
            List {
                ForEach(Array(model.cueTracks.enumerated()), id: \.offset) { index, track in
                    Button {
                        model.playCueTrack(at: index)
                        dismiss()
                    } label: {
                        TrackRow(
                            title: track.title,
                            subtitle: track.performer ?? "CUE 分轨",
                            playing: model.currentCueIndex == index && model.isPlaying
                        )
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(palette.windowBackground)
            .navigationTitle(model.albumName ?? "CUE 分轨")
            .navigationBarTitleDisplayMode(.inline)
        }
        .presentationDetents([.medium, .large])
    }
}

struct TrackInfoView: View {
    @ObservedObject var model: PlayerModel

    @Environment(\.brandPalette) private var palette

    var body: some View {
        NavigationStack {
            Form {
                Section("曲目") {
                    LabeledContent("标题", value: model.trackName)
                    if let artist = model.displayArtist {
                        LabeledContent("表演者", value: artist)
                    }
                    if let album = model.albumName {
                        LabeledContent("专辑", value: album)
                    }
                }
                Section("技术参数") {
                    LabeledContent("来源", value: model.sourceDescription)
                    if let url = model.currentAudioURL {
                        Text(url.path)
                            .font(.caption)
                            .foregroundStyle(palette.secondary)
                            .textSelection(.enabled)
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(palette.windowBackground)
            .navigationTitle("曲目信息")
        }
        .presentationDetents([.medium, .large])
    }
}

func formatTime(_ seconds: Double) -> String {
    let total = max(0, Int(seconds))
    return String(format: "%d:%02d", total / 60, total % 60)
}


struct PlaylistView: View {
    @ObservedObject var model: PlayerModel
    let onAdd: () -> Void
    let onShowPlayer: () -> Void
    let onExport: () -> Void
    @State private var showClearConfirmation = false

    @Environment(\.brandPalette) private var palette

    var body: some View {
        NavigationStack {
            Group {
                if model.queueItems.isEmpty {
                    EmptyStateView(
                        title: "播放列表为空",
                        message: "添加文件或文件夹后，当前队列会显示在这里。",
                        symbol: "list.bullet",
                        actionTitle: "添加音乐",
                        action: onAdd
                    )
                } else {
                    List {
                        Section {
                            ForEach(Array(model.queueItems.enumerated()), id: \.element.id) { index, item in
                                Button {
                                    model.playQueueItem(at: index)
                                    onShowPlayer()
                                } label: {
                                    TrackRow(
                                        title: item.title,
                                        subtitle: item.performer ?? item.albumPerformer ?? item.album ?? "音频",
                                        playing: model.currentQueueIndex == index && model.isPlaying
                                    )
                                }
                            }
                            .onMove(perform: model.moveQueueItems)
                            .onDelete(perform: model.removeQueueItems)
                        } header: {
                            Text("当前队列 · \(model.queueItems.count) 首")
                        } footer: {
                            Text("拖动排序，左滑删除；播放模式会随队列保存。")
                        }
                    }
                }
            }
            .background(palette.windowBackground)
            .scrollContentBackground(.hidden)
            .background(palette.windowBackground)
            .navigationTitle("播放列表")
            .toolbar {
                ToolbarItem(placement: .navigationBarLeading) {
                    if !model.queueItems.isEmpty { EditButton() }
                }
                ToolbarItemGroup(placement: .navigationBarTrailing) {
                    Button(action: model.toggleShuffle) {
                        Image(systemName: "shuffle")
                            .foregroundStyle(model.shuffleEnabled ? palette.accent : .secondary)
                            .accessibilityLabel(model.shuffleEnabled ? "关闭随机" : "开启随机")
                    }
                    Button(action: model.cycleRepeatMode) {
                        Image(systemName: model.repeatMode == .single ? "repeat.1" : "repeat")
                            .accessibilityLabel("循环模式：\(model.repeatMode.title)")
                    }
                    Button(action: onExport) {
                        Image(systemName: "square.and.arrow.up")
                            .accessibilityLabel("导出播放列表")
                    }
                    .disabled(model.queueItems.isEmpty)
                    Button(action: onAdd) {
                        Image(systemName: "plus")
                            .accessibilityLabel("添加音乐")
                    }
                    if !model.queueItems.isEmpty {
                        Button {
                            showClearConfirmation = true
                        } label: {
                            Image(systemName: "trash")
                                .accessibilityLabel("清空播放列表")
                        }
                    }
                }
            }
            .confirmationDialog("清空播放列表", isPresented: $showClearConfirmation, titleVisibility: .visible) {
                Button("清空", role: .destructive) { model.clearPlaylist() }
                Button("取消", role: .cancel) {}
            } message: {
                Text("将停止当前播放并移除全部队列项。")
            }
        }
    }
}

struct VisualizationView: View {
    @ObservedObject var model: PlayerModel
    let barStyle: String

    @Environment(\.brandPalette) private var palette

    private func spectrum(wideLayout: Bool) -> SpectrumView {
        SpectrumView(
            left: model.spectrumLeft,
            right: model.spectrumRight,
            levelLeft: model.levelLeft,
            levelRight: model.levelRight,
            trackID: model.currentAudioURL?.path ?? "",
            wideLayout: wideLayout,
            barStyle: barStyle
        )
    }

    var body: some View {
        NavigationStack {
            GeometryReader { proxy in
                let dashboardLayout = proxy.size.width >= 700 && proxy.size.height >= 320
                let expandedVertical = !dashboardLayout && proxy.size.width >= 500 && proxy.size.height >= 600
                let cardHeight: CGFloat? = expandedVertical
                    ? nil
                    : min(420, max(240, proxy.size.height * 0.48))
                let cardMaxHeight: CGFloat? = expandedVertical ? .infinity : nil
                VStack(spacing: dashboardLayout ? 18 : 24) {
                    VStack(spacing: 6) {
                        Text(model.trackName)
                            .font(.title3.weight(.semibold))
                            .foregroundStyle(palette.title)
                            .lineLimit(1)
                        Text(model.status)
                            .font(.caption)
                            .foregroundStyle(palette.secondary)
                    }
                    if dashboardLayout {
                        spectrum(wideLayout: true)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .background(palette.contentBackground)
                            .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
                    } else {
                        spectrum(wideLayout: false)
                            .frame(maxWidth: .infinity)
                            .frame(height: cardHeight)
                            .frame(maxHeight: cardMaxHeight)
                            .background(palette.contentBackground)
                            .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
                        if expandedVertical {
                            HStack(spacing: 24) {
                                LevelMeter(label: "L", value: model.levelLeft, barStyle: barStyle)
                                LevelMeter(label: "R", value: model.levelRight, barStyle: barStyle)
                            }
                        } else {
                            VStack(spacing: 8) {
                                LevelMeter(label: "L", value: model.levelLeft, barStyle: barStyle)
                                LevelMeter(label: "R", value: model.levelRight, barStyle: barStyle)
                            }
                            Spacer()
                        }
                    }
                }
                .padding(.horizontal, dashboardLayout ? 32 : 24)
                .padding(.vertical, dashboardLayout ? 20 : 24)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.windowBackground)
            .scrollContentBackground(.hidden)
            .background(palette.windowBackground)
            .navigationTitle("可视化")
            .navigationBarTitleDisplayMode(.inline)
        }
    }
}

struct SpectrumView: View {
    let left: [Float]
    let right: [Float]
    let levelLeft: Float
    let levelRight: Float
    let trackID: String
    let wideLayout: Bool
    let barStyle: String
    @State private var peaks: [Double] = []
    @State private var lastUpdate: Double?

    @Environment(\.brandPalette) private var palette

    private var style: SpectrumCharacterStyle {
        SpectrumCharacterStyle(rawValue: barStyle) ?? .matrix
    }

    private var levels: [Double] {
        let count = max(left.count, right.count)
        return (0..<count).map { index in
            let leftValue = left.indices.contains(index) ? Double(left[index]) : 0
            let rightValue = right.indices.contains(index) ? Double(right[index]) : 0
            let value = (leftValue + rightValue) / 2
            return value.isFinite ? min(1, max(0, value)) : 0
        }
    }

    var body: some View {
        Group {
            if wideLayout {
                HStack(spacing: 24) {
                    SpectrumCanvas(levels: levels, peaks: peaks, style: style)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    VStack(alignment: .leading, spacing: 12) {
                        Text("频段")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(palette.secondary)
                        bandMeters
                        Spacer(minLength: 12)
                        Text("电平")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(palette.secondary)
                        LevelMeter(label: "L", value: levelLeft, barStyle: barStyle)
                        LevelMeter(label: "R", value: levelRight, barStyle: barStyle)
                    }
                    .frame(width: 240)
                }
            } else {
                VStack(spacing: 12) {
                    SpectrumCanvas(levels: levels, peaks: peaks, style: style)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    bandMeters
                }
            }
        }
        .padding(wideLayout ? 20 : 14)
        .onAppear(perform: resetPeaks)
        .onDisappear { lastUpdate = nil }
        .onChange(of: left) { _ in updatePeaks() }
        .onChange(of: trackID) { _ in resetPeaks() }
        .accessibilityLabel("左右声道平均字符频谱、峰值保持帽与高中低三桶")
    }

    @ViewBuilder
    private var bandMeters: some View {
        VStack(spacing: 4) {
            CharacterMeter(
                label: "高",
                value: bandMax(from: levels.count * 2 / 3, to: levels.count),
                activeColor: palette.bandHigh,
                style: style,
                isBand: true
            )
            CharacterMeter(
                label: "中",
                value: bandMax(from: levels.count / 3, to: levels.count * 2 / 3),
                activeColor: palette.bandMid,
                style: style,
                isBand: true
            )
            CharacterMeter(
                label: "低",
                value: bandMax(from: 0, to: levels.count / 3),
                activeColor: palette.bandLow,
                style: style,
                isBand: true
            )
        }
    }

    private func bandMax(from: Int, to: Int) -> Double {
        let lower = min(max(0, from), levels.count)
        let upper = min(max(lower, to), levels.count)
        guard lower < upper else { return 0 }
        return levels[lower..<upper].max() ?? 0
    }

    private func resetPeaks() {
        peaks = Array(repeating: 0, count: levels.count)
        lastUpdate = nil
        updatePeaks()
    }

    private func updatePeaks() {
        let current = levels
        if peaks.count != current.count {
            peaks = Array(repeating: 0, count: current.count)
            lastUpdate = nil
        }
        let now = ProcessInfo.processInfo.systemUptime
        let elapsed = lastUpdate.map { min(0.5, max(0, now - $0)) } ?? 0
        lastUpdate = now
        for (index, level) in current.enumerated() {
            peaks[index] = max(level, peaks[index] - 0.6 * elapsed)
        }
    }
}

struct SpectrumCanvas: View {
    let levels: [Double]
    let peaks: [Double]
    let style: SpectrumCharacterStyle

    @Environment(\.brandPalette) private var palette

    var body: some View {
        Canvas { context, size in
            let font = spectrumFont()
            let lineHeight = max(16, font.lineHeight + 2)
            let rowCount = max(2, Int(size.height / lineHeight))
            let dataRows = rowCount - 1
            let top = size.height - CGFloat(rowCount) * lineHeight
            let baselineY = top + CGFloat(dataRows) * lineHeight
            let timeTick = UInt64((ProcessInfo.processInfo.systemUptime * 10).rounded(.down))
            var rng = timeTick

            if palette.blockSpectrum {
                drawSolidSpectrum(
                    context: context,
                    size: size,
                    font: font,
                    lineHeight: lineHeight,
                    dataRows: dataRows,
                    baselineY: baselineY
                )
                return
            }

            let attributes = [NSAttributedString.Key.font: font]
            let cellWidth = max(1, (style.sample as NSString).size(withAttributes: attributes).width)
            let columns = min(levels.count, max(1, Int(size.width / cellWidth)))
            guard columns > 0 else { return }
            let columnWidth = size.width / CGFloat(columns)
            let displayLevels = poolSpectrumToColumns(levels, columns: columns)
            let displayPeaks = poolSpectrumToColumns(peaks, columns: columns)
            let pool = style.pool

            for row in 0..<dataRows {
                let fromBottom = dataRows - row
                let y = top + (CGFloat(row) + 0.5) * lineHeight
                for column in 0..<columns {
                    let barHeight = Int((displayLevels[column] * Double(dataRows)).rounded(.up))
                    let peakHeight = Int((displayPeaks[column] * Double(dataRows)).rounded(.up))
                    let color: Color
                    if peakHeight > 0 && fromBottom == peakHeight {
                        color = palette.spectrumPeak
                    } else if barHeight > 0 && fromBottom <= barHeight {
                        color = palette.spectrumBar
                    } else {
                        continue
                    }
                    let character = pool[Int(nextSpectrumRandom(&rng) % UInt64(pool.count))]
                    context.draw(
                        Text(character).font(Font(font)).foregroundColor(color),
                        at: CGPoint(x: (CGFloat(column) + 0.5) * columnWidth, y: y),
                        anchor: .center
                    )
                }
            }

            let baseline = style == .hanzi ? "──" : "─"
            for column in 0..<columns {
                context.draw(
                    Text(baseline).font(Font(font)).foregroundColor(palette.spectrumGrid),
                    at: CGPoint(
                        x: (CGFloat(column) + 0.5) * columnWidth,
                        y: baselineY + lineHeight / 2
                    ),
                    anchor: .center
                )
            }
        }
    }

    private func drawSolidSpectrum(
        context: GraphicsContext,
        size: CGSize,
        font: UIFont,
        lineHeight: CGFloat,
        dataRows: Int,
        baselineY: CGFloat
    ) {
        let attributes = [NSAttributedString.Key.font: font]
        let unitWidth = max(1, ("M" as NSString).size(withAttributes: attributes).width)
        let columns = min(levels.count, max(1, Int(size.width / (unitWidth * 3))))
        guard columns > 0 else { return }
        let columnWidth = size.width / CGFloat(columns)
        let displayLevels = poolSpectrumToColumns(levels, columns: columns)
        let displayPeaks = poolSpectrumToColumns(peaks, columns: columns)
        let spectrumHeight = CGFloat(dataRows) * lineHeight

        for column in 0..<columns {
            let barHeight = CGFloat(Int((displayLevels[column] * Double(dataRows)).rounded(.up)))
                / CGFloat(dataRows) * spectrumHeight
            let peakHeight = CGFloat(Int((displayPeaks[column] * Double(dataRows)).rounded(.up)))
                / CGFloat(dataRows) * spectrumHeight
            let x = CGFloat(column) * columnWidth
            let barRect = CGRect(
                x: x,
                y: baselineY - barHeight,
                width: columnWidth * 2 / 3,
                height: barHeight
            )
            context.fill(Path(barRect), with: .color(palette.spectrumBar))
            if peakHeight > barHeight {
                let peakRect = CGRect(
                    x: x,
                    y: baselineY - peakHeight,
                    width: columnWidth * 2 / 3,
                    height: peakHeight - barHeight
                )
                context.fill(Path(peakRect), with: .color(palette.spectrumPeak))
            }
        }
        context.fill(
            Path(CGRect(x: 0, y: baselineY, width: size.width, height: 1)),
            with: .color(palette.spectrumGrid)
        )
    }
}

struct CharacterMeter: View {
    let label: String
    let value: Double
    let activeColor: Color
    let style: SpectrumCharacterStyle
    let isBand: Bool

    @Environment(\.brandPalette) private var palette

    var body: some View {
        let font = spectrumFont()
        Canvas { context, size in
            let attributes = [NSAttributedString.Key.font: font]
            let level = value.isFinite ? min(1, max(0, value)) : 0
            let prefix = isBand ? "\(label) " : String(format: "%@ %3.0f%% ", label, level * 100)
            let prefixWidth = (prefix as NSString).size(withAttributes: attributes).width
            let cellWidth = max(1, (style.sample as NSString).size(withAttributes: attributes).width)
            let columns = max(0, Int((size.width - prefixWidth) / cellWidth))
            let active = Int((level * Double(columns)).rounded(.up))
            let centerY = size.height / 2

            context.draw(
                Text(prefix)
                    .font(Font(font))
                    .foregroundColor(isBand ? palette.secondary : palette.accent),
                at: CGPoint(x: 0, y: centerY),
                anchor: .leading
            )

            let levelPool = ["░", "▒", "▓", "█", "#", "@", "*", "+"]
            let bandPool = ["█", "▓", "▒", "░"]
            var rng = UInt64((ProcessInfo.processInfo.systemUptime * 10).rounded(.down))
            if label == "R" { rng = rng &+ 0xc0ffee }
            for column in 0..<columns {
                let activeCell = column < active
                let character: String
                if !activeCell {
                    character = "·"
                } else if isBand && style == .matrix {
                    character = bandPool[min(column * bandPool.count / max(columns, 1), bandPool.count - 1)]
                } else {
                    let pool = !isBand && style == .matrix ? levelPool : style.pool
                    character = pool[Int(nextSpectrumRandom(&rng) % UInt64(pool.count))]
                }
                context.draw(
                    Text(character)
                        .font(Font(font))
                        .foregroundColor(activeCell ? activeColor : palette.spectrumGrid),
                    at: CGPoint(x: prefixWidth + (CGFloat(column) + 0.5) * cellWidth, y: centerY),
                    anchor: .center
                )
            }
        }
        .frame(height: max(22, font.lineHeight + 4))
    }
}

struct LevelMeter: View {
    let label: String
    let value: Float
    let barStyle: String

    @Environment(\.brandPalette) private var palette

    var body: some View {
        let rawLevel = Double(value)
        let level = rawLevel.isFinite ? min(1, max(0, rawLevel)) : 0
        let color = if level < 0.6 {
            palette.levelLow
        } else if level < 0.85 {
            palette.levelMid
        } else {
            palette.levelHigh
        }
        CharacterMeter(
            label: label,
            value: level,
            activeColor: color,
            style: SpectrumCharacterStyle(rawValue: barStyle) ?? .matrix,
            isBand: false
        )
        .accessibilityLabel("\(label) 电平 \(Int(level * 100))%")
    }
}

private func spectrumFont() -> UIFont {
    let size = UIFont.preferredFont(forTextStyle: .caption1).pointSize
    return UIFont.monospacedSystemFont(ofSize: size, weight: .regular)
}

private func poolSpectrumToColumns(_ values: [Double], columns: Int) -> [Double] {
    guard columns > 0 else { return [] }
    guard !values.isEmpty else { return Array(repeating: 0, count: columns) }
    if columns >= values.count {
        return values + Array(repeating: 0, count: columns - values.count)
    }
    return (0..<columns).map { column in
        let start = column * values.count / columns
        let end = max(start + 1, (column + 1) * values.count / columns)
        return values[start..<min(end, values.count)].max() ?? 0
    }
}
