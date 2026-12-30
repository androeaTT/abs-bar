//! Hyprland IPC: requests over `.socket.sock`, change notifications over `.socket2.sock`.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::config::Config;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const RECONNECT_MIN: Duration = Duration::from_millis(200);
const RECONNECT_MAX: Duration = Duration::from_secs(5);

/// Events after which the [`Snapshot`] may differ. Some have a `v2` twin; either one counts.
const RELEVANT_EVENTS: &[&str] = &[
    "workspace",
    "focusedmon",
    "createworkspace",
    "destroyworkspace",
    "moveworkspace",
    "renameworkspace",
    "openwindow",
    "closewindow",
    "movewindow",
    "monitoradded",
    "monitorremoved",
    "configreloaded",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub id: i32,
    pub name: String,
    pub focused: bool,
    pub active_workspace: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub id: i32,
    pub monitor: String,
    /// Initial classes of the windows, in Hyprland's order.
    pub windows: Vec<String>,
}

/// Everything the bar needs to know about Hyprland at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub monitors: Vec<Monitor>,
    /// Sorted by id, without special workspaces.
    pub workspaces: Vec<Workspace>,
}

/// One button of the workspaces widget.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub id: i32,
    /// Class of the first window, `None` when the workspace is empty.
    pub class: Option<String>,
}

impl Snapshot {
    fn parse(monitors: &str, workspaces: &str, clients: &str) -> Option<Self> {
        let array = |text: &str| match serde_json::from_str(text) {
            Ok(Value::Array(items)) => Some(items),
            _ => None,
        };
        let int = |v: &Value| v.as_i64().and_then(|n| i32::try_from(n).ok());
        let text = |v: &Value| v.as_str().map(str::to_owned);

        let monitors = array(monitors)?
            .iter()
            .filter_map(|m| {
                Some(Monitor {
                    id: int(&m["id"])?,
                    name: text(&m["name"])?,
                    focused: m["focused"].as_bool().unwrap_or(false),
                    active_workspace: int(&m["activeWorkspace"]["id"])?,
                })
            })
            .collect();
        let mut workspaces: Vec<_> = array(workspaces)?
            .iter()
            .filter(|w| !w["name"].as_str().is_some_and(|name| name.starts_with("special")))
            .filter_map(|w| {
                Some(Workspace {
                    id: int(&w["id"])?,
                    monitor: text(&w["monitor"])?,
                    windows: vec![],
                })
            })
            .collect();
        workspaces.sort_by_key(|w| w.id);
        for client in array(clients)? {
            let Some(id) = int(&client["workspace"]["id"]) else { continue };
            if let Some(workspace) = workspaces.iter_mut().find(|w| w.id == id) {
                workspace.windows.push(text(&client["initialClass"]).unwrap_or_default());
            }
        }
        Some(Self { monitors, workspaces })
    }

    /// The workspace the user is on.
    pub fn focused_workspace(&self) -> Option<i32> {
        self.monitors.iter().find(|m| m.focused).map(|m| m.active_workspace)
    }

    /// The workspaces to show on `monitor`.
    pub fn slots(&self, monitor: &str, config: &Config) -> Vec<Slot> {
        let here = |w: &&Workspace| w.monitor == monitor;
        let slot = |w: &Workspace| Slot { id: w.id, class: w.windows.first().cloned() };
        match config.workspaces_range_per_monitor.get(monitor) {
            Some(&(first, last)) if !config.is_workspaces_dynamic => (first..=last)
                .map(|id| {
                    let existing = self.workspaces.iter().filter(here).find(|w| w.id == id);
                    existing.map_or(Slot { id, class: None }, slot)
                })
                .collect(),
            _ => self.workspaces.iter().filter(here).map(slot).collect(),
        }
    }
}

/// Address of a running Hyprland.
#[derive(Clone, Debug)]
pub struct Hyprland {
    dir: PathBuf,
}

impl Hyprland {
    /// The instance this process runs under, if any.
    pub fn from_env() -> Option<Self> {
        let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
        Some(Self::new(gtk::glib::user_runtime_dir().join("hypr").join(signature)))
    }

    /// `dir` is the folder with the sockets.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Sends one request and returns the reply. Blocks for a round trip.
    pub fn request(&self, request: &str) -> io::Result<String> {
        let mut socket = UnixStream::connect(self.dir.join(".socket.sock"))?;
        socket.set_read_timeout(Some(REQUEST_TIMEOUT))?;
        socket.set_write_timeout(Some(REQUEST_TIMEOUT))?;
        socket.write_all(request.as_bytes())?;
        let mut reply = vec![];
        socket.read_to_end(&mut reply)?;
        // Window titles may hold broken UTF-8, which must not cost us the whole reply.
        Ok(String::from_utf8_lossy(&reply).into_owned())
    }

    pub fn snapshot(&self) -> io::Result<Snapshot> {
        let (monitors, workspaces, clients) = (
            self.request("j/monitors")?,
            self.request("j/workspaces")?,
            self.request("j/clients")?,
        );
        Snapshot::parse(&monitors, &workspaces, &clients).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "unexpected reply from Hyprland")
        })
    }

    /// Switches to a workspace. Blocks for a round trip.
    pub fn focus_workspace(&self, id: i32) -> io::Result<()> {
        // Lua configs take dispatchers as Lua calls, the classic ones as words.
        let mut reply = String::new();
        for dispatcher in [format!("hl.dsp.focus({{workspace = {id}}})"), format!("workspace {id}")]
        {
            reply = self.request(&format!("dispatch {dispatcher}"))?;
            if reply.trim() == "ok" {
                return Ok(());
            }
        }
        Err(io::Error::other(format!("Hyprland refused to switch workspace: {}", reply.trim())))
    }

    /// Sends a snapshot now and after every relevant change, from a thread of its own.
    /// Survives a restart of the socket; ends when the receiver is gone.
    pub fn watch(&self) -> async_channel::Receiver<Snapshot> {
        let (sender, receiver) = async_channel::bounded(16);
        let this = self.clone();
        thread::Builder::new()
            .name("hyprland".into())
            .spawn(move || {
                let mut delay = RECONNECT_MIN;
                while !sender.is_closed() {
                    let mut connected = false;
                    if let Err(error) = this.follow(&sender, &mut connected)
                        && connected
                    {
                        eprintln!("abs-bar: lost Hyprland: {error}");
                    }
                    delay = if connected { RECONNECT_MIN } else { (delay * 2).min(RECONNECT_MAX) };
                    thread::sleep(delay);
                }
            })
            .expect("failed to start a thread");
        receiver
    }

    fn follow(
        &self,
        sender: &async_channel::Sender<Snapshot>,
        connected: &mut bool,
    ) -> io::Result<()> {
        // Subscribe first: a change between the snapshot and the subscription would get lost.
        let mut events = BufReader::new(UnixStream::connect(self.dir.join(".socket2.sock"))?);
        let send = || sender.send_blocking(self.snapshot()?).map_err(io::Error::other);
        send()?;
        *connected = true;

        let mut line = vec![];
        loop {
            // One action emits several events at once; take all that arrived, then look once.
            let mut dirty = false;
            loop {
                line.clear();
                if events.read_until(b'\n', &mut line)? == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                let name = line.split(|&b| b == b'>').next().unwrap_or_default();
                let name = name.strip_suffix(b"v2").unwrap_or(name);
                dirty |= RELEVANT_EVENTS.iter().any(|event| event.as_bytes() == name);
                if !events.buffer().contains(&b'\n') {
                    break;
                }
            }
            if dirty {
                send()?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Snapshot {
        Snapshot::parse(
            r#"[{"id":0,"name":"DP-3","focused":false,"activeWorkspace":{"id":10}},
                {"id":1,"name":"HDMI-A-4","focused":true,"activeWorkspace":{"id":3}}]"#,
            r#"[{"id":10,"name":"10","monitor":"DP-3"},{"id":3,"name":"3","monitor":"HDMI-A-4"},
                {"id":12,"name":"12","monitor":"HDMI-A-4"},{"id":1,"name":"1","monitor":"HDMI-A-4"},
                {"id":-98,"name":"special:magic","monitor":"HDMI-A-4"}]"#,
            r#"[{"workspace":{"id":3},"initialClass":"firefox"},{"workspace":{"id":3},"initialClass":"kitty"},
                {"workspace":{"id":-98},"initialClass":"steam"}]"#,
        )
        .unwrap()
    }

    fn slot(id: i32, class: Option<&str>) -> Slot {
        Slot { id, class: class.map(Into::into) }
    }

    #[test]
    fn range_is_filled_with_empty_slots() {
        let slots = snapshot().slots("HDMI-A-4", &Config::default());
        assert_eq!(slots.iter().map(|s| s.id).collect::<Vec<_>>(), (1..=9).collect::<Vec<_>>());
        assert_eq!(slots[2], slot(3, Some("firefox")));
        assert_eq!(slots[0], slot(1, None));
    }

    #[test]
    fn dynamic_or_unknown_monitor_shows_existing_workspaces() {
        let existing = [slot(1, None), slot(3, Some("firefox")), slot(12, None)];
        let dynamic = Config { is_workspaces_dynamic: true, ..Default::default() };
        assert_eq!(snapshot().slots("HDMI-A-4", &dynamic), existing);
        let unknown =
            Config { workspaces_range_per_monitor: Default::default(), ..Default::default() };
        assert_eq!(snapshot().slots("HDMI-A-4", &unknown), existing);
    }

    #[test]
    fn focus_follows_the_focused_monitor() {
        assert_eq!(snapshot().focused_workspace(), Some(3));
        assert_eq!(Snapshot::default().focused_workspace(), None);
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert_eq!(Snapshot::parse("unknown request", "[]", "[]"), None);
        assert_eq!(Snapshot::parse("[{}]", "[{}]", "[{}]"), Some(Snapshot::default()));
    }
}
