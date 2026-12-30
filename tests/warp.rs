//! Drives a fake `warp-cli`, a shell script that keeps its mode in a file.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use abs_bar::services::warp::{Cli, Mode, Settings, Status, Warp};
use gtk::glib;

fn fake(name: &str, script: &str) -> (PathBuf, Cli) {
    let dir = std::env::temp_dir().join(format!("abs-bar-warp-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mode"), "proxy").unwrap();
    let program = dir.join("warp-cli");
    std::fs::write(&program, format!("#!/bin/sh\ncd '{}'\n{script}", dir.display())).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    (dir, Cli::new(program))
}

const WORKING: &str = r#"
case "$*" in
  "-j settings") printf '{\n "settings": {"operation_mode": "%s", "switch_locked": false}\n}' "$(cat mode)" ;;
  "mode doh") echo "Error: not allowed" >&2; exit 1 ;;
  "mode "*) printf %s "$2" > mode; echo Success ;;
  "-j -l status") echo '{"status":"Connecting","reason":"x"}'; echo '{"status":"Connected"}'; exec sleep 5 ;;
esac
"#;

fn recv(receiver: &async_channel::Receiver<Status>) -> Status {
    let next = async { glib::future_with_timeout(Duration::from_secs(5), receiver.recv()).await };
    glib::MainContext::new().block_on(next).expect("no status").unwrap()
}

#[test]
fn reads_and_changes_the_mode() {
    let (dir, cli) = fake("mode", WORKING);
    assert_eq!(cli.settings(), Ok(Settings { mode: Some(Mode::Proxy), locked: false }));
    for &mode in Mode::ALL.iter().filter(|m| **m != Mode::Doh) {
        cli.set_mode(mode).unwrap();
        assert_eq!(cli.settings().unwrap().mode, Some(mode));
    }
    assert_eq!(cli.set_mode(Mode::Doh), Err("Error: not allowed".into()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_refused_change_is_shown_and_keeps_the_mode() {
    let (dir, cli) = fake("refused", WORKING);
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            context.block_on(async {
                let warp = Warp::idle(cli);
                let done = async |warp: &Warp| {
                    while warp.busy.get() {
                        glib::timeout_future(Duration::from_millis(5)).await;
                    }
                };
                warp.set_mode(Mode::Warp);
                done(&warp).await;
                assert_eq!(warp.settings.get().unwrap().mode, Some(Mode::Warp));
                warp.set_mode(Mode::Doh);
                done(&warp).await;
                assert_eq!(warp.error.get().as_deref(), Some("Error: not allowed"));
                assert_eq!(warp.settings.get().unwrap().mode, Some(Mode::Warp));
                warp.refresh();
                done(&warp).await;
                assert_eq!(warp.error.get(), None);
            })
        })
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn follows_the_status_stream() {
    let (dir, cli) = fake("stream", WORKING);
    let receiver = cli.watch();
    assert_eq!(recv(&receiver), Status::Connecting);
    assert_eq!(recv(&receiver), Status::Connected);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stopped_daemon_and_missing_program() {
    let (dir, cli) = fake("daemon", "echo 'Unable to connect to the daemon'; exit 1");
    assert_eq!(recv(&cli.watch()), Status::Unavailable);
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(recv(&Cli::new("/nonexistent/warp-cli").watch()), Status::Unknown);
}
