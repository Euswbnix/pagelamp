//! The wrapper and the README's commands. Nothing here opens the keychain: `cargo` is a stand-in,
//! and no command that needs a key is run.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const README: &str = include_str!("../README.md");
const WRAPPER: &str = include_str!("../run.sh");

fn script(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, PermissionsExt::from_mode(0o755)).unwrap();
}

/// A folder to run the wrapper in, with a `cargo` that says it built `program`.
struct Bench {
    temp: tempfile::TempDir,
}

impl Bench {
    fn new(program: &str) -> Bench {
        let temp = tempfile::tempdir().unwrap();
        let built = temp.path().join("built");
        let cargo = format!(
            "env > '{0}/environment'\n\
             echo '{{\"reason\":\"compiler-artifact\",\"executable\":null}}'\n\
             echo '{{\"reason\":\"compiler-artifact\",\"executable\":\"{program}\",\"fresh\":true}}'\n\
             echo '{{\"reason\":\"build-finished\",\"success\":true}}'",
            built.display()
        );
        std::fs::create_dir(&built).unwrap();
        script(&temp.path().join("bin/cargo"), &cargo);
        Bench { temp }
    }

    fn run(&self, args: &[&str]) -> Output {
        let wrapper = Path::new(env!("CARGO_MANIFEST_DIR")).join("run.sh");
        let path = std::env::var("PATH").unwrap();
        Command::new("bash")
            .arg(wrapper)
            .args(args)
            .current_dir(self.temp.path())
            .env(
                "PATH",
                format!("{}:{path}", self.temp.path().join("bin").display()),
            )
            .env("PAGELAMP_EVAL_KEY", "a-key-that-was-exported")
            // Cargo takes this from the folder of the workspace, not from this one.
            .env("CARGO_TARGET_DIR", "elsewhere")
            .output()
            .unwrap()
    }
}

/// An older build where the wrapper might look for one must not get the key.
#[test]
fn it_runs_what_cargo_built_and_nothing_older() {
    let here = tempfile::tempdir().unwrap();
    let program: PathBuf = here.path().join("pagelamp-eval");
    script(
        &program,
        "if [ \"$1\" = key-for ]; then echo none; else echo \"new: $* ${PAGELAMP_EVAL_KEY-no key}\"; fi",
    );
    let bench = Bench::new(&program.display().to_string());
    script(
        &bench.temp.path().join("elsewhere/debug/pagelamp-eval"),
        "echo old",
    );
    let output = bench.run(&["report", "--out", "two words"]);
    let said = String::from_utf8_lossy(&output.stdout);
    assert_eq!(said, "new: report --out two words no key\n", "{output:?}");
    let environment = std::fs::read_to_string(bench.temp.path().join("built/environment"));
    assert!(!environment.unwrap().contains("a-key-that-was-exported"));

    // With nothing to run it stops.
    let output = Bench::new("/nowhere/pagelamp-eval").run(&["help"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Nothing was run"));
}

/// The real program answers the wrapper's question, and refuses a wrong command line before the
/// keychain is opened.
#[test]
fn it_asks_the_evaluation_whether_a_key_is_needed() {
    let bench = Bench::new(env!("CARGO_BIN_EXE_pagelamp-eval"));
    let output = bench.run(&["help"]);
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("--max-usd <n>"));
    let output = bench.run(&["run", "--preset", "hunter2"]);
    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("--preset takes one of"), "{said}");
    // The entry has the server's host in its name.
    let run = [
        "key-for",
        "run",
        "--model",
        "demo",
        "--max-usd",
        "1",
        "--out",
        "o",
    ];
    for (preset, name) in [
        (&["--preset", "openai"][..], "required openai\n"),
        (
            &[
                "--preset",
                "custom",
                "--base-url",
                "https://api.example.com/v1",
            ],
            "required custom-api.example.com\n",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_pagelamp-eval"))
            .args([&run[..], preset].concat())
            .env_remove("PAGELAMP_EVAL_KEY")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), name, "{output:?}");
    }
}

/// `security` refuses to add an entry that exists unless it may update it, and only asks for the
/// key when `-w` comes last.
#[test]
fn the_readme_s_command_stores_a_key_again() {
    let commands: Vec<&str> = README
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("security "))
        .collect();
    assert!(!commands.is_empty());
    for command in commands {
        assert!(command.starts_with("security add-generic-password -U "));
        assert!(command.ends_with(" -w"), "{command}");
        assert!(command.contains(" -s pagelamp-eval-anthropic -a pagelamp-eval "));
    }
    assert!(WRAPPER.contains("entry=\"pagelamp-eval-${need#* }\""));
    assert_eq!(WRAPPER.matches("find-generic-password").count(), 2);
    assert_eq!(
        WRAPPER.matches("-s \"$entry\" -a pagelamp-eval -w").count(),
        2
    );
}

/// Cargo and every build script would inherit a key that is set before the build.
#[test]
fn the_readme_never_builds_with_the_key_set() {
    assert!(!README.contains("cargo run"));
    let build = README.find("cargo build --locked -p pagelamp-eval");
    let ask = README.find("read -rs key");
    let run = README.find("PAGELAMP_EVAL_KEY=\"$key\" target/debug/pagelamp-eval run");
    assert!(build.is_some() && build < ask && ask < run);
    assert!(!README.contains("export PAGELAMP_EVAL_KEY"));
}
