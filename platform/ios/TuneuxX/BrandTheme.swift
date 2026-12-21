import SwiftUI

private extension Color {
    init(rgb: UInt32) {
        self.init(
            .sRGB,
            red: Double((rgb >> 16) & 0xff) / 255,
            green: Double((rgb >> 8) & 0xff) / 255,
            blue: Double(rgb & 0xff) / 255,
            opacity: 1
        )
    }
}

enum BrandTheme: String, CaseIterable, Identifiable {
    case terminal
    case phosphor
    case classic
    case deepblue
    case navy
    case blackwhite
    case graywhite
    case dimcolor

    var id: String { rawValue }

    var name: String {
        switch self {
        case .terminal: "终端原生"
        case .phosphor: "磷光绿"
        case .classic: "经典青"
        case .deepblue: "深蓝"
        case .navy: "藏青"
        case .blackwhite: "黑白"
        case .graywhite: "灰白"
        case .dimcolor: "暗彩"
        }
    }

    var followsSystemAppearance: Bool {
        self == .terminal || self == .classic
    }

    var fixedColorScheme: ColorScheme? {
        switch self {
        case .terminal, .classic: nil
        case .blackwhite, .graywhite, .dimcolor: .light
        case .phosphor, .deepblue, .navy: .dark
        }
    }

    func palette(for colorScheme: ColorScheme) -> BrandPalette {
        switch self {
        case .terminal:
            .adaptive(colorScheme: colorScheme, classic: false)
        case .classic:
            .adaptive(colorScheme: colorScheme, classic: true)
        case .phosphor:
            .fixed(
                background: 0x000000,
                foreground: 0x55ff55,
                border: 0x55ff55,
                dim: 0x00aa00,
                title: 0xffff55,
                bar: 0x55ff55,
                peak: 0xffffff,
                grid: 0x00aa00,
                levelLow: 0x55ff55,
                levelMid: 0xffff00,
                levelHigh: 0xff0000,
                bandLow: 0x00aa00,
                bandMid: 0x55ff55,
                bandHigh: 0x55ff55
            )
        case .deepblue:
            .fixed(
                background: 0x0000aa,
                foreground: 0xaaaaaa,
                border: 0x55ffff,
                dim: 0x999999,
                title: 0xffff55,
                bar: 0x55ffff,
                peak: 0xffffff,
                grid: 0x999999,
                levelLow: 0x55ff55,
                levelMid: 0xffff00,
                levelHigh: 0xff0000,
                bandLow: 0x55ffff,
                bandMid: 0x55ffff,
                bandHigh: 0xffff55
            )
        case .navy:
            .fixed(
                background: 0x10163a,
                foreground: 0xaaaaaa,
                border: 0x00aaaa,
                dim: 0x555555,
                title: 0xffff55,
                bar: 0x55ff55,
                peak: 0xffffff,
                grid: 0x555555,
                levelLow: 0x00aa00,
                levelMid: 0xffff00,
                levelHigh: 0xff0000
            )
        case .blackwhite:
            .fixed(
                background: 0xffffff,
                foreground: 0x000000,
                border: 0x000000,
                onAccent: 0xffffff,
                dim: 0x808080,
                bar: 0x000000,
                peak: 0x808080,
                grid: 0x808080,
                levelLow: 0x000000,
                levelMid: 0x000000,
                levelHigh: 0x000000,
                blockSpectrum: true
            )
        case .graywhite:
            .fixed(
                background: 0xc8cdc5,
                foreground: 0x1b1b19,
                border: 0x373735,
                onAccent: 0xc8cdc5,
                dim: 0x82827e,
                bar: 0x1b1b19,
                peak: 0x82827e,
                grid: 0x82827e,
                levelLow: 0x1b1b19,
                levelMid: 0x1b1b19,
                levelHigh: 0x1b1b19,
                bandLow: 0x373735
            )
        case .dimcolor:
            .fixed(
                background: 0x9ca494,
                foreground: 0x2d352d,
                border: 0x4d574e,
                onAccent: 0x9ca494,
                dim: 0x666e5f,
                bar: 0x41706c,
                peak: 0x755b70,
                grid: 0x666e5f,
                levelLow: 0x48734e,
                levelMid: 0x9a8a3a,
                levelHigh: 0xa04038,
                bandLow: 0x4d574e,
                bandMid: 0x41706c,
                bandHigh: 0x856537
            )
        }
    }
}

struct BrandPalette {
    var windowBackground: Color
    var contentBackground: Color
    var raisedBackground: Color
    var foreground: Color
    var secondary: Color
    var accent: Color
    var onAccent: Color
    var title: Color
    var spectrumBar: Color
    var spectrumPeak: Color
    var spectrumGrid: Color
    var levelLow: Color
    var levelMid: Color
    var levelHigh: Color
    var bandLow: Color
    var bandMid: Color
    var bandHigh: Color
    var blockSpectrum: Bool

    static func adaptive(colorScheme: ColorScheme, classic: Bool) -> BrandPalette {
        let dark = colorScheme == .dark
        let foreground: UInt32 = dark ? 0xffffff : 0x000000
        var palette = BrandPalette(
            windowBackground: Color(rgb: dark ? 0x1b1b1b : 0xd6d6d6),
            contentBackground: Color(rgb: dark ? 0x2a2a2a : 0xf2f2f2),
            raisedBackground: Color(rgb: dark ? 0x383838 : 0xffffff),
            foreground: Color(rgb: foreground),
            secondary: Color(rgb: dark ? 0xaaaaaa : 0x5f5f5f),
            accent: Color(rgb: classic ? 0x00aaaa : foreground),
            onAccent: Color(rgb: classic || dark ? 0x000000 : 0xffffff),
            title: Color(rgb: classic && dark ? 0xffff55 : foreground),
            spectrumBar: Color(rgb: classic ? 0x55ff55 : 0x808080),
            spectrumPeak: Color(rgb: dark ? 0xffffff : 0x000000),
            spectrumGrid: Color(rgb: dark ? 0x555555 : 0x5f5f5f),
            levelLow: Color(rgb: 0x00aa00),
            levelMid: Color(rgb: dark ? 0xffff00 : 0x9a8a3a),
            levelHigh: Color(rgb: dark ? 0xff0000 : 0xa04038),
            bandLow: Color(rgb: classic ? 0x0000ff : 0x808080),
            bandMid: Color(rgb: classic ? 0x55ff55 : 0x808080),
            bandHigh: Color(rgb: classic ? 0x55ff55 : 0x808080),
            blockSpectrum: false
        )
        if !classic {
            palette.bandLow = palette.spectrumBar
            palette.bandMid = palette.spectrumBar
            palette.bandHigh = palette.spectrumBar
        }
        return palette
    }

    static func fixed(
        background: UInt32,
        foreground: UInt32,
        border: UInt32,
        onAccent: UInt32 = 0x000000,
        dim: UInt32,
        title: UInt32? = nil,
        bar: UInt32,
        peak: UInt32,
        grid: UInt32,
        levelLow: UInt32,
        levelMid: UInt32,
        levelHigh: UInt32,
        bandLow: UInt32? = nil,
        bandMid: UInt32? = nil,
        bandHigh: UInt32? = nil,
        blockSpectrum: Bool = false
    ) -> BrandPalette {
        BrandPalette(
            windowBackground: Color(rgb: background),
            contentBackground: Color(rgb: background),
            raisedBackground: Color(rgb: background),
            foreground: Color(rgb: foreground),
            secondary: Color(rgb: dim),
            accent: Color(rgb: border),
            onAccent: Color(rgb: onAccent),
            title: Color(rgb: title ?? foreground),
            spectrumBar: Color(rgb: bar),
            spectrumPeak: Color(rgb: peak),
            spectrumGrid: Color(rgb: grid),
            levelLow: Color(rgb: levelLow),
            levelMid: Color(rgb: levelMid),
            levelHigh: Color(rgb: levelHigh),
            bandLow: Color(rgb: bandLow ?? bar),
            bandMid: Color(rgb: bandMid ?? bar),
            bandHigh: Color(rgb: bandHigh ?? bar),
            blockSpectrum: blockSpectrum
        )
    }
}

private struct BrandPaletteKey: EnvironmentKey {
    static let defaultValue = BrandTheme.terminal.palette(for: .dark)
}

extension EnvironmentValues {
    var brandPalette: BrandPalette {
        get { self[BrandPaletteKey.self] }
        set { self[BrandPaletteKey.self] = newValue }
    }
}

enum SpectrumCharacterStyle: String, CaseIterable, Identifiable {
    case matrix
    case blocks
    case ascii
    case hanzi

    var id: String { rawValue }

    var name: String {
        switch self {
        case .matrix: "Matrix"
        case .blocks: "Blocks"
        case .ascii: "ASCII"
        case .hanzi: "汉字"
        }
    }

    var sample: String { self == .hanzi ? "音" : "M" }

    var pool: [String] {
        switch self {
        case .matrix:
            [
                "1", "l", "i", "I", "|", "'", ":", ".", "·", "•", "◦", ";", ",", "`", "´", "j",
                "J", "~", "/", "\\", "⁄", "-", "–", "—", "=", "│", "┆", "┊", "¦", "∣", "!", "?",
                "+", "×", "∗", "˖", "˗"
            ]
        case .blocks:
            ["█", "▓", "▒", "░", "▄", "■", "●"]
        case .ascii:
            ["#", "*", "=", "+", "x", "%", "@"]
        case .hanzi:
            [
                "音", "声", "波", "频", "人", "生", "得", "意", "须", "尽", "欢", "莫", "使", "金",
                "樽", "空", "对", "月", "天", "生", "我", "材", "必", "有", "用", "千", "金", "散",
                "还", "复", "来"
            ]
        }
    }
}

func nextSpectrumRandom(_ state: inout UInt64) -> UInt64 {
    state = state &+ 0x9e3779b97f4a7c15
    var value = state
    value = (value ^ (value >> 30)) &* 0xbf58476d1ce4e5b9
    value = (value ^ (value >> 27)) &* 0x94d049bb133111eb
    return value ^ (value >> 31)
}
