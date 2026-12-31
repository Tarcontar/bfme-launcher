//! Works out which files a game with its patch, mod and enhancements consists of, and in which
//! folder each belongs. Needs no Windows registry, Wine or DirectX, as the game is not started.
//!
//! The folders are those of the launcher: `<to>/BFME1`, `<to>/BFME2`, `<to>/RotWK` and
//! `<to>/BFME Workshop/Mods/<mod>`.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, anyhow, bail};

use crate::folder::Wanted;
use crate::util::{self, combine};
use crate::workshop::model::{Entry, Preview, game_name};
use crate::workshop::plan::{compatible, guid_part, resolve_implicit, wanted};

pub const BFME2: i32 = 1;
pub const ROTWK: i32 = 2;

const PATCH: i32 = 0;
const MOD: i32 = 1;
const ENHANCEMENT: i32 = 2;
const MAP_PACK: i32 = 3;

pub const LANGUAGES: [&str; 11] = ["EN", "FR", "DE", "IT", "ES", "SV", "NL", "PL", "NO", "RU", "TR"];

/// What to install. Packages are given by guid.
pub struct Request {
    pub game: i32,
    /// A patch or a mod; without one, the game as it was last patched by EA.
    pub package: Option<String>,
    pub extras: Vec<String>,
    /// One of [`LANGUAGES`].
    pub language: String,
    pub to: String,
    /// The game's user data folder, for map packs.
    pub user_data: Option<String>,
}

pub struct Target {
    pub dir: String,
    pub contents: String,
    pub files: Vec<Wanted>,
    pub is_mod: bool,
}

/// The folders to fill, the games first. `get` looks a package up by `guid` or `guid:version`.
pub fn targets(request: &Request, get: &dyn Fn(&str) -> Result<Entry>) -> Result<Vec<Target>> {
    let mut layers = layers(request, get)?;

    let mut games: BTreeSet<i32> = layers.iter().map(|e| e.game).collect();
    games.insert(request.game);
    if games.contains(&ROTWK) {
        games.insert(BFME2);
    }
    for game in games {
        layers.push(get(&format!("original-{}", game_name(game)))?);
    }

    // Folder -> (names, files). The layers are in order of priority: the first file counts.
    let mut folders: BTreeMap<(bool, String), (Vec<String>, Vec<Wanted>)> = BTreeMap::new();
    for entry in &layers {
        let folder = folders.entry((entry.r#type == MOD, directory(entry, request)?)).or_default();
        let name = if entry.is_base_game() { entry.name.clone() } else { format!("{} {}", entry.name, entry.version) };
        folder.0.insert(0, name);
        for file in entry.files.iter().filter(|f| wanted(f, &request.language)) {
            folder.1.push(Wanted::new(&file.name, &file.url, &file.md5, file.size)?);
        }
    }
    Ok(folders
        .into_iter()
        .map(|((is_mod, dir), (names, files))| Target {
            dir,
            contents: format!("{} [{}]", names.join(" + "), request.language),
            files,
            is_mod,
        })
        .collect())
}

/// Everything on top of the games, in order of priority: enhancements, the package, its patches.
fn layers(request: &Request, get: &dyn Fn(&str) -> Result<Entry>) -> Result<Vec<Entry>> {
    let entry = match &request.package {
        Some(guid) => get(guid)?,
        None => get(&format!("original-{}", game_name(request.game)))?,
    };
    if entry.game != request.game {
        bail!("'{}' is for {}, not for {}.", entry.name, entry.game_name(), game_name(request.game));
    }
    if entry.r#type != PATCH && entry.r#type != MOD {
        bail!("'{}' is neither a patch nor a mod; add it to one instead.", entry.name);
    }

    let mut deps = vec![];
    for d in entry.dependencies.iter().filter(|d| guid_part(d) != entry.guid) {
        deps.push(get(d)?);
    }
    resolve_implicit(&entry, &mut deps, get)?;
    for guid in &request.extras {
        let extra = get(guid)?;
        if extra.r#type != ENHANCEMENT && extra.r#type != MAP_PACK {
            bail!("'{}' is neither an enhancement nor a map pack.", extra.name);
        }
        if !compatible(&extra, &entry, &deps) {
            bail!("'{}' does not work with '{}'.", extra.name, entry.full_name());
        }
        if !deps.iter().any(|d| d.guid == extra.guid) {
            deps.push(extra);
        }
    }
    resolve_implicit(&entry, &mut deps, get)?;

    let (mut layers, deps): (Vec<Entry>, Vec<Entry>) =
        deps.into_iter().filter(|d| !d.is_base_game()).partition(|d| d.r#type == ENHANCEMENT || d.r#type == MAP_PACK);
    if !entry.is_base_game() {
        layers.push(entry);
    }
    layers.extend(deps.into_iter().filter(|d| d.r#type == PATCH));

    if let Some(scripted) = layers.iter().find(|e| e.files.iter().any(|f| f.name == "package.wps")) {
        bail!("'{}' checks a Windows installation with a script, which a files-only install cannot do.", scripted.name);
    }
    Ok(layers)
}

fn directory(entry: &Entry, request: &Request) -> Result<String> {
    Ok(match entry.r#type {
        MOD => {
            let name = util::sanitize_path_chars(&format!("{}-{}", entry.name, entry.guid)).replace(['/', '\\', ':'], "_");
            combine(&[&request.to, "BFME Workshop", "Mods", &name])
        }
        MAP_PACK => {
            let user_data = request.user_data.as_ref().ok_or_else(|| {
                anyhow!("The map pack '{}' goes into the game's user data folder: name one with --user-data.", entry.name)
            })?;
            combine(&[user_data, "Maps", "Workshop"])
        }
        _ => combine(&[&request.to, &entry.game_name()]),
    })
}

/// The package that `text` means: its name, or a part of it that fits only one.
pub fn find<'a>(text: &str, packages: &'a [Preview]) -> Result<&'a Preview> {
    let text = text.to_lowercase();
    let named = |name: &str| packages.iter().find(|p| p.name.to_lowercase() == name);
    if let Some(p) = named(&text).or_else(|| named(&format!("patch {text}"))) {
        return Ok(p);
    }
    let close: Vec<&Preview> = packages.iter().filter(|p| p.name.to_lowercase().contains(&text)).collect();
    match close[..] {
        [] => Err(anyhow!("There is no package named '{text}'. The list command shows them all.")),
        [one] => Ok(one),
        _ => {
            let names: Vec<&str> = close.iter().map(|p| p.name.as_str()).collect();
            Err(anyhow!("'{text}' could be any of these: {}.", names.join(", ")))
        }
    }
}

/// Whether `text` is a guid, or `guid:version`, rather than a name.
pub fn is_guid(text: &str) -> bool {
    let guid = guid_part(text);
    guid.starts_with("official-")
        || guid.starts_with("original-")
        || guid.starts_with("exp-original-")
        || (guid.len() == 36 && guid.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workshop::model::WorkshopFile;

    fn package(guid: &str, game: i32, ty: i32, deps: &[&str], files: &[&str]) -> Entry {
        Entry {
            guid: guid.into(),
            name: guid.to_uppercase(),
            version: "1.0".into(),
            game,
            r#type: ty,
            dependencies: deps.iter().map(|d| d.to_string()).collect(),
            files: files
                .iter()
                .map(|f| {
                    let (name, language) = f.split_once('@').unwrap_or((f, "ALL"));
                    WorkshopFile { name: name.into(), language: language.into(), url: format!("{guid}/{name}"), ..Default::default() }
                })
                .collect(),
            ..Default::default()
        }
    }

    fn get(guid: &str) -> Result<Entry> {
        [
            package("original-BFME1", 0, PATCH, &[], &["ini.big", r"lang\english.big@EN", r"lang\german.big@DE NL", "EALogo.vp6"]),
            package("original-BFME2", 1, PATCH, &[], &["ini.big"]),
            package("original-RotWK", 2, PATCH, &[], &["ini.big"]),
            package("patch", 0, PATCH, &[], &["patch.big", "INI.big"]),
            package("mod", 0, MOD, &["patch:1.0", "hd"], &["mod.big"]),
            package("hd", 0, ENHANCEMENT, &["patch"], &["hd.big", "patch.big"]),
            package("maps", 0, MAP_PACK, &["patch"], &[r"map one\map one.map"]),
            package("other", 0, ENHANCEMENT, &["something-else"], &["other.big"]),
            package("rotwk-patch", 2, PATCH, &[], &["202.big"]),
            package("scripted", 0, MOD, &[], &["package.wps"]),
            package("evil", 0, PATCH, &[], &[r"..\..\evil.big"]),
        ]
        .into_iter()
        .find(|e| e.guid == guid_part(guid))
        .ok_or_else(|| anyhow!("no package {guid}"))
    }

    fn request(game: i32, package: Option<&str>, extras: &[&str]) -> Request {
        Request {
            game,
            package: package.map(Into::into),
            extras: extras.iter().map(|e| e.to_string()).collect(),
            language: "EN".into(),
            to: "/games".into(),
            user_data: Some("/user".into()),
        }
    }

    /// `folder: url url ...` for each folder, with only the files that count.
    fn plan(request: &Request) -> Result<Vec<String>> {
        Ok(targets(request, &get)?
            .iter()
            .map(|t| {
                let mut seen = BTreeSet::new();
                let urls: Vec<&str> = t.files.iter().filter(|f| seen.insert(f.path())).map(|f| f.url.as_str()).collect();
                format!("{}: {}", t.dir.replace('\\', "/"), urls.join(" "))
            })
            .collect())
    }

    #[test]
    fn a_game_in_one_language() {
        assert_eq!(plan(&request(0, None, &[])).unwrap(), [r"/games/BFME1: original-BFME1/ini.big original-BFME1/lang\english.big"]);
        let german = Request { language: "DE".into(), ..request(0, None, &[]) };
        assert_eq!(plan(&german).unwrap(), [r"/games/BFME1: original-BFME1/ini.big original-BFME1/lang\german.big"]);
        assert_eq!(targets(&german, &get).unwrap()[0].contents, "ORIGINAL-BFME1 [DE]");
    }

    #[test]
    fn a_patch_covers_the_game() {
        let r = request(0, Some("patch"), &[]);
        assert_eq!(plan(&r).unwrap(), [r"/games/BFME1: patch/patch.big patch/INI.big original-BFME1/lang\english.big"]);
        assert_eq!(targets(&r, &get).unwrap()[0].contents, "ORIGINAL-BFME1 + PATCH 1.0 [EN]");
    }

    #[test]
    fn a_mod_brings_its_patch_and_enhancements() {
        assert_eq!(
            plan(&request(0, Some("mod"), &[])).unwrap(),
            [
                r"/games/BFME1: hd/hd.big hd/patch.big patch/INI.big original-BFME1/lang\english.big",
                "/games/BFME Workshop/Mods/MOD-mod: mod/mod.big",
            ]
        );
    }

    #[test]
    fn the_witch_king_needs_an_unpatched_bfme2() {
        assert_eq!(
            plan(&request(ROTWK, Some("rotwk-patch"), &[])).unwrap(),
            ["/games/BFME2: original-BFME2/ini.big", "/games/RotWK: rotwk-patch/202.big original-RotWK/ini.big"]
        );
    }

    #[test]
    fn map_packs_go_to_the_user_data() {
        let r = request(0, Some("patch"), &["maps"]);
        assert_eq!(plan(&r).unwrap()[1], r"/user/Maps/Workshop: maps/map one\map one.map");
        assert!(plan(&Request { user_data: None, ..r }).unwrap_err().to_string().contains("--user-data"));
    }

    #[test]
    fn refuses_what_does_not_fit() {
        for (game, package, extras) in [
            (0, Some("patch"), &["other"][..]),
            (0, Some("patch"), &["mod"]),
            (0, Some("hd"), &[]),
            (0, Some("rotwk-patch"), &[]),
            (0, Some("scripted"), &[]),
            (0, Some("evil"), &[]),
            (0, Some("missing"), &[]),
        ] {
            assert!(plan(&request(game, package, extras)).is_err(), "{package:?} {extras:?}");
        }
    }

    #[test]
    fn finds_packages_by_name() {
        let names = ["Patch 1.09", "Patch 1.09 HD", "Edain", "Edain Unchained", "Ennorath"];
        let packages: Vec<Preview> = names.iter().map(|n| Preview { name: n.to_string(), ..Default::default() }).collect();
        assert_eq!(find("1.09", &packages).unwrap().name, "Patch 1.09");
        assert_eq!(find("edain", &packages).unwrap().name, "Edain");
        assert_eq!(find("enno", &packages).unwrap().name, "Ennorath");
        assert!(find("eda", &packages).unwrap_err().to_string().contains("Edain, Edain Unchained"));
        assert!(find("2.22", &packages).is_err());
        assert!(is_guid("official-2:9.0.0") && is_guid("4ae751aa-2df4-4bfd-8ba0-1d21c3d80152") && !is_guid("Edain"));
    }
}
