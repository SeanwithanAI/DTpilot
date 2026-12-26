//! The setup window: installs dtpilot and its panel in darktable, or removes them. `dtpilot install`,
//! the program beside this one, does the work and says what it changes.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use anyhow::{Context, Result, anyhow};
use eframe::egui::{self, RichText};

use crate::{look, quiet, settings::Settings};

/// What `dtpilot install` is asked.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Look,
    Install,
    Remove,
}

impl Ask {
    fn arguments(self) -> &'static [&'static str] {
        match self {
            Ask::Look => &["install"],
            Ask::Install => &["install", "--confirm"],
            Ask::Remove => &["install", "--uninstall", "--confirm"],
        }
    }
}

type Answer = std::result::Result<String, String>;
/// Runs dtpilot; replaced in tests.
type Runner = Box<dyn Fn(Ask) -> Receiver<Answer>>;

struct Setup {
    settings: Settings,
    runner: Runner,
    asked: Ask,
    waiting: Option<Receiver<Answer>>,
    answer: Option<Answer>,
    /// "Remove" was pressed once.
    sure: bool,
}

/// The dtpilot beside this program.
pub fn dtpilot() -> Result<PathBuf> {
    let here = std::env::current_exe()?;
    let program = here.with_file_name(format!("dtpilot{}", std::env::consts::EXE_SUFFIX));
    anyhow::ensure!(
        program.is_file(),
        "the program dtpilot must be in the same folder as this one ({})",
        program.display()
    );
    Ok(program)
}

fn ask(what: Ask) -> Answer {
    let run = || -> Result<Answer> {
        let output = quiet(dtpilot()?)
            .args(what.arguments())
            .output()
            .context("dtpilot does not start")?;
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
        Ok(if output.status.success() {
            Ok(text(&output.stdout))
        } else {
            Err(text(&output.stderr))
        })
    };
    run().unwrap_or_else(|error| Err(format!("{error:#}")))
}

/// Shows the window until it is closed.
pub fn run() -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([760.0, 620.0])
            .with_min_inner_size([480.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native(
        "dtpilot setup",
        options,
        Box::new(|creation| {
            look(&creation.egui_ctx);
            let context = creation.egui_ctx.clone();
            let runner = move |what| {
                let (say, answer) = channel();
                let context = context.clone();
                std::thread::spawn(move || {
                    say.send(ask(what)).ok();
                    context.request_repaint();
                });
                answer
            };
            Ok(Box::new(Setup::new(Box::new(runner), Settings::real())))
        }),
    )
    .map_err(|error| anyhow!("the window could not be opened ({error})"))
}

impl Setup {
    fn new(runner: Runner, settings: Settings) -> Self {
        let waiting = Some(runner(Ask::Look));
        Self {
            settings,
            runner,
            asked: Ask::Look,
            waiting,
            answer: None,
            sure: false,
        }
    }

    fn start(&mut self, what: Ask) {
        self.asked = what;
        self.answer = None;
        self.sure = false;
        self.waiting = Some((self.runner)(what));
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        if let Some(answer) = self.waiting.as_ref().and_then(|w| w.try_recv().ok()) {
            self.waiting = None;
            self.answer = Some(answer);
        }
        egui::Panel::bottom("buttons").show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| self.buttons(ui));
            ui.add_space(8.0);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.label(RichText::new("dtpilot: an autopilot for darktable").heading());
            ui.add_space(4.0);
            ui.label(
                "Adds a panel to darktable 5.6.2 that does your easy edits on new duplicates. Your photos are \
                 never changed, and AI is off until you pick it.",
            );
            ui.add_space(12.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                match &self.answer {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("one moment");
                    });
                }
                Some(Ok(text)) => {
                    // The last sentence is for the command line.
                    let text = text.replace(" Add --confirm to do it.", "");
                    ui.add(egui::Label::new(text).wrap());
                }
                Some(Err(why)) => {
                    ui.colored_label(egui::Color32::from_rgb(255, 150, 120), why);
                }
                }
                ui.add_space(12.0);
                ui.separator();
                ui.add_space(6.0);
                self.settings.show(ui);
            });
        });
    }

    fn buttons(&mut self, ui: &mut egui::Ui) {
        let idle = self.waiting.is_none();
        let to_do = matches!((&self.answer, self.asked), (Some(Ok(text)), Ask::Look) if text.starts_with("This would"));
        if ui
            .add_enabled(
                idle && to_do,
                egui::Button::new(RichText::new("install").strong()),
            )
            .clicked()
        {
            self.start(Ask::Install);
        }
        if ui
            .add_enabled(idle, egui::Button::new("look again"))
            .clicked()
        {
            self.start(Ask::Look);
        }
        let remove = if self.sure {
            "yes, remove dtpilot"
        } else {
            "remove dtpilot"
        };
        if ui.add_enabled(idle, egui::Button::new(remove)).clicked() {
            if self.sure {
                self.start(Ask::Remove);
            } else {
                self.sure = true;
            }
        }
    }
}

impl eframe::App for Setup {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use egui_kittest::{Harness, kittest::Queryable};

    use super::*;

    #[test]
    fn it_installs_only_when_told_and_removes_only_when_sure() {
        let asked = Rc::new(RefCell::new(Vec::new()));
        let log = asked.clone();
        let runner = move |what| {
            log.borrow_mut().push(what);
            let (say, answer) = channel();
            let text = match what {
                Ask::Look => {
                    "This would:\n  write a file\nNothing was changed. Add --confirm to do it."
                }
                Ask::Install => "dtpilot is installed.",
                Ask::Remove => "dtpilot is removed.",
            };
            say.send(Ok(text.to_owned())).unwrap();
            answer
        };
        let setup = Setup::new(Box::new(runner), crate::settings::tests::stand_in(&[]).0);
        let mut harness = Harness::new_ui_state(|ui, setup: &mut Setup| setup.show(ui), setup);
        harness.run_steps(3);
        assert_eq!(*asked.borrow(), [Ask::Look]);
        harness.get_by_label("install").click();
        harness.run_steps(3);
        harness.get_by_label("dtpilot is installed.");
        // Once is enough.
        harness.get_by_label("install").click();
        harness.run_steps(3);
        assert_eq!(*asked.borrow(), [Ask::Look, Ask::Install]);
        harness.get_by_label("remove dtpilot").click();
        harness.run_steps(3);
        assert_eq!(asked.borrow().len(), 2);
        harness.get_by_label("yes, remove dtpilot").click();
        harness.run_steps(3);
        assert_eq!(asked.borrow().last(), Some(&Ask::Remove));
    }

    #[test]
    fn a_refusal_is_shown_and_nothing_can_be_installed() {
        let runner = |_| {
            let (say, answer) = channel();
            say.send(Err("Error: darktable was not found".to_owned()))
                .unwrap();
            answer
        };
        let setup = Setup::new(Box::new(runner), crate::settings::tests::stand_in(&[]).0);
        let mut harness = Harness::new_ui_state(|ui, setup: &mut Setup| setup.show(ui), setup);
        harness.run_steps(3);
        harness.get_by_label("Error: darktable was not found");
        harness.get_by_label("install").click();
        harness.run_steps(3);
        assert_eq!(harness.state().asked, Ask::Look);
    }
}
