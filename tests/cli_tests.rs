use std::fs;
use std::path::PathBuf;

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;
use tempfile::TempDir;

fn hemli_cmd() -> Command {
    let mut cmd = cargo_bin_cmd!("hemli");
    for var in [
        "HEMLI_NAMESPACE",
        "HEMLI_NO_STORE",
        "HEMLI_FORCE_REFRESH",
        "HEMLI_NO_REFRESH",
        "HEMLI_KEY_STORE",
        "HEMLI_KEY_FILE",
        "HEMLI_CACHE_DIR",
        "HEMLI_LOG",
        "RUST_LOG",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

/// A private cache directory and key file, so tests touch no OS key store
/// and don't see each other's secrets.
struct Sandbox {
    dir: TempDir,
}

impl Sandbox {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn cache_dir(&self) -> PathBuf {
        self.dir.path().join("cache")
    }

    fn key_file(&self) -> PathBuf {
        self.dir.path().join("key.txt")
    }

    fn cmd(&self) -> Command {
        let mut cmd = hemli_cmd();
        cmd.env("HEMLI_CACHE_DIR", self.cache_dir())
            .env("HEMLI_KEY_FILE", self.key_file());
        cmd
    }

    fn secret_files(&self) -> Vec<PathBuf> {
        match fs::read_dir(self.cache_dir().join("secrets")) {
            Ok(dir) => dir.map(|e| e.unwrap().path()).collect(),
            Err(_) => Vec::new(),
        }
    }
}

#[test]
fn test_help() {
    hemli_cmd()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("Secret management CLI"));
}

#[test]
fn test_version() {
    hemli_cmd()
        .arg("--version")
        .assert()
        .success()
        .stdout(format!("hemli {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn test_help_shows_repository() {
    hemli_cmd()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains(env!("CARGO_PKG_REPOSITORY")));
}

#[test]
fn test_get_subcommand_help() {
    hemli_cmd()
        .args(["get", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--namespace"))
        .stdout(predicate::str::contains("--source-sh"))
        .stdout(predicate::str::contains("--source-cmd"))
        .stdout(predicate::str::contains("--ttl"))
        .stdout(predicate::str::contains("--force-refresh"))
        .stdout(predicate::str::contains("--no-refresh"))
        .stdout(predicate::str::contains("--no-store"))
        .stdout(predicate::str::contains("--key-store"))
        .stdout(predicate::str::contains("--key-file"))
        .stdout(predicate::str::contains("--cache-dir"));
}

#[test]
#[cfg(target_os = "linux")]
fn test_unreachable_keyring_reports_cause() {
    let sandbox = Sandbox::new();
    hemli_cmd()
        .args(["get", "-n", "hemli-test-no-keyring", "x", "--no-store"])
        .args(["--source-sh", "echo hi", "--key-store", "keyring"])
        .env("HEMLI_CACHE_DIR", sandbox.cache_dir())
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env("XDG_RUNTIME_DIR", sandbox.dir.path().join("no-runtime-dir"))
        .assert()
        .failure()
        .stderr(predicate::str::contains("OS keyring is unavailable"))
        .stderr(predicate::str::contains("zbus"));
}

#[test]
fn test_missing_namespace_errors() {
    hemli_cmd()
        .args(["get", "mysecret"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--namespace"));
}

#[test]
fn test_source_sh_and_source_cmd_conflict() {
    hemli_cmd()
        .args([
            "get",
            "-n",
            "ns",
            "sec",
            "--source-sh",
            "echo hi",
            "--source-cmd",
            "echo hi",
        ])
        .assert()
        .failure();
}

#[test]
fn test_force_refresh_and_no_refresh_conflict() {
    hemli_cmd()
        .args(["get", "-n", "ns", "sec", "--force-refresh", "--no-refresh"])
        .assert()
        .failure();
}

#[test]
fn test_log_filter_from_env_and_flag() {
    let sb = Sandbox::new();

    sb.cmd()
        .env("HEMLI_LOG", "debug")
        .arg("list")
        .assert()
        .success()
        .stderr(predicate::str::contains("resolved storage"));

    sb.cmd()
        .env("HEMLI_LOG", "error")
        .args(["list", "--log", "debug"])
        .assert()
        .success()
        .stderr(predicate::str::contains("resolved storage"));

    sb.cmd()
        .env("RUST_LOG", "debug")
        .arg("list")
        .assert()
        .success()
        .stderr(predicate::str::is_empty());
}

#[test]
fn test_invalid_log_filter_errors() {
    hemli_cmd()
        .args(["--log", "hemli=loud", "list"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid log filter"));
}

#[test]
fn test_get_store_and_retrieve() {
    let sb = Sandbox::new();

    // First get: fetch from source
    sb.cmd()
        .args(["get", "-n", "ns", "sec", "--source-sh", "echo hello-e2e"])
        .assert()
        .success()
        .stdout("hello-e2e");

    // Second get: should return cached value (no source needed)
    sb.cmd()
        .args(["get", "-n", "ns", "sec"])
        .assert()
        .success()
        .stdout("hello-e2e");
}

#[test]
fn test_cache_is_encrypted_and_tagged() {
    let sb = Sandbox::new();
    sb.cmd()
        .args([
            "get",
            "-n",
            "my-ns",
            "my-sec",
            "--source-sh",
            "echo hunter2",
        ])
        .assert()
        .success();

    let files = sb.secret_files();
    assert_eq!(files.len(), 1);
    let text = fs::read_to_string(&files[0]).unwrap();
    let file: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(file["namespace"], "my-ns");
    assert_eq!(file["secret"], "my-sec");
    assert_eq!(file["source_command"], "echo hunter2");
    assert!(
        file["value"]
            .as_str()
            .unwrap()
            .starts_with("-----BEGIN AGE ENCRYPTED FILE-----")
    );
    assert!(!text.replace("echo hunter2", "").contains("hunter2"));
    assert!(
        fs::read_to_string(sb.cache_dir().join("CACHEDIR.TAG"))
            .unwrap()
            .starts_with("Signature: 8a477f597d28d172789f06886806bc55")
    );
    assert!(
        fs::read_to_string(sb.key_file())
            .unwrap()
            .contains("AGE-SECRET-KEY-PQ-1")
    );
}

#[test]
fn test_no_refresh_fails_when_not_stored() {
    let sb = Sandbox::new();
    sb.cmd()
        .args(["get", "-n", "ns", "sec", "--no-refresh"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not found"));
}

#[test]
fn test_no_store_does_not_persist() {
    let sb = Sandbox::new();
    sb.cmd()
        .args([
            "get",
            "-n",
            "ns",
            "sec",
            "--source-sh",
            "echo ephemeral",
            "--no-store",
        ])
        .assert()
        .success()
        .stdout("ephemeral");

    sb.cmd()
        .args(["get", "-n", "ns", "sec", "--no-refresh"])
        .assert()
        .failure();
    assert!(sb.secret_files().is_empty());
    assert!(!sb.key_file().exists());
}

#[test]
fn test_force_refresh() {
    let sb = Sandbox::new();
    sb.cmd()
        .args(["get", "-n", "ns", "sec", "--source-sh", "echo old-value"])
        .assert()
        .success()
        .stdout("old-value");

    sb.cmd()
        .args([
            "get",
            "-n",
            "ns",
            "sec",
            "--force-refresh",
            "--source-sh",
            "echo new-value",
        ])
        .assert()
        .success()
        .stdout("new-value");

    sb.cmd()
        .args(["get", "-n", "ns", "sec", "--no-refresh"])
        .assert()
        .success()
        .stdout("new-value");
}

#[test]
fn test_source_cmd_takes_quoted_arguments() {
    let sb = Sandbox::new();
    sb.cmd()
        .args(["get", "-n", "ns", "sec", "--source-cmd", "printf %s 'a  b'"])
        .assert()
        .success()
        .stdout("a  b");
    sb.cmd()
        .args(["get", "-n", "ns", "sec2", "--source-cmd", "printf %s 'a b"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("cannot split"));
}

#[test]
fn test_changed_source_fetches_again() {
    let sb = Sandbox::new();
    let get = |args: &[&str]| {
        let mut cmd = sb.cmd();
        cmd.args(["get", "-n", "ns", "sec"]).args(args);
        cmd
    };
    get(&["--source-sh", "echo OLD-PROJECT"])
        .assert()
        .success()
        .stdout("OLD-PROJECT");
    get(&["--source-sh", "echo NEW-PROJECT"])
        .assert()
        .success()
        .stdout("NEW-PROJECT");
    get(&[]).assert().success().stdout("NEW-PROJECT");

    // The same command with another source type is a different source.
    get(&["--source-cmd", "echo NEW-PROJECT"])
        .assert()
        .success();
    sb.cmd()
        .args(["inspect", "-n", "ns", "sec"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""source_type": "cmd""#));

    get(&["--source-cmd", "echo NEW-PROJECT", "--no-refresh"])
        .assert()
        .success()
        .stdout("NEW-PROJECT")
        .stderr("");
    get(&["--source-sh", "echo OTHER-PROJECT", "--no-refresh"])
        .assert()
        .success()
        .stdout("NEW-PROJECT")
        .stderr(predicate::str::contains("different source command"));
}

#[test]
fn test_changed_ttl_applies_to_cached_secret() {
    let sb = Sandbox::new();
    let get = |ttl: &str, extra: &[&str]| {
        let out = sb
            .cmd()
            .args(["get", "-n", "ns", "sec", "--ttl", ttl])
            .args(["--source-sh", "date +%s%N"])
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let ttl_seconds = || {
        let out = sb
            .cmd()
            .args(["inspect", "-n", "ns", "sec"])
            .output()
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        json["ttl_seconds"].as_i64()
    };

    let first = get("8h", &[]);
    assert_eq!(ttl_seconds(), Some(8 * 3600));

    // --no-store uses the new TTL for this call but leaves the entry alone.
    assert_eq!(get("1h", &["--no-store"]), first);
    assert_eq!(ttl_seconds(), Some(8 * 3600));

    assert_eq!(get("1h", &[]), first);
    assert_eq!(ttl_seconds(), Some(3600));

    // The new TTL counts from when the secret was fetched.
    assert_eq!(get("1", &[]), first);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_ne!(get("1", &[]), first);
}

#[test]
fn test_out_of_range_ttl_is_rejected_before_fetching() {
    let sb = Sandbox::new();
    let marker = sb.dir.path().join("fetched");
    for ttl in ["9999999999999", "-60", "0", "500ms", "101y"] {
        sb.cmd()
            .args([
                "get",
                "-n",
                "ns",
                "sec",
                &format!("--ttl={ttl}"),
                "--source-sh",
            ])
            .arg(format!("touch {}", marker.display()))
            .assert()
            .code(2)
            .stderr(predicate::str::contains(
                "not between 1 second and 100 years",
            ));
    }
    assert!(!marker.exists());
}

#[test]
fn test_invalid_cached_ttl_fails_without_fetching() {
    let sb = Sandbox::new();
    let marker = sb.dir.path().join("fetched");
    sb.cmd()
        .args(["get", "-n", "ns", "sec", "--ttl", "1h", "--source-sh"])
        .arg(format!("touch {} && echo v", marker.display()))
        .assert()
        .success();
    fs::remove_file(&marker).unwrap();

    // What older versions stored for --ttl=-60.
    let path = &sb.secret_files()[0];
    let mut file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    file["ttl_seconds"] = (-60).into();
    file["expires_at"] = "2000-01-01T00:00:00Z".into();
    fs::write(path, file.to_string()).unwrap();

    sb.cmd()
        .args(["get", "-n", "ns", "sec"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("hemli edit --ttl"));
    assert!(!marker.exists());

    sb.cmd()
        .args(["edit", "-n", "ns", "sec", "--clear-ttl"])
        .assert()
        .success();
    sb.cmd()
        .args(["get", "-n", "ns", "sec"])
        .assert()
        .success()
        .stdout("v");
}

#[test]
fn test_list_inspect_edit_delete() {
    let sb = Sandbox::new();
    for (ns, sec) in [("ns-b", "x"), ("ns-a", "y"), ("ns-a", "x")] {
        sb.cmd()
            .args(["get", "-n", ns, sec, "--source-sh", "echo v"])
            .assert()
            .success();
    }

    let out = sb.cmd().arg("list").output().unwrap();
    let names: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| l.split('\t').take(2).collect::<Vec<_>>().join("/"))
        .collect();
    assert_eq!(names, ["ns-a/x", "ns-a/y", "ns-b/x"]);

    sb.cmd()
        .args(["list", "-n", "ns-b"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("ns-b\tx\t"))
        .stdout(predicate::str::contains("ns-a").not());

    sb.cmd()
        .args(["edit", "-n", "ns-a", "x", "--ttl", "2h"])
        .assert()
        .success();
    sb.cmd()
        .args(["inspect", "-n", "ns-a", "x"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""ttl_seconds": 7200"#))
        .stdout(predicate::str::contains(r#""value": "v""#));

    sb.cmd()
        .args(["delete", "-n", "ns-a", "x"])
        .assert()
        .success();
    sb.cmd()
        .args(["inspect", "-n", "ns-a", "x"])
        .assert()
        .failure();
    assert_eq!(sb.secret_files().len(), 2);
}

#[test]
fn test_delete_nonexistent_succeeds() {
    let sb = Sandbox::new();
    sb.cmd()
        .args(["delete", "-n", "ns", "nonexistent-secret"])
        .assert()
        .success();
}

#[test]
fn test_other_key_means_refetch() {
    let sb = Sandbox::new();
    sb.cmd()
        .args(["get", "-n", "ns", "sec", "--source-sh", "echo first"])
        .assert()
        .success();

    let other_key = sb.dir.path().join("other-key.txt");
    let with_other_key = || {
        let mut cmd = sb.cmd();
        cmd.env("HEMLI_KEY_FILE", &other_key);
        cmd
    };
    with_other_key()
        .args(["get", "-n", "ns", "sec", "--no-refresh"])
        .assert()
        .failure();
    with_other_key()
        .args(["edit", "-n", "ns", "sec", "--source-sh", "echo second"])
        .assert()
        .success();
    // The stored source command is readable without the original key.
    with_other_key()
        .args(["get", "-n", "ns", "sec"])
        .assert()
        .success()
        .stdout("second");
    with_other_key()
        .args(["get", "-n", "ns", "sec", "--no-refresh"])
        .assert()
        .success()
        .stdout("second");
    // The original key can no longer read the value written with the new one.
    sb.cmd()
        .args(["inspect", "-n", "ns", "sec"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""value""#).not())
        .stdout(predicate::str::contains("echo second"))
        .stderr(predicate::str::contains("cannot be decrypted"));
}

#[test]
fn test_user_key_file_is_never_overwritten() {
    let sb = Sandbox::new();
    fs::write(sb.key_file(), "not an age key\n").unwrap();
    sb.cmd()
        .args(["get", "-n", "ns", "sec", "--source-sh", "echo v"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("does not contain an age"));
    assert_eq!(
        fs::read_to_string(sb.key_file()).unwrap(),
        "not an age key\n"
    );
}

#[test]
fn test_owned_key_file_is_replaced() {
    let sb = Sandbox::new();
    let cmd = || {
        let mut cmd = hemli_cmd();
        cmd.env("HEMLI_CACHE_DIR", sb.cache_dir())
            .env("HEMLI_KEY_STORE", "file");
        cmd
    };
    fs::create_dir_all(sb.cache_dir()).unwrap();
    fs::write(sb.cache_dir().join("key.txt"), "garbage").unwrap();
    cmd()
        .args(["get", "-n", "ns", "sec", "--source-sh", "echo v"])
        .assert()
        .success();
    cmd()
        .args(["get", "-n", "ns", "sec", "--no-refresh"])
        .assert()
        .success()
        .stdout("v");
    assert!(
        fs::read_to_string(sb.cache_dir().join("key.txt"))
            .unwrap()
            .contains("AGE-SECRET-KEY-PQ-1")
    );
}

#[test]
fn test_key_file_conflicts_with_other_store() {
    let sb = Sandbox::new();
    sb.cmd()
        .args(["list", "--key-store", "keyring"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--key-file only applies"));
}

#[test]
#[cfg(target_os = "linux")]
fn test_runtime_key_store() {
    let sb = Sandbox::new();
    let runtime = sb.dir.path().join("run");
    fs::create_dir(&runtime).unwrap();
    let cmd = || {
        let mut cmd = hemli_cmd();
        cmd.env("HEMLI_CACHE_DIR", sb.cache_dir())
            .env("HEMLI_KEY_STORE", "runtime")
            .env("XDG_RUNTIME_DIR", &runtime);
        cmd
    };

    cmd()
        .args(["get", "-n", "ns", "sec", "--source-sh", "echo before"])
        .assert()
        .success();
    cmd()
        .args(["get", "-n", "ns", "sec", "--no-refresh"])
        .assert()
        .success()
        .stdout("before");
    let key_file = runtime.join("hemli").join("key.txt");
    assert!(
        fs::read_to_string(&key_file)
            .unwrap()
            .contains("AGE-SECRET-KEY-PQ-1")
    );

    // A reboot empties the runtime directory: values become unreadable, but
    // the metadata, including the source command, survives.
    fs::remove_dir_all(runtime.join("hemli")).unwrap();
    cmd()
        .args(["get", "-n", "ns", "sec", "--no-refresh"])
        .assert()
        .failure();
    cmd()
        .arg("list")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("ns\tsec\t"));
    cmd()
        .args(["get", "-n", "ns", "sec"])
        .assert()
        .success()
        .stdout("before");
    cmd()
        .args(["get", "-n", "ns", "sec", "--no-refresh"])
        .assert()
        .success()
        .stdout("before");
    assert_eq!(sb.secret_files().len(), 1);
}

#[test]
#[cfg(target_os = "linux")]
fn test_runtime_key_store_requires_runtime_dir() {
    let sb = Sandbox::new();
    hemli_cmd()
        .args(["get", "-n", "ns", "sec", "--source-sh", "echo v"])
        .env("HEMLI_CACHE_DIR", sb.cache_dir())
        .env("HEMLI_KEY_STORE", "runtime")
        .env_remove("XDG_RUNTIME_DIR")
        .assert()
        .failure()
        .stderr(predicate::str::contains("XDG_RUNTIME_DIR is not set"));
}

#[test]
#[ignore] // Requires OS keyring access
fn test_keyring_key_store() {
    let sb = Sandbox::new();
    let cmd = || {
        let mut cmd = hemli_cmd();
        cmd.env("HEMLI_CACHE_DIR", sb.cache_dir())
            .env("HEMLI_KEY_STORE", "keyring");
        cmd
    };
    cmd()
        .args(["get", "-n", "ns", "sec", "--source-sh", "echo from-keyring"])
        .assert()
        .success();
    cmd()
        .args(["get", "-n", "ns", "sec", "--no-refresh"])
        .assert()
        .success()
        .stdout("from-keyring");
}
