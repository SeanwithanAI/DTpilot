//! Network clients for hosted and local models (feature `http`). Each sends one request with
//! the previews as base64 JPEG and asks for JSON that follows the request's schema. Keys are
//! sent only in headers, never in the URL or the body. Claude goes through Anthropic's official
//! SDK; the others are plain HTTP.

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use crate::provider::{Provider, Reply, Request, parse_json_text, without_ranges};

fn client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .context("cannot set up the HTTP client")
}

fn post(request: reqwest::blocking::RequestBuilder, body: &Value, who: &str) -> Result<Value> {
    let response = request
        .json(body)
        .send()
        .with_context(|| format!("cannot reach {who}"))?;
    let status = response.status();
    let text = response.text().unwrap_or_default();
    ensure!(
        status.is_success(),
        "{who} answered {status}: {}",
        text.chars().take(500).collect::<String>()
    );
    serde_json::from_str(&text).with_context(|| format!("{who} did not answer with JSON"))
}

/// Claude, through Anthropic's official Rust SDK: its client finds the
/// credentials itself (`ANTHROPIC_API_KEY`, or a browser sign-in with `ant auth login`), retries
/// what is worth retrying, and sends the API version it was built for. The SDK is async; each
/// request runs on a small runtime of its own, so the rest of dtpilot stays synchronous.
pub struct Anthropic {
    pub client: anthropic::Client,
    pub model: String,
}

/// Models that take server-side refusal fallbacks.
const FALLBACK_MODELS: [&str; 6] = [
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-sonnet-5-5",
    "claude-fable-5-2",
    "claude-fable-5-1",
    "claude-fable-5",
];

impl Anthropic {
    pub const DEFAULT_MODEL: &'static str = "claude-opus-5-5";

    /// A client with the credentials the SDK finds in the environment or a sign-in profile.
    pub fn from_env(model: impl Into<String>) -> Result<Self> {
        let client = anthropic::Client::from_env().context(
            "no Claude credentials: sign in with `ant auth login`, or set ANTHROPIC_API_KEY",
        )?;
        Ok(Self {
            client,
            model: model.into(),
        })
    }

    /// The request as the SDK's parameters: the system text, each picture after its label as a
    /// base64 JPEG, the question, and the answer's JSON Schema as structured output; refusal
    /// fallbacks (`fallbacks: "default"`) for the models that take them.
    pub fn params(
        &self,
        request: &Request,
    ) -> anthropic::types::beta::messages::MessageCreateParams {
        use anthropic::types::beta::messages::{
            BetaBase64ImageSourceMediaType, BetaContentBlockParam, BetaFallbacksParam,
            BetaImageBlockParam, BetaJsonOutputFormat, BetaMessageParam, BetaOutputConfig,
            MessageCreateParams,
        };
        let mut content: Vec<BetaContentBlockParam> = Vec::new();
        for picture in &request.pictures {
            content.push(BetaContentBlockParam::text(picture.label.clone()));
            content.push(
                BetaImageBlockParam::from_bytes(
                    picture.preview.jpeg.clone(),
                    BetaBase64ImageSourceMediaType::Jpeg,
                )
                .into(),
            );
        }
        content.push(BetaContentBlockParam::text(request.text.clone()));
        let mut params = MessageCreateParams::new(
            self.model.clone(),
            [BetaMessageParam::user(content)],
            i64::from(request.max_tokens),
        )
        .system(request.system.clone())
        .output_config(
            BetaOutputConfig::new()
                .format(BetaJsonOutputFormat::new(without_ranges(&request.schema))),
        );
        if FALLBACK_MODELS.contains(&self.model.as_str()) {
            params = params
                .add_beta("server-side-fallback-2026-07-01")
                .fallbacks(BetaFallbacksParam::Default);
        }
        params
    }
}

impl Provider for Anthropic {
    fn name(&self) -> String {
        format!("anthropic ({})", self.model)
    }

    fn ask(&self, request: &Request) -> Result<Reply> {
        use anthropic::types::beta::messages::BetaStopReason;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("cannot start the runtime for Claude's client")?;
        let message = runtime
            .block_on(async {
                self.client
                    .beta()
                    .messages()
                    .create(self.params(request))
                    .await
            })
            .map_err(|e| anyhow::anyhow!("Anthropic: {e}"))?;
        match message.stop_reason {
            Some(BetaStopReason::Refusal) => bail!("the model declined the request"),
            Some(BetaStopReason::MaxTokens) => bail!("the answer was cut off at the token limit"),
            _ => {}
        }
        Ok(Reply {
            json: parse_json_text(&message.text())?,
            model: message.model.to_string(),
        })
    }
}

/// An OpenAI-compatible chat completions endpoint: OpenAI itself, or a local server such as
/// Ollama (`http://localhost:11434/v1`) or llama.cpp's (`http://localhost:8080/v1`).
pub struct OpenAiCompatible {
    /// Not needed by most local servers.
    pub api_key: Option<String>,
    pub model: String,
    pub base_url: String,
    /// Sent only if given: some hosted models refuse it. 0 makes a local model's answers
    /// steadier, though not strictly repeatable.
    pub temperature: Option<f32>,
    /// Also write the answer's schema into the question, for a server that ignores
    /// `response_format` (Hermes Agent).
    pub schema_in_text: bool,
    /// OpenAI's own models, which think first: `max_tokens` is called `max_completion_tokens` there and
    /// counts the thinking.
    pub thinks: bool,
}

/// Room for thinking on top of the answer, where a service counts both. Only a limit: what is not
/// used is not billed.
const THINKING_TOKENS: u32 = 16_000;

impl OpenAiCompatible {
    pub const DEFAULT_URL: &'static str = "https://api.openai.com/v1";
    /// OpenAI's model "to balance intelligence and cost" (its docs, 2026-12-26).
    pub const DEFAULT_MODEL: &'static str = "gpt-6.2-sol";

    pub fn body(&self, request: &Request) -> Value {
        let mut content = Vec::new();
        for picture in &request.pictures {
            content.push(json!({"type": "text", "text": picture.label}));
            content.push(json!({
                "type": "image_url",
                "image_url": {"url": format!("data:image/jpeg;base64,{}", picture.preview.base64())}
            }));
        }
        let mut text = request.text.clone();
        if self.schema_in_text {
            text.push_str(&format!(
                "\n\nAnswer with only a JSON object that follows this JSON Schema, and use no tools:\n{}",
                request.schema
            ));
        }
        content.push(json!({"type": "text", "text": text}));
        let mut body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": request.system},
                {"role": "user", "content": content}
            ],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "answer", "strict": true, "schema": request.schema}
            }
        });
        if self.thinks {
            body["max_completion_tokens"] = json!(request.max_tokens + THINKING_TOKENS);
            // A short look at one picture; the levels differ by model, but all have this one.
            body["reasoning_effort"] = json!("low");
        } else {
            body["max_tokens"] = json!(request.max_tokens);
            // Ollama's word for it. Hermes, which needs the schema in the text, picks its model itself.
            if request.quick && !self.schema_in_text {
                body["reasoning_effort"] = json!("none");
            }
        }
        if let Some(t) = self.temperature {
            body["temperature"] = json!(t);
        }
        body
    }
}

impl Provider for OpenAiCompatible {
    fn name(&self) -> String {
        format!("openai-compatible ({} at {})", self.model, self.base_url)
    }

    fn ask(&self, request: &Request) -> Result<Reply> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let mut call = client()?.post(url);
        if let Some(key) = &self.api_key {
            call = call.bearer_auth(key);
        }
        let answer = post(call, &self.body(request), &self.base_url)?;
        let choice = &answer["choices"][0];
        if choice["finish_reason"] == "length" {
            bail!("the answer was cut off at the token limit");
        }
        let message = &choice["message"];
        if let Some(refusal) = message["refusal"].as_str() {
            bail!("the model declined: {refusal}");
        }
        let text = message["content"]
            .as_str()
            .context("the answer has no message content")?;
        Ok(Reply {
            json: parse_json_text(text)?,
            model: answer["model"].as_str().unwrap_or(&self.model).to_owned(),
        })
    }
}

/// The base address (`…/v1`) of a Hermes Agent's API server from what the owner typed: this machine,
/// another one at home, or a cloud server. The key goes with every request, so a server outside
/// the home network must use https.
pub fn hermes_url(typed: &str) -> Result<String> {
    let typed = typed.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(typed)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .with_context(|| format!("`{typed}` is not an address like http://localhost:8642"))?;
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "leave the user name and password out of the address"
    );
    let host = url.host_str().unwrap_or_default();
    let at_home = match host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private(),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unique_local(),
        Err(_) => host == "localhost" || host.ends_with(".local"),
    };
    ensure!(
        url.scheme() == "https" || at_home,
        "{host} is outside your home network: use an https address, or the key could be read on the way"
    );
    Ok(if matches!(url.path(), "" | "/") {
        format!("{typed}/v1")
    } else {
        typed.to_owned()
    })
}

/// Asks the server for its models, which sends no picture: whether it is there and takes the key.
pub fn check_server(base_url: &str, key: &str) -> Result<()> {
    let answer = client()?
        .get(format!("{base_url}/models"))
        .bearer_auth(key)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .map_err(|_| anyhow::anyhow!("no answer from {base_url} (is the API server running?)"))?;
    match answer.status().as_u16() {
        200..=299 => Ok(()),
        401 | 403 => bail!("the key was not accepted by {base_url}"),
        code => bail!("{base_url} answered with error {code}"),
    }
}

/// Google's Gemini API (`generateContent`).
pub struct Gemini {
    pub api_key: String,
    pub model: String,
    pub base_url: String,
}

impl Gemini {
    pub const DEFAULT_URL: &'static str = "https://generativelanguage.googleapis.com";
    /// Google's fast model for general use (its docs, 2026-12-26).
    pub const DEFAULT_MODEL: &'static str = "gemini-helium";

    /// Asks for the model's description, which sends no picture: whether the key and the model are right.
    pub fn check(&self) -> Result<()> {
        let base = self.base_url.trim_end_matches('/');
        let answer = client()?
            .get(format!("{base}/v1beta/models/{}", self.model))
            .header("x-goog-api-key", &self.api_key)
            .timeout(Duration::from_secs(10))
            .send()
            .map_err(|_| anyhow::anyhow!("no answer from {base}"))?;
        let status = answer.status().as_u16();
        // Google answers a wrong key with 400 and this reason.
        let refused = matches!(status, 401 | 403)
            || status == 400
                && answer
                    .text()
                    .unwrap_or_default()
                    .contains("API_KEY_INVALID");
        ensure!(!refused, "the key was not accepted by {base}");
        ensure!(status != 404, "{base} has no model {}", self.model);
        ensure!(
            (200..300).contains(&status),
            "{base} answered with error {status}"
        );
        Ok(())
    }

    pub fn body(&self, request: &Request) -> Value {
        let mut parts = Vec::new();
        for picture in &request.pictures {
            parts.push(json!({"text": picture.label}));
            parts.push(json!({
                "inline_data": {"mime_type": "image/jpeg", "data": picture.preview.base64()}
            }));
        }
        parts.push(json!({"text": request.text}));
        json!({
            "systemInstruction": {"parts": [{"text": request.system}]},
            "contents": [{"role": "user", "parts": parts}],
            "generationConfig": {
                "maxOutputTokens": request.max_tokens + THINKING_TOKENS,
                "responseMimeType": "application/json",
                "responseJsonSchema": request.schema
            }
        })
    }
}

impl Provider for Gemini {
    fn name(&self) -> String {
        format!("gemini ({})", self.model)
    }

    fn ask(&self, request: &Request) -> Result<Reply> {
        let url = format!(
            "{}/v1beta/models/{}:generateContent",
            self.base_url.trim_end_matches('/'),
            self.model
        );
        let call = client()?.post(url).header("x-goog-api-key", &self.api_key);
        let answer = post(call, &self.body(request), "Gemini")?;
        let candidate = &answer["candidates"][0];
        match candidate["finishReason"].as_str() {
            Some("MAX_TOKENS") => bail!("the answer was cut off at the token limit"),
            Some("SAFETY") | Some("PROHIBITED_CONTENT") => bail!("the model declined the request"),
            _ => {}
        }
        let text: String = candidate["content"]["parts"]
            .as_array()
            .context("the answer has no content")?
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect();
        Ok(Reply {
            json: parse_json_text(&text)?,
            model: answer["modelVersion"]
                .as_str()
                .unwrap_or(&self.model)
                .to_owned(),
        })
    }
}
