import SwiftUI
import UIKit

enum AppPage: String, CaseIterable, Identifiable {
    case library
    case nowPlaying
    case playlist
    case visual
    case browse
    case settings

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
        }
    }
}

enum BrandStyle {
    static let accent = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark ? .white : .black
    })
    static let onAccent = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark ? .black : .white
    })
    static let windowBackground = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.106, green: 0.106, blue: 0.106, alpha: 1)
            : UIColor(red: 0.839, green: 0.839, blue: 0.839, alpha: 1)
    })
    static let contentBackground = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.165, green: 0.165, blue: 0.165, alpha: 1)
            : UIColor(red: 0.949, green: 0.949, blue: 0.949, alpha: 1)
    })
    static let raisedBackground = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.22, green: 0.22, blue: 0.22, alpha: 1)
            : .white
    })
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

    var body: some View {
        NavigationStack {
            ScrollView {
                Group {
                    if wideLayout {
                        HStack(alignment: .center, spacing: 36) {
                            ArtworkView(image: model.coverImage)
                                .frame(maxWidth: 360)
                            playbackControls
                                .frame(maxWidth: 480)
                        }
                        .frame(maxWidth: 900)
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
                    BrandStyle.windowBackground
                    GeometryReader { proxy in
                        Color.clear
                            .onAppear { viewWidth = proxy.size.width }
                            .onChange(of: proxy.size.width) { viewWidth = $0 }
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(BrandStyle.windowBackground)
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
                        .foregroundStyle(BrandStyle.accent)
                }
                if let album = model.albumName {
                    Text(album)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }

            if !model.lyricText.isEmpty {
                Text(model.lyricText)
                    .font(.headline)
                    .foregroundStyle(BrandStyle.accent)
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
                .tint(BrandStyle.accent)
                HStack {
                    Text(formatTime(seekPreview ?? model.position))
                    Spacer()
                    Text(formatTime(model.duration))
                }
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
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
                        .foregroundStyle(BrandStyle.accent)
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
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)

            HStack(spacing: 12) {
                Button(action: model.toggleShuffle) {
                    Image(systemName: "shuffle")
                        .foregroundStyle(model.shuffleEnabled ? BrandStyle.accent : .secondary)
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
            .tint(BrandStyle.accent)
        }
    }
}

struct ArtworkView: View {
    let image: UIImage?

    var body: some View {
        ZStack {
            if let image {
                Image(uiImage: image)
                    .resizable()
                    .scaledToFill()
            } else {
                LinearGradient(
                    colors: [BrandStyle.accent.opacity(0.28), BrandStyle.accent.opacity(0.08)],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                )
                Image(systemName: "waveform")
                    .font(.system(size: 76, weight: .light))
                    .foregroundStyle(BrandStyle.accent)
            }
        }
        .frame(maxWidth: .infinity)
        .aspectRatio(1, contentMode: .fit)
        .background(BrandStyle.contentBackground)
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
            .background(BrandStyle.windowBackground)
            .scrollContentBackground(.hidden)
            .background(BrandStyle.windowBackground)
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

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: playing ? "speaker.wave.2.fill" : "music.note")
                .foregroundStyle(BrandStyle.accent)
                .frame(width: 28)
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(.secondary)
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
                        .foregroundStyle(.secondary)
                }
                if let url = model.currentAudioURL {
                    Section("当前来源") {
                        LabeledContent("文件", value: url.lastPathComponent)
                        Text(url.path)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(BrandStyle.windowBackground)
            .navigationTitle("浏览")
        }
    }
}

struct SettingsView: View {
    @ObservedObject var model: PlayerModel
    let onAddFile: () -> Void
    let onAddFolder: () -> Void
    @AppStorage("settings.colorMode") private var colorMode = "dark"
    @State private var volumePreview: Double?

    var body: some View {
        NavigationStack {
            Form {
                Section("播放") {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Text("音量")
                            Spacer()
                            Text("\(Int((volumePreview ?? model.volume) * 100))%")
                                .foregroundStyle(.secondary)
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
                    Picker("经典灰阶", selection: $colorMode) {
                        Text("深色").tag("dark")
                        Text("浅色").tag("light")
                        Text("跟随系统").tag("system")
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
                            .foregroundStyle(.secondary)
                    }
                }
                Section {
                    LabeledContent("应用", value: "tuneux-x")
                    LabeledContent("阶段", value: "iOS/iPadOS 纵向验证")
                }
            }
            .scrollContentBackground(.hidden)
            .background(BrandStyle.windowBackground)
            .navigationTitle("设置")
        }
    }
}

struct MiniPlayerView: View {
    @ObservedObject var model: PlayerModel
    let onTap: () -> Void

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
                                .foregroundStyle(BrandStyle.accent)
                        }
                    }
                    .frame(width: 42, height: 42)
                    .background(BrandStyle.raisedBackground)
                    .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    VStack(alignment: .leading, spacing: 2) {
                        Text(model.trackName)
                            .font(.subheadline)
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        Text(model.isPlaying ? "正在播放" : "已暂停")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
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
        .tint(BrandStyle.accent)
    }
}

struct EmptyStateView: View {
    let title: String
    let message: String
    let symbol: String
    let actionTitle: String
    let action: () -> Void

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: symbol)
                .font(.system(size: 48, weight: .light))
                .foregroundStyle(BrandStyle.accent)
            Text(title)
                .font(.title2.weight(.semibold))
            Text(message)
                .font(.body)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 320)
            Button(actionTitle, action: action)
                .buttonStyle(.borderedProminent)
                .tint(BrandStyle.accent)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(32)
        .background(BrandStyle.windowBackground)
    }
}

struct CueTracksView: View {
    @ObservedObject var model: PlayerModel
    @Environment(\.dismiss) private var dismiss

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
            .background(BrandStyle.windowBackground)
            .navigationTitle(model.albumName ?? "CUE 分轨")
            .navigationBarTitleDisplayMode(.inline)
        }
        .presentationDetents([.medium, .large])
    }
}

struct TrackInfoView: View {
    @ObservedObject var model: PlayerModel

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
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(BrandStyle.windowBackground)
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
            .background(BrandStyle.windowBackground)
            .scrollContentBackground(.hidden)
            .background(BrandStyle.windowBackground)
            .navigationTitle("播放列表")
            .toolbar {
                ToolbarItem(placement: .navigationBarLeading) {
                    if !model.queueItems.isEmpty { EditButton() }
                }
                ToolbarItemGroup(placement: .navigationBarTrailing) {
                    Button(action: model.toggleShuffle) {
                        Image(systemName: "shuffle")
                            .foregroundStyle(model.shuffleEnabled ? BrandStyle.accent : .secondary)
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

    var body: some View {
        NavigationStack {
            VStack(spacing: 24) {
                VStack(spacing: 6) {
                    Text(model.trackName)
                        .font(.title3.weight(.semibold))
                        .lineLimit(1)
                    Text(model.status)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                SpectrumView(left: model.spectrumLeft, right: model.spectrumRight)
                    .frame(maxWidth: 760)
                    .frame(height: 300)
                    .background(BrandStyle.contentBackground)
                    .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
                HStack(spacing: 24) {
                    LevelMeter(label: "L", value: model.levelLeft)
                    LevelMeter(label: "R", value: model.levelRight)
                }
                Spacer()
            }
            .padding(24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(BrandStyle.windowBackground)
            .scrollContentBackground(.hidden)
            .background(BrandStyle.windowBackground)
            .navigationTitle("可视化")
            .navigationBarTitleDisplayMode(.inline)
        }
    }
}

struct SpectrumView: View {
    let left: [Float]
    let right: [Float]

    var body: some View {
        Canvas { context, size in
            let count = 64
            let spacing = 2.0
            let width = max(1, (size.width - spacing * Double(count - 1)) / Double(count))
            for index in 0..<count {
                let sourceIndex = Int(Double(index) / Double(count) * Double(max(left.count, right.count)))
                let leftValue = left.indices.contains(sourceIndex) ? Double(left[sourceIndex]) : 0
                let rightValue = right.indices.contains(sourceIndex) ? Double(right[sourceIndex]) : 0
                let value = min(1, max(0, (leftValue + rightValue) / 2))
                let height = max(2, value * size.height)
                let rect = CGRect(
                    x: Double(index) * (width + spacing),
                    y: size.height - height,
                    width: width,
                    height: height
                )
                context.fill(Path(rect), with: .color(BrandStyle.accent))
            }
        }
        .padding(16)
        .accessibilityLabel("左右声道平均频谱")
    }
}

struct LevelMeter: View {
    let label: String
    let value: Float

    var body: some View {
        HStack(spacing: 8) {
            Text(label)
                .font(.caption.monospacedDigit())
            ProgressView(value: min(1, max(0, Double(value))))
                .tint(BrandStyle.accent)
        }
    }
}
