use std::{
    io::Read,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub(crate) fn bounded_output(
    command: &mut Command,
    name: &str,
    timeout: Duration,
    limit: u64,
) -> std::io::Result<Vec<u8>> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdout = child
        .stdout
        .take()
        .expect("stdout is piped")
        .take(limit + 1);
    let (sender, receiver) = mpsc::sync_channel(1);
    let worker = thread::Builder::new().spawn(move || {
        let mut output = Vec::new();
        let _ = sender.send(stdout.read_to_end(&mut output).map(|_| output));
    });
    let result = (|| {
        worker?;
        let deadline = Instant::now() + timeout;
        let output = receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| std::io::Error::other(format!("{name} output timed out")))??;
        if output.len() as u64 > limit {
            return Err(std::io::Error::other(format!(
                "{name} output exceeds size limit"
            )));
        }
        loop {
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err(std::io::Error::other(format!("{name} failed")));
                }
                break;
            }
            if Instant::now() >= deadline {
                return Err(std::io::Error::other(format!("{name} timed out")));
            }
            thread::sleep(Duration::from_millis(20));
        }
        Ok(output)
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
