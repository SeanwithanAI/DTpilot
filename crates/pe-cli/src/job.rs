//! `dtpilot job FILE`: runs a program for darktable's panel, alike on Linux, macOS and Windows. The panel can only hand one command line to the system's shell, which on
//! Windows does not take more than one quoted word, so what to run is in a file:
//!
//! ```text
//! dtpilot job 1
//! out=/runs/20261225-200000-1
//! program=/home/me/.cargo/bin/dtpilot
//! arg=autopilot
//! arg=...
//! ```
//!
//! What the program prints goes into `<out>.log`. When the panel makes `<out>.stop`, the program is
//! stopped with everything it started (darktable-cli too). So is what a program leaves running.

use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use pe_output::JobFiles;
use process_wrap::std::{ChildWrapper, CommandWrap};

const HEADER: &str = "dtpilot job 1";
/// How long a program asked to stop may take before it is ended.
#[cfg(unix)]
const GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq)]
struct Job {
    out: PathBuf,
    program: PathBuf,
    arguments: Vec<String>,
}

impl Job {
    fn parse(text: &str) -> Result<Self> {
        let mut lines = text.lines();
        ensure!(
            lines.next() == Some(HEADER),
            "this is not a job of this dtpilot's panel"
        );
        let (mut out, mut program, mut arguments) = (None, None, Vec::new());
        for line in lines {
            match line.split_once('=') {
                Some(("out", value)) => out = Some(value.into()),
                Some(("program", value)) => program = Some(value.into()),
                Some(("arg", value)) => arguments.push(value.to_owned()),
                _ => bail!("not a line of a job: {line}"),
            }
        }
        Ok(Self {
            out: out.context("the job has no out")?,
            program: program.context("the job has no program")?,
            arguments,
        })
    }
}

/// Runs the job in `file`. Fails if its program failed or was stopped.
pub fn run(file: &Path) -> Result<()> {
    let text =
        std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    let job = Job::parse(&text).with_context(|| format!("{}", file.display()))?;
    let (files, log) = JobFiles::open(&job.out)?;
    let errors = log.try_clone()?;
    let mut command = CommandWrap::with_new(&job.program, |command| {
        command
            .args(&job.arguments)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(errors);
    });
    #[cfg(unix)]
    command.wrap(process_wrap::std::ProcessGroup::leader());
    #[cfg(windows)]
    command.wrap(process_wrap::std::JobObject);
    let child = command
        .spawn()
        .with_context(|| format!("cannot start {}", job.program.display()));
    let status = match child {
        Ok(mut child) => wait(child.as_mut(), &files),
        Err(error) => {
            files.finish()?;
            return Err(error);
        }
    };
    files.finish()?;
    match status? {
        Some(status) => ensure!(status.success(), "the program failed ({status})"),
        None => bail!("stopped"),
    }
    Ok(())
}

/// Waits for the program; `None` if it was stopped.
fn wait(child: &mut dyn ChildWrapper, files: &JobFiles) -> Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            // The versions window may end while the dtpilot it started is still at work.
            child.start_kill().ok();
            return Ok(Some(status));
        }
        if files.stop_asked() {
            stop(child)?;
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn stop(child: &mut dyn ChildWrapper) -> Result<()> {
    // The versions window stops the dtpilot it started when it is asked to end.
    #[cfg(unix)]
    {
        const SIGTERM: i32 = 15;
        child.signal(SIGTERM).ok();
        let asked = std::time::Instant::now();
        while asked.elapsed() < GRACE {
            if child.try_wait()?.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    // Whatever is left of it.
    let ended = child.start_kill();
    if child.try_wait()?.is_none() {
        ended?;
        child.wait()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_file_is_read_and_anything_else_refused() {
        let job = Job::parse("dtpilot job 1\nout=/r/1\nprogram=/p q\narg=--only=a=b.ARW\narg=\n");
        assert_eq!(
            job.unwrap(),
            Job {
                out: "/r/1".into(),
                program: "/p q".into(),
                arguments: vec!["--only=a=b.ARW".into(), String::new()],
            }
        );
        for wrong in [
            "",
            "dtpilot job 2\n",
            "dtpilot job 1\nout=/r\n",
            "dtpilot job 1\nrm -rf\n",
        ] {
            assert!(Job::parse(wrong).is_err(), "{wrong}");
        }
    }
}
