import SwiftUI

/// 平板 / 大折叠横屏布局（提案 `20261220_004` §五）：骨架与 PC tuneux-max 一致——
/// 顶部三栏条（当前曲目 / 频段 / 电平）、左面板（封面 / 媒体库）、播放列表、
/// 底部频谱（可切全屏）、功能键栏；控件用 SwiftUI 原生，一级导航由外层侧栏提供。
/// Apple 目前没有折叠设备；iPad 分屏、台前调度下窗口变窄会按同一规则回到原有页面。
struct TabletLayoutView: View {
    @ObservedObject var model: PlayerModel
    let barStyle: String
    let onAdd: () -> Void
    let onShowPlayer: () -> Void
    let onExport: () -> Void

    @State private var pane: Pane = .cover
    @State private var spectrumVisible = true
    @State private var spectrumFull = false
    @State private var seekPreview: Double?
    @State private var volumePreview: Double?

    @Environment(\.brandPalette) private var palette

    enum Pane: String, CaseIterable, Identifiable {
        case cover
        case library

        var id: String { rawValue }

        var title: String {
            switch self {
            case .cover: "封面"
            case .library: "媒体库"
            }
        }
    }

    /// 平板 / 大折叠横屏判定：横向、短边 ≥600pt、宽 ≥700pt。
    static func applies(width: CGFloat, height: CGFloat) -> Bool {
        width > height && min(width, height) >= 600 && width >= 700
    }

    private var style: SpectrumCharacterStyle {
        SpectrumCharacterStyle(rawValue: barStyle) ?? .matrix
    }

    var body: some View {
        GeometryReader { proxy in
            let leftWidth: CGFloat = proxy.size.width >= 1000 ? 320 : proxy.size.width * 0.38
            VStack(spacing: 0) {
                topStrip
                    .padding(4)
                if spectrumFull {
                    spectrumPanel
                        .frame(maxHeight: .infinity)
                } else {
                    HStack(spacing: 0) {
                        leftPane
                            .frame(width: leftWidth)
                        Divider()
                        PlaylistView(
                            model: model,
                            onAdd: onAdd,
                            onShowPlayer: onShowPlayer,
                            onExport: onExport
                        )
                    }
                    .frame(maxHeight: .infinity)
                    Divider()
                    if spectrumVisible {
                        spectrumPanel
                            .frame(height: spectrumHeight(available: proxy.size.height))
                    } else {
                        HStack {
                            Button {
                                spectrumVisible = true
                            } label: {
                                Label("频谱", systemImage: "chevron.up")
                            }
                            .buttonStyle(.borderless)
                            Spacer()
                        }
                        .padding(.horizontal, 8)
                        .frame(height: 28)
                    }
                }
                functionBar
            }
        }
        .background(palette.windowBackground)
    }

    /// 底部频谱高度：去掉顶部应用栏、顶条与功能键栏后的约三分之一，设上下限。
    private func spectrumHeight(available: CGFloat) -> CGFloat {
        min(280, max(120, (available - 172) * 0.34))
    }

    /// 顶条与频谱画布共用：左右声道平均合并（与 SpectrumView 同口径）。
    private var levels: [Double] {
        let count = max(model.spectrumLeft.count, model.spectrumRight.count)
        return (0..<count).map { index in
            let left = model.spectrumLeft.indices.contains(index) ? Double(model.spectrumLeft[index]) : 0
            let right = model.spectrumRight.indices.contains(index) ? Double(model.spectrumRight[index]) : 0
            let value = (left + right) / 2
            return value.isFinite ? min(1, max(0, value)) : 0
        }
    }

    /// 顶部三栏条：当前曲目｜频段｜电平，与 PC 顶条同一分区。
    private var topStrip: some View {
        let merged = levels
        let count = merged.count
        let band: (Int, Int) -> Double = { from, to in
            let lower = min(max(0, from), count)
            let upper = min(max(lower, to), count)
            guard lower < upper else { return 0 }
            return merged[lower..<upper].max() ?? 0
        }
        return HStack(spacing: 4) {
            VStack(alignment: .leading, spacing: 4) {
                Text("\(model.isPlaying ? "[播]" : "[停]") \(model.trackName)")
                    .font(.headline)
                    .foregroundStyle(palette.title)
                    .lineLimit(1)
                Text("表演者：" + (model.displayArtist ?? ""))
                    .font(.caption)
                    .foregroundStyle(palette.foreground)
                    .lineLimit(1)
                Text("专辑：" + (model.albumName ?? ""))
                    .font(.caption)
                    .foregroundStyle(palette.foreground)
                    .lineLimit(1)
                Text(model.sourceDescription)
                    .font(.caption)
                    .foregroundStyle(palette.secondary)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .padding(8)
            .modifier(TabletPanelBorder())
            VStack(alignment: .leading, spacing: 4) {
                Text("频段")
                    .font(.caption)
                    .foregroundStyle(palette.secondary)
                CharacterMeter(
                    label: "高",
                    value: band(count * 2 / 3, count),
                    activeColor: palette.bandHigh,
                    style: style,
                    isBand: true
                )
                CharacterMeter(
                    label: "中",
                    value: band(count / 3, count * 2 / 3),
                    activeColor: palette.bandMid,
                    style: style,
                    isBand: true
                )
                CharacterMeter(
                    label: "低",
                    value: band(0, count / 3),
                    activeColor: palette.bandLow,
                    style: style,
                    isBand: true
                )
            }
            .frame(width: 210, alignment: .topLeading)
            .frame(maxHeight: .infinity)
            .padding(8)
            .modifier(TabletPanelBorder())
            VStack(alignment: .leading, spacing: 6) {
                Text("电平")
                    .font(.caption)
                    .foregroundStyle(palette.secondary)
                LevelMeter(label: "L", value: model.levelLeft, barStyle: barStyle)
                LevelMeter(label: "R", value: model.levelRight, barStyle: barStyle)
            }
            .frame(width: 300, alignment: .topLeading)
            .frame(maxHeight: .infinity)
            .padding(8)
            .modifier(TabletPanelBorder())
        }
        .frame(height: 108)
    }

    /// 左面板：封面 / 媒体库二选一（PC 左面板的封面与浏览器两态）。
    private var leftPane: some View {
        VStack(spacing: 8) {
            Picker("左面板", selection: $pane) {
                ForEach(Pane.allCases) { item in
                    Text(item.title).tag(item)
                }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, 8)
            .padding(.top, 4)
            if pane == .cover {
                VStack(spacing: 8) {
                    ArtworkView(image: model.coverImage)
                        .padding(12)
                    Button(action: onShowPlayer) {
                        Text("正在播放 · 歌词")
                    }
                    .buttonStyle(.bordered)
                }
                .frame(maxHeight: .infinity)
            } else {
                MediaLibraryView(model: model, onAdd: onAdd, onShowPlayer: onShowPlayer)
            }
        }
    }

    /// 底部频谱面板：双击频谱区或点按钮切全屏（占满左面板与播放列表区域）。
    private var spectrumPanel: some View {
        VStack(spacing: 2) {
            HStack(spacing: 8) {
                Text("频谱")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.secondary)
                Spacer()
                Text(spectrumFull ? "双击频谱区或点「退出全屏」返回" : "双击频谱区切全屏")
                    .font(.caption)
                    .foregroundStyle(palette.secondary)
                Button(spectrumFull ? "退出全屏" : "全屏") {
                    spectrumFull.toggle()
                }
                .buttonStyle(.bordered)
                if !spectrumFull {
                    Button {
                        spectrumVisible = false
                    } label: {
                        Image(systemName: "chevron.down")
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("收起频谱")
                }
            }
            .padding(.horizontal, 8)
            TabletSpectrumCanvas(model: model, style: style)
                .padding(.horizontal, 12)
                .contentShape(Rectangle())
                .onTapGesture(count: 2) {
                    spectrumFull.toggle()
                }
        }
    }

    /// 功能键栏：上一曲 / 播放暂停 / 停止 / 下一曲、进度与时间、播放顺序、应用内音量。
    private var functionBar: some View {
        HStack(spacing: 8) {
            Button(action: model.previousTrack) {
                Image(systemName: "backward.fill")
            }
            .disabled(!model.hasPreviousTrack)
            .accessibilityLabel("上一曲")
            Button(action: model.togglePlayback) {
                Image(systemName: model.isPlaying ? "pause.fill" : "play.fill")
                    .frame(width: 18, height: 18)
            }
            .buttonStyle(.borderedProminent)
            .accessibilityLabel(model.isPlaying ? "暂停" : "播放")
            Button(action: model.stop) {
                Image(systemName: "stop.fill")
            }
            .accessibilityLabel("停止")
            Button(action: model.nextTrack) {
                Image(systemName: "forward.fill")
            }
            .disabled(!model.hasNextTrack)
            .accessibilityLabel("下一曲")
            Text(model.isPlaying ? "[播]" : "[停]")
                .font(.caption)
                .foregroundStyle(palette.secondary)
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
            Text("\(formatTime(seekPreview ?? model.position)) / \(formatTime(model.duration))")
                .font(.caption)
                .monospacedDigit()
                .frame(width: 110)
            Button(action: model.cycleRepeatMode) {
                Text("\(model.repeatMode.title) ▾")
            }
            .buttonStyle(.bordered)
            Button(action: model.toggleShuffle) {
                Image(systemName: "shuffle")
                    .foregroundStyle(model.shuffleEnabled ? palette.accent : palette.secondary)
            }
            .accessibilityLabel(model.shuffleEnabled ? "关闭随机" : "开启随机")
            Text("音量 \(Int((volumePreview ?? model.volume) * 100))%")
                .font(.caption)
                .monospacedDigit()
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
            .frame(width: 120)
        }
        .padding(.horizontal, 8)
        .frame(height: 56)
    }
}

/// 只画频谱本体：峰帽按 0.6/s 线性下落（与 SpectrumView 同参数）；频段与电平在顶条。
private struct TabletSpectrumCanvas: View {
    @ObservedObject var model: PlayerModel
    let style: SpectrumCharacterStyle
    @State private var peaks: [Double] = []
    @State private var lastUpdate: Double?

    private var levels: [Double] {
        let count = max(model.spectrumLeft.count, model.spectrumRight.count)
        return (0..<count).map { index in
            let left = model.spectrumLeft.indices.contains(index) ? Double(model.spectrumLeft[index]) : 0
            let right = model.spectrumRight.indices.contains(index) ? Double(model.spectrumRight[index]) : 0
            let value = (left + right) / 2
            return value.isFinite ? min(1, max(0, value)) : 0
        }
    }

    var body: some View {
        let current = levels
        SpectrumCanvas(levels: current, peaks: peaks, style: style)
            .onAppear {
                resetPeaks(current)
            }
            .onChange(of: current) { _ in
                updatePeaks(current)
            }
            .onChange(of: model.currentAudioURL) { _ in
                resetPeaks(levels)
            }
    }

    private func resetPeaks(_ current: [Double]) {
        peaks = Array(repeating: 0, count: current.count)
        lastUpdate = nil
    }

    private func updatePeaks(_ current: [Double]) {
        if peaks.count != current.count {
            peaks = Array(repeating: 0, count: current.count)
            lastUpdate = nil
        }
        let now = ProcessInfo.processInfo.systemUptime
        let elapsed = lastUpdate.map { min(0.5, max(0, now - $0)) } ?? 0
        lastUpdate = now
        for index in current.indices {
            peaks[index] = max(current[index], peaks[index] - 0.6 * elapsed)
        }
    }
}

/// 顶条三块的细描边（与 tuneux 面板边框同一观感）。
private struct TabletPanelBorder: ViewModifier {
    @Environment(\.brandPalette) private var palette

    func body(content: Content) -> some View {
        content.overlay(
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .stroke(palette.accent.opacity(0.35), lineWidth: 1)
        )
    }
}
