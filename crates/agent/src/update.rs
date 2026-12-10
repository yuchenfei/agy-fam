use crate::app::{http_client, require_success, server_url};
use agent::{Error, Result};
use clap::Args;
use reqwest::blocking::Response;
use serde_json::Value;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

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
        let get = |endpoint: &str| {
            let url = server
                .join(endpoint)
                .map_err(|_| Error::Invalid("invalid update URL"))?;
            require_success(client.get(url).send()?)
        };
        let health: Value = get("healthz")?.json()?;
        let version = match health
            .as_object()
            .ok_or(Error::Invalid("invalid health response"))?
            .get("version")
        {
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

        let artifact = artifact_name(env::consts::OS, env::consts::ARCH)?;
        let target = match self.target_path {
            Some(path) => std::path::absolute(path)?,
            None => fs::canonicalize(env::current_exe()?)?,
        };
        install_download(get(&format!("dl/{artifact}"))?, &target)?;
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

fn install_download(mut response: Response, target: &Path) -> Result<()> {
    let directory = target
        .parent()
        .ok_or(Error::Invalid("update target must have a parent directory"))?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    if response.copy_to(&mut file)? == 0 {
        return Err(Error::Invalid("downloaded agent is empty"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    file.as_file().sync_all()?;
    let temporary = file.into_temp_path();
    replace_executable(&temporary, target)?;
    Ok(())
}

#[cfg(not(windows))]
fn replace_executable(temporary: &Path, target: &Path) -> io::Result<()> {
    fs::rename(temporary, target)
}

#[cfg(windows)]
fn replace_executable(temporary: &Path, target: &Path) -> io::Result<()> {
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
    let mut backup = target.as_os_str().to_os_string();
    backup.push(".old");
    let backup = PathBuf::from(backup);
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
    use super::artifact_name;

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
    fn artifact_names_reject_unsupported_platforms() {
        assert!(artifact_name("windows", "aarch64").is_err());
        assert!(artifact_name("linux", "riscv64").is_err());
        assert!(artifact_name("freebsd", "x86_64").is_err());
    }
}
