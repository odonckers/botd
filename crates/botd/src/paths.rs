//! `bot paths`: where botd's files are on this machine.

use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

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

/// The name a location goes by: its variant in snake case.
fn name(location: Location) -> String {
    let mut out = String::new();
    for (i, c) in format!("{location:?}").chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn dir_name(dir: Dir) -> &'static str {
    match dir {
        Dir::Config => "config",
        Dir::Data => "data",
        Dir::State => "state",
        Dir::Cache => "cache",
        Dir::Runtime => "runtime",
    }
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

pub fn paths(args: &Paths) -> ExitCode {
    let paths = match XdgPaths::from_env() {
        Ok(paths) => paths,
        Err(e) => return fail(e).0,
    };
    if args.json {
        println!("{:#}", as_json(&paths));
    } else {
        print!("{}", as_text(&paths));
    }
    ExitCode::SUCCESS
}

fn as_json(paths: &XdgPaths) -> Value {
    let directories: Map<String, Value> = Dir::ALL
        .iter()
        .map(|d| (dir_name(*d).to_owned(), json!(shown(paths.dir(*d)))))
        .collect();
    let all: Vec<Value> = Location::ALL
        .iter()
        .map(|l| {
            let path = paths.path(*l);
            json!({"name": name(*l), "path": shown(&path), "exists": path.exists()})
        })
        .collect();
    json!({"directories": directories, "paths": all})
}

fn as_text(paths: &XdgPaths) -> String {
    let mut out = String::new();
    let width = Location::ALL
        .iter()
        .map(|l| name(*l).len())
        .max()
        .unwrap_or(0)
        .max("runtime".len());
    for dir in Dir::ALL {
        let _ = writeln!(out, "{:<width$}  {}", dir_name(dir), shown(paths.dir(dir)));
    }
    out.push('\n');
    for location in Location::ALL {
        let path = paths.path(*location);
        let missing = if path.exists() {
            ""
        } else {
            "  (not there yet)"
        };
        let _ = writeln!(
            out,
            "{:<width$}  {}{missing}",
            name(*location),
            shown(&path)
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_go_by_snake_case_names() {
        assert_eq!(name(Location::ConfigFile), "config_file");
        assert_eq!(name(Location::Bots), "bots");
        assert_eq!(name(Location::MemoryMinds), "memory_minds");
    }
}
