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
/// The least and the most of the median lightness (OKLab).
const DARKEST: f32 = 0.55;
const BRIGHTEST: f32 = 1.6;
/// A near-black photo may always get this much lighter.
const LIGHTER: f32 = 0.2;
/// The share of the picture that may turn black, or white, on top of what is.
const MORE_BLACK: f32 = 0.10;
const MORE_WHITE: f32 = 0.10;
/// OKLab lightness below which nothing can be seen, and above which it is paper white.
const BLACK: f32 = 0.06;
const WHITE: f32 = 0.985;
/// The least mean difference (CIEDE2000) that shows between two versions side by side.
const VISIBLE: f32 = 2.0;

/// The mean difference from the usual edit that the AI is asked to aim for. A version with less is
/// still made.
fn aim(strength: Strength) -> f32 {
    match strength {
        Strength::Subtle => 3.0,
        Strength::Medium => 6.0,
        Strength::Strong => 10.0,
    }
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
pub fn entries(base: &LookBase, change: &Change) -> Result<Vec<HistoryItem>> {
    let share = |percent: i32| f64::from(percent) / 100.0;
    let mut settings = base.start()?;
    let v = &mut settings.values;
    v[0] *= BRIGHTNESS.powf(share(change.brightness));
    v[1] *= CONTRAST.powf(share(change.contrast));
    let color = share(change.color_strength);
    v[2] += color * if color < 0.0 { MUTED } else { VIVID };
    for (at, tint, amount) in [
        (
            3,
            change.shadow_tint,
            share(change.shadow_tint_amount) * SHADOW_TINT,
        ),
        (
            5,
            change.highlight_tint,
            share(change.highlight_tint_amount) * HIGHLIGHT_TINT,
        ),
    ] {
        let hue = hue(tint).to_radians();
        v[at] += amount * hue.cos();
        v[at + 1] += amount * hue.sin();
    }
    let black = share(change.black_point);
    let mut cast = Cast {
        black: (-black).max(0.0) * DEEPER,
        // The eye sees the first bit of light in black best.
        faded: black.max(0.0).powi(2) * FADED,
        ..Cast::default()
    };
    if change.warmth != 0 {
        // A bluer light is assumed, so its correction warms.
        let shift = -share(change.warmth) * WARMTH;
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
struct Measured {
    image: LinearImage,
    stats: LookStats,
    black: f32,
    white: f32,
}

impl Measured {
    fn of(image: LinearImage) -> Self {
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
            image,
        }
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

    /// The least and the most of a version's median lightness, and the most black and white it may
    /// have, if this is the usual edit.
    fn room(&self) -> [f32; 4] {
        let own = self.stats.lightness[2];
        [
            own * DARKEST,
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
    let mut before = ("the usual edit", usual, 0.0);
    for (strength, version) in versions {
        let from_usual = compare(&usual.image, &version.image)?.mean_delta_e;
        let step = compare(&before.1.image, &version.image)?.mean_delta_e;
        let problem = version.beyond_limits(usual).or_else(|| {
            if step < VISIBLE {
                Some(format!(
                    "it looks almost the same as {} (difference {step:.1}, at least {VISIBLE:.1} is needed)",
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
/// `possible` tells whether the edit can take some settings. `render` develops the photo with them;
/// `None` is the usual edit. It fails only when darktable does, which stops everything. `say` hears
/// what is being done.
pub fn versions(
    provider: &dyn Provider,
    feeling: &str,
    possible: &dyn Fn(&Change) -> Result<()>,
    render: &mut dyn FnMut(Option<&Change>) -> Result<LinearImage>,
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
    let usual = Measured::of(render(None)?);
    let usual_shown = usual.shown()?;
    let [least, most, black, white] = usual.room().map(|v| (v * 100.0).round());
    let room = format!(
        "middle lightness from {least} to {most}, pure black at most {black} % and pure white at most {white} % \
         of the picture"
    );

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
        measured.insert(*strength, Measured::of(render(Some(change))?));
    }
    let mut wrong = problems(&usual, &measured)?;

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
                    timid: (away < aim(*strength)).then_some((away, aim(*strength))),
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
        wrong = problems(&usual, &measured)?;
        if !moved {
            break;
        }
        say(&format!("the corrected versions ({round})"));
        let mut new_measured = BTreeMap::new();
        for (strength, change) in &new_changes {
            new_measured.insert(*strength, Measured::of(render(Some(change))?));
        }
        let new_wrong = problems(&usual, &new_measured)?;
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
        let mut render = |change: Option<&Change>| {
            renders += 1;
            Ok(picture(change))
        };
        let possible = |c: &Change| -> Result<()> {
            anyhow::ensure!(c.warmth == 0, "no white balance");
            Ok(())
        };
        let made = versions(&mock, "calm", &possible, &mut render, &|_| {}).unwrap();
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
        assert_eq!((asked, renders), (2, 4));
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
        assert_eq!((asked, renders), (3, 10));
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
        let dark = three(-20, -45, -70);
        let (made, _, _) = run(vec![dark.clone(), dark]);
        assert_eq!(made[2], Ok(-70));
        let lightness = |c| {
            Measured::of(picture(Some(
                &serde_json::from_value::<Change>(change(c)).unwrap(),
            )))
            .stats
            .lightness[2]
        };
        assert!(lightness(-70) / lightness(0) < crate::look::DARKEST - 0.2);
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
