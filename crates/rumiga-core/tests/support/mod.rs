// SPDX-License-Identifier: GPL-3.0-only

use std::fs;
use std::path::PathBuf;

fn media_path(env_name: &str, asset_name: &str) -> PathBuf {
    std::env::var_os(env_name).map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets")
                .join(asset_name)
        },
        PathBuf::from,
    )
}

pub fn read_media(env_name: &str, asset_name: &str) -> Vec<u8> {
    let path = media_path(env_name, asset_name);
    fs::read(&path).unwrap_or_else(|error| {
        panic!(
            "could not read required media {asset_name} at {} ({error}); set {env_name} or place the file in ignored assets/",
            path.display()
        )
    })
}
