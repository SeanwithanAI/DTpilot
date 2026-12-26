//! `dtpilot job`, which starts and stops programs for darktable's panel, on every system.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const DTPILOT: &str = env!("CARGO_BIN_EXE_dtpilot");

/// Starts the job `out`, which runs `program` with these arguments.
fn start(folder: &Path, out: &Path, program: &str, arguments: &[&str]) -> Child {
    let file = folder.join("a job.job");
    let mut text = format!("dtpilot job 1\nout={}\nprogram={program}\n", out.display());
    for argument in arguments {
        text += &format!("arg={argument}\n");
    }
    fs::write(&file, text).unwrap();
    Command::new(DTPILOT)
        .arg("job")
        .arg(&file)
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn log(out: &Path) -> String {
    fs::read_to_string(out.with_extension("log")).unwrap_or_default()
}

fn out(folder: &Path) -> PathBuf {
    folder.join("new runs").join("1")
}

#[test]
fn a_job_keeps_what_its_program_printed_and_whether_it_failed() {
    let dir = tempfile::tempdir().unwrap();
    let looks = dir.path().join("my looks");
    fs::create_dir(&looks).unwrap();
    fs::write(looks.join("a ref.jpg"), "x").unwrap();
    let arguments = ["looks", looks.to_str().unwrap()];
    let out = out(dir.path());
    assert!(
        start(dir.path(), &out, DTPILOT, &arguments)
            .wait()
            .unwrap()
            .success()
    );
    assert!(log(&out).contains("a ref.jpg"), "{}", log(&out));
    fs::remove_file(looks.join("a ref.jpg")).unwrap();
    assert!(
        !start(dir.path(), &out, DTPILOT, &arguments)
            .wait()
            .unwrap()
            .success()
    );
    assert!(log(&out).contains("no look references"), "{}", log(&out));
}

/// Whether the program with this process number is still running (never known on Windows).
fn running(process: &str) -> bool {
    cfg!(unix)
        && Command::new("ps")
            .args(["-o", "stat=", "-p", process])
            .output()
            .is_ok_and(|o| !o.stdout.is_empty() && !o.stdout.starts_with(b"Z"))
}

#[cfg(unix)]
#[test]
fn a_finished_job_leaves_nothing_running() {
    let dir = tempfile::tempdir().unwrap();
    let out = out(dir.path());
    let mut child = start(dir.path(), &out, "sh", &["-c", "sleep 60 & echo $!"]);
    assert!(child.wait().unwrap().success());
    let left = log(&out).trim().to_owned();
    assert!(!left.is_empty());
    let ended = Instant::now();
    while running(&left) {
        assert!(
            ended.elapsed() < Duration::from_secs(5),
            "{left} is still running"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The shell starts a program that takes a minute, and waits for it.
#[test]
fn a_job_asked_to_stop_ends_with_what_it_started() {
    let dir = tempfile::tempdir().unwrap();
    let out = out(dir.path());
    let mut child = if cfg!(windows) {
        start(
            dir.path(),
            &out,
            "cmd",
            &["/c", "echo 0 & ping -n 60 127.0.0.1"],
        )
    } else {
        start(dir.path(), &out, "sh", &["-c", "sleep 60 & echo $!; wait"])
    };
    let started = Instant::now();
    let busy = loop {
        if let Some((first, _)) = log(&out).split_once('\n') {
            break first.trim().to_owned();
        }
        assert!(started.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(running(&busy) || cfg!(windows));
    fs::write(out.with_extension("stop"), "").unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(started.elapsed() < Duration::from_secs(40));
    assert!(!out.with_extension("stop").exists());
    assert!(!running(&busy), "{busy} is still running");
    // Windows does not delete a file that a program still writes to.
    fs::remove_file(out.with_extension("log")).unwrap();
}
