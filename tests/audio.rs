//! Volume and visualizer against a private PipeWire with virtual outputs only.

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use abs_bar::services::audio::{Level, Sound, Target};
use abs_bar::services::cava::{BARS, Cava};
use common::{eventually, pause, with_bus};

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Server {
    dir: PathBuf,
    /// The PulseAudio front, then what it needs.
    parts: Vec<Killed>,
}

impl Server {
    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env("PULSE_SERVER", format!("unix:{}", self.dir.join("pulse/native").display()))
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    fn start(&mut self) {
        // The `policy` profile connects streams but never opens sound cards.
        for (program, args) in [
            ("pipewire", &[][..]),
            ("wireplumber", &["-p", "policy"][..]),
            ("pipewire-pulse", &[][..]),
        ] {
            let child = self.command(program).args(args).spawn().unwrap();
            self.parts.insert(0, Killed(child));
            std::thread::sleep(Duration::from_millis(300));
        }
        for sink in ["one", "two"] {
            self.pactl(&["load-module", "module-null-sink", &format!("sink_name={sink}")]);
        }
        self.pactl(&["set-default-sink", "one"]);
    }

    fn pactl(&self, args: &[&str]) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.command("pactl").args(args).status().unwrap().success() {
            assert!(Instant::now() < deadline, "pactl {args:?} fails");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn output(&self, args: &[&str]) -> String {
        let output = self.command("pactl").args(args).stdout(Stdio::piped()).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    /// Plays a tone in the left channel until dropped.
    fn play(&self, sink: &str) -> Killed {
        let mut child = self
            .command("pacat")
            .args([
                "--playback",
                "--format=s16le",
                "--rate=44100",
                "--channels=2",
                "--latency-msec=50",
            ])
            .arg(format!("--device={sink}"))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        std::thread::spawn(move || {
            for i in 0u64.. {
                let phase = i as f64 * 440.0 / 44_100.0 * std::f64::consts::TAU;
                let [a, b] = ((phase.sin() * 12_000.0) as i16).to_le_bytes();
                if input.write_all(&[a, b, 0, 0]).is_err() {
                    break;
                }
            }
        });
        Killed(child)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.parts.clear();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn volume_and_visualizer() {
    let installed = |program: &str| Command::new(program).arg("--version").output().is_ok();
    if !["pipewire", "wireplumber", "pipewire-pulse", "pactl", "pacat"].into_iter().all(installed) {
        eprintln!("SKIPPED: PipeWire and the PulseAudio tools are needed");
        return;
    }
    let dir = std::env::temp_dir().join(format!("abs-bar-audio-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: the only test in this binary, and no other thread runs yet.
    unsafe {
        std::env::set_var("PULSE_SERVER", format!("unix:{}", dir.join("pulse/native").display()))
    };
    let mut server = Server { dir, parts: vec![] };
    server.start();

    with_bus(async |_| {
        let sound = Sound::start();
        let mixer = sound.mixer.clone();
        let cava = Cava::start();
        let expect = async |percent: i64, muted: bool| {
            eventually(&format!("{percent}% muted={muted}"), || {
                let level = mixer.get().output()?.level;
                (level.percent() == percent && level.muted == muted).then_some(())
            })
            .await
        };
        expect(100, false).await;
        server.pactl(&["set-sink-volume", "one", "40%"]);
        expect(40, false).await;
        server.pactl(&["set-sink-mute", "one", "1"]);
        expect(40, true).await;
        server.pactl(&["set-sink-volume", "two", "150%"]);
        server.pactl(&["set-default-sink", "two"]);
        expect(150, false).await;

        // Sound on the new output shows up, in the left half only.
        assert!(cava.silent.get());
        let tone = server.play("two");
        eventually("sound", || (!cava.silent.get()).then_some(())).await;
        eventually("bars", || cava.bars().iter().any(|&bar| bar > 0.3).then_some(())).await;
        let bars = cava.bars();
        assert!(bars[BARS / 2..].iter().all(|&bar| bar < 0.05), "{bars:?}");

        // The same through the menu: the outputs, the program and the volumes of both.
        let (one, two) = eventually("outputs", || {
            let mixer = mixer.get();
            let find = |name| mixer.outputs.iter().find(|output| output.name == name).cloned();
            Some((find("one")?, find("two")?))
        })
        .await;
        assert_eq!(mixer.get().active, Some(two.index));
        let stream = eventually("the program", || mixer.get().streams.first().cloned()).await;
        assert_eq!(stream.app, "pacat");
        assert_eq!(stream.level, Level { volume: 1.0, muted: false });
        let stream = Target::Stream(stream.index);
        // As a slider does it.
        for volume in [0.9, 0.7, 0.5, 0.3] {
            sound.set_volume(stream, volume);
        }
        sound.set_muted(stream, true);
        eventually("quieter program", || {
            let level = mixer.get().streams.first()?.level;
            (level.percent() == 30 && level.muted).then_some(())
        })
        .await;
        sound.set_muted(stream, false);
        // The balance stays, even after silence.
        server.pactl(&["set-sink-volume", "two", "100%", "50%"]);
        expect(100, false).await;
        for volume in [0.6, 0.0, 0.8] {
            sound.set_volume(Target::Output(two.index), volume);
            expect((volume * 100.0) as i64, false).await;
        }
        let volumes = server.output(&["get-sink-volume", "two"]);
        assert!(volumes.contains(" 80% ") && volumes.contains(" 40% "), "{volumes}");
        sound.activate("one");
        eventually("another output", || (mixer.get().active == Some(one.index)).then_some(()))
            .await;
        expect(40, true).await;
        sound.activate("two");
        expect(80, false).await;
        eventually("bars again", || {
            (!cava.silent.get() && cava.bars().iter().any(|&bar| bar > 0.3)).then_some(())
        })
        .await;

        // The bars fall when the sound ends, and then the visualizer hides.
        drop(tone);
        eventually("bars fall", || cava.bars().iter().all(|&bar| bar < 0.01).then_some(())).await;
        assert!(!cava.silent.get(), "hidden too early");
        eventually("silence", || cava.silent.get().then_some(())).await;

        // Everything recovers when the server restarts.
        server.parts.clear();
        eventually("no server", || mixer.get().outputs.is_empty().then_some(())).await;
        server.start();
        // WirePlumber remembers the volume of an output.
        expect(40, true).await;
        server.pactl(&["set-sink-mute", "one", "0"]);
        expect(40, false).await;
        pause(2100).await;
        let _sound = server.play("one");
        eventually("sound again", || (!cava.silent.get()).then_some(())).await;
    });
}
