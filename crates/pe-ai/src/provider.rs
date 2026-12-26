//! The provider interface: one question with pictures, one JSON answer.
//!
//! A [`Request`] can only carry [`Preview`]s, so nothing but small, metadata-free JPEGs can be
//! sent. Requests are built from measurements and setting values; file names, camera data and
//! the photo's location never go into them.

use std::collections::VecDeque;
use std::sync::Mutex;

use anyhow::{Result, bail};
use serde_json::Value;

use crate::preview::Preview;

/// A labelled picture in a request.
#[derive(Clone, Debug)]
pub struct Picture {
    /// What the picture is, e.g. "Current render".
    pub label: String,
    pub preview: Preview,
}

/// One question to a model.
#[derive(Clone, Debug)]
pub struct Request {
    pub system: String,
    pub pictures: Vec<Picture>,
    pub text: String,
    /// JSON Schema the answer must follow (objects with `additionalProperties: false`).
    pub schema: Value,
    pub max_tokens: u32,
    /// Answer at once: a local model that thinks first can think until nothing is left for the answer.
    /// The hosted models keep their own way.
    pub quick: bool,
}

/// A model's answer.
#[derive(Clone, Debug)]
pub struct Reply {
    /// The answer, parsed.
    pub json: Value,
    /// The model that answered, as the provider reports it.
    pub model: String,
}

/// A source of answers: a hosted model, a local one, or the mock.
pub trait Provider: Send + Sync {
    /// Short name for reports, e.g. "anthropic (claude-opus-5-5)".
    fn name(&self) -> String;
    fn ask(&self, request: &Request) -> Result<Reply>;
}

/// Answers from a script, and remembers every request. For tests, and to try AI features
/// without any model.
#[derive(Default)]
pub struct MockProvider {
    replies: Mutex<VecDeque<Value>>,
    requests: Mutex<Vec<Request>>,
}

impl MockProvider {
    /// A mock that gives these answers in order.
    pub fn new(replies: impl IntoIterator<Item = Value>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
        }
    }

    /// Every request asked so far.
    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().expect("not poisoned").clone()
    }
}

impl Provider for MockProvider {
    fn name(&self) -> String {
        "mock".to_owned()
    }

    fn ask(&self, request: &Request) -> Result<Reply> {
        self.requests
            .lock()
            .expect("not poisoned")
            .push(request.clone());
        match self.replies.lock().expect("not poisoned").pop_front() {
            Some(json) => Ok(Reply {
                json,
                model: "mock".to_owned(),
            }),
            None => bail!("the mock provider has no more answers"),
        }
    }
}

/// The schema without the ranges of its numbers, which Claude's structured outputs refuse. Whoever
/// asks checks the numbers anyway.
pub fn without_ranges(schema: &Value) -> Value {
    match schema {
        Value::Object(fields) => {
            let number = matches!(
                fields.get("type").and_then(Value::as_str),
                Some("integer" | "number")
            );
            fields
                .iter()
                .filter(|(name, _)| !(number && ["minimum", "maximum"].contains(&name.as_str())))
                .map(|(name, value)| (name.clone(), without_ranges(value)))
                .collect::<serde_json::Map<_, _>>()
                .into()
        }
        Value::Array(items) => items.iter().map(without_ranges).collect(),
        other => other.clone(),
    }
}

/// Parses a JSON answer from model text, tolerating a Markdown code fence around it.
pub fn parse_json_text(text: &str) -> Result<Value> {
    let trimmed = text.trim();
    let inner = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
        .unwrap_or(trimmed);
    serde_json::from_str(inner.trim()).map_err(|e| {
        let shown: String = trimmed.chars().take(200).collect();
        anyhow::anyhow!("the model did not answer with valid JSON ({e}): {shown}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_read_with_or_without_a_code_fence() {
        assert_eq!(parse_json_text(" {\"a\": 1} ").unwrap()["a"], 1);
        assert_eq!(parse_json_text("```json\n{\"a\": 2}\n```").unwrap()["a"], 2);
        assert!(parse_json_text("I think you should").is_err());
    }

    #[test]
    fn only_the_ranges_of_numbers_leave_a_schema() {
        let schema = serde_json::json!({"type": "object", "required": ["minimum"], "properties": {
            "minimum": {"type": "integer", "minimum": -100, "maximum": 100, "description": "x"}}});
        let bare = serde_json::json!({"type": "object", "required": ["minimum"], "properties": {
            "minimum": {"type": "integer", "description": "x"}}});
        assert_eq!(without_ranges(&schema), bare);
    }

    #[test]
    fn the_mock_answers_in_order_and_records_requests() {
        let mock = MockProvider::new([serde_json::json!({"n": 1})]);
        let request = Request {
            system: "s".into(),
            pictures: Vec::new(),
            text: "t".into(),
            schema: serde_json::json!({}),
            max_tokens: 100,
            quick: false,
        };
        assert_eq!(mock.ask(&request).unwrap().json["n"], 1);
        assert!(mock.ask(&request).is_err());
        assert_eq!(mock.requests().len(), 2);
    }
}
