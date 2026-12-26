//! The AI's review of dtpilot's result (Phase 4, `autopilot --review`): it sees the
//! photo as darktable imports it and as dtpilot edited it, both as small previews, and names what
//! looks wrong. Its notes go into the report only; nothing in the edit changes.

use anyhow::{Context, Result, ensure};
use pe_ai::{Picture, Preview, Provider, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// What the AI may find wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Issue {
    TooDark,
    TooBright,
    BlownHighlights,
    SubjectInShadow,
    ColorCast,
    TooSaturated,
    TooFlat,
    TooContrasty,
}

impl Issue {
    const ALL: [Issue; 8] = [
        Issue::TooDark,
        Issue::TooBright,
        Issue::BlownHighlights,
        Issue::SubjectInShadow,
        Issue::ColorCast,
        Issue::TooSaturated,
        Issue::TooFlat,
        Issue::TooContrasty,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Issue::TooDark => "too dark",
            Issue::TooBright => "too bright",
            Issue::BlownHighlights => "blown highlights",
            Issue::SubjectInShadow => "subject lost in shadow",
            Issue::ColorCast => "color cast",
            Issue::TooSaturated => "too saturated",
            Issue::TooFlat => "too flat",
            Issue::TooContrasty => "too contrasty",
        }
    }
}

/// One thing the AI found, and where.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub issue: Issue,
    pub note: String,
}

/// The AI's review of one photo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Review {
    /// Empty when it found nothing wrong.
    pub findings: Vec<Finding>,
    /// The model that answered, or who was asked if it did not.
    pub model: String,
    /// Why there is no review.
    pub error: Option<String>,
}

const SYSTEM: &str = "You check how photos were developed from RAW, for a photographer who will \
finish them by hand. Developing changes only brightness, contrast and color: nothing in the picture \
was added, removed or retouched. You report only problems that are plain to see, never matters of \
taste.";

const QUESTION: &str = "The first picture is the photo as the camera's RAW opens, the second is \
developed. Is the brightness, contrast or color of the second picture clearly wrong? Answer with \
the one worst problem, or none. Most photos are fine: then answer none. issue: too_dark or \
too_bright (the whole picture), blown_highlights (a large area that should have detail is pure \
white), subject_in_shadow (the main subject is too dark to see), color_cast (everything is tinted \
by a color that does not belong to the scene's light), too_saturated, too_flat, too_contrasty, \
none. Night scenes, silhouettes, lit lamps and signs, and colored lamp light are not problems. \
note: one short sentence that says where and why, about that issue only.";

/// What the model answers when it finds nothing wrong.
const NONE: &str = "none";

/// The question about one photo: the fixed text and the two previews, nothing else.
pub fn request(before: Preview, after: Preview) -> Request {
    let issues: Vec<Value> = std::iter::once(json!(NONE))
        .chain(Issue::ALL.iter().map(|i| json!(i)))
        .collect();
    Request {
        system: SYSTEM.to_owned(),
        pictures: [("As it opens", before), ("Developed", after)]
            .map(|(label, preview)| Picture {
                label: label.to_owned(),
                preview,
            })
            .into(),
        text: QUESTION.to_owned(),
        schema: json!({
            "type": "object",
            "properties": {
                "issue": {"type": "string", "enum": issues},
                "note": {"type": "string"}
            },
            "required": ["issue", "note"],
            "additionalProperties": false
        }),
        max_tokens: 4096,
        quick: false,
    }
}

/// Asks `provider` to review an edit. A failure is part of the review, not of the run.
pub fn review(provider: &dyn Provider, before: Preview, after: Preview) -> Review {
    let answer = provider
        .ask(&request(before, after))
        .and_then(|reply| Ok((parse(&reply.json)?, reply.model)));
    match answer {
        Ok((findings, model)) => Review {
            findings,
            model,
            error: None,
        },
        Err(error) => Review {
            findings: vec![],
            model: provider.name(),
            error: Some(format!("{error:#}")),
        },
    }
}

/// Reads an answer; anything outside the schema is an error, never a guess.
fn parse(answer: &Value) -> Result<Vec<Finding>> {
    if answer["issue"] == NONE {
        return Ok(vec![]);
    }
    let finding: Finding = serde_json::from_value(answer.clone())
        .with_context(|| format!("the model's review does not follow the schema: {answer}"))?;
    ensure!(
        !finding.note.trim().is_empty(),
        "the model gave a finding without a note"
    );
    Ok(vec![finding])
}

#[cfg(test)]
mod tests {
    use super::*;
    use pe_ai::MockProvider;
    use pe_core::image::RgbImage;

    fn preview(v: f32) -> Preview {
        Preview::of(&RgbImage::filled(64, 48, [v; 3]), 768).unwrap()
    }

    #[test]
    fn both_previews_and_fixed_text_are_sent_and_the_findings_read() {
        let mock = MockProvider::new([
            json!({"issue": "too_dark", "note": "The people on the right."}),
            json!({"issue": "none", "note": ""}),
        ]);
        let r = review(&mock, preview(0.4), preview(0.1));
        assert_eq!(r.findings[0].issue, Issue::TooDark);
        assert_eq!((r.model.as_str(), r.error), ("mock", None));
        let asked = &mock.requests()[0];
        assert_eq!(asked.pictures.len(), 2);
        assert_ne!(
            asked.pictures[0].preview.jpeg,
            asked.pictures[1].preview.jpeg
        );
        assert_eq!(
            (asked.text.as_str(), asked.system.as_str()),
            (QUESTION, SYSTEM)
        );
        assert!(
            review(&mock, preview(0.4), preview(0.4))
                .findings
                .is_empty()
        );
        // No answer left: the review says so.
        assert!(review(&mock, preview(0.4), preview(0.4)).error.is_some());
    }

    #[test]
    fn an_answer_outside_the_schema_is_refused() {
        for bad in [
            json!({"issue": "boring", "note": "x"}),
            json!({"issue": "too_flat", "note": " "}),
            json!({}),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }
}
