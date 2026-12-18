//! The command adapter: a child process speaking JSON lines, one request written and its
//! answer read before the next.

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use anyhow::{Context, Result, bail};

use super::Adapter;

pub struct Process {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    line: String,
}

impl Process {
    /// Start the adapter's `[command]`. `{dir}` in argv expands to the adapter file's directory.
    pub fn spawn(adapter: &Adapter) -> Result<Process> {
        let Some(cmd) = &adapter.file.command else { bail!("{} has no [command] section", adapter.file.name) };
        let dir = adapter.dir.as_ref().map(|d| d.display().to_string()).unwrap_or_else(|| ".".into());
        let argv: Vec<String> = cmd.argv.iter().map(|a| a.replace("{dir}", &dir)).collect();
        let Some((prog, args)) = argv.split_first() else { bail!("[command] argv is empty") };
        let mut child = std::process::Command::new(prog)
            .args(args)
            .envs(&cmd.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| format!("starting {prog}"))?;
        let stdin = BufWriter::new(child.stdin.take().expect("piped stdin"));
        let stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        Ok(Process { child, stdin, stdout, line: String::new() })
    }

    /// Write one request line and read one answer line.
    pub fn ask(&mut self, request: &serde_json::Value) -> Result<serde_json::Value> {
        serde_json::to_writer(&mut self.stdin, request)?;
        self.stdin.write_all(b"\n")?;
        self.stdin.flush()?;
        self.line.clear();
        if self.stdout.read_line(&mut self.line)? == 0 {
            bail!("the command closed its output (it may have crashed; its stderr is above)");
        }
        serde_json::from_str(self.line.trim_end()).with_context(|| "the command wrote a line that is not JSON")
    }

    /// Close stdin and wait for the process to exit.
    pub fn finish(mut self) -> Result<()> {
        drop(self.stdin);
        let status = self.child.wait()?;
        if !status.success() {
            bail!("the command exited with {status}");
        }
        Ok(())
    }
}
