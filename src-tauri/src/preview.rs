//! The single-clip buffer for MTP playback in `<workspace>/.mosaic/temp_cache/mtp_preview/`.
//!
//! MTP cannot seek, so a clip has to land on disk before it can play. At most one clip is
//! kept, and it is removed once nothing has played it for a while.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::devices::{DeviceError, DeviceResult};

pub const FOLDER: &str = "mtp_preview";

#[derive(Default)]
pub struct PreviewBuffer {
    /// `<workspace>/.mosaic/temp_cache`
    temp_dir: RwLock<Option<PathBuf>>,
    filling: tokio::sync::Mutex<()>,
    readers: Arc<AtomicUsize>,
    last_used: Mutex<Option<Instant>>,
}

/// A buffered clip in use. Keeps the idle sweep away while it is alive.
pub struct PreviewClip {
    path: PathBuf,
    readers: Arc<AtomicUsize>,
}

impl PreviewClip {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PreviewClip {
    fn drop(&mut self) {
        self.readers.fetch_sub(1, Ordering::SeqCst);
    }
}

impl PreviewBuffer {
    pub fn set_temp_dir(&self, dir: Option<PathBuf>) {
        *self.temp_dir.write().unwrap_or_else(|e| e.into_inner()) = dir;
    }

    fn dir(&self) -> Option<PathBuf> {
        let temp = self.temp_dir.read().unwrap_or_else(|e| e.into_inner()).clone()?;
        Some(temp.join(FOLDER))
    }

    fn touch(&self) {
        *self.last_used.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }

    /// Returns the clip, downloading it first unless it is already buffered.
    pub async fn obtain<F, Fut>(&self, name: &str, size: u64, download: F) -> DeviceResult<PreviewClip>
    where
        F: FnOnce(PathBuf) -> Fut,
        Fut: Future<Output = DeviceResult<()>>,
    {
        let dir = self
            .dir()
            .ok_or_else(|| DeviceError::new(409, "Open a workspace to preview clips from this device."))?;
        let path = dir.join(name);
        let _filling = self.filling.lock().await;
        let complete = |path: &Path| path.metadata().is_ok_and(|m| m.len() == size);
        if !complete(&path) {
            clear_dir(&dir)?;
            std::fs::create_dir_all(&dir)?;
            let part = dir.join(format!("{name}.part"));
            let result = download(part.clone()).await;
            if result.is_err() || !complete(&part) {
                let _ = std::fs::remove_file(&part);
                result?;
                return Err(DeviceError::new(502, "The device sent an incomplete clip."));
            }
            std::fs::rename(&part, &path)?;
        }
        self.touch();
        self.readers.fetch_add(1, Ordering::SeqCst);
        Ok(PreviewClip { path, readers: self.readers.clone() })
    }

    /// Removes the buffered clip after `idle` without playback. Returns whether it did.
    pub async fn sweep(&self, idle: Duration) -> bool {
        if self.readers.load(Ordering::SeqCst) > 0 {
            self.touch();
            return false;
        }
        let expired =
            self.last_used.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|at| at.elapsed() >= idle);
        let Ok(_filling) = self.filling.try_lock() else { return false };
        if !expired {
            return false;
        }
        *self.last_used.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.dir().is_some_and(|dir| dir.exists() && clear_dir(&dir).is_ok())
    }
}

/// `mtp_preview` is only ever filled by Mosaic, but a symlink there is still not followed.
fn clear_dir(dir: &Path) -> std::io::Result<()> {
    match dir.symlink_metadata() {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(dir),
        Ok(_) => std::fs::remove_file(dir),
        Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn keeps_one_clip_and_sweeps_when_idle() {
        let temp = tempfile::tempdir().unwrap();
        let buffer = PreviewBuffer::default();
        let fill = |dest: PathBuf| async move { Ok(std::fs::write(dest, b"clip")?) };
        assert_eq!(buffer.obtain("a.mp4", 4, fill).await.err().unwrap().status, 409);

        buffer.set_temp_dir(Some(temp.path().to_path_buf()));
        let first = buffer.obtain("a.mp4", 4, fill).await.unwrap();
        let again = buffer.obtain("a.mp4", 4, |_| async { panic!("already buffered") }).await.unwrap();
        assert_eq!(first.path(), again.path());
        assert!(!buffer.sweep(Duration::ZERO).await, "still playing");
        drop((first, again));

        let second = buffer.obtain("b.mp4", 4, fill).await.unwrap();
        assert_eq!(std::fs::read_dir(temp.path().join(FOLDER)).unwrap().count(), 1);
        drop(second);
        assert!(buffer.sweep(Duration::ZERO).await);
        assert!(!temp.path().join(FOLDER).exists());
        assert!(buffer.obtain("c.mp4", 9, fill).await.is_err(), "short download");
    }
}
