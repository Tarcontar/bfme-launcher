//! The command line: installs the files of a game, with a patch or mod, into a folder.

use std::io::{IsTerminal, Write};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};

use crate::files_only::{self, BFME2, LANGUAGES, ROTWK, Request};
use crate::folder::{Plan, RECORD};
use crate::util::{self, combine};
use crate::workshop::model::{Preview, game_name};
use crate::{http, workshop};

const USAGE: &str = "\
Installs the files of the Battle for Middle-earth games into a folder, without starting them.

Usage:
  bfme-launcher install <game> --to <folder> [options]
  bfme-launcher list <game> [text]      Show the patches, mods, enhancements and map packs

Games: bfme1, bfme2, rotwk (which also installs bfme2)

Options:
  --to <folder>         The games go into BFME1, BFME2 and RotWK in this folder
  --patch <package>     Install a patch
  --mod <package>       Install a mod, with the patch it needs
  --add <package>       Add an enhancement or a map pack; can be repeated
  --lang <code>         EN (default), FR, DE, IT, ES, SV, NL, PL, NO, RU or TR
  --user-data <folder>  The game's user data folder, where map packs go
  --replace             Replace files that are in the way and were not installed by this program
  --dry-run             Only show what would happen

A package is a name (\"2.22\", \"Edain\") or the guid that the list shows.
Running the same command again repairs the files. Another patch or mod takes the place of the
last one. Files that this program did not install are never deleted.
";

pub fn run(args: &[String]) -> ExitCode {
    let command = match parse(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Error: {e:#}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let result = match command {
        Command::Help => {
            print!("{USAGE}");
            Ok(())
        }
        Command::Version => {
            println!("bfme-launcher {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::List { game, text } => list(game, &text),
        Command::Install(options) => install(options),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    List { game: i32, text: String },
    Install(Install),
}

#[derive(Debug, Default, PartialEq)]
struct Install {
    game: i32,
    to: String,
    patch: Option<String>,
    mod_: Option<String>,
    add: Vec<String>,
    language: String,
    user_data: Option<String>,
    replace: bool,
    dry_run: bool,
}

fn parse(args: &[String]) -> Result<Command> {
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h" || a == "help") {
        return Ok(Command::Help);
    }
    let game = |arg: Option<&String>| match arg.map(|a| a.to_lowercase()).as_deref() {
        Some("bfme1" | "bfme") => Ok(0),
        Some("bfme2") => Ok(BFME2),
        Some("rotwk") => Ok(ROTWK),
        Some(other) => Err(anyhow!("'{other}' is not a game.")),
        None => Err(anyhow!("Which game?")),
    };
    match args[0].as_str() {
        "--version" | "-V" => Ok(Command::Version),
        "list" => Ok(Command::List { game: game(args.get(1))?, text: args[2.min(args.len())..].join(" ") }),
        "install" => {
            let mut out = Install { game: game(args.get(1))?, language: "EN".into(), ..Default::default() };
            let mut rest = args[2..].iter();
            while let Some(option) = rest.next() {
                let mut value = || rest.next().cloned().filter(|v| !v.is_empty()).ok_or_else(|| anyhow!("{option} needs a value."));
                match option.as_str() {
                    "--to" => out.to = absolute(&value()?)?,
                    "--patch" => out.patch = Some(value()?),
                    "--mod" => out.mod_ = Some(value()?),
                    "--add" => out.add.push(value()?),
                    "--lang" => out.language = value()?.to_uppercase(),
                    "--user-data" => out.user_data = Some(absolute(&value()?)?),
                    "--replace" => out.replace = true,
                    "--dry-run" => out.dry_run = true,
                    other => bail!("'{other}' is not an option."),
                }
            }
            if out.to.is_empty() {
                bail!("Install where? Name a folder with --to.");
            }
            if out.patch.is_some() && out.mod_.is_some() {
                bail!("A mod brings the patch it needs; use either --patch or --mod.");
            }
            if !LANGUAGES.contains(&out.language.as_str()) {
                bail!("'{}' is not one of the languages {}.", out.language, LANGUAGES.join(", "));
            }
            Ok(Command::Install(out))
        }
        other => bail!("'{other}' is not a command."),
    }
}

fn absolute(path: &str) -> Result<String> {
    let path = std::path::absolute(path).with_context(|| format!("'{path}' is not a usable folder"))?;
    Ok(util::trim_end_seps(&path.to_string_lossy()).to_string())
}

/// Every package for a game.
fn packages(game: i32) -> Result<Vec<Preview>> {
    let mut all: Vec<Preview> = vec![];
    // The server decides how many fit on a page, and answers with an empty one after the last.
    for page in 0.. {
        let next = workshop::query("", game, -1, 0, page)?;
        if next.iter().all(|p| all.iter().any(|a| a.guid == p.guid)) {
            break;
        }
        all.extend(next);
    }
    Ok(all)
}

fn kind(ty: i32) -> &'static str {
    match ty {
        0 => "patch",
        1 => "mod",
        2 => "enhancement",
        3 => "map pack",
        _ => "other",
    }
}

fn list(game: i32, text: &str) -> Result<()> {
    let text = text.to_lowercase();
    let mut packages = packages(game)?;
    packages.retain(|p| p.name.to_lowercase().contains(&text));
    packages.sort_by_key(|p| (p.r#type, p.name.to_lowercase()));
    for p in &packages {
        println!("{:<11}  {:<44}  {:<12}  {:>9}  {}", kind(p.r#type), p.name, p.version, size(p.size), p.guid);
    }
    if packages.is_empty() {
        eprintln!("Nothing found.");
    }
    Ok(())
}

fn install(options: Install) -> Result<()> {
    // The names are only looked up if there are any.
    let named = options.patch.iter().chain(&options.mod_).chain(&options.add).any(|p| !files_only::is_guid(p));
    let packages = if named { packages(options.game)? } else { vec![] };
    let guid = |text: &String, types: &[i32]| -> Result<String> {
        if files_only::is_guid(text) {
            return Ok(text.clone());
        }
        let fitting: Vec<Preview> = packages.iter().filter(|p| types.contains(&p.r#type)).cloned().collect();
        Ok(files_only::find(text, &fitting)?.guid.clone())
    };
    let package = match (&options.patch, &options.mod_) {
        (Some(p), _) => Some(guid(p, &[0])?),
        (None, Some(m)) => Some(guid(m, &[1])?),
        (None, None) => None,
    };
    let extras = options.add.iter().map(|e| guid(e, &[2, 3])).collect::<Result<_>>()?;
    let request = Request {
        game: options.game,
        package,
        extras,
        language: options.language,
        to: options.to,
        user_data: options.user_data,
    };

    let mut plans = vec![];
    let mut mods = vec![];
    let mut in_the_way = 0;
    for target in files_only::targets(&request, &workshop::download)? {
        println!("{}\n  {}", target.dir, target.contents);
        let plan = Plan::new(&target.dir, &target.contents, target.files)?;
        if !plan.before().is_empty() && plan.before() != target.contents {
            println!("  replaces {}", plan.before());
        }
        println!("  {} files to download ({}), {} to delete", plan.download.len(), size(plan.download_size()), plan.remove.len());
        if !plan.replace.is_empty() {
            println!("  {} files in the way: {}", plan.replace.len(), some(&plan.replace));
        }
        let archives: Vec<String> = plan.others.iter().filter(|f| f.ends_with(".big")).cloned().collect();
        if !archives.is_empty() {
            println!("  Note: the game also loads the {} archives that others put here: {}", archives.len(), some(&archives));
        }
        in_the_way += plan.replace.len();
        if target.is_mod {
            mods.push(target.dir);
        }
        plans.push(plan);
    }
    if request.game == BFME2 && request.package.is_some() && util::exists(&combine(&[&request.to, &game_name(ROTWK), RECORD])) {
        println!("Note: the RotWK in this folder needs an unpatched BFME2. Another --to keeps them apart.");
    }
    if options.dry_run {
        return Ok(());
    }
    if in_the_way > 0 && !options.replace {
        bail!("{in_the_way} files are in the way that this program did not install. Nothing was changed. Use --replace to replace them.");
    }

    let mut progress = Progress::new(plans.iter().map(Plan::download_size).sum());
    for plan in plans {
        plan.apply(&|url, to, report| http::get_file(url, to, |p| { report(p); Ok(()) }), &mut |file, percent| {
            progress.show(file.path(), file.size, percent);
        })?;
    }
    progress.finish();
    println!("Done.");
    for dir in mods {
        println!("The mod is loaded with: -mod \"{dir}\"");
    }
    Ok(())
}

/// The first few of a list.
fn some(files: &[String]) -> String {
    let more = if files.len() > 5 { ", ..." } else { "" };
    format!("{}{more}", files[..files.len().min(5)].join(", "))
}

fn size(bytes: i64) -> String {
    let (n, unit) = match bytes {
        1_000_000_000.. => (bytes as f64 / 1e9, "GB"),
        1_000_000.. => (bytes as f64 / 1e6, "MB"),
        _ => (bytes as f64 / 1e3, "KB"),
    };
    format!("{n:.1} {unit}")
}

/// One line that keeps changing on a terminal, otherwise a line for each file.
struct Progress {
    total: i64,
    done: i64,
    current: Option<(String, i64)>,
    live: bool,
}

impl Progress {
    fn new(total: i64) -> Self {
        Progress { total, done: 0, current: None, live: std::io::stderr().is_terminal() }
    }

    fn show(&mut self, path: &str, bytes: i64, percent: i32) {
        if self.current.as_ref().is_none_or(|(p, _)| p != path) {
            self.done += self.current.take().map_or(0, |(_, bytes)| bytes);
            self.current = Some((path.to_string(), bytes));
            if !self.live {
                eprintln!("{path} ({})", size(bytes));
            }
        }
        if self.live {
            let done = self.done + bytes * percent as i64 / 100;
            let name = path.chars().rev().take(48).collect::<Vec<_>>().into_iter().rev().collect::<String>();
            eprint!("\r\x1b[K{} of {}  {name}", size(done), size(self.total));
            let _ = std::io::stderr().flush();
        }
    }

    fn finish(&self) {
        if self.live && self.current.is_some() {
            eprintln!();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Result<Command> {
        parse(&line.split(' ').filter(|a| !a.is_empty()).map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn reads_commands() {
        assert_eq!(parsed("").unwrap(), Command::Help);
        assert_eq!(parsed("install bfme1 --help").unwrap(), Command::Help);
        assert_eq!(parsed("list bfme2").unwrap(), Command::List { game: 1, text: String::new() });
        assert_eq!(parsed("list RotWK age of").unwrap(), Command::List { game: 2, text: "age of".into() });
        let Command::Install(i) = parsed("install rotwk --patch 2.02 --lang de --add a --add b --to games/ --dry-run").unwrap() else {
            panic!("not an installation");
        };
        assert_eq!((i.game, i.patch.as_deref(), i.language.as_str(), i.add.len(), i.dry_run, i.replace), (2, Some("2.02"), "DE", 2, true, false));
        assert!(std::path::Path::new(&i.to).is_absolute() && i.to.ends_with("games"));
    }

    #[test]
    fn refuses_unclear_commands() {
        for line in [
            "remove bfme1",
            "list",
            "install",
            "install generals --to x",
            "install bfme1",
            "install bfme1 --to",
            "install bfme1 --to x --lang xx",
            "install bfme1 --to x --patch a --mod b",
            "install bfme1 --to x --force",
        ] {
            assert!(parsed(line).is_err(), "{line}");
        }
    }

    #[test]
    fn sizes() {
        assert_eq!((size(500), size(2_500_000), size(3_260_000_000)), ("0.5 KB".into(), "2.5 MB".into(), "3.3 GB".into()));
    }
}
