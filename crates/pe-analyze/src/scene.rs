//! The rule-based scene classifier (Phase 4): the light a photo was taken in, from how much light
//! the camera needed (EXIF). The AI's scene classification is measured against it
//! (`dtpilot classify`); the AI adds what the numbers cannot tell, such as indoors or a street at
//! night (neither shows sky).

use serde::{Deserialize, Serialize};

use crate::exif::Exif;

/// The scene's light.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lighting {
    /// A night street, a dim interior, dusk: EV100 below [`LOW_LIGHT_EV`].
    LowLight,
    /// Daylight, overcast or shade, a bright interior.
    Daylight,
}

impl Lighting {
    pub fn label(self) -> &'static str {
        match self {
            Lighting::LowLight => "low light",
            Lighting::Daylight => "daylight",
        }
    }
}

/// Below this exposure value at ISO 100 a scene is low light. The owner's photos: night streets
/// 5.3–6.6, café interiors 6.3–8.3; daylight streets and landscapes 10.9–15.6
/// (a village at dusk 8.9 is the one in between).
pub const LOW_LIGHT_EV: f64 = 8.5;

/// The rule's answer, with its reason; `None` without the exposure data.
pub fn lighting(exif: &Exif) -> Option<(Lighting, String)> {
    let ev = exif.ev100()?;
    let lighting = if ev < LOW_LIGHT_EV {
        Lighting::LowLight
    } else {
        Lighting::Daylight
    };
    Some((
        lighting,
        format!(
            "{}: EV {ev:.1} at ISO 100 ({} {LOW_LIGHT_EV})",
            lighting.label(),
            if ev < LOW_LIGHT_EV {
                "below"
            } else {
                "at or above"
            }
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(f_number: f64, exposure_time: f64, iso: f64) -> Exif {
        Exif {
            f_number: Some(f_number),
            exposure_time: Some(exposure_time),
            iso: Some(iso),
            ..Exif::default()
        }
    }

    #[test]
    fn little_light_is_low_light_and_sun_is_daylight() {
        // f/1.8, 1/60 s, ISO 3200: EV 2.6.
        let (l, why) = lighting(&shot(1.8, 1.0 / 60.0, 3200.0)).unwrap();
        assert_eq!(l, Lighting::LowLight);
        assert!(why.starts_with("low light: EV 2.6"), "{why}");
        // f/8, 1/500 s, ISO 100: sunny 16 territory, EV 15.
        assert_eq!(
            lighting(&shot(8.0, 1.0 / 500.0, 100.0)).unwrap().0,
            Lighting::Daylight
        );
        assert!(lighting(&Exif::default()).is_none());
        assert_eq!(
            serde_json::to_string(&Lighting::LowLight).unwrap(),
            "\"low_light\""
        );
    }
}
