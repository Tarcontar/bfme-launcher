//! Port of WorkshopKit (the parts the launcher uses).

pub mod hashes;
#[cfg(feature = "gui")]
mod local;
pub mod model;
pub mod plan;
#[cfg(feature = "gui")]
pub mod script;
#[cfg(feature = "gui")]
pub mod sync;

use anyhow::{Result, anyhow};

use crate::http;
#[cfg(feature = "gui")]
pub use local::*;
use model::{Entry, Preview};

pub const SERVER_HOST: &str = "https://bfmeladder.com";
pub const FILES_HOST: &str = "https://workshop-files.bfmeladder.com";

pub const IGNORED_GAME_FILES: &[&str] = &[
    "_zzlotr.big",
    "cs01.vp6",
    "nlc_logo.vp6",
    "te_logo.vp6",
    "newlinelogo.vp6",
    "ealogo.vp6",
    "242.vp6",
    "intel.vp6",
    "thx.vp6",
    "mod.txt",
    "timer_frame.png",
];

// ---------------------------------------------------------------------------
// HTTP API (HttpUtils / DownloadManager / QueryManager)

fn api_url(path: &str, params: &[(&str, String)]) -> String {
    let mut url = format!("{SERVER_HOST}/api/{path}");
    if !params.is_empty() {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in params {
            ser.append_pair(k, if v.is_empty() { "~" } else { v });
        }
        url.push('?');
        url.push_str(&ser.finish());
    }
    url
}

const AUTH_HEADERS: &[(&str, &str)] = &[("AuthAccountUuid", "unauthenticated"), ("AuthAccountPassword", "")];

pub fn download(guid: &str) -> Result<Entry> {
    let entry: Option<Entry> = http::get_json(&api_url("workshop/download", &[("guid", guid.into())]), AUTH_HEADERS)?;
    entry.filter(|e| !e.guid.is_empty()).ok_or_else(|| anyhow!("The package {guid} was not found on the workshop."))
}

pub fn base_game(game: usize) -> Result<Entry> {
    download(&format!("original-{}", model::game_name(game as i32)))
}

pub fn query(keyword: &str, game: i32, ty: i32, sort_mode: i32, page: i32) -> Result<Vec<Preview>> {
    let url = api_url(
        "workshop/query",
        &[
            ("keyword", keyword.into()),
            ("game", game.to_string()),
            ("type", ty.to_string()),
            ("sortMode", sort_mode.to_string()),
            ("page", page.to_string()),
        ],
    );
    Ok(http::get_json::<Option<Vec<Preview>>>(&url, AUTH_HEADERS)?.unwrap_or_default())
}
