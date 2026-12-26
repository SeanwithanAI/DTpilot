//! Choosing the AI provider from the command line (Phase 4): `--ai claude`, `--ai
//! claude-code` (the owner's Claude subscription), `--ai ollama` (a local model), `--ai hermes` (the
//! owner's Hermes Agent), or `--ai mock:FILE` (answers replayed from a JSON list, to try the
//! commands without any model). The network providers exist only in a build with the `ai` feature.

use std::path::Path;

use anyhow::{Context, Result, bail};
use pe_ai::{MockProvider, Provider};

/// The local model the owner chose (2026-12-22).
#[cfg(feature = "ai")]
pub const DEFAULT_LOCAL_MODEL: &str = "gemma4:12b";
/// Ollama's OpenAI-compatible endpoint.
#[cfg(feature = "ai")]
pub const DEFAULT_OLLAMA_URL: &str = "http://localhost:11434/v1";

/// The API server of a Hermes Agent on this machine (`hermes gateway`).
#[cfg(feature = "ai")]
pub const DEFAULT_HERMES_URL: &str = "http://localhost:8642";

/// The provider named by `--ai`, with `--ai-model`, `--ai-url` and `--ai-key-file` if given.
pub fn provider(
    spec: &str,
    model: Option<&str>,
    url: Option<&str>,
    key_file: Option<&Path>,
) -> Result<Box<dyn Provider>> {
    anyhow::ensure!(
        key_file.is_none() || spec == "hermes",
        "--ai-key-file is only for hermes"
    );
    if let Some(file) = spec.strip_prefix("mock:") {
        let text = std::fs::read_to_string(Path::new(file))
            .with_context(|| format!("cannot read the mock answers {file}"))?;
        let answers: Vec<serde_json::Value> = serde_json::from_str(&text)
            .with_context(|| format!("{file} is not a JSON list of answers"))?;
        return Ok(Box::new(MockProvider::new(answers)));
    }
    network(spec, model, url, key_file)
}

#[cfg(feature = "ai")]
fn network(
    spec: &str,
    model: Option<&str>,
    url: Option<&str>,
    key_file: Option<&Path>,
) -> Result<Box<dyn Provider>> {
    use pe_ai::claude_code::ClaudeCode;
    use pe_ai::http::{Anthropic, OpenAiCompatible, check_server, hermes_url};
    match spec {
        "claude" | "anthropic" => {
            let mut claude = Anthropic::from_env(model.unwrap_or(Anthropic::DEFAULT_MODEL))?;
            if let Some(url) = url {
                claude.client = claude.client.to_builder().base_url(url).build()?;
            }
            Ok(Box::new(claude))
        }
        "ollama" | "local" => Ok(Box::new(OpenAiCompatible {
            api_key: None,
            model: model.unwrap_or(DEFAULT_LOCAL_MODEL).to_owned(),
            base_url: url.unwrap_or(DEFAULT_OLLAMA_URL).to_owned(),
            temperature: Some(0.0),
            schema_in_text: false,
        })),
        "claude-code" => Ok(Box::new(ClaudeCode::new(
            model.unwrap_or(Anthropic::DEFAULT_MODEL),
        ))),
        "hermes" => {
            let key = match key_file {
                Some(file) => std::fs::read_to_string(file)
                    .with_context(|| format!("cannot read the key file {}", file.display()))?,
                None => std::env::var("API_SERVER_KEY").context(
                    "Hermes needs its API server's key: --ai-key-file, or API_SERVER_KEY as in \
                     ~/.hermes/.env",
                )?,
            };
            let key = key.trim().to_owned();
            anyhow::ensure!(!key.is_empty(), "the Hermes key is empty");
            let base_url = hermes_url(url.unwrap_or(DEFAULT_HERMES_URL))?;
            // Before any photo is edited: a wrong key would only show as "the AI did not answer".
            check_server(&base_url, &key).context("Hermes")?;
            Ok(Box::new(OpenAiCompatible {
                api_key: Some(key),
                model: model.unwrap_or("hermes-agent").to_owned(),
                base_url,
                temperature: None,
                schema_in_text: true,
            }))
        }
        other => bail!(
            "unknown AI provider `{other}`: use claude, claude-code, ollama, hermes or mock:FILE"
        ),
    }
}

#[cfg(not(feature = "ai"))]
fn network(
    spec: &str,
    _model: Option<&str>,
    _url: Option<&str>,
    _key_file: Option<&Path>,
) -> Result<Box<dyn Provider>> {
    match spec {
        "claude" | "anthropic" | "claude-code" | "ollama" | "local" | "hermes" => bail!(
            "this dtpilot was built without AI, so it cannot contact `{spec}`: build it with \
             `cargo build -p pe-cli --features ai` (only mock:FILE works without it)"
        ),
        other => bail!(
            "unknown AI provider `{other}`: use claude, claude-code, ollama, hermes or mock:FILE"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mock_reads_its_answers_and_unknown_providers_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("answers.json");
        std::fs::write(&file, r#"[{"n": 1}]"#).unwrap();
        let mock = provider(&format!("mock:{}", file.display()), None, None, None).unwrap();
        assert_eq!(mock.name(), "mock");
        assert!(provider("mock:/nonexistent/answers.json", None, None, None).is_err());
        let error = provider("gpt-who", None, None, None)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("unknown AI provider"), "{error}");
    }

    #[cfg(not(feature = "ai"))]
    #[test]
    fn without_the_feature_no_network_provider_exists() {
        let error = provider("ollama", None, None, None)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("--features ai"), "{error}");
    }
}
