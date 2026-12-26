//! The panel's settings in the setup window: the photo and look folders, and the AI. `dtpilot settings`
//! reads and keeps them.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;

use anyhow::{Context, Result};
use eframe::egui;

use crate::{quiet, setup::dtpilot};

/// `--ai` names, as the panel calls them, and what each needs.
const AIS: [(&str, &str, &str); 7] = [
    (
        "none",
        "none (AI is off)",
        "Nothing uses AI. Matching a look and your usual edit never need one.",
    ),
    (
        "ollama",
        "gemma (on this computer)",
        "Needs Ollama with gemma4:12b, and a graphics card with 12 GB. Nothing is sent to the internet.",
    ),
    (
        "claude-code",
        "Claude, your plan (internet)",
        "Needs Claude Code, signed in. Sends Anthropic small previews without metadata.",
    ),
    (
        "claude",
        "Claude, paid API (internet)",
        "Needs `ant auth login` or ANTHROPIC_API_KEY. Sends Anthropic small previews without metadata, billed to your API account.",
    ),
    (
        "hermes",
        "Hermes Agent (your server)",
        "Sends your server small previews without metadata; it passes them on to the model it uses.",
    ),
    (
        "openai",
        "OpenAI, paid API (internet)",
        "Needs an API key from platform.openai.com. Sends OpenAI small previews without metadata, billed to your API account.",
    ),
    (
        "gemini",
        "Google Gemini, API (internet)",
        "Needs an API key from aistudio.google.com. Sends Google small previews without metadata. With a free key, \
         Google may use them to improve its products and people there may see them; with a paid one it does not.",
    ),
];

/// The AIs that need a key, and what the empty field says.
const KEYS: [(&str, &str); 3] = [
    ("hermes", "API_SERVER_KEY on the server"),
    ("openai", "API key"),
    ("gemini", "API key"),
];

type Values = BTreeMap<String, String>;
/// Changes to make (NAME=VALUE), and an AI with a key to save for it; gives the settings after that.
type Store = Box<dyn Fn(&[String], Option<(&str, &str)>) -> Result<Values>>;
/// Asks for a folder.
type Pick = Box<dyn Fn() -> Option<PathBuf>>;

pub struct Settings {
    store: Store,
    pick: Pick,
    kept: Values,
    now: Values,
    /// A typed key for the picked AI, until it is saved.
    key: String,
    /// What the last save said, and whether it worked.
    told: Option<(bool, String)>,
}

fn store(changes: &[String], key: Option<(&str, &str)>) -> Result<Values> {
    let mut command = quiet(dtpilot()?);
    command.arg("settings");
    for change in changes {
        command.arg(format!("--set={change}"));
    }
    if let Some((ai, _)) = key {
        command.arg(format!("--key={ai}"));
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("dtpilot does not start")?;
    // The key goes in here, never on the command line. Closed right after, so dtpilot goes on.
    child
        .stdin
        .take()
        .context("no way to dtpilot")?
        .write_all(key.map_or("", |k| k.1).as_bytes())
        .ok();
    let output = child.wait_with_output()?;
    let errors = String::from_utf8_lossy(&output.stderr);
    anyhow::ensure!(
        output.status.success(),
        "{}",
        errors.trim().trim_start_matches("Error: ")
    );
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect())
}

impl Settings {
    /// With the real dtpilot and the system's own folder dialog.
    pub fn real() -> Self {
        Self::new(
            Box::new(store),
            Box::new(|| rfd::FileDialog::new().pick_folder()),
        )
    }

    fn new(store: Store, pick: Pick) -> Self {
        let (kept, told) = match store(&[], None) {
            Ok(values) => (values, None),
            Err(error) => (Values::new(), Some((false, format!("{error:#}")))),
        };
        Self {
            store,
            pick,
            now: kept.clone(),
            kept,
            key: String::new(),
            told,
        }
    }

    fn save(&mut self) {
        let changes: Vec<String> = self
            .now
            .iter()
            .filter(|(name, value)| self.kept.get(*name) != Some(value))
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let ai = self.now.get("ai").map_or("", String::as_str);
        let key = (!self.key.is_empty()).then_some((ai, self.key.as_str()));
        self.told = Some(match (self.store)(&changes, key) {
            Ok(values) => {
                self.key.clear();
                self.now.clone_from(&values);
                self.kept = values;
                (
                    true,
                    "Saved. darktable uses it the next time it starts.".to_owned(),
                )
            }
            Err(error) => (false, format!("Not saved: {error:#}")),
        });
    }

    fn folder(&mut self, ui: &mut egui::Ui, name: &str, label: &str, button: &str, several: bool) {
        let title = ui.label(label);
        ui.horizontal(|ui| {
            let value = self.now.entry(name.to_owned()).or_default();
            let width = (ui.available_width() - 130.0).max(100.0);
            ui.add(egui::TextEdit::singleline(value).desired_width(width))
                .labelled_by(title.id);
            if ui.button(button).clicked()
                && let Some(folder) = (self.pick)()
            {
                let folder = folder.display().to_string();
                if several && !value.trim().is_empty() {
                    *value = format!("{};{folder}", value.trim_end_matches([';', ' ']));
                } else {
                    *value = folder;
                }
            }
        });
        ui.add_space(6.0);
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        self.folder(
            ui,
            "photos",
            "Folders with your edited photos, to learn your style from (only read; several with ; between)",
            "add a folder…",
            true,
        );
        self.folder(
            ui,
            "looks",
            "Folder with pictures whose look you like",
            "choose a folder…",
            false,
        );
        let ai = self.now.entry("ai".to_owned()).or_default();
        let picked = AIS.iter().find(|a| a.0 == ai).unwrap_or(&AIS[0]);
        egui::ComboBox::from_label(
            "AI, used only by \"by scene\", the review and versions for a feeling",
        )
        .selected_text(picked.1)
        .show_ui(ui, |ui| {
            for (name, label, _) in AIS {
                if ui.selectable_value(ai, name.to_owned(), label).changed() {
                    // Never one service's key for another.
                    self.key.clear();
                }
            }
        });
        ui.label(egui::RichText::new(picked.2).weak());
        if let Some((name, hint)) = KEYS.iter().find(|k| k.0 == picked.0) {
            let hint = if self.kept.contains_key(&format!("{name}_key")) {
                "saved; type a new one to replace it"
            } else {
                hint
            };
            let mut fields = Vec::new();
            if *name == "hermes" {
                let url = self.now.entry("hermes_url".to_owned()).or_default();
                fields.push(("address", egui::TextEdit::singleline(url)));
            }
            let key = egui::TextEdit::singleline(&mut self.key);
            fields.push(("key", key.password(true).hint_text(hint)));
            for (label, field) in fields {
                ui.horizontal(|ui| {
                    let title = ui.add_sized([60.0, 20.0], egui::Label::new(label));
                    ui.add_sized([360.0, 20.0], field).labelled_by(title.id);
                });
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let changed = self.now != self.kept || !self.key.is_empty();
            if ui
                .add_enabled(changed, egui::Button::new("save settings"))
                .clicked()
            {
                self.save();
            }
            if let Some((worked, text)) = &self.told {
                let color = if *worked {
                    egui::Color32::from_rgb(150, 220, 150)
                } else {
                    egui::Color32::from_rgb(255, 150, 120)
                };
                ui.colored_label(color, text);
            }
        });
    }
}

#[cfg(test)]
pub mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use egui_kittest::{Harness, kittest::Queryable};

    use super::*;

    type Calls = Rc<RefCell<Vec<(Vec<String>, String)>>>;

    /// Settings that are kept nowhere, and what was asked of them.
    pub fn stand_in(first: &[(&str, &str)]) -> (Settings, Calls) {
        let kept: Values = first
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect();
        let kept = RefCell::new(kept);
        let calls = Calls::default();
        let log = calls.clone();
        let store = move |changes: &[String], key: Option<(&str, &str)>| {
            let key = key.map_or(String::new(), |(ai, key)| format!("{ai}: {key}"));
            log.borrow_mut().push((changes.to_vec(), key));
            anyhow::ensure!(!changes.iter().any(|c| c.contains("bad")), "a bad folder");
            let mut kept = kept.borrow_mut();
            for (name, value) in changes.iter().filter_map(|c| c.split_once('=')) {
                kept.insert(name.to_owned(), value.to_owned());
            }
            Ok(kept.clone())
        };
        let pick = || Some(PathBuf::from("/nas"));
        (Settings::new(Box::new(store), Box::new(pick)), calls)
    }

    #[test]
    fn only_what_changed_is_saved_and_a_key_goes_apart() {
        let (settings, calls) = stand_in(&[
            ("photos", "/a"),
            ("looks", "/l"),
            ("ai", "hermes"),
            ("hermes_url", "http://localhost:8642"),
        ]);
        let mut harness = Harness::new_ui_state(|ui, s: &mut Settings| s.show(ui), settings);
        harness.get_by_label("save settings").click();
        harness.run_steps(3);
        assert_eq!(calls.borrow().len(), 1, "nothing to save yet");
        harness.get_by_label("add a folder…").click();
        harness.run_steps(3);
        assert_eq!(harness.state().now["photos"], "/a;/nas");
        harness.get_by_label("key").focus();
        harness.run_steps(2);
        harness.get_by_label("key").type_text("s3cret");
        harness.run_steps(3);
        harness.get_by_label("save settings").click();
        harness.run_steps(3);
        assert_eq!(
            calls.borrow().last().unwrap(),
            &(
                vec!["photos=/a;/nas".to_owned()],
                "hermes: s3cret".to_owned()
            )
        );
        assert!(harness.state().key.is_empty());
        harness.get_by_label_contains("Saved.");
    }

    #[test]
    fn a_key_typed_for_one_service_never_goes_to_another() {
        let (mut settings, calls) =
            stand_in(&[("photos", "/a"), ("looks", "/l"), ("ai", "openai")]);
        settings.key = "for-openai".to_owned();
        let mut harness = Harness::new_ui_state(|ui, s: &mut Settings| s.show(ui), settings);
        assert!(harness.query_by_label("address").is_none());
        harness.get_by_role(egui::accesskit::Role::ComboBox).click();
        harness.run_steps(3);
        harness
            .get_by_label("Google Gemini, API (internet)")
            .click();
        harness.run_steps(3);
        assert_eq!(harness.state().now["ai"], "gemini");
        assert!(harness.state().key.is_empty());
        harness.get_by_label_contains("With a free key");
        harness.get_by_label("key").focus();
        harness.run_steps(2);
        harness.get_by_label("key").type_text("for-gemini");
        harness.run_steps(3);
        harness.get_by_label("save settings").click();
        harness.run_steps(3);
        assert_eq!(
            calls.borrow().last().unwrap(),
            &(
                vec!["ai=gemini".to_owned()],
                "gemini: for-gemini".to_owned()
            )
        );
    }

    #[test]
    fn a_refused_change_stays_to_be_corrected() {
        let (mut settings, _) = stand_in(&[("photos", "/a"), ("ai", "ollama")]);
        settings.now.insert("photos".to_owned(), "bad".to_owned());
        settings.save();
        assert_eq!(
            settings.told,
            Some((false, "Not saved: a bad folder".to_owned()))
        );
        assert_eq!(
            (&*settings.now["photos"], &*settings.kept["photos"]),
            ("bad", "/a")
        );
    }
}
