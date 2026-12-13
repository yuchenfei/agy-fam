use crate::app::{http_client, require_success, server_url};
use crate::{Error, Result};
use clap::Args;
use reqwest::{
    blocking::{Client, Response},
    Url,
};
use serde_json::Value;
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;

pub fn allows_auto_update_server(server: &Url) -> bool {
    if server.scheme() == "https" {
        return true;
    }
    let Some(host) = server.host_str() else {
        return false;
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn release_version(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        let part = parts.next()?;
        if (part.len() > 1 && part.starts_with('0')) || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

pub fn is_newer_version(server: &str, local: &str) -> bool {
    matches!((release_version(server), release_version(local)), (Some(a), Some(b)) if a > b)
}

#[derive(Args)]
pub struct Update {
    /// Use this server instead of the configured one.
    #[arg(long)]
    server: Option<String>,
    /// Report versions without downloading an update.
    #[arg(long)]
    check: bool,
    /// Download even if the versions match.
    #[arg(long)]
    force: bool,
    /// Replace this path instead of the running executable.
    #[arg(long)]
    target_path: Option<PathBuf>,
}

impl Update {
    pub fn run(self, configured_server: impl FnOnce() -> Result<String>) -> Result<()> {
        let server = match self.server {
            Some(url) => url,
            None => configured_server()?,
        };
        let server = server_url(&server)?;
        let client = http_client()?;
        let health: Value = get(&client, &server, "healthz", None)?.json()?;
        let object = health
            .as_object()
            .ok_or(Error::Invalid("invalid health response"))?;
        let raw_version = match object.get("agent_version") {
            Some(Value::Null) | None => object.get("version"),
            other => other,
        };
        let version = match raw_version {
            None | Some(Value::Null) => None,
            Some(Value::String(version)) if !version.trim().is_empty() => Some(version.as_str()),
            _ => return Err(Error::Invalid("invalid server version in health response")),
        };
        let local_version = env!("CARGO_PKG_VERSION");
        let same_version = version == Some(local_version);
        println!("Local version: {local_version}");
        println!("Server version: {}", version.unwrap_or("unknown"));
        if same_version && (self.check || !self.force) {
            println!("agy-agent is already up to date");
            return Ok(());
        }
        if self.check {
            return Ok(());
        }

        let target = match self.target_path {
            Some(path) => std::path::absolute(path)?,
            None => fs::canonicalize(env::current_exe()?)?,
        };
        install(&client, &server, &target, version)?;
        println!("Updated {}", target.display());
        Ok(())
    }
}

fn artifact_name(os: &str, arch: &str) -> Result<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Ok("agy-agent-macos-arm64"),
        ("macos", "x86_64") => Ok("agy-agent-macos-x86_64"),
        ("linux", "x86_64") => Ok("agy-agent-linux-x86_64"),
        ("linux", "aarch64") => Ok("agy-agent-linux-arm64"),
        ("windows", "x86_64") => Ok("agy-agent-windows-x86_64.exe"),
        _ => Err(Error::Invalid(
            "no update artifact for this operating system and architecture",
        )),
    }
}

fn get(
    client: &Client,
    server: &Url,
    endpoint: &str,
    timeout: Option<Duration>,
) -> Result<Response> {
    let url = server
        .join(endpoint)
        .map_err(|_| Error::Invalid("invalid update URL"))?;
    let mut request = client.get(url);
    if let Some(timeout) = timeout {
        request = request.timeout(timeout);
    }
    require_success(request.send()?)
}

pub fn install(
    client: &Client,
    server: &Url,
    target: &Path,
    target_version: Option<&str>,
) -> Result<()> {
    let artifact = artifact_name(env::consts::OS, env::consts::ARCH)?;
    let response = get(
        client,
        server,
        &format!("dl/{artifact}"),
        Some(DOWNLOAD_TIMEOUT),
    )?;
    let directory = target
        .parent()
        .ok_or(Error::Invalid("update target must have a parent directory"))?;
    let mut file = tempfile::Builder::new()
        .suffix(env::consts::EXE_SUFFIX)
        .tempfile_in(directory)?;
    let bytes = io::copy(&mut response.take(MAX_DOWNLOAD_BYTES + 1), &mut file)?;
    if bytes == 0 {
        return Err(Error::Invalid("downloaded agent is empty"));
    }
    if bytes > MAX_DOWNLOAD_BYTES {
        return Err(Error::Invalid("downloaded agent exceeds size limit"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    file.as_file().sync_all()?;
    let temporary = file.into_temp_path();
    let output = crate::process::bounded_output(
        Command::new(&temporary).arg("--version"),
        "downloaded agent --version",
        Duration::from_secs(5),
        1024,
    )?;
    let version = std::str::from_utf8(&output)
        .ok()
        .and_then(|line| {
            line.trim_end_matches(['\r', '\n'])
                .strip_prefix("agy-agent ")
        })
        .filter(|version| release_version(version).is_some())
        .ok_or(Error::Invalid("invalid downloaded agent --version output"))?;
    if target_version.is_some_and(|expected| expected != version) {
        return Err(Error::Invalid("downloaded agent version mismatch"));
    }
    replace_executable(&temporary, target)?;
    Ok(())
}

#[cfg(not(windows))]
fn replace_executable(temporary: &Path, target: &Path) -> io::Result<()> {
    fs::rename(temporary, target)
}

#[cfg(any(windows, test))]
fn remove_backup(target: &Path) -> PathBuf {
    let mut backup = target.as_os_str().to_os_string();
    backup.push(".old");
    let backup = PathBuf::from(backup);
    let _ = fs::remove_file(&backup);
    backup
}

#[cfg(windows)]
pub(crate) fn cleanup_old_executable() {
    if let Ok(target) = env::current_exe() {
        remove_backup(&target);
    }
}

#[cfg(windows)]
use replace_with_backup as replace_executable;

#[cfg(any(windows, test))]
fn replace_with_backup(temporary: &Path, target: &Path) -> io::Result<()> {
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.is_dir() => {
            return Err(io::Error::new(
                io::ErrorKind::IsADirectory,
                "update target is a directory",
            ));
        }
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return fs::rename(temporary, target),
        Err(err) => return Err(err),
    }
    let backup = remove_backup(target);
    fs::rename(target, &backup)?;
    if let Err(err) = fs::rename(temporary, target) {
        if let Err(restore) = fs::rename(&backup, target) {
            return Err(io::Error::other(format!(
                "update failed: {err}; could not restore {}: {restore}",
                backup.display()
            )));
        }
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{artifact_name, is_newer_version};

    #[test]
    fn windows_backup_is_reused_across_updates_and_removed_on_cleanup() {
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("agent.exe");
        let backup = home.path().join("agent.exe.old");
        let temporary = home.path().join("download.exe");
        std::fs::write(&target, "first").unwrap();
        for (old, new) in [("first", "second"), ("second", "third")] {
            std::fs::write(&temporary, new).unwrap();
            super::replace_with_backup(&temporary, &target).unwrap();
            assert_eq!(std::fs::read_to_string(&target).unwrap(), new);
            assert_eq!(std::fs::read_to_string(&backup).unwrap(), old);
        }
        super::remove_backup(&target);
        assert!(!backup.exists());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "third");
    }

    #[test]
    fn only_strictly_newer_release_triples_are_eligible() {
        for newer in ["1.0.0", "0.10.0", "0.9.11"] {
            assert!(is_newer_version(newer, "0.9.10"));
            assert!(!is_newer_version("0.9.10", newer));
        }
        assert!(!is_newer_version("1.2.3", "1.2.3"));
        for invalid in [
            "",
            "v1.2.3",
            "1.2",
            "1.2.3.4",
            "1..3",
            "1.2.3-beta",
            "1.2.3+build",
            "01.2.3",
            "+1.2.3",
            "1.2.3 ",
            "18446744073709551616.0.0",
        ] {
            assert!(!is_newer_version(invalid, "0.0.0"), "{invalid}");
            assert!(!is_newer_version("9.9.9", invalid), "{invalid}");
        }
    }

    #[test]
    fn artifact_names_match_the_distribution_allowlist() {
        for (os, arch, expected) in [
            ("macos", "aarch64", "agy-agent-macos-arm64"),
            ("macos", "x86_64", "agy-agent-macos-x86_64"),
            ("linux", "aarch64", "agy-agent-linux-arm64"),
            ("linux", "x86_64", "agy-agent-linux-x86_64"),
            ("windows", "x86_64", "agy-agent-windows-x86_64.exe"),
        ] {
            assert_eq!(artifact_name(os, arch).unwrap(), expected);
        }
    }

    #[test]
    fn auto_update_requires_https_or_loopback() {
        use super::{allows_auto_update_server, Url};

        for allowed in [
            "https://agy.example.com/",
            "http://localhost:8080/",
            "http://127.0.0.1:8080/",
            "http://[::1]:8080/",
        ] {
            let url = Url::parse(allowed).unwrap();
            assert!(allows_auto_update_server(&url), "{allowed}");
        }
        for rejected in ["http://agy.example.com/", "http://192.168.1.10:8080/"] {
            let url = Url::parse(rejected).unwrap();
            assert!(!allows_auto_update_server(&url), "{rejected}");
        }
    }

    #[test]
    fn artifact_names_reject_unsupported_platforms() {
        assert!(artifact_name("windows", "aarch64").is_err());
        assert!(artifact_name("linux", "riscv64").is_err());
        assert!(artifact_name("freebsd", "x86_64").is_err());
    }
}
