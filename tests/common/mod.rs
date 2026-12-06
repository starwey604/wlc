// SPDX-License-Identifier: Apache-2.0
use std::path::{Path, PathBuf};

/// Integration tests support both a nested compiler (CI) and sibling checkouts.
pub fn wirelink_root() -> PathBuf {
    if let Some(path) = std::env::var_os("WIRELINK_SOURCE_DIR") {
        return path.into();
    }
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    if parent.join("include/wirelink").is_dir() {
        parent.into()
    } else {
        parent.join("wirelink")
    }
}
