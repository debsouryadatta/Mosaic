//! Verified copies of approved clips into `<workspace>/.mosaic/selected_media/`.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::devices::{check_media_path, media_id, DeviceError, DeviceManager, DeviceResult, Reader};
use crate::models::{PullFailure, PullResult, PulledFile, SelectionItem};
use crate::state::AppCore;
use crate::storage;
use crate::workspace;

const CHUNK: usize = 1024 * 1024;

/// Writes a stream to a new file on this computer. Returns the size and SHA-256 of what was read.
pub async fn spool(mut reader: Reader, dest: &Path) -> DeviceResult<(u64, String)> {
    let mut file = tokio::fs::File::create_new(dest).await?;
    let (mut hasher, mut size) = (Sha256::new(), 0u64);
    let mut buffer = vec![0; CHUNK];
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read]).await?;
        size += read as u64;
    }
    file.sync_all().await?;
    Ok((size, hex::encode(hasher.finalize())))
}

pub async fn sha256_file(path: &Path) -> DeviceResult<String> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; CHUNK];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&buffer[..read]);
    }
}

/// Removes an unfinished copy however the pull ends.
struct Partial(PathBuf);

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn copy_verified(
    devices: &DeviceManager,
    item: &SelectionItem,
    dest: &Path,
) -> DeviceResult<(u64, String)> {
    if item.device_id.starts_with("iphone:") {
        // The helper streams, hashes, re-reads and renames the copy itself.
        let dest = dest.to_str().ok_or_else(|| DeviceError::new(500, "Invalid workspace path."))?;
        return devices.iphone.pull(&item.device_id, &item.relative_path, dest).await;
    }
    let (reader, expected) = devices.reader(&item.device_id, &item.relative_path).await?;
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    let suffix = hex::encode(rand::random::<[u8; 4]>());
    let partial = Partial(dest.with_file_name(format!(".{name}.{suffix}.part")));
    let (size, checksum) = spool(reader, &partial.0).await?;
    if size != expected {
        return Err(DeviceError::new(502, "The copy is incomplete; nothing was saved."));
    }
    if sha256_file(&partial.0).await? != checksum {
        return Err(DeviceError::new(500, "The copy did not match the original; nothing was saved."));
    }
    std::fs::rename(&partial.0, dest)?;
    Ok((size, checksum))
}

/// `IMG_0001.MOV`, or `IMG_0001_<id>.MOV` when another clip already owns that name.
fn destination(folder: &Path, item: &SelectionItem, items: &[SelectionItem]) -> PathBuf {
    let name = item.relative_path.rsplit('/').next().unwrap_or_default();
    let local = workspace::pulled_path(name);
    let taken = items.iter().any(|other| {
        other.pulled_local_path.as_deref() == Some(&local)
            && (&other.device_id, &other.relative_path) != (&item.device_id, &item.relative_path)
    });
    let own = item.pulled_local_path.as_deref() == Some(&local);
    if !taken && (own || folder.join(name).symlink_metadata().is_err()) {
        return folder.join(name);
    }
    let id = media_id(&item.device_id, &item.relative_path);
    folder.join(match name.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}_{}.{ext}", &id[..8]),
        None => format!("{name}_{}", &id[..8]),
    })
}

/// The already pulled copy, if it is still there and still matches its checksum.
async fn existing_copy(workspace: &Path, item: &SelectionItem) -> Option<PulledFile> {
    let relative = item.pulled_local_path.as_deref()?.strip_prefix(&workspace::pulled_path(""))?;
    let path = storage::resolve_entry(workspace, "selected_media", relative).ok()?;
    let sha256 = sha256_file(&path).await.ok()?;
    if item.sha256.as_ref() != Some(&sha256) {
        return None;
    }
    Some(PulledFile {
        media_id: item.media_id.clone(),
        filename: item.filename.clone(),
        bytes: path.metadata().ok()?.len(),
        local_path: path.to_string_lossy().into_owned(),
        sha256,
    })
}

impl AppCore {
    /// Copies approved picks, or only the approved ones among `media_ids`. A clip that fails
    /// is reported and does not stop the others. Copies that are already verified are kept.
    pub async fn pull_approved(&self, media_ids: Option<Vec<String>>) -> Result<PullResult, String> {
        let _one_at_a_time = self.pulling.lock().await;
        let workspace = self.require_workspace()?;
        let selection = self.selection().await?;
        let folder = storage::ensure_bucket(&workspace, "selected_media").map_err(|e| e.to_string())?;
        let status = self.status().await.unwrap_or_default();

        let mut result = PullResult::default();
        let mut queue = Vec::new();
        match &media_ids {
            None => queue.extend(selection.items.iter().filter(|i| i.is_approved())),
            Some(ids) => {
                for id in ids {
                    let item = selection.items.iter().find(|i| &i.media_id == id);
                    match item {
                        Some(item) if item.is_approved() => queue.push(item),
                        _ => result.failed.push(PullFailure {
                            media_id: id.clone(),
                            filename: item.map(|i| i.filename.clone()).unwrap_or_default(),
                            error: "Approve this clip before copying it.".into(),
                        }),
                    }
                }
            }
        }

        let total = queue.len();
        // Tracks names claimed during this run, so two clips never share a destination.
        let mut items = selection.items.clone();
        for (index, item) in queue.into_iter().enumerate() {
            if let Some(copy) = existing_copy(&workspace, item).await {
                result.total_bytes += copy.bytes;
                result.pulled.push(copy);
                continue;
            }
            // Progress is shown live but not written: `status.json` belongs to the agent.
            let mut progress = status.clone();
            progress.state = "pulling".into();
            progress.message = Some(format!("Copying {} of {total} approved files", index + 1));
            progress.current_clip = Some(item.filename.clone());
            progress.processed_clips = index as u64;
            progress.total_clips = total as u64;
            progress.progress_percent = (index * 100 / total) as f64;
            self.emit("status:updated", &progress);

            let copied = async {
                check_media_path(&item.relative_path)?;
                let dest = destination(&folder, item, &items);
                let (bytes, sha256) = copy_verified(&self.devices, item, &dest).await?;
                Ok::<_, DeviceError>((dest, bytes, sha256))
            };
            match copied.await {
                Ok((dest, bytes, sha256)) => {
                    let name = dest.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let local = workspace::pulled_path(&name);
                    for known in items.iter_mut().filter(|i| i.media_id == item.media_id) {
                        known.pulled_local_path = Some(local.clone());
                    }
                    if let Err(error) = workspace::record_pull(&workspace, item, &local, &sha256) {
                        result.failed.push(failure(
                            item,
                            format!("Copied, but selection.json was not updated: {error}"),
                        ));
                        continue;
                    }
                    self.publish_selection().await;
                    result.total_bytes += bytes;
                    result.pulled.push(PulledFile {
                        media_id: item.media_id.clone(),
                        filename: item.filename.clone(),
                        local_path: dest.to_string_lossy().into_owned(),
                        bytes,
                        sha256,
                    });
                }
                Err(error) => result.failed.push(failure(item, error.to_string())),
            }
        }
        self.publish_status().await;
        self.publish_storage().await;
        Ok(result)
    }
}

fn failure(item: &SelectionItem, error: String) -> PullFailure {
    PullFailure { media_id: item.media_id.clone(), filename: item.filename.clone(), error }
}
