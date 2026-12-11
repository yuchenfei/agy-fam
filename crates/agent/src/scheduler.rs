use crate::{Error, Result};
use protocol::{OsKind, DEFAULT_SYNC_INTERVAL_MINUTES};
use std::{
    fs,
    io::ErrorKind,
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

pub fn schtasks(exe: &str, config_dir: &str) -> Vec<String> {
    schtasks_with_interval(exe, config_dir, INTERVAL_MINUTES)
}

fn schtasks_with_interval(exe: &str, config_dir: &str, interval_minutes: u32) -> Vec<String> {
    fn quote(arg: &str) -> String {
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
    [
        "/Create",
        "/SC",
        "MINUTE",
        "/MO",
        &interval_minutes.to_string(),
        "/TN",
        "agy-agent",
        "/TR",
        &format!("{} --config-dir {} sync", quote(exe), quote(config_dir)),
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
        OsKind::Windows => {
            let args = schtasks_with_interval(&executable, &config, interval_minutes);
            run(
                "schtasks.exe",
                &args.iter().map(String::as_str).collect::<Vec<_>>(),
            )
        }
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
        OsKind::Windows => {
            if is_registered("schtasks.exe", &["/Query", "/TN", "agy-agent"])? {
                run("schtasks.exe", &["/Delete", "/TN", "agy-agent", "/F"])?;
            }
            Ok(())
        }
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
    Ok(Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?
        .success())
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    if Command::new(program).args(args).status()?.success() {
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
    fn renders_custom_interval_for_every_platform() {
        let plist = launchd_with_interval("agy-agent", "collector", 5);
        assert!(plist.contains("<key>StartInterval</key><integer>300</integer>"));

        let (_, timer) = systemd_with_interval("agy-agent", "collector", 5);
        assert!(timer.contains("OnUnitInactiveSec=5min"));

        let args = schtasks_with_interval("agy-agent", "collector", 5);
        assert!(args
            .windows(4)
            .any(|args| args == ["/SC", "MINUTE", "/MO", "5"]));
    }
}
