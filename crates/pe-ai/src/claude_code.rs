//! Claude through the owner's own Claude Code (feature `http`): for a claude.ai subscription,
//! which the API does not take. dtpilot starts the installed `claude` in print mode and never sees
//! its sign-in: `claude` signs in by itself (`claude auth login`). The question goes in on
//! standard input, so no picture is written to disk. It runs without tools, MCP servers, or the
//! owner's settings, and saves no session.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::provider::{Provider, Reply, Request, without_ranges};

/// The installed Claude Code and the model to ask.
pub struct ClaudeCode {
    pub program: PathBuf,
    pub model: String,
    /// An answer that takes longer is given up.
    pub timeout: Duration,
}

/// Credentials that would be used, and billed, in place of the subscription.
const OTHER_CREDENTIALS: [&str; 3] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_PROFILE",
];

impl ClaudeCode {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            program: "claude".into(),
            model: model.into(),
            timeout: Duration::from_secs(180),
        }
    }

    fn command(&self, request: &Request) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(["-p", "--input-format", "stream-json"])
            .args(["--output-format", "stream-json", "--verbose"])
            .args(["--model", &self.model])
            .args(["--system-prompt", &request.system])
            .args([
                "--json-schema",
                &without_ranges(&request.schema).to_string(),
            ])
            .args(["--tools", "", "--setting-sources", ""])
            .args(["--strict-mcp-config", "--restricted"])
            .arg("--no-session-persistence")
            // Not in the photos' folder: Claude Code tells the model where it runs.
            .current_dir("/");
        for name in OTHER_CREDENTIALS {
            command.env_remove(name);
        }
        command
    }
}

/// The question as one line of Claude Code's streaming input.
fn message(request: &Request) -> Value {
    let mut content = Vec::new();
    for picture in &request.pictures {
        content.push(json!({"type": "text", "text": picture.label}));
        content.push(json!({"type": "image", "source": {
            "type": "base64", "media_type": "image/jpeg", "data": picture.preview.base64()
        }}));
    }
    content.push(json!({"type": "text", "text": request.text}));
    json!({"type": "user", "message": {"role": "user", "content": content}})
}

impl Provider for ClaudeCode {
    fn name(&self) -> String {
        format!("claude code ({})", self.model)
    }

    fn ask(&self, request: &Request) -> Result<Reply> {
        let mut child = self
            .command(request)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| {
                format!(
                    "cannot start Claude Code (`{}`): is it installed?",
                    self.program.display()
                )
            })?;
        let mut stdout = child.stdout.take().context("no output pipe")?;
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            stdout.read_to_string(&mut text).map(|_| text)
        });
        // A failed write means it ended early: its answer says why.
        if let Some(mut stdin) = child.stdin.take() {
            let _ = writeln!(stdin, "{}", message(request));
        }
        let start = Instant::now();
        while child.try_wait()?.is_none() {
            if start.elapsed() > self.timeout {
                child.kill()?;
                child.wait()?;
                bail!("Claude Code did not answer in {} s", self.timeout.as_secs());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let text = reader
            .join()
            .map_err(|_| anyhow::anyhow!("reading Claude Code's answer failed"))??;
        parse(&text, &self.model)
    }
}

/// The answer among Claude Code's output lines: its `result`.
fn parse(output: &str, model: &str) -> Result<Reply> {
    let result = output
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|v| v["type"] == "result")
        .context("Claude Code gave no answer: is it signed in (`claude auth login`)?")?;
    if result["is_error"] != false {
        bail!(
            "Claude Code: {}",
            result["result"]
                .as_str()
                .or(result["subtype"].as_str())
                .unwrap_or("unknown error")
        );
    }
    let json = &result["structured_output"];
    if !json.is_object() {
        bail!("Claude Code's answer does not follow the schema");
    }
    Ok(Reply {
        json: json.clone(),
        model: model.to_owned(),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use pe_core::image::RgbImage;

    use super::*;
    use crate::{Picture, Preview};

    fn request() -> Request {
        Request {
            system: "You classify.".into(),
            pictures: vec![Picture {
                label: "The photo".into(),
                preview: Preview::of(&RgbImage::filled(32, 24, [0.2, 0.3, 0.4]), 768).unwrap(),
            }],
            text: "What is it?".into(),
            schema: json!({"type": "object"}),
            max_tokens: 100,
            quick: false,
        }
    }

    /// Asks a stand-in script; returns the answer and what the script recorded.
    fn ask(script: &str, timeout: Duration) -> (Result<Reply>, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("claude");
        let at = dir.path().display();
        std::fs::write(
            &program,
            format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > {at}/args\nenv >> {at}/args\ncat > {at}/in\n{script}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
        let claude = ClaudeCode {
            program,
            timeout,
            ..ClaudeCode::new("claude-test")
        };
        let reply = claude.ask(&request());
        let read = |f: &str| std::fs::read_to_string(dir.path().join(f)).unwrap_or_default();
        (reply, read("args"), read("in"))
    }

    #[test]
    fn the_question_goes_in_on_stdin_without_tools_or_settings() {
        let (reply, args, input) = ask(
            r#"echo '{"type":"system"}'
echo '{"type":"result","is_error":false,"structured_output":{"ok":true}}'"#,
            Duration::from_secs(20),
        );
        assert_eq!(reply.unwrap().json["ok"], true);
        assert!(args.contains("--tools\n\n--setting-sources\n\n--strict-mcp-config\n--restricted"));
        assert!(args.contains("--no-session-persistence"));
        assert!(!args.contains("ANTHROPIC_API_KEY="));
        let sent: Value = serde_json::from_str(input.trim()).unwrap();
        let content = &sent["message"]["content"];
        assert_eq!(content.as_array().unwrap().len(), 3);
        assert_eq!(
            content[1]["source"]["data"],
            request().pictures[0].preview.base64()
        );
        assert_eq!(content[2]["text"], "What is it?");
    }

    #[test]
    fn errors_no_answer_and_a_hang_are_errors() {
        let error = |script: &str, ms| {
            let (reply, ..) = ask(script, Duration::from_millis(ms));
            format!("{:#}", reply.unwrap_err())
        };
        let e = error(
            r#"echo '{"type":"result","is_error":true,"result":"usage limit reached"}'"#,
            20_000,
        );
        assert!(e.contains("usage limit reached"), "{e}");
        assert!(error("exit 1", 20_000).contains("claude auth login"));
        assert!(error(r#"echo '{"type":"result","is_error":false}'"#, 20_000).contains("schema"));
        assert!(error("exec sleep 30", 300).contains("did not answer"));
    }
}
