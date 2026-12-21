use super::*;
use botd_harness::domain::NativeThreadRef;
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const SCRIPT: &str = "BOTD_CODEX_RESTART_SCRIPT";
const THREAD: &str = "persisted-thread-42";

// Keep libtest's stdout off the wire. Only the script writes to the stderr pipe.
fn serve(script: &str) {
    let mut input = io::stdin().lock().lines();
    let mut read = || serde_json::from_str::<Value>(&input.next().unwrap().unwrap()).unwrap();
    let mut request = value(0);
    request["params"]["threadId"] = json!(THREAD);
    assert_eq!(read(), request);

    let mut reply = value(1);
    reply["result"]["thread"]["id"] = json!(if script == "wrong" { "other" } else { THREAD });
    writeln!(io::stderr(), "{reply}").unwrap();
    if script != "wrong" {
        let mut prompt = value(2);
        prompt["params"]["threadId"] = json!(THREAD);
        writeln!(io::stderr(), "{prompt}").unwrap();
        if script == "eof" {
            return;
        }
        assert_eq!(read(), json!({"id":7,"result":{"decision":"decline"}}));
    }
    assert!(input.next().is_none(), "unexpected reply or fallback");
}

fn run(path: &Path, script: &str, stale: Option<&Arc<Prompt>>) -> Option<Arc<Prompt>> {
    let native: NativeThreadRef = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let (resume, request) = Resume::request(1, &native.0).unwrap();
    let mut child = Command::new(env::current_exe().unwrap())
        .args(["--exact", "protocol::tests::restart::resume_after_eof"])
        .env_clear()
        .env(SCRIPT, script)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stderr.take().unwrap()).lines();

    // Supervise independently so a blocked read or write ends when the child dies.
    thread::scope(|scope| {
        let exchange = scope.spawn(move || {
            writeln!(input, "{request}").unwrap();
            let mut connection = resume.finish(&output.next().unwrap().unwrap())?;
            assert!(connection.start_turn("turn-a"));
            let prompt = connection
                .receive(&output.next().unwrap().unwrap())
                .unwrap();
            if let Some(old) = stale {
                assert!(connection.answer(old, Decision::Accept).is_none());
                let denial = connection.answer(&prompt, Decision::Decline).unwrap();
                writeln!(input, "{denial}").unwrap();
            } else {
                assert!(output.next().is_none());
                connection.disconnect();
                assert!(connection.answer(&prompt, Decision::Accept).is_none());
            }
            Some(prompt)
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                let result = exchange.join().unwrap();
                assert!(status.success(), "{script} child failed: {status}");
                return result;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("{script} child timed out");
            }
            thread::sleep(Duration::from_millis(10));
        }
    })
}

#[test]
fn resume_after_eof() {
    if let Ok(script) = env::var(SCRIPT) {
        return serve(&script);
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("native.json");
    let native = NativeThreadRef(THREAD.to_owned());
    fs::write(&path, serde_json::to_vec(&native).unwrap()).unwrap();

    let stale = run(&path, "eof", None).unwrap();
    run(&path, "decline", Some(&stale)).unwrap();
    assert!(run(&path, "wrong", None).is_none());
}
