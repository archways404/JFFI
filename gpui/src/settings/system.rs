use super::{Engine, capture, trace_level, worker};
use std::{env, process::Command, time::Instant};

const BACKGROUND: &str = "--background-sync";

pub fn handle_login() -> bool {
    if !env::args_os().skip(1).any(|arg| arg == BACKGROUND) {
        return false;
    }
    if let Err(error) =
        Engine::new().and_then(|engine| worker::start_worker(&engine.db, trace_level()))
    {
        eprintln!("Could not start background sync. {error}");
    }
    true
}

fn login_item(name: &str, path: &str) -> Result<auto_launch::AutoLaunch, String> {
    let mut builder = auto_launch::AutoLaunchBuilder::new();
    #[cfg(target_os = "macos")]
    builder
        .set_macos_launch_mode(auto_launch::MacOSLaunchMode::LaunchAgent)
        .set_bundle_identifiers(&[name]);
    builder
        .set_app_name(name)
        .set_app_path(path)
        .set_args(&[BACKGROUND])
        .build()
        .map_err(|e| e.to_string())
}

pub(super) fn login(enabled: Option<bool>) -> Result<bool, String> {
    let path = env::current_exe().map_err(|e| e.to_string())?;
    let path = dunce::simplified(&path)
        .to_str()
        .ok_or("Unsupported executable path")?;
    let (name, previous) = if cfg!(debug_assertions) {
        ("com.archways404.jffi.dev", "com.archways404.phlr.dev")
    } else {
        ("com.archways404.jffi", "com.archways404.phlr")
    };
    let registration = login_item(name, path)?;
    if let Some(enable) = enabled {
        if enable {
            registration.enable()
        } else {
            registration.disable()
        }
        .map_err(|e| e.to_string())?;
        // Reading settings must never change startup. When the user sets
        // the preference, retire the old entry only after the new write succeeds.
        let legacy = login_item(previous, path)?;
        if legacy.is_enabled().map_err(|e| e.to_string())? {
            legacy.disable().map_err(|e| e.to_string())?;
        }
    }
    registration.is_enabled().map_err(|e| e.to_string())
}

// Health checks use the sidecar's no-argument entry point, without opening the index.
pub(super) fn check() -> Result<String, String> {
    let start = Instant::now();
    let exe = env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name(format!("jffi-engine{}", env::consts::EXE_SUFFIX));
    let mut command = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    if let Some(level) = trace_level() {
        command.env("JFFI_TRACE", level);
    }
    let output = command.output().map_err(|e| e.to_string())?;
    capture("check", &output);
    if !output.status.success() {
        return Err(format!(
            "{}  {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    Ok(format!(
        "Ready in {} ms  ·  Zig {}  ·  {}  ·  {}",
        start.elapsed().as_millis(),
        value["zig"].as_str().unwrap_or("unknown"),
        value["target"].as_str().unwrap_or("unknown"),
        value["mode"].as_str().unwrap_or("unknown")
    ))
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn replaces_the_old_login_item_only_when_the_preference_changes() {
    // The LaunchAgent backend uses HOME. Isolate that process-wide change
    // in a child test so other concurrent tests keep their own environment.
    const TEST_HOME: &str = "JFFI_LOGIN_TEST_HOME";
    let Some(home) = env::var_os(TEST_HOME) else {
        let home = tempfile::tempdir().unwrap();
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env("HOME", home.path())
            .env(TEST_HOME, home.path())
            .status()
            .unwrap();
        assert!(status.success());
        assert!(home.path().join("Library/LaunchAgents").is_dir());
        return;
    };
    let home = std::path::PathBuf::from(home);
    assert_eq!(dirs::home_dir().as_deref(), Some(home.as_path()));
    std::fs::create_dir(home.join("Library")).unwrap();
    let agents = home.join("Library/LaunchAgents");
    std::fs::create_dir(&agents).unwrap();
    let suffix = if cfg!(debug_assertions) { ".dev" } else { "" };
    let old = agents.join(format!("com.archways404.phlr{suffix}.plist"));
    let new = agents.join(format!("com.archways404.jffi{suffix}.plist"));
    std::fs::write(&old, []).unwrap();
    assert!(!login(None).unwrap());
    assert!(old.is_file());
    assert!(login(Some(true)).unwrap());
    assert!(!old.exists());
    let plist = std::fs::read_to_string(&new).unwrap();
    assert!(plist.contains(&format!("com.archways404.jffi{suffix}")));
    assert!(plist.contains(BACKGROUND));
    assert!(!login(Some(false)).unwrap());
    assert!(!new.exists());
}
