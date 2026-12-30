//! Cloudflare WARP, through `warp-cli`: the daemon's own protocol is private.

use std::io::{self, BufReader};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use gtk::{gio, glib};
use serde_json::Value;

use crate::state::State;

const RETRY: Duration = Duration::from_secs(3);
const RETRY_NOT_INSTALLED: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Status {
    /// Not known yet, or WARP is not installed.
    #[default]
    Unknown,
    /// The daemon does not answer.
    Unavailable,
    Disconnected,
    Connecting,
    Connected,
}

impl Status {
    fn parse(value: &Value) -> Self {
        // {"status":"Connected","reason":"NetworkHealthy"}
        match value["status"].as_str() {
            Some("Connected") => Self::Connected,
            Some("Connecting") => Self::Connecting,
            Some("Disconnected") => Self::Disconnected,
            _ => Self::Unavailable,
        }
    }

    pub fn icon(self) -> Option<&'static str> {
        match self {
            Self::Unknown => None,
            Self::Unavailable => Some("network-vpn-no-route-symbolic"),
            Self::Disconnected => Some("network-shield-crossed-symbolic"),
            Self::Connecting => Some("network-shield-dots-symbolic"),
            Self::Connected => Some("network-shield-symbolic"),
        }
    }
}

macro_rules! modes {
    ($($variant:ident: $arg:literal, $label:literal, $about:literal;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Mode { $($variant),+ }

        impl Mode {
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            /// Name in `warp-cli mode <name>`.
            pub fn arg(self) -> &'static str {
                match self { $(Self::$variant => $arg),+ }
            }

            pub fn label(self) -> &'static str {
                match self { $(Self::$variant => $label),+ }
            }

            pub fn about(self) -> &'static str {
                match self { $(Self::$variant => $about),+ }
            }
        }
    };
}

modes! {
    Warp: "warp", "WARP", "Tunnel, plain DNS";
    WarpDoh: "warp+doh", "WARP + DoH", "Tunnel, DNS over HTTPS";
    WarpDot: "warp+dot", "WARP + DoT", "Tunnel, DNS over TLS";
    Proxy: "proxy", "Proxy", "Local SOCKS5 proxy";
    TunnelOnly: "tunnel_only", "Tunnel only", "Tunnel, DNS untouched";
    Doh: "doh", "DoH", "Only DNS over HTTPS";
    Dot: "dot", "DoT", "Only DNS over TLS";
}

impl Mode {
    /// Reads `operation_mode` from `warp-cli -j settings`, whatever the separators and case.
    fn parse(name: &str) -> Option<Self> {
        let plain = |s: &str| {
            s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase()
        };
        let name = plain(name)
            .replace("with", "")
            .replace("dnsoverhttps", "doh")
            .replace("dnsovertls", "dot")
            .replace("warpproxy", "proxy");
        Self::ALL.iter().copied().find(|mode| plain(mode.arg()) == name)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Settings {
    /// `None` for a mode the menu does not offer.
    pub mode: Option<Mode>,
    /// An administrator forbids changing it.
    pub locked: bool,
}

/// Runs `warp-cli`. All methods block.
#[derive(Clone, Debug)]
pub struct Cli {
    program: PathBuf,
}

impl Cli {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self { program: program.into() }
    }

    fn run(&self, args: &[&str]) -> Result<String, String> {
        let output = Command::new(&self.program)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("{}: {e}", self.program.display()))?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
        let message =
            [text(&output.stderr), text(&output.stdout)].into_iter().find(|s| !s.is_empty());
        Err(message.unwrap_or_else(|| format!("warp-cli failed: {}", output.status)))
    }

    pub fn settings(&self) -> Result<Settings, String> {
        let reply = self.run(&["-j", "settings"])?;
        let value: Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
        let settings = &value["settings"];
        Ok(Settings {
            mode: settings["operation_mode"].as_str().and_then(Mode::parse),
            locked: settings["switch_locked"].as_bool().unwrap_or(false),
        })
    }

    pub fn set_mode(&self, mode: Mode) -> Result<(), String> {
        self.run(&["mode", mode.arg()]).map(drop)
    }

    /// Prints a status now and after every change, until killed.
    fn listen(&self) -> io::Result<Child> {
        let mut command = Command::new(&self.program);
        command
            .args(["-j", "-l", "status"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // SAFETY: prctl is async-signal-safe.
        unsafe {
            command.pre_exec(|| {
                // It would otherwise outlive the bar until the next status change.
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        command.spawn()
    }

    /// Follows the status from a thread of its own.
    pub fn watch(&self) -> async_channel::Receiver<Status> {
        let (sender, receiver) = async_channel::unbounded();
        let this = self.clone();
        thread::Builder::new()
            .name("warp".into())
            .spawn(move || {
                while !sender.is_closed() {
                    let installed = this.follow(&sender);
                    let status = if installed { Status::Unavailable } else { Status::Unknown };
                    let _ = sender.send_blocking(status);
                    thread::sleep(if installed { RETRY } else { RETRY_NOT_INSTALLED });
                }
            })
            .expect("failed to start a thread");
        receiver
    }

    /// Returns whether `warp-cli` exists, once it has stopped.
    fn follow(&self, sender: &async_channel::Sender<Status>) -> bool {
        let mut child = match self.listen() {
            Ok(child) => child,
            Err(error) => return error.kind() != io::ErrorKind::NotFound,
        };
        let output = BufReader::new(child.stdout.take().expect("stdout is piped"));
        for value in serde_json::Deserializer::from_reader(output).into_iter::<Value>() {
            let Ok(value) = value else { break };
            if sender.send_blocking(Status::parse(&value)).is_err() {
                break;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        true
    }
}

/// WARP as the bar sees it.
#[derive(Clone)]
pub struct Warp {
    pub status: State<Status>,
    /// `None` until [`Warp::refresh`] has succeeded.
    pub settings: State<Option<Settings>>,
    /// Why the last command failed.
    pub error: State<Option<Rc<str>>>,
    /// A command is running.
    pub busy: State<bool>,
    cli: Cli,
}

impl Warp {
    /// Does not follow the status by itself.
    pub fn idle(cli: Cli) -> Self {
        Self {
            status: State::default(),
            settings: State::default(),
            error: State::new(None),
            busy: State::default(),
            cli,
        }
    }

    pub fn start(cli: Cli) -> Self {
        let receiver = cli.watch();
        let this = Self::idle(cli);
        let status = this.status.clone();
        glib::spawn_future_local(async move {
            while let Ok(value) = receiver.recv().await {
                status.set(value);
            }
        });
        this
    }

    /// Reads the settings again.
    pub fn refresh(&self) {
        self.command(|cli| cli.settings().map(Some));
    }

    pub fn set_mode(&self, mode: Mode) {
        self.command(move |cli| {
            cli.set_mode(mode)?;
            cli.settings().map(Some)
        });
    }

    fn command(&self, run: impl FnOnce(&Cli) -> Result<Option<Settings>, String> + Send + 'static) {
        if self.busy.get() {
            return;
        }
        self.busy.set(true);
        let this = self.clone();
        glib::spawn_future_local(async move {
            let cli = this.cli.clone();
            match gio::spawn_blocking(move || run(&cli)).await {
                Ok(Ok(settings)) => {
                    this.settings.set(settings);
                    this.error.set(None);
                }
                Ok(Err(error)) => this.error.set(Some(error.into())),
                Err(_) => this.error.set(Some("warp-cli call crashed".into())),
            }
            this.busy.set(false);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_is_recognised() {
        for &mode in Mode::ALL {
            assert_eq!(Mode::parse(mode.arg()), Some(mode));
        }
        assert_eq!(Mode::parse("WarpWithDnsOverHttps"), Some(Mode::WarpDoh));
        assert_eq!(Mode::parse("warp_dot"), Some(Mode::WarpDot));
        assert_eq!(Mode::parse("WarpProxy"), Some(Mode::Proxy));
        assert_eq!(Mode::parse("posture_only"), None);
    }
}
