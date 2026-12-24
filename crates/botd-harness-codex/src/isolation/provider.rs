//! The scripted provider issues two file requests. Only the test
//! operator supplies the decisions. The provider never receives a handle.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};

struct Request<'a> {
    stream: &'a TcpStream,
    deadline: Instant,
}

impl Read for Request<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let left = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(std::io::ErrorKind::TimedOut)?;
        self.stream.set_read_timeout(Some(left))?;
        self.stream.read(out)
    }
}

pub(crate) fn request_with_body(listener: &TcpListener) -> (TcpStream, Value) {
    let start = Instant::now();
    let stream = loop {
        if let Ok((stream, _)) = listener.accept() {
            break stream;
        }
        assert!(start.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(10));
    };
    stream.set_nonblocking(false).unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let request = Request {
        stream: &stream,
        deadline: Instant::now() + Duration::from_secs(5),
    };
    let mut reader = BufReader::new(request).take(32 * 1024);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("POST /v1/responses "));
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = Some(n.trim().parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; length.filter(|len| *len <= 1_048_576).unwrap()];
    reader.into_inner().read_exact(&mut body).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    (stream, body)
}

pub(crate) fn serve_reads(listener: &TcpListener, responses: usize) {
    serve_file(listener, responses, "sample", None, false, false);
}

pub(crate) fn serve_file(
    listener: &TcpListener,
    responses: usize,
    path: &str,
    content: Option<&str>,
    edit: bool,
    check: bool,
) {
    let (name, arguments, outcome) = if check {
        ("botd_check", json!({"path":path}), "syntax OK")
    } else if let Some(body) = content {
        (
            if edit { "botd_edit" } else { "botd_create" },
            json!({"path":path,"content":body}),
            if edit { "edited" } else { "created" },
        )
    } else {
        ("botd_read", json!({"path":path}), "original")
    };
    for (index, expected) in [
        None,
        Some(if edit { "original" } else { "denied" }),
        Some(outcome),
    ]
    .into_iter()
    .take(responses)
    .enumerate()
    {
        let (mut stream, body) = request_with_body(listener);
        let tools = body["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "botd_read"));
        assert_eq!(
            tools.iter().any(|t| t["name"] == "botd_create"),
            content.is_some() && !edit
        );
        assert_eq!(
            tools.iter().any(|t| t["name"] == "botd_edit"),
            edit || check
        );
        assert_eq!(tools.iter().any(|t| t["name"] == "botd_check"), check);
        assert!(!tools.iter().any(|t| matches!(
            t["name"].as_str(),
            Some("exec_command" | "shell" | "apply_patch")
        )));
        if let Some(text) = expected {
            let last = body["input"].as_array().unwrap().last().unwrap();
            assert!(
                last["type"] == "function_call_output"
                    && last["call_id"] == format!("call_{index}")
                    && last["output"] == text,
                "unexpected sample tool result"
            );
        }
        let n = index + 1;
        let item = if edit && n == 1 {
            json!({"type":"function_call","name":"botd_read","id":"fc_1",
                "call_id":"call_1","arguments":json!({"path":path}).to_string()})
        } else if n < 3 {
            json!({"type":"function_call","name":name,"id":format!("fc_{n}"),
                "call_id":format!("call_{n}"),"arguments":arguments.to_string()})
        } else {
            json!({"type":"message","id":"msg","role":"assistant",
                "content":[{"type":"output_text","text":"Done"}]})
        };
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        for event in [
            json!({"type":"response.created","response":{"id":"r","status":"in_progress"}}),
            json!({"type":"response.output_item.added","item":item,"output_index":0}),
            json!({"type":"response.output_item.done","item":item,"output_index":0}),
            json!({"type":"response.completed","response":{"id":"r","status":"completed","output":[item]}}),
        ] {
            write!(
                stream,
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
            .unwrap();
        }
    }
}
