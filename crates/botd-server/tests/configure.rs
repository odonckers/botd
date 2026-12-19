//! `configure` over the wire: the person's change is made on the files and
//! logged, and the server says what a refused change was.

mod support;

use botd_domain::{ConfigChange, ConfigFile, ConfigOutcome};
use botd_protocol::{ErrorCode, RequestBody, ResponseBody, ServerFrame};
use support::*;

#[test]
fn fake_harness() {
    support::fake_harness();
}

fn set(key: &str, value: &str) -> RequestBody {
    RequestBody::Configure {
        change: ConfigChange::Set {
            file: ConfigFile::Settings,
            key: key.to_owned(),
            value: value.to_owned(),
        },
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_persons_change_is_made_on_the_file_and_a_wrong_one_is_an_invalid_config() {
    let server = Running::start().await;
    match ask(&server, set("schedule.missed", "skip")).await {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Configured {
                outcome: ConfigOutcome::Changed { diff },
            } => assert!(diff.contains("missed"), "{diff}"),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
    let file = server
        .paths
        .dir(botd_config::Dir::Config)
        .join("config.toml");
    assert!(
        std::fs::read_to_string(file)
            .unwrap()
            .contains("missed = \"skip\"")
    );
    match ask(&server, set("schedule.missed", "maybe")).await {
        ServerFrame::Error(e) => assert_eq!(e.code, ErrorCode::InvalidConfig, "{e:?}"),
        other => panic!("{other:?}"),
    }
    server.stop().await;
}
