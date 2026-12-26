//! `dtpilot settings`: shows and changes the panel's settings, for the setup window.

use std::io::Read;

use anyhow::{Context, Result};
use pe_core::places;
use pe_output::{KEY_FILE_NAME, PANEL_AIS, read_settings, save_hermes_key, save_settings};

/// Saves the changes (NAME=VALUE), and the Hermes key from standard input if asked. Returns the settings.
pub fn run(changes: &[String], hermes_key: bool) -> Result<String> {
    let config =
        places::darktable_config_dir().context("cannot tell where darktable's settings are")?;
    let data = places::data_dir().context("cannot tell where dtpilot's files go")?;
    let changes: Vec<(String, String)> = changes
        .iter()
        .map(|c| {
            let (name, value) = c
                .split_once('=')
                .with_context(|| format!("not NAME=VALUE: {c}"))?;
            Ok((name.to_owned(), value.to_owned()))
        })
        .collect::<Result<_>>()?;
    if !changes.is_empty() {
        save_settings(&config, &data, &changes)?;
    }
    if hermes_key {
        let mut key = String::new();
        std::io::stdin().take(10_000).read_to_string(&mut key)?;
        save_hermes_key(&data, &key)?;
    }
    let mut text = String::new();
    let mut settings = read_settings(&config, &data);
    // As the panel has them before anything is chosen.
    let looks = data.join("looks").display().to_string().replace('\\', "/");
    for (name, value) in [
        ("photos", "~/Pictures"),
        ("looks", looks.as_str()),
        ("ai", PANEL_AIS[0]),
        ("hermes_url", "http://localhost:8642"),
    ] {
        settings
            .entry(name.to_owned())
            .or_insert_with(|| value.to_owned());
    }
    for (name, value) in settings {
        text += &format!("{name}={value}\n");
    }
    if data.join(KEY_FILE_NAME).is_file() {
        text += "hermes_key=saved\n";
    }
    Ok(text)
}
