//! The scripted provider requests the same read twice. Only the test
//! operator supplies the decisions. The provider never receives a handle.
use super::*;

pub(super) fn serve_reads(listener: &TcpListener, responses: usize) {
    for (index, expected) in [None, Some("denied"), Some("original")]
        .into_iter()
        .take(responses)
        .enumerate()
    {
        let (mut stream, body) = request_with_body(listener);
        let tools = body["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "botd_read"));
        assert!(!tools.iter().any(|t| matches!(
            t["name"].as_str(),
            Some("exec_command" | "shell" | "apply_patch")
        )));
        if let Some(text) = expected {
            let last = body["input"].as_array().unwrap().last().unwrap();
            assert_eq!(last["type"], "function_call_output");
            assert_eq!(last["call_id"], format!("call_{index}"));
            assert_eq!(last["output"], text);
        }
        let n = index + 1;
        let item = if n < 3 {
            json!({"type":"function_call","name":"botd_read","id":format!("fc_{n}"),
                "call_id":format!("call_{n}"),"arguments":json!({"path":"sample"}).to_string()})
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
