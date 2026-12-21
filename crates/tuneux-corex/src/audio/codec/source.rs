//! # 媒体源抽象（MediaSource）
//!
//! 把解码打开层的「字节从哪里来」统一为三种形态：文件路径、文件描述符
//! （仅 unix）、内存流。全部解码后端与元数据探测只面向本抽象取读取器，
//! 不再各自 `File::open`——路径之外的音源（移动端 SAF 描述符、已在内存
//! 的字节）由此与路径音源走完全相同的解码/探测链路。
//!
//! ## 可重复打开（核心契约）
//!
//! 解码链会多次打开同一音源（采样率探测 → 后端打开 → 元数据探测），
//! 因此 [`MediaSource::open`] 必须可多次调用，且每次从流首读取，源本身不被
//! 消费。Path 态每次重新 `File::open`；Memory 态每次克隆字节构造新游标；
//! Fd 态经 `try_clone_to_owned` 复制描述符并把共享偏移重置到流首。
//! **Fd 副本共享 open file description，不保证并发读取器偏移互不影响；调用方
//! 必须串行使用各次 open 返回的读取器。**
//!
//! ## Fd 所有权契约（零 unsafe）
//!
//! Fd 态持有 `Arc<OwnedFd>`——Rust 侧**拥有**交入的描述符。调用方
//! （移动端原生壳）须先 dup 出副本、把副本交入本抽象，原生侧保留原
//! fd：本抽象的 drop 只关闭自己持有的副本，不关闭原生侧原 fd；所有权与
//! 共享文件偏移是两套语义，seek 对共享偏移的影响见上节。RawFd → OwnedFd
//! 的转换（唯一需要 unsafe 的环节）隔离在 FFI 边界层完成，本 crate 主体保持零 unsafe。
//!
//! ## 编码判定口径
//!
//! 扩展名判定统一经 [`MediaSource::extension`]：Path 态取真实路径的
//! 扩展名（与旧 `&Path` 口径完全一致）；Fd/Memory 态取 hint 的扩展名。
//! hint 是「名义文件名」（如 `song.flac`），只供格式判定与编码名兜底，
//! 不参与任何文件系统操作。

use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use symphonia::core::io::{MediaSource as SymphoniaMediaSource, MediaSourceStream};

/// 可读取、可定位、可跨线程的字节流（解码后端对读取器的最小要求）。
///
/// blanket impl：任何 `Read + Seek + Send + Sync` 的类型（`File`、
/// `Cursor<Vec<u8>>` 等）自动满足，无需逐个实现。`Send + Sync` 与
/// symphonia 的 `MediaSource` trait 约束对齐（后端要跨线程移动）。
pub trait ReadSeek: Read + Seek + Send + Sync {}

impl<T: Read + Seek + Send + Sync> ReadSeek for T {}

/// 媒体源：路径 / 文件描述符（仅 unix）/ 内存流三态。
///
/// 可克隆：克隆只复制「源的描述」（路径、描述符编号、共享字节），
/// 不复制底层句柄——每次 [`MediaSource::open`] 才产生真实读取器。
#[derive(Clone)]
pub enum MediaSource {
    /// 文件系统路径（桌面存量形态，行为与旧 `&Path` 链路完全一致）。
    Path(PathBuf),
    /// 已打开的文件描述符（仅 unix；移动端 SAF / ContentProvider 场景）。
    ///
    /// 持有 `Arc<OwnedFd>`：Rust 侧拥有交入的描述符副本（调用方先 dup
    /// 再交入，原生侧保留原 fd）。`Arc` 共享使源可克隆而不复制描述符；
    /// 每次 open 才经 `try_clone_to_owned` 复制出独立读取器。
    #[cfg(unix)]
    Fd {
        /// Rust 侧持有的描述符副本（拥有所有权；drop 只关闭副本）。
        fd: std::sync::Arc<std::os::fd::OwnedFd>,
        /// 名义文件名（供扩展名判定，如 `song.flac`）。
        hint: String,
    },
    /// 内存字节流（整段已在内存的场景）。`Arc` 共享避免克隆源时复制字节；
    /// 每次 open 克隆一份字节构造独立游标（读互不干扰）。
    Memory {
        /// 完整音频字节（共享持有）。
        data: Arc<Vec<u8>>,
        /// 名义文件名（供扩展名判定，如 `song.flac`）。
        hint: String,
    },
}

impl std::fmt::Debug for MediaSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Path(path) => write!(formatter, "Path({path:?})"),
            #[cfg(unix)]
            Self::Fd { hint, .. } => write!(formatter, "Fd {{ hint: {hint:?} }}"),
            Self::Memory { data, hint } => write!(
                formatter,
                "Memory {{ bytes: {}, hint: {:?} }}",
                data.len(),
                hint
            ),
        }
    }
}

impl MediaSource {
    /// 从路径构造（桌面 Path API 薄封装的统一入口）。
    pub fn from_path(path: impl Into<PathBuf>) -> Self {
        Self::Path(path.into())
    }

    /// 从内存字节构造：`hint` 为名义文件名（含扩展名，供格式判定）。
    pub fn from_memory(data: impl Into<Arc<Vec<u8>>>, hint: impl Into<String>) -> Self {
        Self::Memory {
            data: data.into(),
            hint: hint.into(),
        }
    }

    /// 从已打开的文件描述符构造（仅 unix）。
    ///
    /// 所有权契约：交入的 `OwnedFd` 归本抽象所有（drop 时关闭）。
    /// 调用方须先 dup 出副本再交入、自己保留原 fd——「不夺原 fd
    /// 所有权」由交入前的 dup 保证；RawFd → OwnedFd 的 unsafe 转换
    /// 隔离在 FFI 边界层，本 crate 内一律走 safe 路径（如
    /// `OwnedFd::from(file)`）。`hint` 为名义文件名（含扩展名）。
    #[cfg(unix)]
    pub fn from_fd(fd: std::os::fd::OwnedFd, hint: impl Into<String>) -> Self {
        Self::Fd {
            fd: Arc::new(fd),
            hint: hint.into(),
        }
    }

    /// 名义文件名：Path 态取真实文件名；Fd/Memory 态取 hint。
    /// 只供展示与格式判定兜底，不参与文件系统操作。
    pub fn hint(&self) -> &str {
        match self {
            Self::Path(p) => p.file_name().and_then(|n| n.to_str()).unwrap_or(""),
            #[cfg(unix)]
            Self::Fd { hint, .. } => hint,
            Self::Memory { hint, .. } => hint,
        }
    }

    /// 名义路径：编码名兜底（扩展名大写化）与扩展名判定的统一口径。
    ///
    /// Path 态即原路径——扩展名取值与旧 `&Path` 链路逐字节一致
    ///（含非 UTF-8 文件名等边缘形态）；Fd/Memory 态以 hint 构造。
    pub fn name_path(&self) -> &Path {
        match self {
            Self::Path(p) => p.as_path(),
            #[cfg(unix)]
            Self::Fd { hint, .. } => Path::new(hint),
            Self::Memory { hint, .. } => Path::new(hint),
        }
    }

    /// 扩展名（小写原样，不含点）：各后端谓词与 symphonia Hint 的判定依据。
    pub fn extension(&self) -> Option<&str> {
        self.name_path().extension().and_then(|e| e.to_str())
    }

    /// 打开一个从流首读取的新读取器（可多次调用，见模块文档）。
    ///
    /// 每次调用返回新读取器：Path 重新打开文件；Memory 克隆字节构造
    /// 新游标；Fd 复制描述符并重置共享偏移到流首，读取器必须串行使用。
    pub fn open(&self) -> io::Result<Box<dyn ReadSeek>> {
        match self {
            Self::Path(p) => Ok(Box::new(std::fs::File::open(p)?)),
            #[cfg(unix)]
            Self::Fd { fd, .. } => {
                use std::os::fd::AsFd;
                // try_clone_to_owned 以 fcntl(F_DUPFD_CLOEXEC) 复制描述符
                //（全 safe，无需 libc/unsafe）：副本独立拥有、drop 只关闭
                // 副本，不触碰交入的 fd，更不触碰原生侧保留的原 fd。
                let mut file = std::fs::File::from(fd.as_fd().try_clone_to_owned()?);
                // 复制出的描述符与交入的 fd 共享 open file description
                //（含文件偏移）。解码链多次打开同一源（探测 → 打开 →
                // 元数据）都假设「从头的新流」，故把偏移重置到流首；
                // 副作用：交入 fd 的偏移随之归零（所有权不受影响）。
                // 失败（如管道类不可 seek 源）按 IO 错误上抛，file 随即
                // drop 关闭副本，不泄漏。
                file.seek(SeekFrom::Start(0))?;
                Ok(Box::new(file))
            }
            Self::Memory { data, .. } => {
                // 克隆字节构造独立游标：多次 open 的读位置互不干扰，
                // 这是「可重复打开」契约在内存态的实现。
                Ok(Box::new(io::Cursor::new(data.as_ref().clone())))
            }
        }
    }

    /// 打开或复制一个由调用方独占拥有的文件描述符，并把偏移归零。
    /// Path 会打开新文件，Fd 只复制自身持有的描述符；Memory 无描述符可取。
    #[cfg(unix)]
    pub fn open_owned_fd(&self) -> io::Result<std::os::fd::OwnedFd> {
        match self {
            Self::Path(path) => Ok(std::fs::File::open(path)?.into()),
            Self::Fd { fd, .. } => {
                use std::os::fd::AsFd;
                let mut file = std::fs::File::from(fd.as_fd().try_clone_to_owned()?);
                file.seek(SeekFrom::Start(0))?;
                Ok(file.into())
            }
            Self::Memory { .. } => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "内存音源没有文件描述符",
            )),
        }
    }

    /// 字节总长（打开新读取器 seek 到流尾求得）。
    /// 供需要文件尺寸的后端（CD-DA 扇区探测 / WavPack 预算防线）使用，
    /// 三态统一口径，不再依赖 `std::fs::metadata`。
    pub fn byte_len(&self) -> io::Result<u64> {
        let mut reader = self.open()?;
        reader.seek(SeekFrom::End(0))
    }

    /// 打开为 symphonia 媒体流（`ReadSeek` → symphonia `MediaSource` 桥接）。
    ///
    /// symphonia 0.6 的 `MediaSource` 要求 `Read + Seek + Send + Sync`
    /// 且额外提供 `is_seekable` / `byte_len` 两方法；这里用适配器补齐：
    /// 字节长在构造期 seek 到流尾求得（常规文件与 `File` 的 metadata
    /// 口径等值），随后归位到流首，不影响后续探测读取。
    /// 返回流为 `'static`：读取器由源新建并移交所有权，不借用源本身。
    pub(crate) fn open_stream(&self) -> io::Result<MediaSourceStream<'static>> {
        let mut inner = self.open()?;
        let len = inner.seek(SeekFrom::End(0)).ok();
        if len.is_some() {
            inner.seek(SeekFrom::Start(0))?;
        }
        Ok(MediaSourceStream::new(
            Box::new(SymphoniaReadSeek { inner, len }),
            Default::default(),
        ))
    }
}

/// symphonia 桥接适配器：把 `Box<dyn ReadSeek>` 包装为 symphonia 的
/// `MediaSource`（补 `is_seekable` / `byte_len` 两方法）。
struct SymphoniaReadSeek {
    /// 底层读取器（本适配器独占）。
    inner: Box<dyn ReadSeek>,
    /// 构造期求得的字节总长（seek 失败为 None，语义同 symphonia 对
    /// 不可测长源的口径）。
    len: Option<u64>,
}

impl Read for SymphoniaReadSeek {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Seek for SymphoniaReadSeek {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

impl SymphoniaMediaSource for SymphoniaReadSeek {
    fn is_seekable(&self) -> bool {
        // ReadSeek 契约即「可定位流」：三态源（文件/描述符/内存游标）
        // 都支持 seek，与 symphonia 对常规 File 的判定口径一致。
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.len
    }
}

#[cfg(test)]
mod tests {
    //! MediaSource 三态契约单测：可重复打开、hint/扩展名口径、
    //! Fd dup 不夺所有权（unix）。解码一致性对拍见各后端测试模块。
    use super::*;
    use std::io::Write;

    /// 最小 WAV 字节（1 声道 8kHz 16bit，4 帧已知样本），供读取对拍。
    fn wav_bytes() -> Vec<u8> {
        let data: Vec<u8> = [1i16, -2, 3, -4]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36u32 + data.len() as u32).to_le_bytes());
        v.extend_from_slice(b"WAVE");
        v.extend_from_slice(b"fmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // PCM
        v.extend_from_slice(&1u16.to_le_bytes()); // 单声道
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&16000u32.to_le_bytes()); // byte_rate
        v.extend_from_slice(&2u16.to_le_bytes()); // block_align
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(data.len() as u32).to_le_bytes());
        v.extend_from_slice(&data);
        v
    }

    /// 写临时文件（进程号 + 序号防并发冲突）。
    fn write_temp(bytes: &[u8], name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("tuneux-source-test-{}-{name}", std::process::id()));
        let mut f = std::fs::File::create(&path).expect("应能创建临时文件");
        f.write_all(bytes).expect("应能写入临时文件");
        path
    }

    /// 读尽读取器全部字节。
    fn read_all(reader: &mut dyn ReadSeek) -> Vec<u8> {
        let mut out = Vec::new();
        reader.read_to_end(&mut out).expect("应能读尽");
        out
    }

    /// hint 口径：Path 取真实文件名；Memory/Fd 取 hint 原样。
    #[test]
    fn hint_returns_nominal_name() {
        let src = MediaSource::from_path("/tmp/some.dir/song.flac");
        assert_eq!(src.hint(), "song.flac");
        assert_eq!(src.extension(), Some("flac"));
        let mem = MediaSource::from_memory(vec![0u8], "track.WAV");
        assert_eq!(mem.hint(), "track.WAV");
        // 扩展名判定大小写不敏感由各后端谓词负责；这里只验取值原样。
        assert_eq!(mem.extension(), Some("WAV"));
        // 无扩展名 / 空 hint：None / 空串，不 panic。
        assert_eq!(MediaSource::from_path("/tmp/noext").extension(), None);
        assert_eq!(MediaSource::from_memory(vec![], "").hint(), "");
    }

    #[test]
    fn debug_redacts_memory_audio_bytes() {
        let source = MediaSource::from_memory(vec![0xAA, 0xBB, 0xCC], "secret.flac");
        let text = format!("{source:?}");
        assert!(text.contains("bytes: 3"), "只保留长度：{text}");
        assert!(text.contains("secret.flac"));
        assert!(
            !text.contains("170") && !text.contains("187"),
            "不得输出音频字节：{text}"
        );
    }

    /// Path 态扩展名口径与旧 &Path 完全一致（含多点文件名）。
    #[test]
    fn path_extension_matches_legacy() {
        for name in ["a.flac", "a.b.wav", "A.MP3", "noext", ".hidden"] {
            let p = Path::new(name);
            let src = MediaSource::from_path(p);
            assert_eq!(src.extension(), p.extension().and_then(|e| e.to_str()));
        }
    }

    /// 可重复打开：同一源连续 open 两次，各自独立读尽全部字节。
    #[test]
    fn reopen_yields_independent_readers() {
        let bytes = wav_bytes();
        let path = write_temp(&bytes, "reopen.wav");
        for src in [
            MediaSource::from_path(&path),
            MediaSource::from_memory(bytes.clone(), "reopen.wav"),
        ] {
            let mut a = src.open().expect("首次打开");
            let mut b = src.open().expect("二次打开");
            // 交错读：两个读取器游标互不干扰。
            let mut head_a = [0u8; 12];
            a.read_exact(&mut head_a).expect("a 读头");
            assert_eq!(read_all(&mut b), bytes, "b 应从头读尽");
            let mut rest_a = Vec::new();
            a.read_to_end(&mut rest_a).expect("a 续读");
            assert_eq!([head_a.to_vec(), rest_a].concat(), bytes, "a 续读拼接完整");
            assert_eq!(src.byte_len().expect("测长"), bytes.len() as u64);
        }
        let _ = std::fs::remove_file(&path);
    }

    /// Path 与 Memory 同字节：open 读取内容逐字节一致。
    #[test]
    fn path_and_memory_read_identical_bytes() {
        let bytes = wav_bytes();
        let path = write_temp(&bytes, "same.wav");
        let mut from_path = MediaSource::from_path(&path).open().expect("路径打开");
        let mut from_mem = MediaSource::from_memory(bytes.clone(), "same.wav")
            .open()
            .expect("内存打开");
        assert_eq!(read_all(&mut from_path), read_all(&mut from_mem));
        let _ = std::fs::remove_file(&path);
    }

    /// （unix）Fd 态：复制重开可读、偏移重置到流首、不夺原 fd 所有权。
    ///
    /// 模拟 FFI 契约：原生侧持有原 File，先 try_clone 出副本交入
    /// MediaSource（对应原生壳 dup 后交副本）；本抽象的任何操作与
    /// drop 都只作用于副本。
    #[cfg(unix)]
    #[test]
    fn fd_clone_reopens_without_taking_ownership() {
        let bytes = wav_bytes();
        let path = write_temp(&bytes, "fd.wav");
        let original = std::fs::File::open(&path).expect("原文件打开");
        let copy = original.try_clone().expect("原生侧 dup 副本");
        let src = MediaSource::from_fd(std::os::fd::OwnedFd::from(copy), "fd.wav");

        // 第一次打开读尽（会把共享偏移推到流尾）。
        let mut first = src.open().expect("Fd 首次打开");
        assert_eq!(read_all(&mut first), bytes);
        drop(first);
        // 第二次打开仍从头读尽：复制后偏移已重置（可重复打开契约）。
        let mut second = src.open().expect("Fd 二次打开");
        assert_eq!(read_all(&mut second), bytes);
        drop(second);

        // 原 File 仍可用（所有权未被夺取）：重置偏移后照常读取。
        let mut original = original;
        original.seek(SeekFrom::Start(0)).expect("原 fd 仍可 seek");
        assert_eq!(read_all(&mut original), bytes, "原 fd 仍可读");
        // 源整体 drop（关闭副本）后，原 File 依旧可用。
        drop(src);
        original
            .seek(SeekFrom::Start(0))
            .expect("源 drop 后原 fd 仍可 seek");
        assert_eq!(read_all(&mut original), bytes, "源 drop 不关闭原 fd");
        let _ = std::fs::remove_file(&path);
    }

    /// symphonia 桥接：三态 open_stream 的 byte_len 与直接测长一致。
    #[test]
    fn symphonia_stream_byte_len_matches() {
        let bytes = wav_bytes();
        let path = write_temp(&bytes, "stream.wav");
        for src in [
            MediaSource::from_path(&path),
            MediaSource::from_memory(bytes.clone(), "stream.wav"),
        ] {
            let mut stream = src.open_stream().expect("桥接打开");
            assert_eq!(
                symphonia::core::io::MediaSource::byte_len(&stream),
                Some(bytes.len() as u64)
            );
            // 构造期测长后归位流首：首字节仍是 RIFF。
            let mut head = [0u8; 4];
            stream.read_exact(&mut head).expect("读头");
            assert_eq!(&head, b"RIFF");
        }
        let _ = std::fs::remove_file(&path);
    }
}
