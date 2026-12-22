// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Named, private desktop state files. Only names and metadata cross HTTP.

use super::{
    ApiCommand, ApiJsonResponse, AppState, Json, MediaStore, State, StatusCode, StorageError,
    api_error_response, api_ok_response, storage_error_response,
};
use rumiga_api::{LoadStateRequest, SaveStateRequest, SavedState};
use rumiga_core::emulator::SuspendedMachine;
use std::{fs, io, path::PathBuf, time::UNIX_EPOCH};

pub const SUFFIX: &str = ".rumiga-state";

fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Debug)]
pub struct Slot(PathBuf);

impl Slot {
    pub fn new(store: &MediaStore, name: &str) -> Option<Self> {
        valid_name(name).then(|| Self(store.root().join(format!("{name}{SUFFIX}"))))
    }

    fn check(&self) -> Result<(), StorageError> {
        match fs::symlink_metadata(&self.0) {
            Ok(meta) if meta.is_file() => Ok(()),
            Ok(_) => Err(StorageError::AccessDenied),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(StorageError::NotFound),
            Err(error) => Err(StorageError::Io(error)),
        }
    }

    pub fn save(&self, frozen: &SuspendedMachine, overwrite: bool) -> ApiJsonResponse {
        let result = match self.check() {
            Ok(()) if overwrite => rumiga_desktop::save_state(&self.0, frozen),
            Ok(()) => return storage_error_response(&StorageError::AlreadyExists),
            Err(StorageError::NotFound) => rumiga_desktop::save_new_state(&self.0, frozen),
            Err(error) => return storage_error_response(&error),
        };
        match result {
            Ok(()) => api_ok_response(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                storage_error_response(&StorageError::AlreadyExists)
            }
            Err(error) => storage_error_response(&StorageError::Io(error)),
        }
    }

    pub fn load(&self) -> Result<SuspendedMachine, ApiJsonResponse> {
        self.check()
            .map_err(|error| storage_error_response(&error))?;
        rumiga_desktop::load_state(&self.0).map_err(|error| match error.kind() {
            io::ErrorKind::InvalidData => api_error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_machine_state_file",
                "The saved state is damaged or incompatible with this version.",
            ),
            io::ErrorKind::NotFound => storage_error_response(&StorageError::NotFound),
            _ => storage_error_response(&StorageError::Io(error)),
        })
    }
}

fn catalog(store: &MediaStore) -> io::Result<Vec<SavedState>> {
    let mut states = Vec::new();
    for entry in fs::read_dir(store.root())? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str().and_then(|s| s.strip_suffix(SUFFIX)) else {
            continue;
        };
        if !valid_name(name) || !entry.file_type()?.is_file() {
            continue;
        }
        let metadata = entry.metadata()?;
        let modified = metadata
            .modified()?
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        states.push(SavedState {
            name: name.to_owned(),
            size: metadata.len(),
            modified_unix_ms: u64::try_from(modified.as_millis()).unwrap_or(u64::MAX),
        });
    }
    states.sort_by(|a, b| {
        b.modified_unix_ms
            .cmp(&a.modified_unix_ms)
            .then(a.name.cmp(&b.name))
    });
    Ok(states)
}

pub async fn list(State(store): State<MediaStore>) -> ApiJsonResponse {
    match tokio::task::spawn_blocking(move || catalog(&store)).await {
        Ok(Ok(states)) => api_ok_response(states),
        Ok(Err(error)) => storage_error_response(&StorageError::Io(error)),
        Err(error) => storage_error_response(&StorageError::Io(io::Error::other(error))),
    }
}

fn invalid_name() -> ApiJsonResponse {
    api_error_response(
        StatusCode::BAD_REQUEST,
        "invalid_state_name",
        "Use 1–64 ASCII letters, digits, underscores or hyphens, starting with a letter or digit.",
    )
}

pub async fn save(
    State(app): State<AppState>,
    Json(body): Json<SaveStateRequest>,
) -> ApiJsonResponse {
    let Some(slot) = Slot::new(&app.media_store, &body.name) else {
        return invalid_name();
    };
    app.machine
        .command(ApiCommand::SaveState {
            slot,
            overwrite: body.overwrite,
        })
        .await
}

pub async fn load(
    State(app): State<AppState>,
    Json(body): Json<LoadStateRequest>,
) -> ApiJsonResponse {
    let Some(slot) = Slot::new(&app.media_store, &body.name) else {
        return invalid_name();
    };
    app.machine.command(ApiCommand::LoadState(slot)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_named_regular_state_files_are_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let store = MediaStore::new(dir.path(), 1024).unwrap();
        for bad in [
            "",
            ".",
            "..",
            "/foo",
            "a/b",
            "a\\b",
            "foo.rom",
            "slot.rumiga-state",
            "-1",
            &"x".repeat(65),
        ] {
            assert!(Slot::new(&store, bad).is_none());
        }
        fs::write(dir.path().join("disk.adf"), [1]).unwrap();
        fs::create_dir(dir.path().join("directory.rumiga-state")).unwrap();
        fs::write(dir.path().join("A_1-2.rumiga-state"), [2]).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("disk.adf", dir.path().join("link.rumiga-state")).unwrap();
            let link = Slot::new(&store, "link").unwrap();
            assert!(matches!(link.check(), Err(StorageError::AccessDenied)));
        }
        let files = store.list("/").unwrap();
        assert!(
            files
                .files
                .iter()
                .all(|file| file.is_directory || !file.name.ends_with(SUFFIX))
        );
        let states = catalog(&store).unwrap();
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].name, "A_1-2");
        assert_eq!(states[0].size, 1);
    }
}
