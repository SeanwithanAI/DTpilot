//! Versions for a feeling (`dtpilot suggest --feeling TEXT`): the AI chooses settings, darktable
//! renders them, and the AI sees the result and may correct it twice. dtpilot measures every render
//! against limits of its own. Those of look matching ([`crate::look::DARKEST`]) would not let a photo get
//! moody. A version that cannot be made well is left out with the reason.

use std::collections::BTreeMap;

use anyhow::Result;
use pe_ai::{Provider, Request};
use pe_autopilot::feeling::{
    Change, Shown, Strength, Tint, Tried, ask, correction_request, first_request,
};
use pe_core::color::linear_srgb_to_oklab;
use pe_darktable::HistoryItem;
use pe_metrics::{LinearImage, LookStats, compare};
use pe_mimic::look::{Cast, LookBase};
use pe_taste::whitebalance::shift_illuminant;

use crate::classify::preview_of;

/// How often the AI may correct its settings.
const CORRECTIONS: usize = 2;

// What 100 % of a setting does.
/// AgX's brightness, as a factor.
const BRIGHTNESS: f64 = 2.2;
/// AgX's contrast, as a factor.
const CONTRAST: f64 = 1.5;
/// Deeper blacks: how far AgX's black point rises, in EV.
const DEEPER: f64 = 2.0;
/// Faded blacks: AgX's target black, linear.
const FADED: f64 = 0.006;
/// Color balance rgb's global chroma: less, and more.
const MUTED: f64 = 0.7;
const VIVID: f64 = 0.45;
/// How far the light color calibration assumes moves, in mired.
const WARMTH: f64 = 55.0;
/// Color balance rgb's chroma of a tint.
const SHADOW_TINT: f64 = 0.08;
const HIGHLIGHT_TINT: f64 = 0.07;

// What a version may do to the picture, next to the usual edit.
/// The least of the median lightness (OKLab): all of it in a photo as dark as the first number, and
/// `DARKEST` of it in one as bright as the second. What is dark already only gets lost when darkened.
const KEEPS_LIGHT: [f32; 2] = [0.3, 0.7];
const DARKEST: f32 = 0.55;
/// How much of its light the brightest part may lose on top of that.
const DIMMER: f32 = 0.05;
/// The most of the median lightness.
const BRIGHTEST: f32 = 1.6;
/// A near-black photo may always get this much lighter.
const LIGHTER: f32 = 0.2;
/// The share of the picture that may turn black, or white, on top of what is.
const MORE_BLACK: f32 = 0.10;
const MORE_WHITE: f32 = 0.10;
/// OKLab lightness below which nothing can be seen, and above which it is paper white.
const BLACK: f32 = 0.06;
const WHITE: f32 = 0.985;
/// OKLab lightness from which a color can be told.
const SEEN: f32 = 0.15;
/// The least mean difference (CIEDE2000) that shows between two versions side by side.
const VISIBLE: f32 = 2.0;
/// The same at night, where most of the picture is black in both and counts as no difference.
const VISIBLE_AT_NIGHT: f32 = 1.5;

/// What is left at night of the settings that color the whole picture: they turn black into mud and
/// lie over lamps and signs of other colors.
const WARMTH_AT_NIGHT: f64 = 0.35;
const SHADOW_TINT_AT_NIGHT: f64 = 0.2;
/// Cool colors suit a night with lights of several colors, so more of them is left there. Under orange lamps alone
/// they only turn green.
const COOLNESS_AT_NIGHT: f64 = 1.0;
const COOL_SHADOW_TINT_AT_NIGHT: f64 = 0.6;
const HIGHLIGHT_TINT_AT_NIGHT: f64 = 0.6;
const FADED_AT_NIGHT: f64 = 0.1;
const MUTED_AT_NIGHT: f64 = 0.5;
/// How much of a setting at 100 % is held back at night; small settings keep nearly all.
const HELD_BACK_AT_NIGHT: f64 = 0.4;
/// The most lightness that the darkest part of a night photo may get: above it, black is a gray veil.
const VEIL: f32 = 0.16;
/// How much smaller the difference is that the AI is asked to aim for at night.
const AIM_AT_NIGHT: f32 = 0.7;

/// Said to the AI about a dark photo.
const NIGHT: &str = ". This is a dark photo, perhaps at night: no version may be darker than the usual edit, and \
negative brightness does nothing. For a dark, quiet or sad feeling raise brightness only a little (5 to 25) and mute the colors or \
cool them; for a warm or happy one raise it more and keep the colors rich. Keep the blacks clean and the lamps and signs in their own colors: show the feeling with color_strength, \
contrast, some warmth or coolness and the highlight tint, and with little shadow tint and black_point";

/// Said on top of it when the lights have several colors: what the owner picked for a moody night street.
const MIXED: &str = ". The lights here have several colors, so a dark, quiet, sad or nostalgic feeling may cool the \
night. For such a feeling, subtle: a little more light and slightly muted colors, near neutral (brightness about 45, \
color_strength about -40, warmth about 0). Medium: a cool blue night (brightness about 25, contrast about 30, \
color_strength about -15, warmth about -90, shadow_tint blue about 80). Strong: teal shadows against warm lights \
(brightness about 30, contrast about 45, color_strength about 10, warmth about -60, shadow_tint teal about 100, \
highlight_tint orange about 80). For any other feeling choose freely and do not cool it unless the feeling is cool";
/// The share of the visible picture that is bluish from which the lights have several colors.
const SEVERAL_COLORS: f32 = 0.1;

/// How far the settings may go on this photo, from how dark its usual edit is.
#[derive(Clone, Copy, Debug)]
pub struct Reach {
    /// What is left of darkening: 1 for a daylight photo, 0 for a dark one.
    darker: f64,
    /// 0 for a daylight photo, 1 at night.
    night: f64,
    /// Whether the lights have several colors.
    mixed: bool,
}

impl Reach {
    fn of(median: f32, bluish: f32) -> Self {
        let between =
            |none: f32, all: f32| f64::from(((median - none) / (all - none)).clamp(0.0, 1.0));
        Self {
            darker: between(0.4, 0.5),
            night: between(0.35, 0.2),
            mixed: bluish >= SEVERAL_COLORS,
        }
    }

    /// A setting from -1 to 1, its far end held back at night.
    fn held(self, share: f64) -> f64 {
        share * (1.0 - self.night * HELD_BACK_AT_NIGHT * share.abs())
    }

    /// `at_night` at night, 1 by day.
    fn less(self, at_night: f64) -> f64 {
        1.0 - self.night * (1.0 - at_night)
    }
}

/// The mean difference from the usual edit that the AI is asked to aim for. A version with less is
/// still made.
fn aim(strength: Strength, reach: Reach) -> f32 {
    let by_day = match strength {
        Strength::Subtle => 3.0,
        Strength::Medium => 6.0,
        Strength::Strong => 10.0,
    };
    by_day * (1.0 - reach.night as f32 * (1.0 - AIM_AT_NIGHT))
}

/// The hue of a tint in color balance rgb, in degrees.
fn hue(tint: Tint) -> f64 {
    match tint {
        Tint::Red => 20.0,
        Tint::Orange => 64.0,
        Tint::Yellow => 90.0,
        Tint::Green => 120.0,
        Tint::Teal => 190.0,
        Tint::Blue => 262.0,
        Tint::Purple => 284.0,
        Tint::Magenta => 318.0,
    }
}

/// The history entries that make `change` on the edit.
pub fn entries(base: &LookBase, change: &Change, reach: Reach) -> Result<Vec<HistoryItem>> {
    let share = |percent: i32| reach.held(f64::from(percent) / 100.0);
    let darkening = |v: f64| if v < 0.0 { v * reach.darker } else { v };
    let shadow_left = match change.shadow_tint {
        Tint::Teal | Tint::Blue | Tint::Purple if reach.mixed => COOL_SHADOW_TINT_AT_NIGHT,
        _ => SHADOW_TINT_AT_NIGHT,
    };
    let mut settings = base.start()?;
    let v = &mut settings.values;
    v[0] *= BRIGHTNESS.powf(darkening(share(change.brightness)));
    v[1] *= CONTRAST.powf(share(change.contrast));
    let color = share(change.color_strength);
    v[2] += color
        * if color < 0.0 {
            MUTED * reach.less(MUTED_AT_NIGHT)
        } else {
            VIVID
        };
    for (at, tint, amount) in [
        (
            3,
            change.shadow_tint,
            share(change.shadow_tint_amount) * SHADOW_TINT * reach.less(shadow_left),
        ),
        (
            5,
            change.highlight_tint,
            share(change.highlight_tint_amount)
                * HIGHLIGHT_TINT
                * reach.less(HIGHLIGHT_TINT_AT_NIGHT),
        ),
    ] {
        let hue = hue(tint).to_radians();
        v[at] += amount * hue.cos();
        v[at + 1] += amount * hue.sin();
    }
    let black = darkening(share(change.black_point));
    let mut cast = Cast {
        black: (-black).max(0.0) * DEEPER,
        // The eye sees the first bit of light in black best.
        faded: black.max(0.0).powi(2) * FADED * reach.less(FADED_AT_NIGHT),
        ..Cast::default()
    };
    if change.warmth != 0 {
        // A bluer light is assumed, so its correction warms.
        let shift = -share(change.warmth)
            * WARMTH
            * reach.less(if change.warmth < 0 && reach.mixed {
                COOLNESS_AT_NIGHT
            } else {
                WARMTH_AT_NIGHT
            });
        let shifted = match &base.calibration {
            Some(own) => shift_illuminant(own, shift)?.map(|(new, _)| (own, new)),
            None => None,
        };
        let Some((own, new)) = shifted else {
            anyhow::bail!("this photo's white balance cannot be made warmer or cooler");
        };
        let (own, new) = (own.decode()?, new.decode()?);
        for (i, name) in ["x", "y"].into_iter().enumerate() {
            cast.white_balance[i] = new.number(name)? - own.number(name)?;
        }
    }
    base.entries_with(&settings, &cast)
}

/// A rendered picture with what the limits need.
pub struct Measured {
    image: LinearImage,
    stats: LookStats,
    black: f32,
    white: f32,
    /// The share of what can be seen that leans to blue.
    bluish: f32,
}

impl Measured {
    pub fn of(image: LinearImage) -> Self {
        let (mut seen, mut blue) = (0usize, 0usize);
        for p in &image.pixels {
            let [l, _, b] = linear_srgb_to_oklab(p.map(|v| v.clamp(0.0, 1.0)));
            if l > SEEN {
                seen += 1;
                blue += usize::from(b < -0.005);
            }
        }
        let share = |test: &dyn Fn(f32) -> bool| {
            let n = image
                .pixels
                .iter()
                .filter(|p| test(linear_srgb_to_oklab(p.map(|v| v.clamp(0.0, 1.0)))[0]))
                .count();
            n as f32 / image.pixels.len().max(1) as f32
        };
        Self {
            stats: LookStats::of(&image),
            black: share(&|l| l < BLACK),
            white: share(&|l| l > WHITE),
            bluish: blue as f32 / seen.max(1) as f32,
            image,
        }
    }

    pub fn reach(&self) -> Reach {
        Reach::of(self.stats.lightness[2], self.bluish)
    }

    fn shown(&self) -> Result<Shown> {
        let s = &self.stats;
        let percent = |v: f32| (v * 100.0).round();
        // OKLab's a and b run from green to magenta and from blue to yellow.
        let [a, b] = s.tint[1];
        Ok(Shown {
            preview: preview_of(LinearImage {
                width: self.image.width,
                height: self.image.height,
                pixels: self.image.pixels.clone(),
            })?,
            measured: format!(
                "lightness from 0 to 100: darkest parts {}, middle {}, brightest parts {}; pure black {} % and \
                 pure white {} % of the picture; color strength {}; the grays lean {:+.1} to yellow (negative: \
                 blue) and {:+.1} to magenta (negative: green)",
                percent(s.lightness[0]),
                percent(s.lightness[2]),
                percent(s.lightness[4]),
                percent(self.black),
                percent(self.white),
                percent(s.chroma[1]),
                b * 100.0,
                a * 100.0
            ),
        })
    }

    /// The share of its light that a version of this keeps at least.
    fn keeps(&self) -> f32 {
        let [dark, bright] = KEEPS_LIGHT;
        let along = ((self.stats.lightness[2] - dark) / (bright - dark)).clamp(0.0, 1.0);
        1.0 + along * (DARKEST - 1.0)
    }

    /// The least and the most of a version's median lightness, and the most black and white it may
    /// have, if this is the usual edit.
    fn room(&self) -> [f32; 4] {
        let own = self.stats.lightness[2];
        [
            own * self.keeps(),
            (own * BRIGHTEST).max(own + LIGHTER),
            self.black + MORE_BLACK,
            self.white + MORE_WHITE,
        ]
    }

    /// What is wrong with this version of `usual`, if anything.
    fn beyond_limits(&self, usual: &Self) -> Option<String> {
        let now = self.stats.lightness[2];
        let [least, most, black, white] = usual.room();
        if now < least {
            return Some(format!(
                "it is too dark: the middle lightness is {:.0}, and must stay above {:.0}",
                now * 100.0,
                least * 100.0
            ));
        }
        if now > most {
            return Some(format!(
                "it is too bright: the middle lightness is {:.0}, and must stay below {:.0}",
                now * 100.0,
                most * 100.0
            ));
        }
        let (veil, most) = (self.stats.lightness[0], VEIL.max(usual.stats.lightness[0]));
        if usual.reach().night > 0.0 && veil > most {
            return Some(format!(
                "its blacks turned gray: the darkest parts are {:.0}, and must stay below {:.0}; lower black_point \
                 and brightness, or raise contrast",
                veil * 100.0,
                most * 100.0
            ));
        }
        let (lights, least) = (
            self.stats.lightness[4],
            usual.stats.lightness[4] * (usual.keeps() - DIMMER),
        );
        if lights < least {
            return Some(format!(
                "its lights are too dim: the brightest parts are {:.0}, and must stay above {:.0}",
                lights * 100.0,
                least * 100.0
            ));
        }
        for (now, most, what) in [(self.black, black, "black"), (self.white, white, "white")] {
            if now > most {
                return Some(format!(
                    "too much of it is pure {what}: {:.0} % of the picture, at most {:.0} % is allowed",
                    now * 100.0,
                    most * 100.0
                ));
            }
        }
        None
    }
}

/// What is wrong with each version. A version with a problem is not what the next one is compared
/// with, so leaving it out leaves versions that can be told apart.
fn problems(
    usual: &Measured,
    versions: &BTreeMap<Strength, Measured>,
) -> Result<BTreeMap<Strength, String>> {
    let mut found = BTreeMap::new();
    let night = usual.reach().night as f32;
    let visible = VISIBLE + night * (VISIBLE_AT_NIGHT - VISIBLE);
    let mut before = ("the usual edit", usual, 0.0);
    for (strength, version) in versions {
        let from_usual = compare(&usual.image, &version.image)?.mean_delta_e;
        let step = compare(&before.1.image, &version.image)?.mean_delta_e;
        let problem = version.beyond_limits(usual).or_else(|| {
            if step < visible {
                Some(format!(
                    "it looks almost the same as {} (difference {step:.1}, at least {visible:.1} is needed)",
                    before.0
                ))
            } else if from_usual <= before.2 {
                Some(format!("it is not stronger than {}", before.0))
            } else {
                None
            }
        });
        match problem {
            Some(problem) => {
                found.insert(*strength, problem);
            }
            None => before = (strength.name(), version, from_usual),
        }
    }
    Ok(found)
}

/// The versions for a feeling: each strength's settings, or why there is no such version.
/// `usual` is the usual edit, `possible` tells whether it can take some settings, and `render` develops the
/// photo with them. It fails only when darktable does, which stops everything. `say` hears
/// what is being done.
pub fn versions(
    provider: &dyn Provider,
    feeling: &str,
    usual: &Measured,
    possible: &dyn Fn(&Change) -> Result<()>,
    render: &mut dyn FnMut(&Change) -> Result<LinearImage>,
    say: &dyn Fn(&str),
) -> Result<BTreeMap<Strength, Result<Change, String>>> {
    let mut left_out: BTreeMap<Strength, String> = BTreeMap::new();
    let all_out = |why: &anyhow::Error, mut out: BTreeMap<Strength, String>| {
        for strength in Strength::ALL {
            out.entry(strength).or_insert_with(|| format!("{why:#}"));
        }
        out.into_iter().map(|(s, why)| (s, Err(why))).collect()
    };
    let ask =
        |request: &Request, asked: &[Strength]| -> Result<BTreeMap<Strength, Result<Change>>> {
            let answer = ask(provider, request, asked)?;
            Ok(answer
                .into_iter()
                .map(|(s, c)| (s, c.and_then(|c| possible(&c).map(|()| c))))
                .collect())
        };
    let usual_shown = usual.shown()?;
    let [least, most, black, white] = usual.room().map(|v| (v * 100.0).round());
    let reach = usual.reach();
    let mut room = format!(
        "middle lightness from {least} to {most}, pure black at most {black} % and pure white at most {white} % \
         of the picture"
    );

    if reach.night > 0.0 {
        room += NIGHT;
        if reach.mixed {
            room += MIXED;
        }
    }

    say("the AI's settings for this feeling");
    let answer = match ask(&first_request(feeling, &usual_shown, &room), &Strength::ALL) {
        Ok(answer) => answer,
        Err(why) => return Ok(all_out(&why, left_out)),
    };
    let mut changes: BTreeMap<Strength, Change> = BTreeMap::new();
    for (strength, change) in answer {
        match change {
            Ok(change) => {
                changes.insert(strength, change);
            }
            Err(why) => {
                left_out.insert(strength, format!("{why:#}"));
            }
        }
    }
    say("the three strengths of this feeling");
    let mut measured = BTreeMap::new();
    for (strength, change) in &changes {
        measured.insert(*strength, Measured::of(render(change)?));
    }
    let mut wrong = problems(usual, &measured)?;

    for round in 1..=CORRECTIONS {
        if changes.is_empty() {
            break;
        }
        say(&format!(
            "the AI's look at the result ({round} of at most {CORRECTIONS})"
        ));
        let mut tried = BTreeMap::new();
        for (strength, change) in &changes {
            let away = compare(&usual.image, &measured[strength].image)?.mean_delta_e;
            tried.insert(
                *strength,
                Tried {
                    change: change.clone(),
                    shown: measured[strength].shown()?,
                    problem: wrong.get(strength).cloned(),
                    timid: (away < aim(*strength, reach)).then_some((away, aim(*strength, reach))),
                },
            );
        }
        let asked: Vec<Strength> = changes.keys().copied().collect();
        let answer = match ask(
            &correction_request(feeling, &usual_shown, &room, &tried),
            &asked,
        ) {
            Ok(answer) => answer,
            Err(why) => return Ok(all_out(&why, left_out)),
        };
        let mut new_changes = BTreeMap::new();
        let mut moved = false;
        for (strength, change) in answer {
            match change {
                Ok(change) if change.same_settings(&changes[&strength]) => {
                    // The words belong to these settings already.
                    new_changes.insert(strength, changes[&strength].clone());
                }
                Ok(change) => {
                    moved = true;
                    new_changes.insert(strength, change);
                }
                Err(why) => {
                    left_out.insert(strength, format!("{why:#}"));
                    changes.remove(&strength);
                    measured.remove(&strength);
                }
            }
        }
        wrong = problems(usual, &measured)?;
        if !moved {
            break;
        }
        say(&format!("the corrected versions ({round})"));
        let mut new_measured = BTreeMap::new();
        for (strength, change) in &new_changes {
            new_measured.insert(*strength, Measured::of(render(change)?));
        }
        let new_wrong = problems(usual, &new_measured)?;
        // A correction that breaks a limit does not replace versions that kept it.
        if new_wrong.len() <= wrong.len() {
            (changes, measured, wrong) = (new_changes, new_measured, new_wrong);
        }
    }
    let mut out: BTreeMap<_, _> = left_out.into_iter().map(|(s, why)| (s, Err(why))).collect();
    for (strength, change) in changes {
        out.insert(strength, wrong.remove(&strength).map_or(Ok(change), Err));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use pe_ai::MockProvider;
    use serde_json::{Value, json};

    use super::*;

    /// A stand-in for darktable: a gradient, made darker or brighter.
    fn picture(change: Option<&Change>) -> LinearImage {
        let factor = 2f32.powf(change.map_or(0, |c| c.brightness) as f32 / 30.0);
        LinearImage {
            width: 64,
            height: 48,
            pixels: (0..64 * 48)
                .map(|i| [0.6 * (i % 64) as f32 / 64.0 * factor; 3])
                .collect(),
        }
    }

    fn change(brightness: i32) -> Value {
        json!({
            "brightness": brightness, "contrast": 0, "black_point": 0, "color_strength": 0,
            "warmth": 0, "shadow_tint": "teal", "shadow_tint_amount": 0,
            "highlight_tint": "orange", "highlight_tint_amount": 0, "reason": format!("By {brightness}.")
        })
    }

    fn three(a: i32, b: i32, c: i32) -> Value {
        json!({"subtle": change(a), "medium": change(b), "strong": change(c)})
    }

    type Outcome = Vec<Result<i32, String>>;

    fn run(answers: Vec<Value>) -> (Outcome, usize, usize) {
        let mock = MockProvider::new(answers);
        let mut renders = 0;
        let mut render = |change: &Change| {
            renders += 1;
            Ok(picture(Some(change)))
        };
        let possible = |c: &Change| -> Result<()> {
            anyhow::ensure!(c.warmth == 0, "no white balance");
            Ok(())
        };
        let usual = Measured::of(picture(None));
        let made = versions(&mock, "calm", &usual, &possible, &mut render, &|_| {}).unwrap();
        assert_eq!(made.len(), 3, "every strength is made or left out");
        (
            made.into_values()
                .map(|r| r.map(|c| c.brightness))
                .collect(),
            mock.requests().len(),
            renders,
        )
    }

    fn why(result: &Result<i32, String>) -> &str {
        result.as_ref().unwrap_err()
    }

    #[test]
    fn settled_versions_are_kept_after_one_look() {
        let good = three(-15, -30, -45);
        let (made, asked, renders) = run(vec![good.clone(), good]);
        assert_eq!(made, [Ok(-15), Ok(-30), Ok(-45)]);
        assert_eq!((asked, renders), (2, 3));
    }

    #[test]
    fn there_are_at_most_two_corrections() {
        let (made, asked, renders) = run(vec![
            three(-1, -2, -3),
            three(-10, -11, -30),
            three(-15, -30, -45),
            three(-20, -35, -50),
        ]);
        assert_eq!(made, [Ok(-15), Ok(-30), Ok(-45)]);
        assert_eq!((asked, renders), (3, 9));
    }

    #[test]
    fn a_version_too_dark_too_bright_or_like_its_neighbor_is_left_out() {
        let bad = three(-20, -21, -100);
        let (made, _, _) = run(vec![bad.clone(), bad]);
        assert_eq!(made[0], Ok(-20));
        assert!(why(&made[1]).contains("almost the same as subtle"));
        assert!(why(&made[2]).contains("too dark"));
        // The strong one is weaker than the medium one.
        let bad = three(-10, -40, -25);
        let (made, _, _) = run(vec![bad.clone(), bad]);
        assert_eq!(made[..2], [Ok(-10), Ok(-40)]);
        assert!(why(&made[2]).contains("not stronger than medium"));
        let bad = three(15, 30, 100);
        let (made, _, _) = run(vec![bad.clone(), bad]);
        assert!(why(&made[2]).contains("pure white"), "{made:?}");
    }

    #[test]
    fn a_feeling_may_go_darker_than_a_look() {
        let dark = three(-20, -40, -60);
        let (made, _, _) = run(vec![dark.clone(), dark]);
        assert_eq!(made[2], Ok(-60));
        let lightness = |c| {
            Measured::of(picture(Some(
                &serde_json::from_value::<Change>(change(c)).unwrap(),
            )))
            .stats
            .lightness[2]
        };
        assert!(lightness(-60) / lightness(0) < crate::look::DARKEST - 0.2);
    }

    #[test]
    fn a_dark_photo_keeps_its_light_and_a_daylight_one_all_settings() {
        let of = |factor: f32| {
            let mut image = picture(None);
            for pixel in &mut image.pixels {
                *pixel = pixel.map(|v| v * factor);
            }
            Measured::of(image)
        };
        let (day, night) = (of(0.6), of(0.02));
        assert_eq!(
            day.keeps(),
            1.0 + (day.stats.lightness[2] - 0.3) / 0.4 * (DARKEST - 1.0)
        );
        assert_eq!((day.reach().darker, day.reach().night), (1.0, 0.0));
        assert_eq!(day.reach().less(SHADOW_TINT_AT_NIGHT), 1.0);
        assert_eq!(
            (night.keeps(), night.reach().darker, night.reach().night),
            (1.0, 0.0, 1.0)
        );
        assert!((night.reach().less(SHADOW_TINT_AT_NIGHT) - SHADOW_TINT_AT_NIGHT).abs() < 1e-9);
        assert!(
            of(0.017)
                .beyond_limits(&night)
                .unwrap()
                .contains("too dark")
        );
        assert!(of(0.025).beyond_limits(&night).is_none());
        // Cool colors are for a night with lights of several colors.
        assert!(!night.reach().mixed);
        let mut signs = of(0.02).image;
        for pixel in signs.pixels.iter_mut().step_by(4) {
            *pixel = [0.02, 0.03, 0.2];
        }
        let signs = Measured::of(signs);
        assert!(signs.reach().mixed && signs.reach().night > 0.0);
        // Small settings are kept, large ones held back, and only at night.
        assert_eq!(day.reach().held(-1.0), -1.0);
        assert!((night.reach().held(-1.0) + 0.6).abs() < 1e-9);
        assert!(night.reach().held(0.25) > 0.22);
        let mut veiled = of(0.02).image;
        for pixel in &mut veiled.pixels {
            *pixel = pixel.map(|v| v + 0.006);
        }
        let why = Measured::of(veiled).beyond_limits(&night).unwrap();
        assert!(why.contains("blacks turned gray"), "{why}");
    }

    #[test]
    fn dimmed_lights_are_refused_even_if_the_middle_is_kept() {
        let usual = Measured::of(picture(None));
        let mut image = picture(None);
        for pixel in &mut image.pixels {
            *pixel = pixel.map(|v| v.min(0.08));
        }
        let why = Measured::of(image).beyond_limits(&usual);
        assert!(why.unwrap().contains("lights are too dim"));
    }

    #[test]
    fn a_correction_that_breaks_a_limit_is_not_taken() {
        let good = three(-15, -30, -45);
        let (made, asked, _) = run(vec![good.clone(), three(-15, -30, -100), good]);
        assert_eq!(made, [Ok(-15), Ok(-30), Ok(-45)]);
        assert_eq!(asked, 3);
    }

    #[test]
    fn an_unusable_or_impossible_answer_leaves_out_its_version_and_a_failed_one_all() {
        let mut wild = three(-15, -30, -45);
        wild["medium"]["contrast"] = json!(400);
        let left = json!({"subtle": change(-15), "strong": change(-45)});
        let (made, asked, _) = run(vec![wild, left]);
        assert_eq!((&made[0], &made[2], asked), (&Ok(-15), &Ok(-45), 2));
        assert!(why(&made[1]).contains("contrast 400 is outside"));

        let mut warm = three(-15, -30, -45);
        warm["strong"]["warmth"] = json!(5);
        let left = json!({"subtle": change(-15), "medium": change(-30)});
        let (made, _, _) = run(vec![warm, left]);
        assert_eq!(made[..2], [Ok(-15), Ok(-30)]);
        assert!(why(&made[2]).contains("no white balance"));

        // The correction itself is unusable, malformed or never comes.
        let good = three(-15, -30, -45);
        let mut wild = good.clone();
        wild["subtle"] = json!({"brightness": -10});
        let (made, _, _) = run(vec![good.clone(), wild]);
        assert!(made[0].is_err() && made[1] == Ok(-30) && made[2] == Ok(-45));
        for answers in [
            vec![],
            vec![json!("I would make it darker")],
            vec![good.clone()],
            vec![good, json!([1, 2, 3])],
        ] {
            let (made, _, _) = run(answers);
            assert!(made.iter().all(Result::is_err), "{made:?}");
        }
    }
}
