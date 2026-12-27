//! Thumbnail rendering: `ffmpeg` for videos, and for photos `sips` on macOS or the first of
//! `ffmpeg`, ImageMagick and libheif that can read the format.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::Semaphore;

use crate::tools;

const SIZE: u32 = 480;
const TIMEOUT: Duration = Duration::from_secs(45);
/// Formats every ffmpeg build decodes. It may return a single tile of a HEIC photo, or only the
/// small preview inside a RAW file, so those go to better tools first.
const FFMPEG_PHOTOS: [&str; 9] = ["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff", "gif", "avif"];
/// Formats ImageMagick may open, always with an explicit prefix. Without one it guesses from the
/// contents, and some of its formats can read other files or run programs.
const MAGICK_PHOTOS: [&str; 18] = [
    "jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff", "gif", "avif", "heic", "heif", "dng", "cr2", "cr3",
    "nef", "arw", "orf", "rw2",
];

pub struct Thumbnailer {
    scratch: PathBuf,
    permits: Semaphore,
}

/// A scratch file or folder in the app cache, removed as soon as the thumbnail is done.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if std::fs::remove_file(&self.0).is_err() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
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
        match ffmpeg_frame(&["-ss", "1", "-i", input], &filter).await {
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                ffmpeg_frame(&["-ss", "0", "-i", input], &filter).await
            }
            result => result,
        }
    }

    pub async fn photo(&self, path: &Path) -> io::Result<Vec<u8>> {
        let _permit = self.permits.acquire().await.map_err(io::Error::other)?;
        let source = path.to_str().ok_or_else(undecodable)?;
        // Decodes HEIC, RAW and SVG natively.
        if cfg!(target_os = "macos") {
            if let Ok(bytes) = self.sips(source).await {
                return Ok(bytes);
            }
        }
        let ext = crate::devices::extension(source);
        if FFMPEG_PHOTOS.contains(&ext.as_str()) {
            if let Ok(bytes) = ffmpeg_photo(source).await {
                return Ok(bytes);
            }
            return self.magick(source, &ext).await.map_err(|_| undecodable());
        }
        if let Ok(bytes) = self.magick(source, &ext).await {
            return Ok(bytes);
        }
        if matches!(ext.as_str(), "heic" | "heif") {
            if let Ok(bytes) = self.heif(source).await {
                return Ok(bytes);
            }
        }
        ffmpeg_photo(source).await.map_err(|_| undecodable())
    }

    async fn sips(&self, source: &str) -> io::Result<Vec<u8>> {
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
        rendered(target.path()).await
    }

    async fn magick(&self, source: &str, ext: &str) -> io::Result<Vec<u8>> {
        let tool = tools::image_magick().filter(|_| MAGICK_PHOTOS.contains(&ext)).ok_or_else(undecodable)?;
        // Only the first picture of a burst or an animation.
        let input = format!("{ext}:{source}[0]");
        let target = self.scratch("jpg")?;
        let output = format!("jpg:{}", target.path().to_str().ok_or_else(undecodable)?);
        let size = format!("{SIZE}x{SIZE}>");
        let args = [&input, "-auto-orient", "-thumbnail", &size, "-quality", "75", &output];
        tools::run(&tool.to_string_lossy(), &args, TIMEOUT).await?;
        rendered(target.path()).await
    }

    async fn heif(&self, source: &str) -> io::Result<Vec<u8>> {
        let tool = tools::heif_converter().ok_or_else(undecodable)?;
        // A file with several pictures becomes several numbered files, hence the folder.
        let folder = self.scratch("heif")?;
        std::fs::create_dir(folder.path())?;
        let out = folder.path().join("photo.jpg");
        let args = ["-q", "90", source, out.to_str().ok_or_else(undecodable)?];
        tools::run(&tool.to_string_lossy(), &args, TIMEOUT).await?;
        let pictures = std::fs::read_dir(folder.path())?.flatten().map(|entry| entry.path());
        let first = pictures.min().ok_or_else(undecodable)?;
        ffmpeg_photo(first.to_str().ok_or_else(undecodable)?).await
    }
}

async fn rendered(path: &Path) -> io::Result<Vec<u8>> {
    match tokio::fs::read(path).await {
        Ok(bytes) if !bytes.is_empty() => Ok(bytes),
        _ => Err(undecodable()),
    }
}

async fn ffmpeg_photo(source: &str) -> io::Result<Vec<u8>> {
    let filter = format!(
        "scale=w='min({SIZE},iw)':h='min({SIZE},ih)':force_original_aspect_ratio=decrease,format=yuvj420p"
    );
    ffmpeg_frame(&["-i", source], &filter).await
}

/// One JPEG frame of `input`. `InvalidData` when ffmpeg runs but finds no picture.
async fn ffmpeg_frame(input: &[&str], filter: &str) -> io::Result<Vec<u8>> {
    let mut args = vec!["-nostdin", "-v", "error"];
    args.extend(input);
    args.extend(["-map", "0:v:0", "-frames:v", "1", "-vf", filter]);
    args.extend(["-f", "image2pipe", "-vcodec", "mjpeg", "pipe:1"]);
    let output = tools::run("ffmpeg", &args, TIMEOUT).await?;
    if output.status.success() && !output.stdout.is_empty() {
        return Ok(output.stdout);
    }
    Err(undecodable())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The path Linux and Windows take, with the real tools; skipped where ffmpeg is missing.
    #[tokio::test]
    async fn photos_render_without_sips() {
        let Some(ffmpeg) = tools::find_binary("ffmpeg") else {
            eprintln!("skipped: ffmpeg is not installed");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        for name in ["wide.png", "photo.jpg", "scan.tiff", "old.bmp", "loop.gif"] {
            let path = dir.path().join(name);
            let made = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=size=900x601:rate=1:duration=1"])
                .args(["-frames:v", "1"])
                .arg(&path)
                .status();
            assert!(made.unwrap().success(), "{name}");
            let bytes = ffmpeg_photo(path.to_str().unwrap()).await.unwrap();
            assert!(bytes.starts_with(&[0xff, 0xd8]), "{name}");
            let thumb = dir.path().join("thumb.jpg");
            std::fs::write(&thumb, bytes).unwrap();
            let info = crate::probe::ffprobe(thumb.to_str().unwrap()).await.unwrap();
            assert_eq!((info.width, info.height), (Some(480), Some(321)), "{name}");
        }
    }

    #[tokio::test]
    async fn broken_photos_fail_and_leave_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let thumbs = Thumbnailer::new(dir.path().join("scratch"));
        for name in ["bad.jpg", "bad.heic", "bad.dng", "bad.svg"] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"not a picture").unwrap();
            assert!(thumbs.photo(&path).await.is_err(), "{name}");
        }
        let left = std::fs::read_dir(dir.path().join("scratch")).map_or(0, |files| files.count());
        assert_eq!(left, 0);
    }
}
