use crate::{Error, Result};
use protocol::{OsKind, DEFAULT_SYNC_INTERVAL_MINUTES};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub const INTERVAL_MINUTES: u32 = DEFAULT_SYNC_INTERVAL_MINUTES;
const LABEL: &str = "com.agy-fam.agent";

pub fn launchd(exe: &str, config_dir: &str) -> String {
    launchd_with_interval(exe, config_dir, INTERVAL_MINUTES)
}

fn launchd_with_interval(exe: &str, config_dir: &str, interval_minutes: u32) -> String {
    fn xml(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
    let args = [exe, "--config-dir", config_dir, "sync"]
        .map(|arg| format!("<string>{}</string>", xml(arg)))
        .join("\n");
    let interval_seconds = u64::from(interval_minutes) * 60;
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n<key>Label</key><string>{LABEL}</string>\n<key>ProgramArguments</key><array>\n{args}\n</array>\n<key>StartInterval</key><integer>{interval_seconds}</integer>\n</dict></plist>\n")
}

pub fn systemd(exe: &str, config_dir: &str) -> (String, String) {
    systemd_with_interval(exe, config_dir, INTERVAL_MINUTES)
}

fn systemd_with_interval(exe: &str, config_dir: &str, interval_minutes: u32) -> (String, String) {
    fn escape(value: &str) -> String {
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
    }
    let service = format!("[Unit]\nDescription=Upload agy-fam metrics\n\n[Service]\nType=oneshot\nExecStart=\"{}\" --config-dir \"{}\" sync\n", escape(exe), escape(config_dir));
    let timer = format!("[Unit]\nDescription=Sync agy-fam metrics periodically\n\n[Timer]\nOnActiveSec=1min\nOnUnitInactiveSec={interval_minutes}min\nUnit=agy-agent.service\n\n[Install]\nWantedBy=timers.target\n");
    (service, timer)
}

#[cfg(windows)]
fn windows_local_app_data(_home: &Path) -> Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr, slice};
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
    };

    let mut path = ptr::null_mut();
    // The null token selects the current user. Free the returned allocation
    // even if the API reports an error.
    unsafe {
        let status = SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, ptr::null_mut(), &mut path);
        if status < 0 || path.is_null() {
            CoTaskMemFree(path.cast());
            return Err(std::io::Error::other(format!(
                "could not resolve Windows LocalAppData (HRESULT {status:#010x})"
            ))
            .into());
        }
        let mut length = 0;
        while *path.add(length) != 0 {
            length += 1;
        }
        let directory = OsString::from_wide(slice::from_raw_parts(path, length));
        CoTaskMemFree(path.cast());
        Ok(PathBuf::from(directory))
    }
}

#[cfg(not(windows))]
fn windows_local_app_data(home: &Path) -> Result<PathBuf> {
    Ok(home.join("AppData/Local"))
}

fn lock_windows_scheduler(home: &Path) -> Result<(PathBuf, fs::File)> {
    let directory = windows_local_app_data(home)?.join("agy-fam/scheduler");
    fs::create_dir_all(&directory)?;
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(".lock"))?;
    lock.lock()?;
    Ok((directory, lock))
}

fn install_windows_task(
    home: &Path,
    executable: &str,
    config: &str,
    interval_minutes: u32,
) -> Result<()> {
    let (directory, _lock) = lock_windows_scheduler(home)?;
    let source = windows_sync_script(executable, config)?;
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    let script = directory.join(format!("scheduled-sync-{:016x}.js", hasher.finish()));
    let path = script
        .to_str()
        .ok_or(Error::Invalid("scheduler requires UTF-8 paths"))?;
    if path.contains('%') {
        return Err(Error::Invalid(
            "Windows scheduled launcher path cannot contain '%' because Task Scheduler expands environment variables",
        ));
    }
    let args = schtasks_with_interval(path, interval_minutes);
    // The BOM selects Unicode in Windows Script Host. Each launcher stays immutable
    // so a failed registration leaves the current task's command intact.
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(source.encode_utf16().flat_map(u16::to_le_bytes));
    let created = match fs::read(&script) {
        Ok(existing) if existing == bytes => false,
        Ok(_) => {
            return Err(Error::Invalid(
                "unexpected Windows scheduler launcher content",
            ))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let mut file = tempfile::NamedTempFile::new_in(&directory)?;
            file.write_all(&bytes)?;
            file.persist_noclobber(&script).map_err(|err| err.error)?;
            true
        }
        Err(err) => return Err(err.into()),
    };
    let result = run(
        "schtasks.exe",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    if result.is_err() && created {
        remove_file(&script)?;
    } else if result.is_ok() {
        // Best-effort cleanup so an in-use old launcher never fails a succeeded registration.
        let _ = remove_windows_sync_scripts(&directory, Some(&script));
    }
    result
}

fn remove_windows_sync_scripts(directory: &Path, keep: Option<&Path>) -> Result<()> {
    let keep_name = keep.and_then(Path::file_name);
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if keep_name == Some(name.as_os_str()) {
            continue;
        }
        let text = name.to_string_lossy();
        if text.starts_with("scheduled-sync-") && text.ends_with(".js") {
            remove_file(&entry.path())?;
        }
    }
    Ok(())
}

fn uninstall_windows_task(home: &Path) -> Result<()> {
    let (directory, _lock) = lock_windows_scheduler(home)?;
    if is_registered("schtasks.exe", &["/Query", "/TN", "agy-agent"])? {
        run("schtasks.exe", &["/Delete", "/TN", "agy-agent", "/F"])?;
        remove_windows_sync_scripts(&directory, None)?;
        return Ok(());
    }
    // A targeted query also fails when Task Scheduler cannot be reached.
    let output = scheduler_command("schtasks.exe")
        .args(["/Query", "/FO", "CSV", "/NH"])
        .output()?;
    if !output.status.success() || windows_task_list_contains_agent(&output.stdout) {
        return Err(Error::Invalid("could not query Windows scheduled task"));
    }
    Ok(())
}

fn windows_task_list_contains_agent(output: &[u8]) -> bool {
    output.split(|byte| *byte == b'\n').any(|line| {
        let task = line.split(|byte| *byte == b',').next().unwrap_or_default();
        task.eq_ignore_ascii_case(br#""\agy-agent""#)
            || task.eq_ignore_ascii_case(br#""agy-agent""#)
    })
}

fn windows_quote(arg: &str) -> String {
    let mut argument = String::from("\"");
    let mut slashes = 0;
    for ch in arg.chars() {
        if ch == '\\' {
            slashes += 1;
            continue;
        }
        argument.extend(std::iter::repeat_n(
            '\\',
            if ch == '"' { slashes * 2 + 1 } else { slashes },
        ));
        argument.push(ch);
        slashes = 0;
    }
    argument.extend(std::iter::repeat_n('\\', slashes * 2));
    argument.push('"');
    argument
}

fn windows_sync_script(exe: &str, config_dir: &str) -> Result<String> {
    let command = format!(
        "{} --config-dir {} sync",
        windows_quote(exe),
        windows_quote(config_dir)
    );
    let literal = serde_json::to_string(&command)?
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    // Run expands environment variables. A process-local variable keeps literal
    // percent signs in the command from being interpreted as variables.
    Ok(format!(
        "var shell = new ActiveXObject('WScript.Shell');\n\
         var env = shell.Environment('Process');\n\
         env('AGY_FAM_SYNC_COMMAND') = {literal};\n\
         WScript.Quit(shell.Run('%AGY_FAM_SYNC_COMMAND%', 0, true));\n"
    ))
}

pub fn schtasks(script: &str) -> Vec<String> {
    schtasks_with_interval(script, INTERVAL_MINUTES)
}

fn schtasks_with_interval(script: &str, interval_minutes: u32) -> Vec<String> {
    [
        "/Create",
        "/SC",
        "MINUTE",
        "/MO",
        &interval_minutes.to_string(),
        "/TN",
        "agy-agent",
        "/TR",
        &format!("wscript.exe //B //NoLogo {}", windows_quote(script)),
        "/IT",
        "/F",
    ]
    .map(String::from)
    .into()
}

pub fn install(os: OsKind, home: &Path, exe: &Path, config_dir: &Path) -> Result<()> {
    install_with_interval(os, home, exe, config_dir, INTERVAL_MINUTES)
}

pub fn install_with_interval(
    os: OsKind,
    home: &Path,
    exe: &Path,
    config_dir: &Path,
    interval_minutes: u32,
) -> Result<()> {
    let path_text = |path: &Path| {
        path.to_str()
            .map(str::to_owned)
            .ok_or(Error::Invalid("scheduler requires UTF-8 paths"))
    };
    let executable = path_text(exe)?;
    let config = path_text(config_dir)?;
    match os {
        OsKind::Macos => {
            let plist = home.join(format!("Library/LaunchAgents/{LABEL}.plist"));
            let domain = launchd_domain()?;
            let target = format!("{domain}/{LABEL}");
            if is_registered("launchctl", &["print", &target])? {
                run("launchctl", &["bootout", &target])?;
            }
            fs::create_dir_all(plist.parent().expect("plist has parent"))?;
            fs::write(
                &plist,
                launchd_with_interval(&executable, &config, interval_minutes),
            )?;
            run("launchctl", &["bootstrap", &domain, &path_text(&plist)?])
        }
        OsKind::Linux => {
            let directory = systemd_directory(home);
            fs::create_dir_all(&directory)?;
            let (service, timer) = systemd_with_interval(&executable, &config, interval_minutes);
            fs::write(directory.join("agy-agent.service"), service)?;
            fs::write(directory.join("agy-agent.timer"), timer)?;
            run("systemctl", &["--user", "daemon-reload"])?;
            run(
                "systemctl",
                &["--user", "enable", "--now", "agy-agent.timer"],
            )
        }
        OsKind::Windows => install_windows_task(home, &executable, &config, interval_minutes),
    }
}

pub fn uninstall(os: OsKind, home: &Path) -> Result<()> {
    match os {
        OsKind::Macos => {
            let plist = home.join(format!("Library/LaunchAgents/{LABEL}.plist"));
            let target = format!("{}/{LABEL}", launchd_domain()?);
            if is_registered("launchctl", &["print", &target])? {
                run("launchctl", &["bootout", &target])?;
            }
            remove_file(&plist)
        }
        OsKind::Linux => {
            let directory = systemd_directory(home);
            let timer = directory.join("agy-agent.timer");
            if timer.exists() {
                run(
                    "systemctl",
                    &["--user", "disable", "--now", "agy-agent.timer"],
                )?;
            }
            remove_file(&timer)?;
            remove_file(&directory.join("agy-agent.service"))?;
            run("systemctl", &["--user", "daemon-reload"])
        }
        OsKind::Windows => uninstall_windows_task(home),
    }
}

fn systemd_directory(home: &Path) -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("systemd/user")
}

fn launchd_domain() -> Result<String> {
    let output = Command::new("id").arg("-u").output()?;
    let user = std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok());
    match user {
        Some(uid) if output.status.success() => Ok(format!("gui/{uid}")),
        _ => Err(Error::Invalid("could not determine launchd user")),
    }
}

fn is_registered(program: &str, args: &[&str]) -> Result<bool> {
    Ok(scheduler_command(program)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?
        .success())
}

fn scheduler_command(program: &str) -> Command {
    let command = Command::new(program);
    #[cfg(windows)]
    let command = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let mut command = command;
        command.creation_flags(CREATE_NO_WINDOW);
        command
    };
    command
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    if scheduler_command(program).args(args).status()?.success() {
        Ok(())
    } else {
        Err(Error::Invalid("system scheduler command failed"))
    }
}

pub fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_launcher_preserves_the_sync_command_and_waits_for_its_exit() {
        let exe = r"C:\Program Files\agy-agent.exe";
        let config = r"C:\Usage Data\用量 %LOCALAPPDATA%\";
        let script = windows_sync_script(exe, config).unwrap();
        let literal = script
            .lines()
            .find_map(|line| line.strip_prefix("env('AGY_FAM_SYNC_COMMAND') = "))
            .unwrap()
            .trim_end_matches(';');
        let command: String = serde_json::from_str(literal).unwrap();
        assert_eq!(
            command,
            r#""C:\Program Files\agy-agent.exe" --config-dir "C:\Usage Data\用量 %LOCALAPPDATA%\\" sync"#
        );
        assert!(script.contains("WScript.Quit(shell.Run('%AGY_FAM_SYNC_COMMAND%', 0, true))"));
    }

    #[test]
    fn windows_task_listing_only_matches_the_agent_in_the_root_folder() {
        assert!(windows_task_list_contains_agent(
            b"\"\\Other\",\"N/A\",\"Ready\"\r\n\"\\Agy-Agent\",\"N/A\",\"Ready\"\r\n"
        ));
        assert!(!windows_task_list_contains_agent(
            b"\"\\Other\\agy-agent\",\"N/A\",\"Ready\"\r\n"
        ));
    }

    #[test]
    fn removes_stale_windows_launchers_while_keeping_active_and_unrelated_files() {
        let dir = tempfile::tempdir().unwrap();
        let active = dir.path().join("scheduled-sync-new.js");
        let stale = dir.path().join("scheduled-sync-old.js");
        let lock = dir.path().join(".lock");
        fs::write(&active, b"new").unwrap();
        fs::write(&stale, b"old").unwrap();
        fs::write(&lock, b"").unwrap();

        remove_windows_sync_scripts(dir.path(), Some(&active)).unwrap();
        assert!(active.exists());
        assert!(!stale.exists());
        assert!(lock.exists());

        remove_windows_sync_scripts(dir.path(), None).unwrap();
        assert!(!active.exists());
        assert!(lock.exists());
    }

    #[test]
    fn renders_custom_interval_for_every_platform() {
        let plist = launchd_with_interval("agy-agent", "collector", 5);
        assert!(plist.contains("<key>StartInterval</key><integer>300</integer>"));

        let (_, timer) = systemd_with_interval("agy-agent", "collector", 5);
        assert!(timer.contains("OnUnitInactiveSec=5min"));

        let args = schtasks_with_interval(r"C:\Collector\scheduled-sync.js", 5);
        assert!(args
            .windows(4)
            .any(|args| args == ["/SC", "MINUTE", "/MO", "5"]));
    }
}
