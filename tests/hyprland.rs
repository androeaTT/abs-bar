//! Talks to a fake Hyprland over real sockets.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use abs_bar::services::hyprland::{Hyprland, Snapshot};

struct Fake {
    dir: PathBuf,
    active: Arc<Mutex<i32>>,
    requests: Arc<Mutex<Vec<String>>>,
    events: UnixListener,
}

impl Fake {
    fn new(name: &str, lua: bool) -> Self {
        let dir = std::env::temp_dir().join(format!("abs-bar-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let requests_socket = UnixListener::bind(dir.join(".socket.sock")).unwrap();
        let events = UnixListener::bind(dir.join(".socket2.sock")).unwrap();
        let (active, requests) = (Arc::new(Mutex::new(1)), Arc::new(Mutex::new(vec![])));
        std::thread::spawn({
            let (active, requests) = (active.clone(), requests.clone());
            move || {
                for stream in requests_socket.incoming() {
                    let mut stream = stream.unwrap();
                    let mut buffer = [0; 1024];
                    let n = stream.read(&mut buffer).unwrap();
                    let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
                    let active = *active.lock().unwrap();
                    let reply = match request.as_str() {
                        "j/monitors" => format!(
                            r#"[{{"id":0,"name":"DP-1","focused":true,"activeWorkspace":{{"id":{active}}}}}]"#
                        ),
                        "j/workspaces" => {
                            format!(r#"[{{"id":{active},"name":"x","monitor":"DP-1"}}]"#)
                        }
                        "j/clients" => "[]".into(),
                        r if r.starts_with("dispatch hl.") && !lua => "Invalid dispatcher".into(),
                        _ => "ok".into(),
                    };
                    requests.lock().unwrap().push(request);
                    // Split, as a big reply would be.
                    let (a, b) = reply.as_bytes().split_at(reply.len() / 2);
                    let _ = stream.write_all(a).and_then(|()| stream.write_all(b));
                }
            }
        });
        Self { dir, active, requests, events }
    }

    fn switch(&self, id: i32, stream: &mut UnixStream) {
        *self.active.lock().unwrap() = id;
        write!(stream, "workspace>>{id}\nworkspacev2>>{id},{id}\nactivewindow>>,\n").unwrap();
    }

    fn snapshots(&self) -> usize {
        self.requests.lock().unwrap().iter().filter(|r| *r == "j/monitors").count()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn next(receiver: &async_channel::Receiver<Snapshot>) -> Option<i32> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(snapshot) = receiver.try_recv() {
            return snapshot.focused_workspace();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("no snapshot arrived");
}

#[test]
fn sends_the_current_state_then_each_change() {
    let fake = Fake::new("events", true);
    let receiver = Hyprland::new(&fake.dir).watch();
    let mut events = fake.events.accept().unwrap().0;
    assert_eq!(next(&receiver), Some(1));
    fake.switch(4, &mut events);
    assert_eq!(next(&receiver), Some(4));
}

#[test]
fn unrelated_events_cost_nothing() {
    let fake = Fake::new("unrelated", true);
    let receiver = Hyprland::new(&fake.dir).watch();
    let mut events = fake.events.accept().unwrap().0;
    next(&receiver);
    events.write_all(b"windowtitlev2>>1,openwindow>>x\nactivelayout>>kb,us\n").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(fake.snapshots(), 1);
    fake.switch(2, &mut events);
    assert_eq!(next(&receiver), Some(2));
    assert_eq!(fake.snapshots(), 2);
}

#[test]
fn reconnects_after_the_socket_closes() {
    let fake = Fake::new("reconnect", true);
    let receiver = Hyprland::new(&fake.dir).watch();
    let events = fake.events.accept().unwrap().0;
    assert_eq!(next(&receiver), Some(1));
    *fake.active.lock().unwrap() = 7;
    drop(events);
    let _events = fake.events.accept().unwrap().0;
    assert_eq!(next(&receiver), Some(7));
}

#[test]
fn switches_workspace_with_lua_and_classic_configs() {
    let lua = Fake::new("lua", true);
    Hyprland::new(&lua.dir).focus_workspace(5).unwrap();
    assert_eq!(*lua.requests.lock().unwrap(), ["dispatch hl.dsp.focus({workspace = 5})"]);

    let classic = Fake::new("classic", false);
    Hyprland::new(&classic.dir).focus_workspace(5).unwrap();
    assert_eq!(classic.requests.lock().unwrap().last().unwrap(), "dispatch workspace 5");
}

#[test]
fn missing_hyprland_is_an_error() {
    assert!(Hyprland::new("/nonexistent").snapshot().is_err());
}
