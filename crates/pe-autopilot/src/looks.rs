//! The look reference for a photo's scene (Phase 4, `autopilot --looks DIR`): one of
//! the owner's references, or none. With the AI's scene labels a reference must show the same place
//! and subject; the light always comes from the rules (EXIF), whatever the AI says of it. Without
//! an AI answer, the rules pick by the amount of light alone.

use std::path::PathBuf;

use pe_analyze::{Exif, Lighting, lighting};
use serde::{Deserialize, Serialize};

use crate::scene::SceneLabel;

/// With the AI's labels, a reference is used only for photos within this many EV of it: an
/// overcast field is not a sunny summit, though both are daylight landscapes.
pub const AI_EV_RANGE: f64 = 3.0;
/// By the rules alone, which cannot tell a street from a landscape, the light must be closer.
pub const RULES_EV_RANGE: f64 = 1.5;

/// What is known about a photo's or a reference's scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    /// The rules' light and the exposure value at ISO 100; `None` without exposure data.
    pub light: Option<(Lighting, f64)>,
    /// The AI's answer; `None` when it was not asked or did not answer.
    pub label: Option<SceneLabel>,
}

impl Scene {
    pub fn new(exif: &Exif, label: Option<SceneLabel>) -> Self {
        Self {
            light: lighting(exif).map(|(l, _)| l).zip(exif.ev100()),
            label,
        }
    }
}

/// A look reference and its scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LookReference {
    pub path: PathBuf,
    pub scene: Scene,
}

/// Who picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickedBy {
    /// The AI's place and subject, with the rules' light.
    Ai,
    /// The amount of light alone.
    Rules,
}

/// The reference picked for one photo, or none, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LookPick {
    pub reference: Option<PathBuf>,
    pub by: PickedBy,
    pub reason: String,
}

/// Picks one of `references` for a photo of `scene`, or none.
pub fn pick_look(scene: &Scene, references: &[LookReference]) -> LookPick {
    let Some((light, ev)) = scene.light else {
        return LookPick {
            reference: None,
            by: PickedBy::Rules,
            reason: "no exposure data to check the light with".into(),
        };
    };
    let label = scene.label.as_ref();
    let (by, range, what) = match label {
        Some(l) => (
            PickedBy::Ai,
            AI_EV_RANGE,
            format!(
                "{} {} {} at EV {ev:.1}{}",
                light.label(),
                l.place.label(),
                l.subject.label(),
                if l.lighting == light {
                    String::new()
                } else {
                    format!(" (the AI says {})", l.lighting.label())
                }
            ),
        ),
        None => (
            PickedBy::Rules,
            RULES_EV_RANGE,
            format!("{} at EV {ev:.1}, by the light alone", light.label()),
        ),
    };
    let nearest = references
        .iter()
        .filter_map(|r| {
            let (r_light, r_ev) = r.scene.light?;
            let same_scene = match label {
                Some(l) => r
                    .scene
                    .label
                    .as_ref()
                    .is_some_and(|x| x.place == l.place && x.subject == l.subject),
                None => true,
            };
            let apart = (r_ev - ev).abs();
            (r_light == light && same_scene && apart <= range).then_some((apart, r_ev, r))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0));
    match nearest {
        Some((_, r_ev, r)) => LookPick {
            reference: Some(r.path.clone()),
            by,
            reason: format!("{what}; the reference is at EV {r_ev:.1}"),
        },
        None => LookPick {
            reference: None,
            by,
            reason: format!("{what}; no reference of such a scene within {range} EV"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Place, Subject};
    use Lighting::{Daylight, LowLight};

    fn scene(ev: f64, label: Option<(Lighting, Place, Subject)>) -> Scene {
        let light = if ev < pe_analyze::scene::LOW_LIGHT_EV {
            LowLight
        } else {
            Daylight
        };
        Scene {
            light: Some((light, ev)),
            label: label.map(|(lighting, place, subject)| SceneLabel {
                lighting,
                place,
                subject,
                reason: "r".into(),
                model: "m".into(),
            }),
        }
    }

    fn references() -> Vec<LookReference> {
        use Place::{Indoor, Outdoor};
        use Subject::{Interior, Landscape, Street};
        [
            ("fuji", 16.6, (Daylight, Outdoor, Landscape)),
            ("lobby", 8.3, (LowLight, Indoor, Interior)),
            ("alley", 5.6, (LowLight, Outdoor, Street)),
            ("neon-street", 6.6, (LowLight, Outdoor, Street)),
            ("sunny", 14.3, (Daylight, Outdoor, Street)),
        ]
        .map(|(name, ev, label)| LookReference {
            path: name.into(),
            scene: scene(ev, Some(label)),
        })
        .to_vec()
    }

    fn picked(s: &Scene) -> (Option<String>, PickedBy) {
        let p = pick_look(s, &references());
        (p.reference.map(|r| r.display().to_string()), p.by)
    }

    #[test]
    fn the_ai_picks_the_same_scene_with_the_nearest_light() {
        use Place::{Indoor, Outdoor};
        let night = |ev| scene(ev, Some((LowLight, Outdoor, Subject::Street)));
        assert_eq!(picked(&night(5.3)), (Some("alley".into()), PickedBy::Ai));
        assert_eq!(
            picked(&night(7.0)),
            (Some("neon-street".into()), PickedBy::Ai)
        );
        // By the light alone this interior would be nearest to neon-street.
        assert_eq!(
            picked(&scene(6.3, Some((LowLight, Indoor, Subject::Interior)))),
            (Some("lobby".into()), PickedBy::Ai)
        );
    }

    #[test]
    fn no_reference_of_the_scene_means_no_look() {
        use Place::{Indoor, Outdoor};
        for s in [
            scene(12.0, Some((Daylight, Outdoor, Subject::Vehicle))),
            scene(7.3, Some((LowLight, Indoor, Subject::Vehicle))),
            // Overcast: a landscape, but far from the sunny summit's light.
            scene(11.3, Some((Daylight, Outdoor, Subject::Landscape))),
        ] {
            assert_eq!(picked(&s), (None, PickedBy::Ai));
        }
    }

    #[test]
    fn the_light_is_the_rules_whatever_the_ai_says() {
        use Place::Indoor;
        // A skylit atrium at EV 7.3, which Claude calls daylight: still the lobby's look.
        let atrium = scene(7.3, Some((Daylight, Indoor, Subject::Interior)));
        assert_eq!(picked(&atrium), (Some("lobby".into()), PickedBy::Ai));
        let reason = pick_look(&atrium, &references()).reason;
        assert!(reason.contains("the AI says daylight"), "{reason}");
        // A car in a showroom does not get the night alley's look.
        let car = scene(7.3, Some((Daylight, Indoor, Subject::Vehicle)));
        assert_eq!(picked(&car), (None, PickedBy::Ai));
    }

    #[test]
    fn without_an_answer_the_light_alone_picks() {
        assert_eq!(
            picked(&scene(5.3, None)),
            (Some("alley".into()), PickedBy::Rules)
        );
        assert_eq!(picked(&scene(11.0, None)), (None, PickedBy::Rules));
        let blind = Scene {
            light: None,
            label: None,
        };
        assert_eq!(picked(&blind), (None, PickedBy::Rules));
    }
}
