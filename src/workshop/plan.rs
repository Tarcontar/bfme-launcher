//! Which packages and files belong to an installation. Shared by the launcher's sync and the
//! files-only install; nothing here touches the disk or the network.

use std::collections::HashSet;

use anyhow::Result;

use super::IGNORED_GAME_FILES;
use super::model::{Entry, WorkshopFile};
use crate::util;

/// The guid of a `guid` or `guid:version` reference.
pub fn guid_part(s: &str) -> &str {
    s.split(':').next().unwrap_or(s)
}

/// Whether an enhancement or map pack says it works with `entry` or one of its dependencies.
pub fn compatible(package: &Entry, entry: &Entry, deps: &[Entry]) -> bool {
    std::iter::once(entry).chain(deps).any(|e| {
        let versioned = format!("{}:{}", e.guid, e.version);
        package.dependencies.iter().any(|d| *d == e.guid || *d == versioned)
    })
}

/// Adds the dependencies of `deps`, and theirs, to `deps`.
pub fn resolve_implicit(entry: &Entry, deps: &mut Vec<Entry>, get: &dyn Fn(&str) -> Result<Entry>) -> Result<()> {
    let mut asked = HashSet::new();
    loop {
        let missing: Vec<String> = deps
            .iter()
            .flat_map(|x| x.dependencies.iter())
            .filter(|x| guid_part(x) != entry.guid && !deps.iter().any(|y| guid_part(x) == y.guid) && !asked.contains(*x))
            .cloned()
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        for d in missing {
            if !deps.iter().any(|y| guid_part(&d) == y.guid) {
                deps.push(get(&d)?);
            }
            asked.insert(d);
        }
    }
}

/// Whether a file is installed for `language` (a code such as `EN`).
pub fn wanted(file: &WorkshopFile, language: &str) -> bool {
    !IGNORED_GAME_FILES.contains(&util::file_name(&file.name).to_lowercase().as_str())
        && (file.language.is_empty() || file.language == "ALL" || file.language.split(' ').any(|l| l == language))
}
