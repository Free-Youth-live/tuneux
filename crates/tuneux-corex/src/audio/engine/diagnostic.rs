//! 低频控制事件诊断日志：限量滚动、跨线程串行写入，不进入实时音频回调。

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 1024 * 1024;
const MAX_BACKUPS: usize = 3;

#[derive(Default)]
pub(super) struct DiagnosticLogger {
    sink: Mutex<Option<DiagnosticSink>>,
}

impl DiagnosticLogger {
    pub(super) fn configure(&self, path: &Path) -> io::Result<()> {
        let sink = DiagnosticSink::create(path, MAX_LOG_BYTES)?;
        let mut guard = self
            .sink
            .lock()
            .map_err(|_| io::Error::other("诊断日志锁已中毒"))?;
        *guard = Some(sink);
        Ok(())
    }

    pub(super) fn enabled(&self) -> bool {
        self.sink
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }

    pub(super) fn log(&self, event: &str, detail: &str) {
        let Ok(mut guard) = self.sink.lock() else {
            return;
        };
        if let Some(sink) = guard.as_mut() {
            let _ = sink.write_event(event, detail);
        }
    }
}

struct DiagnosticSink {
    path: PathBuf,
    file: Option<File>,
    bytes: u64,
    limit: u64,
}

impl DiagnosticSink {
    fn create(path: &Path, limit: u64) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let bytes = file.metadata()?.len();
        Ok(Self {
            path: path.to_path_buf(),
            file: Some(file),
            bytes,
            limit,
        })
    }

    fn write_event(&mut self, event: &str, detail: &str) -> io::Result<()> {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("unnamed");
        let detail = detail.replace(['\r', '\n'], " ");
        let line = format!(
            "{millis} pid={} thread={thread_name} event={event} detail={detail}\n",
            std::process::id()
        );
        if self.bytes.saturating_add(line.len() as u64) > self.limit {
            self.rotate()?;
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("诊断日志文件未打开"))?;
        file.write_all(line.as_bytes())?;
        file.flush()?;
        self.bytes = self.bytes.saturating_add(line.len() as u64);
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
        }
        let result = (|| {
            let oldest = self.path.with_extension("log.3");
            let _ = std::fs::remove_file(oldest);
            for index in (1..MAX_BACKUPS).rev() {
                let source = self.path.with_extension(format!("log.{index}"));
                let destination = self.path.with_extension(format!("log.{}", index + 1));
                if source.exists() {
                    let _ = std::fs::remove_file(&destination);
                    std::fs::rename(source, destination)?;
                }
            }
            let first = self.path.with_extension("log.1");
            let _ = std::fs::remove_file(&first);
            std::fs::rename(&self.path, first)?;
            self.file = Some(
                OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(&self.path)?,
            );
            self.bytes = 0;
            Ok(())
        })();
        if result.is_err() && self.file.is_none() {
            self.file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .ok();
            self.bytes = self
                .file
                .as_ref()
                .and_then(|file| file.metadata().ok())
                .map(|metadata| metadata.len())
                .unwrap_or(0);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tuneux-diagnostic-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("系统时间")
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).expect("建测试目录");
        path
    }

    #[test]
    fn logger_sanitizes_multiline_details() {
        let dir = test_dir();
        let path = dir.join("tuneux-max.log");
        let logger = DiagnosticLogger::default();
        logger.configure(&path).expect("配置日志");
        logger.log("play_enqueue", "a.flac\nsecond line");
        let text = std::fs::read_to_string(path).expect("读日志");
        assert!(text.contains("event=play_enqueue detail=a.flac second line"));
        assert_eq!(text.lines().count(), 1);
        drop(logger);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sink_rolls_and_keeps_bounded_backups() {
        let dir = test_dir();
        let path = dir.join("tuneux-max.log");
        let mut sink = DiagnosticSink::create(&path, 220).expect("建日志");
        for index in 0..12 {
            sink.write_event("test", &format!("{index:064}"))
                .expect("写日志");
        }
        assert!(path.exists());
        assert!(path.with_extension("log.1").exists());
        assert!(path.metadata().expect("当前日志大小").len() <= 220);
        drop(sink);
        let _ = std::fs::remove_dir_all(dir);
    }
}
