//! The Tauri window: its commands, events and lifecycle.

use std::path::Path;
use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, RunEvent};
use tauri_plugin_opener::OpenerExt;

use crate::cli::{Options, USAGE};
use crate::instance::InstanceGuard;
use crate::models::*;
use crate::state::{asset_roots, AppCore, Paths};
use crate::{http_server, workspace};

type Core<'a> = tauri::State<'a, Arc<AppCore>>;
type CommandResult<T> = Result<T, String>;

#[tauri::command]
async fn get_bridge_info(core: Core<'_>) -> CommandResult<BridgeInfo> {
    core.urls.bridge().cloned().ok_or_else(|| "The local media bridge is not running.".into())
}

#[tauri::command]
async fn get_settings(core: Core<'_>) -> CommandResult<AppSettings> {
    Ok(core.settings())
}

#[tauri::command]
async fn update_settings(core: Core<'_>, settings: serde_json::Value) -> CommandResult<AppSettings> {
    core.patch_settings(settings, "user").await
}

#[tauri::command]
async fn list_recent_workspaces(core: Core<'_>) -> CommandResult<Vec<WorkspaceSummary>> {
    Ok(core.recent_workspaces().await)
}

#[tauri::command]
async fn open_or_create_workspace(core: Core<'_>, path: String) -> CommandResult<WorkspaceInfo> {
    core.open_workspace(&path).await
}

#[tauri::command]
async fn get_active_workspace(core: Core<'_>) -> CommandResult<Option<WorkspaceInfo>> {
    Ok(core.workspace().map(|root| workspace::info(&root)))
}

#[tauri::command]
async fn list_devices(core: Core<'_>) -> CommandResult<Vec<DeviceInfo>> {
    Ok(core.devices.list().await)
}

#[tauri::command]
async fn add_local_folder_device(core: Core<'_>, path: String) -> CommandResult<DeviceInfo> {
    let device = core.devices.volumes.add_local_folder(Path::new(&path)).await.map_err(|e| e.to_string())?;
    core.refresh_devices().await;
    Ok(device)
}

#[tauri::command]
async fn list_device_media(
    core: Core<'_>,
    device_id: String,
    folder_path: Option<String>,
) -> CommandResult<Vec<MediaItem>> {
    core.devices.media(&device_id, folder_path.as_deref()).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_device_folders(core: Core<'_>, device_id: String) -> CommandResult<Vec<FolderNode>> {
    core.devices.folders(&device_id).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_selection(core: Core<'_>) -> CommandResult<SelectionFile> {
    core.selection().await
}

#[tauri::command]
async fn save_selection(core: Core<'_>, selection: SelectionFile) -> CommandResult<SelectionFile> {
    core.save_selection(selection).await
}

#[tauri::command]
async fn approve_pending(
    core: Core<'_>,
    media_ids: std::collections::HashSet<String>,
) -> CommandResult<(SelectionFile, usize)> {
    core.approve_pending(media_ids).await
}

#[tauri::command]
async fn get_agent_status(core: Core<'_>) -> CommandResult<StatusFile> {
    core.status().await
}

#[tauri::command]
async fn pull_approved_media(core: Core<'_>, media_ids: Option<Vec<String>>) -> CommandResult<PullResult> {
    core.pull_approved(media_ids).await
}

#[tauri::command]
async fn list_outputs(core: Core<'_>) -> CommandResult<Vec<OutputFile>> {
    Ok(core.outputs().await)
}

#[tauri::command]
async fn get_storage_inventory(core: Core<'_>) -> CommandResult<StorageInventory> {
    Ok(core.inventory().await)
}

#[tauri::command]
async fn clear_storage_bucket(core: Core<'_>, bucket: String) -> CommandResult<StorageInventory> {
    core.clear_storage(&bucket).await
}

#[tauri::command]
async fn delete_storage_entry(
    core: Core<'_>,
    bucket: String,
    relative_path: String,
) -> CommandResult<StorageInventory> {
    core.delete_storage_entry(&bucket, relative_path).await
}

#[tauri::command]
async fn run_health_check(core: Core<'_>) -> CommandResult<HealthReport> {
    Ok(core.health_report().await)
}

/// Accepts an absolute path, or one relative to the open workspace.
#[tauri::command]
async fn reveal_in_finder(app: AppHandle, core: Core<'_>, path: String) -> CommandResult<()> {
    let path = core.workspace().unwrap_or_default().join(path);
    if !path.is_absolute() || !path.exists() {
        return Err("That file is not on this computer.".into());
    }
    app.opener().reveal_item_in_dir(path).map_err(|e| e.to_string())
}

fn setup(
    app: &mut tauri::App,
    instance: InstanceGuard,
    workspace: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let paths = Paths::standard(asset_roots(app.path().resource_dir().ok()))?;
    let events = app.handle().clone();
    let core = AppCore::new(
        paths,
        "desktop",
        Arc::new(move |event, payload| {
            if let Err(error) = events.emit(event, payload) {
                log!("could not emit {event}: {error}");
            }
        }),
    )?;
    core.hold_instance(instance);
    tauri::async_runtime::block_on(async {
        http_server::start(&core).await?;
        core.describe_instance();
        // The welcome screen offers other folders when this one cannot be used.
        if let Err(error) = core.open_startup_workspace(workspace).await {
            log!("{error}");
        }
        Ok::<_, std::io::Error>(())
    })?;
    tauri::async_runtime::spawn(core.clone().poll_devices());
    app.manage(core);
    Ok(())
}

/// Takes the single-instance lock, or ends this process with the reason.
fn claim_instance() -> InstanceGuard {
    let paths = Paths::standard(Vec::new()).map_err(|error| error.to_string());
    let claimed = paths.and_then(|paths| {
        InstanceGuard::acquire(paths.config_dir(), "desktop").map_err(|error| error.to_string())
    });
    claimed.unwrap_or_else(|error| {
        log!("{error}");
        std::process::exit(1);
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let options = Options::from_env();
    if options.help || options.version {
        println!("{}", if options.help { USAGE } else { concat!("mosaic ", env!("CARGO_PKG_VERSION")) });
        return;
    }
    // Launchers add arguments of their own, so an unknown one does not keep the window closed.
    if let Some(problem) = options.problem {
        log!("{problem}");
    }
    let instance = claim_instance();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(move |app| setup(app, instance, options.workspace))
        .invoke_handler(tauri::generate_handler![
            get_bridge_info,
            get_settings,
            update_settings,
            list_recent_workspaces,
            open_or_create_workspace,
            get_active_workspace,
            list_devices,
            add_local_folder_device,
            list_device_media,
            list_device_folders,
            get_selection,
            save_selection,
            approve_pending,
            get_agent_status,
            pull_approved_media,
            list_outputs,
            get_storage_inventory,
            clear_storage_bucket,
            delete_storage_entry,
            run_health_check,
            reveal_in_finder,
        ])
        .build(tauri::generate_context!())
        .expect("Mosaic could not start")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                if let Some(core) = app.try_state::<Arc<AppCore>>() {
                    tauri::async_runtime::block_on(core.shutdown());
                }
            }
        });
}
