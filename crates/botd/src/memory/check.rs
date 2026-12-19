//! `botd memory check`: runs the memory protocol's checks against a server
//! and prints each rule, passed, failed or skipped, with why.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use botd_config::Location;
use botd_engine::MemoryTarget;
use botd_memory::check::{AGENT, Cleanup, Outcome, Report, Rule, check};

use crate::exit;
use crate::session::fail;

/// How long each call of the check may take.
const DEADLINE: Duration = Duration::from_secs(10);

pub fn run(server: Option<String>, json: bool, flags: &[String]) -> ExitCode {
    let (paths, effective) = match crate::serve::load("botd", flags) {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    let target = match server {
        Some(url) if url.starts_with("http://") || url.starts_with("https://") => {
            MemoryTarget::Http {
                url,
                tokens: paths.path(Location::MemoryTokens),
            }
        }
        Some(socket) => MemoryTarget::Socket(PathBuf::from(socket)),
        None => match botd_server::memory_target(&paths, &effective.config) {
            Ok(target) => target,
            Err(e) => return fail(e).0,
        },
    };
    let place = match &target {
        MemoryTarget::Socket(path) => path.display().to_string(),
        MemoryTarget::Http { url, .. } => url.clone(),
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => return fail(format!("starting the async runtime: {e}")).0,
    };
    let report = match runtime.block_on(check(target, DEADLINE)) {
        Ok(report) => report,
        Err(e) => return fail(format!("{place}: {e}")).0,
    };
    if json {
        println!(
            "{}",
            serde_json::to_string(&report).expect("a report serializes")
        );
    } else {
        print!("{}", shown(&report, &place));
    }
    if report.passed() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(exit::FAILURE)
    }
}

/// The report as a person reads it.
fn shown(report: &Report, place: &str) -> String {
    let mut out = String::new();
    let server = report.server.as_deref().unwrap_or("a memory server");
    let _ = writeln!(out, "{server} at {place}");
    let _ = writeln!(
        out,
        "offers: {}",
        list(report.offered.iter().map(String::as_str))
    );
    let missing = report.not_offered();
    if !missing.is_empty() {
        let _ = writeln!(out, "does not offer: {}", list(missing.into_iter()));
    }
    out.push('\n');
    let width = Rule::ALL.iter().map(|r| r.name().len()).max().unwrap_or(0);
    let mut counts = [0; 3];
    for finding in &report.findings {
        let (word, n) = match finding.outcome {
            Outcome::Pass => ("pass", 0),
            Outcome::Fail => ("FAIL", 1),
            Outcome::Skip => ("skip", 2),
        };
        counts[n] += 1;
        let _ = writeln!(
            out,
            "{word}  {:width$}  {}",
            finding.rule.name(),
            finding.why
        );
    }
    let _ = writeln!(
        out,
        "\n{} passed, {} failed, {} skipped.",
        counts[0], counts[1], counts[2]
    );
    match &report.cleanup {
        Cleanup::Nothing => {}
        Cleanup::Forgot { count } => {
            let _ = writeln!(out, "Forgot the {count} memories {AGENT} wrote.");
        }
        Cleanup::Left { ids, why } => {
            let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
            let _ = writeln!(
                out,
                "Could not clean up, because {why}: {AGENT}'s mind still holds {}.",
                ids.join(", ")
            );
        }
    }
    out
}

fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.collect();
    if names.is_empty() {
        "nothing".to_owned()
    } else {
        names.join(", ")
    }
}
