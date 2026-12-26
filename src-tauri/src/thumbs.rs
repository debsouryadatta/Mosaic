//! Thumbnail rendering with `ffmpeg` (videos) and `sips` (photos).

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::Semaphore;

use crate::tools;

const SIZE: u32 = 480;
const TIMEOUT: Duration = Duration::from_secs(45);

pub struct Thumbnailer {
    scratch: PathBuf,
    permits: Semaphore,
}

/// A scratch file in the app cache, removed as soon as the thumbnail is done.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn undecodable() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "This file could not be decoded.")
}

impl Thumbnailer {
    pub fn new(scratch: PathBuf) -> Self {
        // Leftovers from a crash.
        let _ = std::fs::remove_dir_all(&scratch);
        Self { scratch, permits: Semaphore::new(4) }
    }

    pub fn scratch(&self, ext: &str) -> io::Result<Scratch> {
        std::fs::create_dir_all(&self.scratch)?;
        let name = format!("{}.{ext}", hex::encode(rand::random::<[u8; 8]>()));
        Ok(Scratch(self.scratch.join(name)))
    }

    /// `input` is an absolute path or a loopback URL; ffmpeg only reads the index and one GOP.
    pub async fn video(&self, input: &str) -> io::Result<Vec<u8>> {
        let _permit = self.permits.acquire().await.map_err(io::Error::other)?;
        let filter = format!("scale=w='min({SIZE},iw)':h=-2,format=yuvj420p");
        // Clips shorter than a second have no frame at 1s.
        for seek in ["1", "0"] {
            let args = [
                "-nostdin",
                "-v",
                "error",
                "-ss",
                seek,
                "-i",
                input,
                "-map",
                "0:v:0",
                "-frames:v",
                "1",
                "-vf",
                &filter,
                "-f",
                "image2pipe",
                "-vcodec",
                "mjpeg",
                "pipe:1",
            ];
            let output = tools::run("ffmpeg", &args, TIMEOUT).await?;
            if output.status.success() && !output.stdout.is_empty() {
                return Ok(output.stdout);
            }
        }
        Err(undecodable())
    }

    /// `sips` decodes HEIC and DNG natively, where ffmpeg returns a single HEIC tile.
    pub async fn photo(&self, path: &Path) -> io::Result<Vec<u8>> {
        let _permit = self.permits.acquire().await.map_err(io::Error::other)?;
        let source = path.to_str().ok_or_else(undecodable)?;
        let info = tools::stdout("sips", &["-g", "pixelWidth", "-g", "pixelHeight", source], TIMEOUT)
            .await
            .ok_or_else(undecodable)?;
        let longest = info
            .lines()
            .filter_map(|line| line.trim().strip_prefix("pixel")?.split_once(": ")?.1.parse::<u32>().ok())
            .max()
            .ok_or_else(undecodable)?;
        // sips would otherwise upscale small images.
        let size = longest.min(SIZE).to_string();
        let target = self.scratch("jpg")?;
        let out = target.path().to_str().ok_or_else(undecodable)?;
        let args = ["-s", "format", "jpeg", "-s", "formatOptions", "75", "-Z", &size, source, "--out", out];
        tools::run("sips", &args, TIMEOUT).await?;
        tokio::fs::read(target.path()).await.map_err(|_| undecodable())
    }
}
