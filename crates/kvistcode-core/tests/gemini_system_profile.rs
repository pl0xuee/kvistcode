//! The system Gemini account reads the folder its sign-in wrote to: with
//! `KVISTCODE_GEMINI_PROFILE` set, the status looks for the sign-in there, and the usage
//! check points the CLI at it the way agents run. One test per binary: it sets the
//! process environment.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use kvistcode_core::model::{Account, AuthKind, Provider};
use kvistcode_core::{accounts, gemini};

mod common;

#[tokio::test]
async fn the_system_account_uses_the_profile_its_sign_in_used() {
    let dir = common::scratch("gemini-system-profile");
    let home = dir.join("home");
    let profile = dir.join("profile");
    let bin = dir.join("bin");
    let record = dir.join("args.txt");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    // A stand-in `agy`: writes down its arguments and answers `/usage`.
    let agy = bin.join("agy");
    std::fs::write(
        &agy,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho '{{\"status\":\"SUCCESS\",\"response\":\"Weekly: 35% used\"}}'\n",
            record.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = vec![bin.clone()];
    dirs.extend(std::env::split_paths(&path));
    std::env::set_var("PATH", std::env::join_paths(dirs).unwrap());
    std::env::set_var("HOME", &home);
    std::env::set_var("KVISTCODE_GEMINI_PROFILE", &profile);
    std::env::remove_var("KVISTCODE_GEMINI_USAGE_COMMAND");

    let system = Account {
        id: "gemini-system".into(),
        provider: Provider::Gemini,
        name: "Gemini".into(),
        color: String::new(),
        auth_kind: AuthKind::Oauth,
        is_system: true,
        config_dir: None,
        created_at: 0,
        status: None,
        usage: None,
        local: None,
    };
    assert_eq!(gemini::default_profile(), profile);
    assert_eq!(gemini::config_dir(&system), Some(profile.clone()));

    // What the sign-in writes when it is done.
    gemini::mark_signed_in(&gemini::default_profile()).unwrap();
    let status = accounts::check_status(&system, &dir.join("data")).await;
    assert!(status.logged_in, "{status:?}");
    assert!(
        !home.join(".gemini").exists(),
        "the sign-in went to the profile, not ~/.gemini"
    );

    let check = gemini::check_usage(&system).await;
    assert!(matches!(check, gemini::UsageCheck::Usage(_)), "{check:?}");
    let args: Vec<String> = std::fs::read_to_string(&record)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let at = args
        .iter()
        .position(|a| a == "--gemini-dir")
        .unwrap_or_else(|| panic!("no --gemini-dir in {args:?}"));
    assert_eq!(PathBuf::from(&args[at + 1]), profile);
}
