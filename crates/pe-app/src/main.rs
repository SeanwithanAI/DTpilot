//! `dtpilot-window`: dtpilot's windows.
//!
//! Opened by itself it is the setup window: what `dtpilot install` would do, and buttons to do it.
//!
//! `dtpilot-window versions PHOTO-NAME DTPILOT suggest RAW --out DIR …` is the panel's "suggest
//! versions". It runs that dtpilot command and shows each version as soon as it is ready. For every
//! version ticked when "make duplicates" is pressed it prints `pick: SIDECAR`; closing the window
//! picks nothing. It writes no files. `dtpilot job`, which starts it, stops what is still running
//! when it ends.

// Without this, Windows opens a console beside the window.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod settings;
mod setup;
mod versions;

use std::process::{Command, ExitCode};

use eframe::egui;

/// Dark, as darktable is, with tick boxes and buttons that can be seen on it.
fn look(context: &egui::Context) {
    context.set_theme(egui::Theme::Dark);
    context.style_mut_of(egui::Theme::Dark, |style| {
        style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, egui::Color32::GRAY);
        style.visuals.widgets.inactive.fg_stroke.color = egui::Color32::from_gray(225);
        style.visuals.widgets.noninteractive.fg_stroke.color = egui::Color32::from_gray(200);
    });
}

/// A program to start without a console window of its own on Windows.
fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    }
    command
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = match arguments.split_first() {
        None => setup::run(),
        Some((kind, [photo, program, rest @ ..])) if kind == "versions" && !rest.is_empty() => {
            versions::run(photo, program, rest)
        }
        _ => Err(anyhow::anyhow!(
            "usage: dtpilot-window versions PHOTO-NAME DTPILOT suggest RAW --out DIR ..."
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            println!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}
