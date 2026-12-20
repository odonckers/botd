//! `botd paths`: where botd's files are on this machine.

use std::fmt::Write as _;
use std::process::ExitCode;

use botd_config::value::StoreDatabase;
use botd_config::{Dir, Location, XdgPaths};
use clap::Args;
use serde_json::{Map, Value, json};

use crate::session::fail;

#[derive(Args)]
pub struct Paths {
    /// Print JSON.
    #[arg(long)]
    json: bool,
}

/// The URL of the user's own database, when `store.database` names one. A
/// configuration that does not load leaves the managed folder as the answer:
/// this command is how a person finds the files that hold it.
fn own_database(paths: &XdgPaths, flags: &[String]) -> Option<String> {
    let loaded = crate::config::load(paths, flags).ok()?;
    match loaded.config.store.database {
        StoreDatabase::Url(url) => Some(url),
        StoreDatabase::Managed => None,
    }
}

pub fn paths(args: &Paths, flags: &[String]) -> ExitCode {
    let paths = match XdgPaths::from_env() {
        Ok(paths) => paths,
        Err(e) => return fail(e).0,
    };
    let database = own_database(&paths, flags);
    if args.json {
        println!("{:#}", as_json(&paths, database.as_deref()));
    } else {
        print!("{}", as_text(&paths, database.as_deref()));
    }
    ExitCode::SUCCESS
}

fn as_json(paths: &XdgPaths, database: Option<&str>) -> Value {
    let directories: Map<String, Value> = Dir::ALL
        .iter()
        .map(|d| {
            (
                d.name().to_owned(),
                json!(paths.dir(*d).display().to_string()),
            )
        })
        .collect();
    let all: Vec<Value> = Location::ALL
        .iter()
        .map(|&location| {
            if let (Location::Database, Some(url)) = (location, database) {
                return json!({"name": location.name(), "url": url});
            }
            let path = paths.path(location);
            json!({
                "name": location.name(),
                "path": path.display().to_string(),
                "exists": path.exists(),
            })
        })
        .collect();
    json!({"directories": directories, "paths": all})
}

fn as_text(paths: &XdgPaths, database: Option<&str>) -> String {
    let width = Location::ALL
        .iter()
        .map(|l| l.name().len())
        .chain(Dir::ALL.iter().map(|d| d.name().len()))
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for dir in Dir::ALL {
        let _ = writeln!(out, "{:<width$}  {}", dir.name(), paths.dir(dir).display());
    }
    out.push('\n');
    for &location in Location::ALL {
        let path = paths.path(location);
        let line = match (location, database) {
            (Location::Database, Some(url)) => format!("{url}  (your own server)"),
            _ if path.exists() => path.display().to_string(),
            _ => format!("{}  (not there yet)", path.display()),
        };
        let _ = writeln!(out, "{:<width$}  {line}", location.name());
    }
    out
}
