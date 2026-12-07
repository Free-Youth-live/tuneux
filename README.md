# tuneux™

# **不羁的青春**® **FreeYouth**®

> 一个音乐播放器系列，含三个产品：TUI 的 tuneux（基础版）与 tuneux-fx（插件版），以及 GUI 的 tuneux-max。
> 用 Rust 编写，跨平台。

## 特性

- 支持 MP3 / FLAC / WAV / OGG / M4A / AAC / ALAC / Opus / WavPack 等格式（核心格式全部纯 Rust 解码，无需系统编解码器）
- **FFmpeg 扩展格式**（正式发行包随附 FFmpeg 组件；自行制作的精简包可检测系统安装）：APE / WMA / FLV / TAK / AC3 / DTS / DSD（DSF/DFF）等格式自动解码；无组件则跳过
- **无缝播放**：同格式曲目间无间隙衔接（Gapless，下一曲预载）
- **设备热切换**：播放中拔插耳机 / 切换输出设备自动重连，无需重启程序
- **系统媒体键**：Linux 经 MPRIS（桌面媒体键自动路由）；Windows 用低层键盘钩子捕获媒体键——终端在后台也能控制；macOS 因需 app bundle 暂不支持；可用 `media_keys_enabled = false` 关闭
- **ReplayGain 响度归一**：按 −14 LUFS 目标统一各专辑音量（**默认关闭**；fx 可在「音效 › ReplayGain 响度归一」开关，max 同名菜单在「音效」栏；也可在配置文件设 `replay_gain = true`——基础版为 `tuneux.toml`、fx 为 `tuneux-fx.toml`、max 为 `tuneux-max.toml`——开启后下次播放生效）
- **自定义键位**：`tuneux.toml` 的 `keymap` 可重映射播放控制键
- **配色主题（tuneux 基础版）**：8 套内置配色——`terminal` 终端原生（默认）/ `phosphor` 磷光绿 / `classic` 经典青 / `deepblue` 深蓝 / `navy` 藏青 / `blackwhite` 黑白 / `graywhite` 灰白 / `dimcolor` 暗彩；`t` 键运行中循环切换，即时生效并写回配置（退出 / 定时保存持久化），未知配置值回落终端原生
- **插件化（tuneux-fx）**：WASM 插件系统——均衡器 / 压缩器 DSP 插件（e 键均衡器面板、动态多槽位叠加）与皮肤插件（界面配色只来自皮肤：随包「磷光绿」「经典青」「深蓝」「终端原生」「黑白」「灰白」「暗彩」7 款第一方皮肤，均官方验签；默认使用「终端原生」，缺件时回落内置「藏青」，可在设置中改选）。插件开发见仓库根《插件开发指南.txt》，host ABI v1（含 v2 增补）
- **菜单栏与命令模式（tuneux-fx）**：数字 1-8 菜单栏；`:` 命令模式（m3u、书签、歌词偏移等）
- **图形界面（tuneux-max）**：0.6.2 重制的 egui 图形界面，布局对齐 tuneux-fx——菜单栏、顶部三栏条（曲目 / 三桶频段 / 电平）、浏览器 / 封面 + 播放列表 + 歌词、频谱面板；音频内核与 tuneux / tuneux-fx 完全同源（无损解码、Gapless 无缝切曲、断点续播、CUE 分轨、ReplayGain、介质风格 DSP）；默认使用「终端原生」皮肤，皮肤清单与 fx 一致（7 款第一方签名皮肤 + 内置藏青），支持单色 / 反射屏封面、实心频谱、均衡器 / 压缩器 / 可视化插件、命令模式、自定义键位、系统媒体键、递归搜索与播放列表过滤；浏览器支持鼠标和键盘选择及返回上一级。0.7.0 起恢复 max 应用包；0.6.2 为仅源码的历史例外
- **CUE 分轨**：整轨 + 同名 `.cue` 自动分轨播放
- **M3U / M3U8 播放列表**：三端均可导入；双击替换、`a` 追加并按轨去重，支持相对路径与 CUE 展开。fx 可通过菜单或命令导出，max 可用 `save-m3u` 导出，基础版可用 `Ctrl+S` 导出、`Ctrl+O` 载入
- **歌词**：优先同目录 `.lrc`，无则读取歌曲内嵌歌词标签
- 直接运行 `tuneux` 进入交互式 TUI，无子命令
- TUI 内置文件浏览器：显示全部普通文件，不再按扩展名过滤；浏览目录、播放文件、加入播放列表；`/` 递归搜索子目录，实际能否播放由解码结果决定
- 播放控制：单曲循环、列表循环、随机、音量、5 秒快进快退、断点续播
- 播放列表：加入目录后按"专辑-曲序"自动排序展示与播放
- 专辑封面：`c` 键三态（关 → 单封面 → 封面网格 → 关），封面网格按专辑分组浏览
- 元数据：标题、艺术家、专辑、曲序、编码格式、码率、采样率、位深
- 实时频谱可视化（`v` 键四态：关 → 半屏 → 全屏 Matrix 频谱 → 示波器；fx 为六态，再加插件面板与指针表）
- 电平表：顶部条右侧实时显示左右声道电平
- **介质风格（播放介质 DSP）**：`m` 键在 无 → 4 档磁带 → 4 档黑胶 间循环，**只修饰听感、不占界面**（默认关闭，界面照常切换）——磁带从新到旧（底噪 / 磁饱和 / 抖晃 / 掉粉 + 周期带盘老化），黑胶从新到旧（底噪 / 唱针噼啪 / 槽纹磨损 + 周期偏心 wow）
- `?` 键"关于"弹窗：版本号、简介、开源声明、版权
- Windows / Linux / macOS 功能一致（macOS 暂缺系统媒体键），配置可便携

## 支持的音频格式

tuneux 的解码采用「纯 Rust 为主 + FFmpeg 进程外补位」的双层架构：MP3 / FLAC / WAV / OGG / M4A / AAC / ALAC / Opus / WavPack 等核心格式由纯 Rust 解码（自研 WAV / FLAC / WavPack / CD-DA 后端 + [symphonia](https://github.com/pdeljanov/Symphonia) + Opus）进程内解码，**无需任何系统编解码器**；APE / WMA / DSD 等格式由随包的 FFmpeg 组件进程外解码（自行制作的精简包可检测系统 ffmpeg，缺失自动跳过）。核心格式如下：

| 格式        | 扩展名            | 编码类型                   | 码率范围                   | 采样率                                                    | 位深                     | 是否无损 |
| --------- | -------------- | ---------------------- | ---------------------- | ------------------------------------------------------ | ---------------------- | ---- |
| MP3       | `.mp3`         | MPEG-1/2/2.5 Layer III | 8 – 320 kbps（CBR/VBR）  | 8 / 11.025 / 12 / 16 / 22.05 / 24 / 32 / 44.1 / 48 kHz | 16-bit（解码输出）           | 否    |
| FLAC      | `.flac`        | FLAC                   | 800 – 1500 kbps（取决于内容） | 最高 655 kHz，常见 44.1 / 48 / 96 / 192 / 384 kHz           | 4 – 32 bit，常见 16 / 24  | 是    |
| WAV       | `.wav`         | PCM                    | 取决于采样率×位深×声道           | 任意（常见 8 – 384 kHz）                                     | 8 / 16 / 24 / 32 bit   | 是    |
| OGG       | `.ogg`         | Vorbis                 | 45 – 500 kbps（VBR）     | 8 – 192 kHz，常见 44.1 / 48 kHz                           | 16 / 24 / 32 bit（解码输出） | 否    |
| M4A / AAC | `.m4a` `.aac`  | AAC-LC                 | 8 – 576 kbps           | 8 – 96 kHz                                             | 16 / 24 / 32 bit（解码输出） | 否    |
| ALAC      | `.m4a` `.alac` | Apple Lossless         | 取决于内容                  | 8 – 384 kHz                                            | 16 / 24 bit            | 是    |
| Opus      | `.opus`        | Opus（Ogg 容器）           | 6 – 510 kbps（可变）       | 8 / 12 / 16 / 24 / 48 kHz（输入任意）                        | 16-bit（解码输出）           | 否    |
| WavPack   | `.wv`          | WavPack（无损，含浮点）        | 取决于内容                  | 任意                                                     | 16 / 24 / 32 bit + 浮点  | 是    |

说明：

- **码率**：有损格式（MP3/OGG/AAC）的码率由编码决定，播放器按原始码率解码；无损格式（FLAC/WAV/ALAC）码率 = 采样率 × 位深 × 声道数，随内容变化。
- **位深**：有损格式在文件中无固定"位深"概念，此处为解码后 PCM 输出的位深，统一以 32-bit 浮点送入音频设备，由设备完成数模转换。
- **采样率/位深不匹配**：当文件采样率与音频输出设备不一致时，tuneux 自动使用高质量重采样（rubato）避免变调变速。
- **无缝播放（Gapless）**：同采样率曲目间预载下一曲、无间隙衔接；采样率变化时自动降级（短间隙）。
- **CUE 分轨**：`.cue` 支持 UTF-8 / UTF-16 / GB18030 编码；分轨曲目快进快退限制在本曲区间内；支持 cue+bin 光盘镜像（cue 里 FILE 指向 `.bin` 时经自研 CDDA 后端解码）；数据轨（非 AUDIO 轨）自动跳过。
- **DSD（经 FFmpeg 组件）**：DSF / DFF（SACD 使用的 1-bit Delta-Sigma 调制格式）经 FFmpeg 进程外组件解码（自动完成 DSD→PCM 转换后以浮点送入音频设备）；组件缺席时提示（见「关于 FFmpeg」）。DSD 原生位流不直通输出，统一转为 PCM 播放。

### 单个文件大小限制

- **流式为主，WavPack 例外**：多数后端逐包或逐块解码，FFmpeg 通过进程管道输出，内存中只保留有限播放缓冲。自研 WavPack 后端会读入整个文件并预解码，因此其可用大小还受解码预算和可用内存限制；其他文件也没有脱离文件系统与运行环境的无限大小承诺。
- **WAV 格式**：受 RIFF 容器规范约束，标准 WAV 单文件上限约 **4 GB**（RF64 扩展格式可更大）。
- **FLAC / ALAC / MP3 / OGG / AAC**：格式本身无 4 GB 限制，实际可播放数 GB 乃至更大的高清无损文件。
- **64 位系统**下实测可正常播放数 GB 的 24-bit/192 kHz 无损文件；32 位进程受地址空间限制，建议单文件不超过约 2 GB。

## 关于 FFmpeg（扩展格式解码组件）

**核心格式不需要它**：MP3 / FLAC / WAV / OGG / M4A / AAC / ALAC / Opus / WavPack 全部由纯 Rust 解码库进程内解码，tuneux 自带、零依赖，不装任何东西都能播。

**FFmpeg 支持格式**：APE / WMA / FLV / TAK / AC3 / DTS / DSD（DSF/DFF）等较少见的格式，tuneux 检测到 FFmpeg 组件（随包附带或系统已安装的 `ffmpeg` 命令）就自动调用它解码；没有则跳过（打开这类文件时会提示），**不需要任何配置**。

### tuneux 如何合规使用 FFmpeg

tuneux 在**符合 FFmpeg 开源协议**的前提下使用 FFmpeg：

- **进程外独立组件**：tuneux 不链接 FFmpeg 的任何库，而是以独立子进程
  调用 `ffmpeg` 命令行（经管道读写 PCM 数据），不构成衍生作品意义上的
  链接；tuneux 本体保持纯木兰宽松许可证 v2；
- **许可形态**：随包附带的 FFmpeg 为官方源码的**未修改 LGPL 构建**
  （LGPL-2.1-or-later；不启用 GPL / nonfree 部件）；
- **义务随包履行**：许可文本、版本与哈希登记、源码指引均随包
  （见包内 `ffmpeg/` 目录与 THIRD-PARTY-LICENSES.txt）；
- **两种获取途径**：六个平台的正式发行包均随附组件；自行制作的精简包
  或自行构建版本可检测系统已安装的 `ffmpeg` 自动调用——找不到就跳过
  （打开这类文件时会提示），**不需要任何配置**。

### 系统自装 FFmpeg（精简包 / 自行构建适用）

| 系统                   | 安装命令 / 方法                                                                                        | 验证                       |
| -------------------- | ------------------------------------------------------------------------------------------------ | ------------------------ |
| Windows              | `winget install ffmpeg`，或到 [ffmpeg.org](https://ffmpeg.org/download.html) 下载解压后把 `bin` 目录加入 PATH | 新开终端执行 `ffmpeg -version` |
| macOS                | `brew install ffmpeg`                                                                            | 终端执行 `ffmpeg -version`   |
| Linux（Debian/Ubuntu） | `sudo apt install ffmpeg`                                                                        | 终端执行 `ffmpeg -version`   |
| Linux（Fedora）        | `sudo dnf install ffmpeg`                                                                        | 终端执行 `ffmpeg -version`   |
| Linux（Arch）          | `sudo pacman -S ffmpeg`                                                                          | 终端执行 `ffmpeg -version`   |

安装完成后**无需任何配置**：tuneux 每次打开扩展格式文件时自动探测 `ffmpeg`，找到即用。

### 注意事项

- **只播扩展格式才需要 FFmpeg**；没有它也不影响核心格式的播放、Gapless、CUE 等全部功能。
- **系统自装请从官方渠道**（系统包管理器 / ffmpeg.org / Homebrew），不要下载来路不明的"绿色版"，以免捆绑恶意软件。
- **PATH 生效问题**：Windows 安装后如仍提示"ffmpeg 未安装或不在 PATH 中"，需**重开终端**，或手动把 ffmpeg 的 `bin` 目录加入系统 PATH；macOS 用 Homebrew 时请确认 `/opt/homebrew/bin`（Apple Silicon）或 `/usr/local/bin`（Intel）在 PATH 中。
- **解码质量**：无论经哪条途径，tuneux 统一把解码结果以浮点 PCM 送入音频设备，不引入额外质量损失。

## 快捷键

> 下表为 tuneux / tuneux-fx（TUI）的键位；tuneux-max 的键位见其随包《使用手册-tuneux-max.txt》。

| 按键                     | 作用                                      |
| ---------------------- | --------------------------------------- |
| `↑` / `↓`（或 `k` / `j`） | 浏览列表（文件浏览器或播放列表，取决于当前焦点）                |
| `Home` / `End`         | 列表跳到顶部 / 底部                             |
| `Enter`                | 文件浏览器：进入目录 / 播放文件；播放列表：播放选中曲            |
| `Backspace`            | 文件浏览器：返回上级目录；播放列表：回到浏览器                 |
| `a`                    | 加入播放列表（文件或整个目录，目录内容按专辑-曲序排序）            |
| `d`                    | 删除选中的曲目                                 |
| `x`                    | 清空播放列表（按两次确认）                           |
| `b`                    | 显示 / 隐藏左侧文件浏览器                          |
| `c`                    | 切换封面（关 → 单封面 → 封面网格 → 关，占用文件浏览器位置）      |
| `/`                    | 搜索：浏览器递归搜索子目录；播放列表按曲名/歌手/专辑/路径；`Esc` 退出 |
| `Tab`                  | 切换面板焦点（文件浏览器 ↔ 播放列表）                    |
| `空格`                   | 播放 / 暂停                                 |
| `←` / `→`              | 快退 / 快进 5 秒                             |
| `+` / `-`              | 音量增减                                    |
| `n` / `p`              | 下一曲 / 上一曲                               |
| `r`                    | 切换循环模式（关 → 单曲 → 列表）                     |
| `s`                    | 切换随机播放                                  |
| `g`                    | 切换播放列表视图（平铺 ↔ 按专辑分组，分组可折叠/展开）           |
| `v`                    | 切换频谱（关 → 半屏 → 全屏 → 示波器）                 |
| `m`                    | 切换介质风格（无 → 4 磁带 → 4 黑胶，只修饰声音，界面不变）      |
| `t`                    | 切换配色主题（终端原生 → 磷光绿 → 经典青 → 深蓝 → 藏青 → 黑白 → 灰白 → 暗彩；仅 tuneux 基础版，fx 换肤走「设置 › 皮肤配色」） |
| `l`                    | 显示/隐藏歌词（播放列表右侧面板，同目录同名 .lrc 自动加载）       |
| `?`                    | 显示"关于"（版本号、简介、开源声明、版权），任意键关闭            |
| `q`                    | 退出（自动保存配置）                              |
| `Ctrl+C`               | 退出                                      |

## 配置

正常退出时自动保存音量、循环、随机、列宽、上次浏览目录、每首曲目的播放进度（断点续播）等设置，下次启动自动恢复。

- **介质风格（playback_medium）**：`m` 键切换的介质风格（只修饰声音）会写入 `tuneux.toml` 的 `playback_medium`，下次启动自动恢复。默认 `none`（无修饰）；旧配置短名 `tape` / `vinyl` 兼容解析为对应中档。tuneux-fx 另有「介质」菜单可逐档选择。

- **自定义键位（keymap）**：在 `tuneux.toml` 中可重映射播放控制键。动作名：`toggle_play`（播放/暂停）、`next`（下一曲）、`prev`（上一曲）、`volume_up`（音量+）、`volume_down`（音量−）、`cycle_repeat`（循环模式）、`toggle_shuffle`（随机）、`cycle_medium`（介质）、`cycle_visual`（频谱）、`cycle_theme`（配色主题）、`toggle_group_view`（分组视图）、`toggle_lyrics`（歌词）、`cycle_cover`（封面）、`toggle_browser`（浏览器）。键描述语法：`[shift+][ctrl+][alt+]<键名>`，键名为单字符或 `space` / `tab` / `enter` / `esc` / `backspace` / `up` / `down` / `left` / `right` / `home` / `end`。示例：

  ```toml
  [keymap]
  toggle_play = "ctrl+p"
  next = "ctrl+n"
  prev = "ctrl+b"
  volume_up = "shift+="
  ```

  非法键描述会被忽略并回退默认键，不会导致启动失败。

- **默认**：配置存放在 `tuneux`（或 `tuneux.exe`）**同目录的 `tuneux.toml`**，适合 U 盘随身带——单文件就是一个完整的播放器（Windows / macOS）。

  > 注：Linux 的 U 盘默认以 `noexec` 挂载、无法直接运行程序，需先复制到本地磁盘再运行，此时配置自动保存到本地或系统目录。

- **回退**：如果 exe 同目录不可写（只读 U 盘、装到系统位置 `/usr/local/bin` 等），配置自动改存到系统目录：

  - Windows：`%APPDATA%\tuneux\tuneux.toml`
  - macOS：`~/Library/Application Support/tuneux/tuneux.toml`
  - Linux：`~/.config/tuneux/tuneux.toml`

- **播放状态单独存放**：播放列表、断点续播位置与 ReplayGain 缓存存于同目录的 `tuneux-playlist.toml`（与 `tuneux-fx-playlist.toml` / `tuneux-max-playlist.toml` 命名一致）。旧版 `playlist.toml` 不再读取；若需沿用，请在首次启动前手工改名为 `tuneux-playlist.toml`。

## 系统要求

| 平台      | 最低系统版本                      | CPU 架构                              | 系统依赖                                                                          |
| ------- | --------------------------- | ----------------------------------- | ----------------------------------------------------------------------------- |
| Windows | Windows 10                  | x86_64、aarch64                      | 无                                                                             |
| macOS   | macOS 10.13（High Sierra）及以上 | x86_64（Intel）、aarch64（M 系列）         | 无                                                                             |
| Linux   | 主流发行版（内核自带 ALSA 即可）         | x86_64、aarch64（另支持 armv7、riscv64 等） | libasound2（多数发行版预装）；随包 ffmpeg（播放 APE/WMA 等扩展格式）；桌面环境（媒体键经 MPRIS，GNOME/KDE 均可） |

> 上表为 tuneux / tuneux-fx（TUI 双产品）的平台面。0.7.0 起恢复 tuneux-max
> 应用包，平台为 macOS 双架构、Windows x86_64 与 Linux x86_64；0.6.2 是仅提供
> max 源码的历史例外。也可自行构建：`cargo build --release -p tuneux-max`
> （GUI 依赖见「构建」节）。

最低 Rust 工具链版本：**1.88+**（ratatui 0.30 要求）

## 构建

本仓是 Cargo workspace，含三个可执行产品：`tuneux`（TUI 基础版）、`tuneux-fx`（TUI 插件版）、`tuneux-max`（GUI 版）。

```bash
# 调试构建（默认构建全部三个产品）
cargo build

# 发布构建（启用 LTO、去除符号，体积更小）
cargo build --release

# 只构建 TUI 双产品（Linux 上未装 GUI 开发库时用这个）
cargo build --release -p tuneux -p tuneux-fx

# 运行 TUI
cargo run --release -p tuneux
```

编译产物位于 `target/release/`：`tuneux` / `tuneux-fx` / `tuneux-max`（Windows 下为对应的 `.exe`），可单独复制到任意目录运行。

### 构建 tuneux-max（GUI 版）

```bash
# 只构建 max
cargo build --release -p tuneux-max

# 构建并直接运行
cargo run --release -p tuneux-max
```

编译产物为 `target/release/tuneux-max`（Windows 下 `tuneux-max.exe`）。0.7.0 起提供 max 六平台预编译应用包，具体形态与首次运行说明见「下载与首次运行」节。

> **Linux 上 max 的构建与运行**：0.7.0 起提供 Linux x86_64 / ARM64 应用包；
> 自行构建使用上面的 `cargo build --release -p tuneux-max`。运行需要发行版的
> X11 / Wayland、GL 与 ALSA 运行库；自行构建还需对应开发库，具体包名视发行版而定。
> TUI 的音频后端依赖为 libasound2。Wayland 与 X11 环境下均可运行。

### 构建标准发行包

三款产品共用 `tools/package-release.py`。默认读取当前产品的 `Cargo.toml` 版本号，
按宿主系统选择 tar.gz 或 zip，并把产物写入 `dist/`。需要 Python 3.11+；
Linux/macOS 通常使用 `python3`，Windows 可使用 `python` 或 `py -3`。

先准备完整 FFmpeg 组件（默认查找仓外同级目录 `../ffmpeg/build/ffmpeg`），
然后执行：

```bash
# 分别构建并打包（默认平台与版本自动识别）
python3 tools/package-release.py --product tuneux
python3 tools/package-release.py --product tuneux-fx
python3 tools/package-release.py --product tuneux-max

# 已有 release 二进制或自定义组件位置时
python3 tools/package-release.py \
  --product tuneux-max \
  --no-build \
  --binary target/release/tuneux-max \
  --ffmpeg /path/to/ffmpeg
```

标准包包含程序、对应手册、`LICENSE`、第三方许可、语言表，以及对应产品
应随附的插件和字体许可；FFmpeg 的 `bin/`、`licenses/` 与 `VERSIONS.txt`
也是强制项，缺件即失败。自行制作 `linux-arm64` / `windows-arm64` 双 TUI
精简包时可显式加 `--allow-missing-ffmpeg`，但正式 CI 发布不使用此例外。
CI 与本地均调用此入口，产物命名与包内容使用同一规则。

> Linux 上自行构建运行 max 仍需 X11 / Wayland 与 GL 开发库；TUI 只需
> libasound2。打包不会消除这些构建依赖。

## 下载与首次运行

0.7.0 的正式发行面为三产品 × 三系统 × 双架构，共 **18 个压缩包**，均附 FFmpeg。
Linux 两架构的三产品程序及随包 FFmpeg 均以 **glibc 2.17** 为兼容基线。

| 系统      | CPU 架构              | 文件（以 v0.7.0 为例）                    |
| ------- | ------------------- | ---------------------------------- |
| Windows | x86_64（多数 PC）       | `tuneux-0.7.0-windows-x86_64.zip`  |
| Windows | arm64               | `tuneux-0.7.0-windows-arm64.zip`   |
| macOS   | Apple Silicon（M 系列） | `tuneux-0.7.0-macos-arm64.tar.gz`  |
| macOS   | Intel               | `tuneux-0.7.0-macos-x86_64.tar.gz` |
| Linux   | x86_64              | `tuneux-0.7.0-linux-x86_64.tar.gz` |
| Linux   | arm64               | `tuneux-0.7.0-linux-arm64.tar.gz`  |

插件版 **tuneux-fx** 另有一套下载包（以 v0.7.0 为例），压缩包内额外含 `plugins/` 插件目录（均衡器 / 压缩器 / 可视化 ×2（能量条、频谱瀑布）/ 皮肤「磷光绿」「经典青」「深蓝」「终端原生」「黑白」「灰白」「暗彩」7 款，共 11 组签名三件套）与《插件开发指南.txt》：

| 系统      | CPU 架构              | 文件                                    |
| ------- | ------------------- | ------------------------------------- |
| Windows | x86_64（多数 PC）       | `tuneux-fx-0.7.0-windows-x86_64.zip`  |
| Windows | arm64               | `tuneux-fx-0.7.0-windows-arm64.zip`   |
| macOS   | Apple Silicon（M 系列） | `tuneux-fx-0.7.0-macos-arm64.tar.gz`  |
| macOS   | Intel               | `tuneux-fx-0.7.0-macos-x86_64.tar.gz` |
| Linux   | x86_64              | `tuneux-fx-0.7.0-linux-x86_64.tar.gz` |
| Linux   | arm64               | `tuneux-fx-0.7.0-linux-arm64.tar.gz`  |

**tuneux-max** 同样提供六个应用包：

| 系统 | CPU 架构 | 文件 |
| --- | --- | --- |
| Windows | x86_64 | `tuneux-max-0.7.0-windows-x86_64.zip` |
| Windows | arm64 | `tuneux-max-0.7.0-windows-arm64.zip` |
| macOS | Apple Silicon（M 系列） | `tuneux-max-0.7.0-macos-arm64.zip` |
| macOS | Intel | `tuneux-max-0.7.0-macos-x86_64.zip` |
| Linux | x86_64 | `tuneux-max-0.7.0-linux-x86_64.tar.gz` |
| Linux | arm64 | `tuneux-max-0.7.0-linux-arm64.tar.gz` |

0.6.2 是仅提供 max 源码的历史例外。max 的 Windows / Linux ARM64 为新增
预编译平台，个别图形驱动组合的兼容性仍需实机验证。

> 预编译二进制未做代码签名，首次运行会被系统拦截，按下面步骤放行即可。
> 若不想处理提示，用源码自行编译（`cargo build --release`）则不会有任何拦截。

### Windows 首次运行

1. 解压 zip，双击 `tuneux.exe`（tuneux-fx 为 `tuneux-fx.exe`，tuneux-max 为 `tuneux-max.exe`）
2. 出现蓝色「Windows 已保护你的电脑」→ 点「更多信息」
3. 点「仍要运行」

### macOS 首次运行（tuneux / tuneux-fx）

在「终端」里执行：

```bash
# 1. 进入下载目录（假设解压后的 tuneux 在 ~/Downloads）
cd ~/Downloads

# 2. 解压
tar xzf tuneux-0.7.0-macos-arm64.tar.gz

# 3. 清除隔离属性（关键一步）
xattr -cr tuneux

# 4. 运行
./tuneux
```

`xattr -cr` 会清除文件上所有隔离标记，之后就能正常打开了（双击或 `./tuneux` 都行）。

### macOS 首次运行（tuneux-max）

max 的交付物与 TUI 不同：归档是 `.zip`（不是 `.tar.gz`），解压后**外层还有一层版本文件夹**，
里面是 `tuneux-max.app` 与《使用手册-tuneux-max.txt》（同级）。max 未做代码签名与公证，
首次打开会被 Gatekeeper 拦截，二选一放行：

**方式一：右键打开（推荐，不用终端）**

1. 双击 `tuneux-max-0.7.0-macos-arm64.zip` 解压，进入含 `tuneux-max.app` 的那层版本文件夹
2. 右键点 `tuneux-max.app` → 选「打开」
3. 弹窗里再点「打开」；之后双击即可正常启动

**方式二：终端清除隔离属性**

```bash
cd ~/Downloads

# 1. 解压（文件名按架构替换：arm64 = Apple Silicon，x86_64 = Intel）
ditto -x -k tuneux-max-0.7.0-macos-arm64.zip .

# 2. 清除隔离属性：目标是 .app 这个 bundle，不是裸二进制
xattr -cr tuneux-max-0.7.0-macos-arm64/tuneux-max.app

# 3. 启动（双击 .app 亦可）
open tuneux-max-0.7.0-macos-arm64/tuneux-max.app
```

若仍被拦：系统设置 › 隐私与安全性 › 拉到底部点「仍要打开」。若提示「已损坏，无法打开」，
那是隔离属性所致（包本身没坏），用方式二的 `xattr -cr` 清除即可。

把 `.app` 拖进「应用程序」文件夹即为常规安装。注意配置与播放列表默认写在 `.app` 内部
（便携模式），**换位置启动会像丢了配置**——数据其实留在原处、不会自动迁移；建议固定从
一处启动，详见包内《使用手册-tuneux-max.txt》的【数据与持久化】段。

### Linux 首次运行

```bash
# TUI；ARM64 设备把文件名中的 x86_64 改为 arm64
tar xzf tuneux-0.7.0-linux-x86_64.tar.gz
chmod +x tuneux
./tuneux

# max；进入版本目录后执行用户级安装，无需 sudo
tar xzf tuneux-max-0.7.0-linux-x86_64.tar.gz
cd tuneux-max-0.7.0-linux-x86_64
./install.sh

# 也可以不安装，直接运行包内程序
./bin/tuneux-max
```

## 项目代码约定

1. 许可证：木兰宽松许可证 v2（MulanPSL-2.0），新增依赖须与其兼容
2. 安全：内核（corex / mediax）纯离线，禁止引入任何联网依赖（reqwest/http 等）
3. 代码：简洁优先，所有公开项与复杂逻辑必须写详细注释

## 隐私与安全

音频内核（tuneux-corex / tuneux-mediax）**纯离线、永不联网**。当前三个产品（tuneux / tuneux-fx / tuneux-max）均不含任何联网功能，播放 NAS 上的音乐需要操作系统把网盘映射到本地。后续版本可能提供**可选**的联网能力（如在线歌词 / 封面），默认关闭、经能力制授权、可编译期核查。**所有版本都不收集任何数据。**

## 许可

版权所有 © 2026 不羁的青春（FreeYouth）。

本项目采用 [木兰宽松许可证，第 2 版](LICENSE)（MulanPSL-2.0）开源。

### 第三方组件声明

本项目使用以下开源库，在此致谢：

| 库                 | 许可证                             | 用途                                       |
| ----------------- | ------------------------------- | ---------------------------------------- |
| cpal              | Apache-2.0                      | 跨平台音频输出                                  |
| symphonia         | MPL-2.0                         | 音频解码（MP3/OGG/M4A/AAC/ALAC）+ 标签/封面读取 + 回退 |
| opus-decoder      | MIT / Apache-2.0                | Opus 解码                                  |
| wasmi             | MIT / Apache-2.0                | WASM 插件运行时（沙箱）                           |
| ed25519-dalek     | BSD-3-Clause                    | 插件验签（Ed25519 数字签名）                       |
| ratatui           | MIT                             | 终端界面框架                                   |
| crossterm         | MIT                             | 终端后端                                     |
| rustfft           | MIT / Apache-2.0                | FFT 频谱分析                                 |
| rubato            | MIT / Apache-2.0                | 采样率重采样                                   |
| ringbuf           | MIT / Apache-2.0                | 无锁环形缓冲                                   |
| crossbeam-channel | MIT / Apache-2.0                | 多线程通道                                    |
| serde             | MIT / Apache-2.0                | 序列化                                      |
| toml              | MIT / Apache-2.0                | TOML 配置解析                                |
| dirs              | MIT / Apache-2.0                | 系统目录定位                                   |
| encoding_rs       | Apache-2.0 / MIT / BSD-3-Clause | 歌词编码识别（UTF-8 / UTF-16 / GBK）             |
| zbus              | MIT                             | Linux 系统媒体键 MPRIS D-Bus 服务               |
| rdev              | MIT                             | Windows 系统媒体键低层键盘钩子                      |
| image             | MIT / Apache-2.0                | 专辑封面解码（JPEG / PNG）                       |
| unicode-width     | MIT / Apache-2.0                | 终端字符宽度计算（对齐布局）                           |

其中 symphonia 采用 MPL-2.0（Mozilla Public License 2.0），属文件级弱 copyleft 许可——仅对 symphonia 库本身的修改需以 MPL-2.0 开源，不影响以木兰宽松许可证 v2 分发本项目整体。MPL-2.0 与木兰宽松许可证 v2 兼容。
