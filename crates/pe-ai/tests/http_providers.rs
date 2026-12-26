//! The network clients, each against a local stand-in server that records the request and
//! answers like the real service. No real service is contacted.
#![cfg(feature = "http")]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use pe_ai::http::{Anthropic, Gemini, OpenAiCompatible};
use pe_ai::{Picture, Preview, Provider, Request};
use pe_core::image::RgbImage;
use serde_json::{Value, json};

/// Claude's client against a stand-in: a test key, no retries.
fn claude(key: &str, url: String) -> Anthropic {
    Anthropic {
        client: anthropic::ClientBuilder::new()
            .api_key(key)
            .base_url(url)
            .max_retries(0)
            .build()
            .unwrap(),
        model: Anthropic::DEFAULT_MODEL.into(),
    }
}

/// A whole Messages API answer, as the SDK reads it.
fn claude_answer(stop_reason: &str, text: &str) -> Value {
    let content = if text.is_empty() {
        json!([])
    } else {
        json!([{"type": "text", "text": text}])
    };
    json!({"id": "msg_test", "type": "message", "role": "assistant",
           "model": "claude-opus-5-5", "content": content, "stop_reason": stop_reason,
           "stop_sequence": null, "usage": {"input_tokens": 10, "output_tokens": 5}})
}

struct Recorded {
    request_line: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Recorded {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Serves one request on a free local port with `answer`; returns the base URL and a receiver
/// for what was asked.
fn stand_in(status: u16, answer: Value) -> (String, mpsc::Receiver<Recorded>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request_line = String::new();
        reader.read_line(&mut request_line).unwrap();
        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            let (k, v) = line.split_once(':').unwrap();
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
        let length: usize = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, v)| v.parse().unwrap());
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let text = answer.to_string();
        let mut stream = stream;
        write!(
            stream,
            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
            text.len()
        )
        .unwrap();
        send.send(Recorded {
            request_line: request_line.trim_end().to_owned(),
            headers,
            body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        })
        .unwrap();
    });
    (url, receive)
}

fn request() -> Request {
    let picture = RgbImage::filled(120, 80, [0.2, 0.3, 0.4]);
    Request {
        system: "You review photo edits.".into(),
        pictures: vec![Picture {
            label: "The photo now".into(),
            preview: Preview::of(&picture, 768).unwrap(),
        }],
        text: "Suggest changes.".into(),
        schema: json!({"type": "object", "properties": {"ok": {"type": "boolean"}},
                       "required": ["ok"], "additionalProperties": false}),
        max_tokens: 2000,
        quick: false,
    }
}

#[test]
fn anthropic_sends_the_preview_and_schema_and_reads_the_json_answer() {
    let (url, recorded) = stand_in(200, claude_answer("end_turn", "{\"ok\": true}"));
    let provider = claude("test-key", url);
    let request = request();
    let reply = provider.ask(&request).unwrap();
    assert_eq!(reply.json["ok"], true);
    let r = recorded.recv().unwrap();
    assert_eq!(r.request_line, "POST /v1/messages HTTP/1.1");
    // The SDK sends an API key as a bearer credential.
    assert_eq!(r.header("authorization"), Some("Bearer test-key"));
    assert!(r.header("anthropic-version").is_some_and(|v| !v.is_empty()));
    assert_eq!(
        r.header("anthropic-beta"),
        Some("server-side-fallback-2026-07-01")
    );
    assert_eq!(r.body["fallbacks"], "default");
    assert_eq!(r.body["model"], "claude-opus-5-5");
    assert_eq!(r.body["output_config"]["format"]["type"], "json_schema");
    let image = &r.body["messages"][0]["content"][1];
    assert_eq!(image["type"], "image");
    assert_eq!(image["source"]["media_type"], "image/jpeg");
    assert_eq!(
        image["source"]["data"],
        request.pictures[0].preview.base64()
    );
    assert!(
        !r.body.to_string().contains("test-key"),
        "the key is only in a header"
    );
}

#[test]
fn anthropic_reports_a_refusal_instead_of_reading_it() {
    let (url, _recorded) = stand_in(200, claude_answer("refusal", ""));
    let provider = claude("k", url);
    let error = provider.ask(&request()).unwrap_err().to_string();
    assert!(error.contains("declined"), "{error}");
}

#[test]
fn an_openai_compatible_server_gets_a_data_url_and_needs_no_key() {
    let (url, recorded) = stand_in(
        200,
        json!({"model": "llava", "choices": [{"finish_reason": "stop",
               "message": {"role": "assistant", "content": "```json\n{\"ok\": false}\n```"}}]}),
    );
    let provider = OpenAiCompatible {
        api_key: None,
        model: "llava".into(),
        base_url: format!("{url}/v1"),
        temperature: Some(0.0),
        schema_in_text: false,
        thinks: false,
    };
    let request = request();
    let reply = provider.ask(&request).unwrap();
    assert_eq!(reply.json["ok"], false);
    let r = recorded.recv().unwrap();
    assert_eq!(r.request_line, "POST /v1/chat/completions HTTP/1.1");
    assert_eq!(r.header("authorization"), None);
    assert_eq!(r.body["messages"][0]["role"], "system");
    let url = r.body["messages"][1]["content"][1]["image_url"]["url"]
        .as_str()
        .unwrap();
    assert_eq!(
        url,
        format!(
            "data:image/jpeg;base64,{}",
            request.pictures[0].preview.base64()
        )
    );
    assert_eq!(r.body["response_format"]["json_schema"]["strict"], true);
    assert_eq!(r.body["temperature"], 0.0);
    // Left out unless given: some hosted models refuse it.
    let plain = OpenAiCompatible {
        temperature: None,
        ..provider
    };
    let body = plain.body(&request);
    assert!(body.get("temperature").is_none());
    // Told not to think first only when the question asks for it.
    let quick = Request {
        quick: true,
        ..request.clone()
    };
    assert!(body.get("reasoning_effort").is_none());
    assert_eq!(plain.body(&quick)["reasoning_effort"], "none");
    let question = |body: &Value| body["messages"][1]["content"][2]["text"].to_string();
    assert!(!question(&body).contains("JSON Schema"));
    // Hermes Agent ignores response_format, so the schema is in the question too.
    let hermes = OpenAiCompatible {
        schema_in_text: true,
        ..plain
    };
    assert!(question(&hermes.body(&request)).contains("JSON Schema"));
    assert!(hermes.body(&quick).get("reasoning_effort").is_none());
    // OpenAI's own models refuse `max_tokens`, and their thinking counts too.
    let openai = OpenAiCompatible {
        thinks: true,
        ..hermes
    };
    assert_eq!(body["max_tokens"], request.max_tokens);
    let body = openai.body(&request);
    assert!(body.get("max_tokens").is_none());
    assert!(body["max_completion_tokens"].as_u64().unwrap() > u64::from(request.max_tokens));
    assert_eq!(body["reasoning_effort"], "low");
    assert_eq!(openai.body(&quick)["reasoning_effort"], "low");
}

#[test]
fn geminis_key_and_model_are_checked_without_a_picture() {
    let check = |status, answer| {
        let (url, asked) = stand_in(status, answer);
        let gemini = Gemini {
            api_key: "g-key".into(),
            model: "gemini-test".into(),
            base_url: url,
        };
        let result = gemini.check().map_err(|e| e.to_string());
        let asked = asked.recv().unwrap();
        assert_eq!(
            asked.request_line,
            "GET /v1beta/models/gemini-test HTTP/1.1"
        );
        assert_eq!(asked.header("x-goog-api-key"), Some("g-key"));
        result
    };
    check(200, json!({"name": "models/gemini-test"})).unwrap();
    let wrong = json!({"error": {"code": 400, "details": [{"reason": "API_KEY_INVALID"}]}});
    let error = check(400, wrong).unwrap_err();
    assert!(
        error.contains("key was not accepted") && !error.contains("g-key"),
        "{error}"
    );
    assert!(
        check(404, json!({}))
            .unwrap_err()
            .contains("no model gemini-test")
    );
    assert!(check(500, json!({})).unwrap_err().contains("error 500"));
}

#[test]
fn gemini_puts_the_key_in_a_header_and_the_picture_inline() {
    let (url, recorded) = stand_in(
        200,
        json!({"modelVersion": "gemini-test", "candidates": [{"finishReason": "STOP",
               "content": {"parts": [{"text": "{\"ok\": true}"}]}}]}),
    );
    let provider = Gemini {
        api_key: "g-key".into(),
        model: "gemini-test".into(),
        base_url: url,
    };
    let request = request();
    assert_eq!(provider.ask(&request).unwrap().json["ok"], true);
    let r = recorded.recv().unwrap();
    assert_eq!(
        r.request_line,
        "POST /v1beta/models/gemini-test:generateContent HTTP/1.1"
    );
    assert_eq!(r.header("x-goog-api-key"), Some("g-key"));
    let part = &r.body["contents"][0]["parts"][1]["inline_data"];
    assert_eq!(part["mime_type"], "image/jpeg");
    assert_eq!(part["data"], request.pictures[0].preview.base64());
    assert_eq!(
        r.body["generationConfig"]["responseMimeType"],
        "application/json"
    );
}

#[test]
fn an_error_status_is_reported_with_the_services_message() {
    let (url, _recorded) = stand_in(
        401,
        json!({"type": "error", "error": {"type": "authentication_error",
               "message": "invalid x-api-key"}}),
    );
    let provider = claude("wrong", url);
    let error = provider.ask(&request()).unwrap_err().to_string();
    assert!(
        error.contains("401") && error.contains("invalid x-api-key"),
        "{error}"
    );
}

#[test]
fn a_hermes_server_may_be_anywhere_but_its_key_is_not_sent_in_the_clear() {
    use pe_ai::http::{check_server, hermes_url};
    for (typed, url) in [
        ("http://localhost:8642", "http://localhost:8642/v1"),
        (" http://192.168.1.5:8642/ ", "http://192.168.1.5:8642/v1"),
        ("http://nas.local:8642/v1", "http://nas.local:8642/v1"),
        (
            "https://hermes.example/api/v1",
            "https://hermes.example/api/v1",
        ),
        ("http://[::1]:8642", "http://[::1]:8642/v1"),
    ] {
        assert_eq!(hermes_url(typed).unwrap(), url);
    }
    for refused in [
        "http://hermes.example:8642",
        "http://8.8.8.8",
        "http://localhost.example",
        "ftp://localhost",
        "localhost:8642",
        "https://user:pass@hermes.example",
        "",
    ] {
        assert!(hermes_url(refused).is_err(), "{refused}");
    }
    let (url, asked) = stand_in(401, json!({"error": "no"}));
    let error = check_server(&url, "k3y").unwrap_err().to_string();
    assert!(
        error.contains("key was not accepted") && !error.contains("k3y"),
        "{error}"
    );
    let asked = asked.recv().unwrap();
    assert_eq!(asked.request_line, "GET /models HTTP/1.1");
    assert_eq!(asked.header("authorization"), Some("Bearer k3y"));
    let (url, _asked) = stand_in(200, json!({"data": []}));
    check_server(&url, "k3y").unwrap();
    assert!(check_server("http://127.0.0.1:1/v1", "k").is_err());
}
