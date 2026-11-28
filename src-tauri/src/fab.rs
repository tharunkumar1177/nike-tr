//! Fabrication output as the UI sees it: the readiness check the export dialog shows, the
//! export of the package into a folder, and opening that folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tron_core::write_atomic_bytes;
use tron_fab::{FabError, FabFile, FabOptions, Readiness, Timestamp};
use ts_rs::TS;

use crate::error::{AppError, AppErrorKind};
use crate::ipc::AppState;

/// What the export dialog warns about before the user exports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FabricationReadiness {
    pub has_outline: bool,
    pub drc_errors: u32,
    pub drc_warnings: u32,
    pub unannotated: Vec<String>,
    pub outside_outline: Vec<String>,
    pub footprints: u32,
}

impl From<Readiness> for FabricationReadiness {
    /// The IPC form of a readiness check.
    fn from(readiness: Readiness) -> FabricationReadiness {
        let count = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        FabricationReadiness {
            has_outline: readiness.has_outline,
            drc_errors: count(readiness.drc_errors),
            drc_warnings: count(readiness.drc_warnings),
            unannotated: readiness.unannotated,
            outside_outline: readiness.outside_outline,
            footprints: count(readiness.footprints),
        }
    }
}

/// The choices of the export dialog. Layers are board layer names, such as `F.Cu`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FabricationSettings {
    pub directory: String,
    pub layers: Vec<String>,
    pub drill: bool,
    pub bom: bool,
    pub placement: bool,
    pub bundle: bool,
}

/// What an export wrote: file names in the output folder, in the order they were written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FabricationReport {
    pub directory: String,
    pub files: Vec<String>,
    pub zip: Option<String>,
}

impl From<FabError> for AppError {
    /// The error the UI shows for a failed export.
    fn from(error: FabError) -> AppError {
        let kind = match error {
            FabError::UnknownLayer(_) | FabError::NothingSelected => AppErrorKind::InvalidEdit,
            FabError::Archive(_) => AppErrorKind::Io,
        };
        AppError::new(kind, error.to_string(), None)
    }
}

/// An I/O failure on `path`.
fn io_error(path: &Path, error: std::io::Error) -> AppError {
    AppError::new(
        AppErrorKind::Io,
        format!("Could not write to {}.", path.display()),
        Some(error.to_string()),
    )
}

/// The output folder the user chose, which must be a full path.
fn output_directory(directory: &str) -> Result<PathBuf, AppError> {
    let directory = directory.trim();
    if directory.is_empty() {
        let message = "Choose an output folder.";
        return Err(AppError::new(AppErrorKind::InvalidEdit, message, None));
    }
    let path = PathBuf::from(directory);
    if !path.is_absolute() {
        let message = "The output folder must be a full path.";
        return Err(AppError::new(AppErrorKind::InvalidEdit, message, None));
    }
    Ok(path)
}

/// Writes `files` into `directory`, creating it when needed, then the zip bundle of them
/// when `bundle` is set. Each file is written atomically.
fn write_package(
    directory: &Path,
    name: &str,
    files: &[FabFile],
    bundle: bool,
    created: Timestamp,
) -> Result<FabricationReport, AppError> {
    fs::create_dir_all(directory).map_err(|error| io_error(directory, error))?;
    for file in files {
        write_atomic_bytes(&directory.join(&file.name), file.contents.as_bytes())?;
    }
    let zip = if bundle {
        let zip_name = tron_fab::bundle_name(name);
        let bytes = tron_fab::bundle(files, created)?;
        write_atomic_bytes(&directory.join(&zip_name), &bytes)?;
        Some(zip_name)
    } else {
        None
    };
    Ok(FabricationReport {
        directory: directory.display().to_string(),
        files: files.iter().map(|file| file.name.clone()).collect(),
        zip,
    })
}

/// Runs the design rules check and reports what the board house might reject.
#[tauri::command]
pub fn check_fabrication_readiness(
    state: State<'_, AppState>,
) -> Result<FabricationReadiness, AppError> {
    state.with_session(|session| {
        let violations = session.drc();
        let board = session.project().board();
        FabricationReadiness::from(tron_fab::readiness(board, &violations))
    })
}

/// Writes the fabrication package of the open board into the chosen folder.
#[tauri::command]
pub fn export_fabrication(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: FabricationSettings,
) -> Result<FabricationReport, AppError> {
    let directory = output_directory(&settings.directory)?;
    let options = FabOptions {
        layers: settings.layers,
        drill: settings.drill,
        bom: settings.bom,
        placement: settings.placement,
        version: app.package_info().version.to_string(),
        created: Timestamp::from_system_time(SystemTime::now()),
    };
    let (name, files) = state.with_session(|session| {
        let project = session.project();
        let name = project.name().to_owned();
        let files = tron_fab::export(project.board(), &name, &options);
        files.map(|files| (name, files))
    })??;
    write_package(&directory, &name, &files, settings.bundle, options.created)
}

/// Opens a folder in the system file manager.
#[tauri::command]
pub fn open_folder(path: String) -> Result<(), AppError> {
    let folder = PathBuf::from(&path);
    if !folder.is_dir() {
        let message = format!("{path} is not a folder.");
        return Err(AppError::new(AppErrorKind::Io, message, None));
    }
    let program = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let spawned = Command::new(program).arg(&folder).spawn();
    let mut child = spawned.map_err(|error| {
        let message = "The folder could not be opened.";
        AppError::new(AppErrorKind::Io, message, Some(error.to_string()))
    })?;
    // The file manager keeps running on its own; reap the launcher when it exits.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_folders_must_be_full_paths() {
        let empty = output_directory("  ").unwrap_err();
        assert_eq!(empty.kind, AppErrorKind::InvalidEdit);
        assert_eq!(empty.message, "Choose an output folder.");
        let relative = output_directory("fab").unwrap_err();
        assert_eq!(relative.message, "The output folder must be a full path.");
        let temp = tempfile::tempdir().unwrap();
        let full = temp.path().display().to_string();
        assert_eq!(output_directory(&full).unwrap(), temp.path());
    }

    #[test]
    fn packages_write_every_file_and_the_bundle() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("fab");
        let files = vec![
            FabFile {
                name: "amp-bom.csv".to_owned(),
                contents: "Reference,Value,Footprint,Quantity\n".to_owned(),
            },
            FabFile {
                name: "amp-F_Cu.gtl".to_owned(),
                contents: "M02*\n".to_owned(),
            },
        ];
        let created = Timestamp::from_system_time(SystemTime::UNIX_EPOCH);
        let report = write_package(&directory, "amp", &files, true, created).unwrap();
        assert_eq!(report.files, ["amp-bom.csv", "amp-F_Cu.gtl"]);
        assert_eq!(report.zip.as_deref(), Some("amp-fab.zip"));
        let gerber = fs::read_to_string(directory.join("amp-F_Cu.gtl")).unwrap();
        assert_eq!(gerber, "M02*\n");
        assert!(directory.join("amp-fab.zip").is_file());
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["zip"], "amp-fab.zip");
    }

    #[test]
    fn export_errors_keep_a_kind_the_ui_maps() {
        let unknown = AppError::from(FabError::UnknownLayer("In3.Cu".to_owned()));
        assert_eq!(unknown.kind, AppErrorKind::InvalidEdit);
        assert_eq!(unknown.message, "The board has no In3.Cu layer to plot.");
    }
}
