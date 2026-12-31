//! macOS: games are installed but not started, so there is no Wine or Proton to set up. Only the
//! folder that stands in for the Wine prefix is left, for the registry and the user data.

use std::path::{Path, PathBuf};

use crate::util;

pub fn prefix_dir() -> PathBuf {
    Path::new(&util::exe_dir()).join("prefix")
}

/// The games' user data folders (maps, Options.ini) are in here.
pub fn app_data_dir() -> String {
    prefix_dir().join("AppData/Roaming").to_string_lossy().into_owned()
}

pub fn ensure_ready(_progress: &dyn Fn(i32, &str)) -> anyhow::Result<()> {
    Ok(())
}
