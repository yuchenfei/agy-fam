use agent::scheduler::{launchd, schtasks, systemd, INTERVAL_MINUTES};

#[test]
fn launchd_escapes_paths_and_uses_a_fixed_interval() {
    let plist = launchd("/example/a&b", "/example/data directory");
    assert!(plist.contains("<string>/example/a&amp;b</string>"));
    assert!(plist.contains("<string>/example/data directory</string>"));
    assert!(plist.contains(&format!("<integer>{}</integer>", INTERVAL_MINUTES * 60)));
}

#[test]
fn systemd_quotes_arguments_and_escapes_specifiers() {
    let (service, timer) = systemd("/example/a %b", "/example/data directory");
    assert!(service
        .contains("ExecStart=\"/example/a %%b\" --config-dir \"/example/data directory\" sync"));
    assert!(timer.contains(&format!("OnUnitInactiveSec={INTERVAL_MINUTES}min")));
}

#[test]
fn windows_uses_a_windowless_task_host_and_minutes() {
    let args = schtasks(r"C:\Example Data\scheduled-sync.js");
    let task = args.iter().position(|arg| arg == "/TR").unwrap();
    assert_eq!(
        args[task + 1],
        r#"wscript.exe //B //NoLogo "C:\Example Data\scheduled-sync.js""#
    );
    assert!(args.iter().any(|arg| arg == "/IT"));
    let interval = args.iter().position(|arg| arg == "/MO").unwrap();
    assert_eq!(args[interval + 1], INTERVAL_MINUTES.to_string());
}
