//! The AI's scene classification (Phase 4): what a photo shows, from a small preview
//! only. The question is fixed text, so no file name, camera data or place ever goes with the
//! picture. The light it names is measured against the rule-based classifier
//! (`pe_analyze::scene`); the place and subject are what it adds.

use anyhow::{Context, Result, bail};
use pe_ai::{Picture, Preview, Provider, Request};
use pe_analyze::Lighting;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Indoors or out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Indoor,
    Outdoor,
}

impl Place {
    pub fn label(self) -> &'static str {
        match self {
            Place::Indoor => "indoor",
            Place::Outdoor => "outdoor",
        }
    }
}

/// What the photo is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    Street,
    Landscape,
    Portrait,
    Architecture,
    Interior,
    Vehicle,
    Animal,
    Other,
}

impl Subject {
    pub fn label(self) -> &'static str {
        match self {
            Subject::Street => "street",
            Subject::Landscape => "landscape",
            Subject::Portrait => "portrait",
            Subject::Architecture => "architecture",
            Subject::Interior => "interior",
            Subject::Vehicle => "vehicle",
            Subject::Animal => "animal",
            Subject::Other => "other",
        }
    }
}

/// The AI's answer about one photo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneLabel {
    pub lighting: Lighting,
    pub place: Place,
    pub subject: Subject,
    /// Its reason, in a sentence.
    pub reason: String,
    /// The model that answered.
    pub model: String,
}

const SYSTEM: &str = "You classify photographs for a photo-editing tool. Judge only from what the \
picture shows. The picture has already been edited, so judge the light from the scene (the sky, \
lamps, signs, windows, shadows), not from how bright the picture looks.";

const QUESTION: &str = "Classify this photo. lighting: low_light for night, dusk or a dim \
interior lit by lamps; daylight for sun, overcast, shade or an interior lit by daylight. place: \
indoor or outdoor. subject: what the photo is mainly of: street (a street or alley, with or \
without people), landscape (nature, mountains, water, fields or a wide view), portrait (one \
person, close), architecture (a building seen from outside), interior (the inside of a \
building), vehicle (a car, train or other vehicle), animal (only a living animal), other \
(anything else, such as statues or objects). reason: one short sentence.";

/// The JSON Schema of the answer.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "lighting": {"type": "string", "enum": ["low_light", "daylight"]},
            "place": {"type": "string", "enum": ["indoor", "outdoor"]},
            "subject": {"type": "string", "enum": [
                "street", "landscape", "portrait", "architecture", "interior", "vehicle",
                "animal", "other"
            ]},
            "reason": {"type": "string"}
        },
        "required": ["lighting", "place", "subject", "reason"],
        "additionalProperties": false
    })
}

/// The question about one photo: the fixed text and the preview, nothing else.
pub fn request(preview: Preview) -> Request {
    Request {
        system: SYSTEM.to_owned(),
        pictures: vec![Picture {
            label: "The photo".to_owned(),
            preview,
        }],
        text: QUESTION.to_owned(),
        schema: schema(),
        // Room for a model that thinks before it answers.
        max_tokens: 4096,
        quick: false,
    }
}

/// Asks `provider` about the photo in `preview`.
pub fn classify(provider: &dyn Provider, preview: Preview) -> Result<SceneLabel> {
    let reply = provider.ask(&request(preview))?;
    parse(&reply.json, &reply.model)
}

/// Reads an answer; anything outside the schema is an error, never a guess.
pub fn parse(answer: &Value, model: &str) -> Result<SceneLabel> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Answer {
        lighting: Lighting,
        place: Place,
        subject: Subject,
        reason: String,
    }
    let a: Answer = serde_json::from_value(answer.clone()).with_context(|| {
        format!("the model's scene answer does not follow the schema: {answer}")
    })?;
    if a.reason.trim().is_empty() {
        bail!("the model gave no reason");
    }
    Ok(SceneLabel {
        lighting: a.lighting,
        place: a.place,
        subject: a.subject,
        reason: a.reason.trim().to_owned(),
        model: model.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pe_ai::MockProvider;
    use pe_core::image::RgbImage;

    fn preview() -> Preview {
        Preview::of(&RgbImage::filled(64, 48, [0.2, 0.3, 0.4]), 768).unwrap()
    }

    #[test]
    fn the_question_carries_only_the_preview_and_fixed_text() {
        let mock = MockProvider::new([json!({
            "lighting": "low_light", "place": "outdoor", "subject": "street",
            "reason": "Neon signs at night."
        })]);
        let label = classify(&mock, preview()).unwrap();
        assert_eq!(label.lighting, Lighting::LowLight);
        assert_eq!(label.place, Place::Outdoor);
        assert_eq!(label.subject, Subject::Street);
        assert_eq!(label.model, "mock");
        let asked = &mock.requests()[0];
        assert_eq!(asked.pictures.len(), 1);
        assert_eq!(asked.text, QUESTION);
        assert_eq!(asked.system, SYSTEM);
        assert_eq!(asked.schema["additionalProperties"], false);
    }

    #[test]
    fn an_answer_outside_the_schema_is_refused() {
        let bad = [
            json!({"lighting": "twilight", "place": "outdoor", "subject": "street", "reason": "x"}),
            json!({"lighting": "daylight", "place": "outdoor", "subject": "street"}),
            json!({"lighting": "daylight", "place": "outdoor", "subject": "street",
                   "reason": "x", "extra": 1}),
            json!({"lighting": "daylight", "place": "outdoor", "subject": "street", "reason": " "}),
        ];
        for answer in bad {
            assert!(parse(&answer, "m").is_err(), "{answer}");
        }
    }
}
