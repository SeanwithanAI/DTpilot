//! The window of "suggest versions".

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow, bail};
use eframe::egui::{self, Align, Layout, RichText, TextureHandle, vec2};
use serde::Deserialize;

use crate::{look, quiet};

/// One version, as `dtpilot suggest` prints it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Version {
    name: String,
    picture: PathBuf,
    sidecar: PathBuf,
}

/// What a line of `dtpilot suggest` says.
#[derive(Debug, PartialEq)]
enum Line {
    Version(Version),
    Next(String),
    LeftOut(String),
    Error(String),
    Other,
}

fn read_line(line: &str) -> Line {
    let Some((kind, rest)) = line.trim().split_once(": ") else {
        return Line::Other;
    };
    match kind {
        "version" => match serde_json::from_str(rest) {
            Ok(version) => Line::Version(version),
            Err(error) => Line::LeftOut(format!("a version that cannot be read ({error})")),
        },
        "next" => Line::Next(rest.to_owned()),
        "left out" => Line::LeftOut(rest.to_owned()),
        "error" | "Error" => Line::Error(rest.to_owned()),
        _ => Line::Other,
    }
}

fn button_label(count: usize) -> String {
    match count {
        0 => "tick the versions you want".to_owned(),
        1 => "make 1 duplicate".to_owned(),
        _ => format!("make {count} duplicates"),
    }
}

/// What dtpilot has said so far, and what is ticked: the window without its widgets.
#[derive(Default)]
struct State {
    versions: Vec<Version>,
    ticked: Vec<bool>,
    shown: usize,
    working_on: Option<String>,
    left_out: Vec<String>,
    error: Option<String>,
    /// Whether dtpilot has ended, and whether it succeeded.
    ended: Option<bool>,
}

impl State {
    fn hear(&mut self, line: Line) {
        match line {
            Line::Version(version) => {
                self.versions.push(version);
                self.ticked.push(false);
            }
            Line::Next(name) => self.working_on = Some(name),
            Line::LeftOut(why) => self.left_out.push(why),
            Line::Error(why) => self.error = Some(why),
            Line::Other => {}
        }
    }

    fn status(&self) -> String {
        let text = match (self.ended, &self.working_on) {
            (Some(true), _) => "all versions are ready".to_owned(),
            (Some(false), _) => {
                let why = self.error.as_deref().unwrap_or("it failed");
                format!("dtpilot stopped: {why}")
            }
            (None, Some(name)) => format!("working on {name}"),
            (None, None) => "starting".to_owned(),
        };
        if self.left_out.is_empty() {
            text
        } else {
            format!("{text} (left out: {})", self.left_out.join("; "))
        }
    }

    fn picks(&self) -> Vec<&Path> {
        let ticked = self.versions.iter().zip(&self.ticked);
        ticked
            .filter(|(_, ticked)| **ticked)
            .map(|(version, _)| version.sidecar.as_path())
            .collect()
    }
}

/// A line dtpilot printed, with the picture of a version, or that it has ended.
enum Heard {
    Line(Line, Option<egui::ColorImage>),
    Ended,
}

struct Window {
    state: State,
    pictures: Vec<Option<TextureHandle>>,
    heard: Receiver<Heard>,
    /// The dtpilot at work; none in tests.
    child: Option<Child>,
    /// The sidecars picked, for after the window is closed.
    picked: Arc<Mutex<Vec<PathBuf>>>,
    failed: Arc<Mutex<Option<String>>>,
}

fn load_picture(path: &Path) -> Result<egui::ColorImage> {
    let picture = image::open(path)
        .with_context(|| format!("cannot open {}", path.display()))?
        .into_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(size, &picture))
}

/// Runs `program` with `arguments` and shows its versions until the window is closed.
pub fn run(photo: &str, program: &str, arguments: &[String]) -> Result<()> {
    let picked = Arc::new(Mutex::new(Vec::new()));
    let failed = Arc::new(Mutex::new(None));
    let (picks, failure) = (picked.clone(), failed.clone());
    let mut command = quiet(program);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1200.0, 860.0])
            .with_min_inner_size([640.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        &format!("dtpilot: versions of {photo}"),
        options,
        Box::new(move |creation| {
            look(&creation.egui_ctx);
            let mut child = command.spawn()?;
            let (say, heard) = channel();
            let out = child.stdout.take().context("no output")?;
            let errors = child.stderr.take().context("no error output")?;
            let (context, also) = (creation.egui_ctx.clone(), say.clone());
            let errors = std::thread::spawn(move || {
                for line in BufReader::new(errors).lines().map_while(Result::ok) {
                    println!("{line}");
                    also.send(Heard::Line(read_line(&line), None)).ok();
                }
            });
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    println!("{line}");
                    let line = read_line(&line);
                    let picture = match &line {
                        Line::Version(version) => load_picture(&version.picture).ok(),
                        _ => None,
                    };
                    say.send(Heard::Line(line, picture)).ok();
                    context.request_repaint();
                }
                errors.join().ok();
                say.send(Heard::Ended).ok();
                context.request_repaint();
            });
            Ok(Box::new(Window {
                state: State::default(),
                pictures: Vec::new(),
                heard,
                child: Some(child),
                picked: picks,
                failed: failure,
            }))
        }),
    )
    .map_err(|error| anyhow!("the window could not be opened ({error})"))?;
    for sidecar in picked.lock().unwrap().iter() {
        println!("pick: {}", sidecar.display());
    }
    if let Some(why) = failed.lock().unwrap().take() {
        bail!("{why}");
    }
    Ok(())
}

impl Window {
    fn listen(&mut self, context: &egui::Context) {
        while let Ok(heard) = self.heard.try_recv() {
            match heard {
                Heard::Line(line, picture) => {
                    if let Line::Version(version) = &line {
                        self.pictures.push(picture.map(|picture| {
                            context.load_texture(&version.name, picture, Default::default())
                        }));
                    }
                    self.state.hear(line);
                }
                Heard::Ended => {
                    self.state.ended = Some(
                        self.child
                            .as_mut()
                            .is_some_and(|c| c.wait().is_ok_and(|s| s.success())),
                    );
                }
            }
        }
    }

    fn footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if self.state.ended.is_none() {
                ui.spinner();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let count = self.state.picks().len();
                let make = egui::Button::new(RichText::new(button_label(count)).strong());
                if ui.add_enabled(count > 0, make).clicked() {
                    *self.picked.lock().unwrap() =
                        self.state.picks().into_iter().map(Path::to_owned).collect();
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if ui.button("close without a duplicate").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let status = self.state.status();
                    ui.add(egui::Label::new(&status).truncate())
                        .on_hover_text(&status);
                });
            });
        });
    }

    fn strip(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal(|ui| {
                for (i, version) in self.state.versions.iter().enumerate() {
                    ui.vertical(|ui| {
                        ui.set_width(210.0);
                        let picture = self.pictures.get(i).and_then(Option::as_ref);
                        let shown = i == self.state.shown;
                        let clicked = match picture {
                            Some(texture) => {
                                let small = egui::Image::new(texture).max_size(vec2(200.0, 140.0));
                                ui.add(egui::Button::image(small).selected(shown))
                            }
                            None => ui.button("no picture"),
                        }
                        .on_hover_text("show it large")
                        .clicked();
                        if clicked {
                            self.state.shown = i;
                        }
                        ui.checkbox(&mut self.state.ticked[i], &version.name);
                    });
                }
            });
        });
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.end();
    }
}

impl Window {
    fn show(&mut self, ui: &mut egui::Ui) {
        let context = ui.ctx().clone();
        self.listen(&context);
        egui::Panel::bottom("footer").show(ui, |ui| {
            ui.add_space(6.0);
            self.footer(ui);
            ui.add_space(6.0);
        });
        if !self.state.versions.is_empty() {
            egui::Panel::bottom("strip").show(ui, |ui| {
                ui.add_space(6.0);
                self.strip(ui);
                ui.add_space(6.0);
            });
        }
        egui::CentralPanel::default().show(ui, |ui| {
            let shown = self.state.shown;
            let Some(version) = self.state.versions.get(shown) else {
                ui.centered_and_justified(|ui| {
                    let text = match self.state.ended {
                        None => "The first version is on its way…",
                        Some(_) => "There is no version to show.",
                    };
                    ui.label(RichText::new(text).heading());
                });
                return;
            };
            ui.vertical_centered(|ui| ui.label(RichText::new(&version.name).heading()));
            if let Some(Some(texture)) = self.pictures.get(shown) {
                ui.centered_and_justified(|ui| {
                    ui.add(egui::Image::new(texture).shrink_to_fit());
                });
            }
        });
    }

    fn end(&mut self) {
        // Picked early or closed: dtpilot need not finish. `dtpilot job` ends what it started.
        if let Some(child) = &mut self.child {
            child.kill().ok();
            child.wait().ok();
        }
        if self.state.ended == Some(false) && self.state.versions.is_empty() {
            let why = self.state.error.clone();
            *self.failed.lock().unwrap() = Some(why.unwrap_or_else(|| "it failed".into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::{Harness, kittest::Queryable};

    use super::*;

    /// A real click on a tick box and on the button, without a screen.
    #[test]
    fn what_is_ticked_when_the_button_is_pressed_is_picked() {
        let (say, heard) = channel();
        let picked = Arc::new(Mutex::new(Vec::new()));
        let window = Window {
            state: State::default(),
            pictures: Vec::new(),
            heard,
            child: None,
            picked: picked.clone(),
            failed: Arc::default(),
        };
        let mut harness = Harness::new_ui_state(|ui, window: &mut Window| window.show(ui), window);
        harness.run_steps(2);
        harness.get_by_label("The first version is on its way…");
        for name in ["one", "two"] {
            let picture = egui::ColorImage::filled([30, 20], egui::Color32::RED);
            let line = read_line(&version(name));
            say.send(Heard::Line(line, Some(picture))).unwrap();
        }
        harness.run_steps(2);
        harness.get_by_label("tick the versions you want").click();
        harness.run_steps(2);
        assert!(picked.lock().unwrap().is_empty());
        harness.get_by_label("two").click();
        harness.run_steps(2);
        harness.get_by_label("make 1 duplicate").click();
        harness.run_steps(2);
        assert_eq!(*picked.lock().unwrap(), [PathBuf::from("/o/two.xmp")]);
    }

    fn version(name: &str) -> String {
        format!(
            r#"version: {{"name": "{name}", "picture": "/o/{name}.jpg", "sidecar": "/o/{name}.xmp", "more": 1}}"#
        )
    }

    #[test]
    fn the_window_understands_what_dtpilot_says() {
        let Line::Version(v) = read_line(&version("a: b")) else {
            panic!("not a version");
        };
        assert_eq!((v.name.as_str(), v.sidecar), ("a: b", "/o/a: b.xmp".into()));
        assert_eq!(
            read_line("next: your usual edit\n"),
            Line::Next("your usual edit".into())
        );
        assert_eq!(
            read_line("left out: x: too old"),
            Line::LeftOut("x: too old".into())
        );
        assert_eq!(read_line("Error: it broke"), Line::Error("it broke".into()));
        assert_eq!(read_line("Something: else"), Line::Other);
        assert_eq!(read_line("nothing"), Line::Other);
    }

    #[test]
    fn only_ticked_versions_are_picked_and_the_status_says_what_happens() {
        let mut state = State::default();
        assert_eq!(state.status(), "starting");
        state.hear(read_line("next: 2"));
        assert_eq!(state.status(), "working on 2");
        for name in ["1", "2", "3"] {
            state.hear(read_line(&version(name)));
        }
        assert!(state.picks().is_empty());
        state.ticked[0] = true;
        state.ticked[2] = true;
        assert_eq!(
            state.picks(),
            [Path::new("/o/1.xmp"), Path::new("/o/3.xmp")]
        );
        assert_eq!(button_label(state.picks().len()), "make 2 duplicates");
        assert_eq!(button_label(1), "make 1 duplicate");
        state.hear(read_line("left out: Neon: too old"));
        state.ended = Some(true);
        assert_eq!(
            state.status(),
            "all versions are ready (left out: Neon: too old)"
        );
        state.hear(read_line("error: it broke"));
        state.ended = Some(false);
        assert!(state.status().starts_with("dtpilot stopped: it broke"));
    }
}
