use std::path::Path;
use std::process::Command;

fn kata(config_home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kata"));
    cmd.env_clear().env("XDG_CONFIG_HOME", config_home);
    cmd
}

#[test]
fn broken_config_does_not_leak_or_pollute_config_path_output() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("kata/config.toml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "[oidc]\nclient-secret = \"test-secret-value").unwrap();

    let output = kata(home.path()).arg("serve").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("config.toml at line 2"), "{stderr}");
    assert!(!stderr.contains("test-secret-value"));
    assert!(output.stdout.is_empty());

    let output = kata(home.path()).args(["config", "path"]).output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, format!("{}\n", path.display()).as_bytes());
    assert!(output.stderr.is_empty());
}

#[cfg(unix)]
#[test]
fn config_edit_starts_with_a_private_file_and_does_not_truncate_it() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("kata/config.toml");
    let edit = || {
        kata(home.path())
            .env("VISUAL", "true")
            .args(["config", "edit"])
            .output()
            .unwrap()
    };

    let output = edit();
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);

    // Malformed config must still be editable, without truncating it.
    std::fs::write(&path, "[broken").unwrap();
    assert!(edit().status.success());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[broken");
}
