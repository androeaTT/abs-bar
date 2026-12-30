//! Outputs, their volume, and the volume of the programs that play.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use libpulse_binding as pulse;
use pulse::callbacks::ListResult;
use pulse::context::introspect::{SinkInfo, SinkInputInfo};
use pulse::context::subscribe::InterestMaskSet;
use pulse::proplist::properties;
use pulse::volume::{ChannelVolumes, Volume};

use super::pulse_session::Session;
use crate::state::State;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Level {
    /// Of the loudest channel; 1.0 is 100%.
    pub volume: f64,
    pub muted: bool,
}

impl Level {
    fn new(volume: &ChannelVolumes, muted: bool) -> Self {
        Self { volume: f64::from(volume.max().0) / f64::from(Volume::NORMAL.0), muted }
    }

    /// Rounded as volume controls show it, so that 100% is never "above" 100%.
    pub fn percent(self) -> i64 {
        (self.volume * 100.0).round() as i64
    }

    pub fn icon(self) -> &'static str {
        match self.percent() {
            _ if self.muted => "audio-volume-muted-symbolic",
            ..=0 => "audio-volume-muted-symbolic",
            1..=33 => "audio-volume-low-symbolic",
            34..=66 => "audio-volume-medium-symbolic",
            67..=100 => "audio-volume-high-symbolic",
            _ => "audio-volume-overamplified-symbolic",
        }
    }
}

/// A device sound can go to.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub index: u32,
    pub name: String,
    pub title: String,
    pub level: Level,
}

/// Something a program plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stream {
    pub index: u32,
    pub app: String,
    /// What is playing, if the program tells.
    pub title: Option<String>,
    /// Names to look the icon of the program up by, the best first.
    pub ids: Vec<String>,
    pub level: Level,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mixer {
    /// Index of the output in use.
    pub active: Option<u32>,
    pub outputs: Vec<Output>,
    pub streams: Vec<Stream>,
}

impl Mixer {
    pub fn output(&self) -> Option<&Output> {
        self.outputs.iter().find(|output| Some(output.index) == self.active)
    }
}

/// What has a volume of its own, by index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Output(u32),
    Stream(u32),
}

#[derive(Clone, Debug, PartialEq)]
enum Command {
    Activate(String),
    SetVolume(Target, f64),
    SetMuted(Target, bool),
}

/// Sound as the bar sees it. The server is served by a thread of its own.
#[derive(Clone, Default)]
pub struct Sound {
    /// Empty while there is no server.
    pub mixer: State<Mixer>,
    commands: Option<Rc<Commands>>,
}

struct Commands {
    queue: async_channel::Sender<Command>,
    /// Wakes the thread, which sleeps waiting for the server.
    waker: UnixStream,
}

/// The other end of [`Commands`].
struct Inbox {
    queue: async_channel::Receiver<Command>,
    wakeups: UnixStream,
}

impl Sound {
    pub fn start() -> Self {
        let mixer = State::default();
        let (updates, receiver) = async_channel::unbounded();
        let (queue, commands) = async_channel::unbounded();
        let (waker, wakeups) = UnixStream::pair().expect("failed to create a socket");
        for socket in [&waker, &wakeups] {
            socket.set_nonblocking(true).expect("failed to set up a socket");
        }
        let inbox = Inbox { queue: commands, wakeups };
        thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                while !updates.is_closed() {
                    let _ = follow(&updates, &inbox);
                    let _ = updates.send_blocking(Mixer::default());
                    thread::sleep(Duration::from_secs(1));
                }
            })
            .expect("failed to start a thread");
        gtk::glib::spawn_future_local({
            let mixer = mixer.clone();
            async move {
                while let Ok(update) = receiver.recv().await {
                    mixer.set(update);
                }
            }
        });
        Self { mixer, commands: Some(Rc::new(Commands { queue, waker })) }
    }

    /// Makes an output the one in use. What plays moves there.
    pub fn activate(&self, output: &str) {
        self.send(Command::Activate(output.into()));
    }

    /// Keeps the balance between the channels.
    pub fn set_volume(&self, target: Target, volume: f64) {
        self.send(Command::SetVolume(target, volume));
    }

    pub fn set_muted(&self, target: Target, muted: bool) {
        self.send(Command::SetMuted(target, muted));
    }

    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.queue.try_send(command);
            // If it does not fit, the thread has plenty to wake up from already.
            let _ = (&commands.waker).write(&[0]);
        }
    }
}

/// Real volumes by channel, which [`Level`] does not have.
type Volumes = Rc<RefCell<HashMap<Target, ChannelVolumes>>>;

/// Reports and obeys until the server goes away.
fn follow(updates: &async_channel::Sender<Mixer>, inbox: &Inbox) -> Result<(), String> {
    let mut session = Session::connect("abs-bar")?;
    let mut wakeups = inbox.wakeups.try_clone().map_err(|error| error.to_string())?;
    session.on_readable(wakeups.as_raw_fd(), move || {
        while matches!(wakeups.read(&mut [0; 64]), Ok(1..)) {}
    })?;
    // Meant for the previous server, where the same index was something else.
    while inbox.queue.try_recv().is_ok() {}

    let dirty = Rc::new(Cell::new(true));
    session.context.set_subscribe_callback(Some(Box::new({
        let dirty = dirty.clone();
        move |_, _, _| dirty.set(true)
    })));
    let interest = InterestMaskSet::SINK | InterestMaskSet::SINK_INPUT | InterestMaskSet::SERVER;
    session.context.subscribe(interest, |_| {});

    let volumes = Volumes::default();
    let reading = Rc::new(Cell::new(false));
    while !updates.is_closed() {
        // One reading at a time: while a slider moves, changes come faster than answers.
        if !reading.get() && dirty.take() {
            reading.set(true);
            let (updates, reading, volumes) = (updates.clone(), reading.clone(), volumes.clone());
            read(&session, move |mixer, now| {
                reading.set(false);
                remember(&mut volumes.borrow_mut(), now);
                let _ = updates.try_send(mixer);
            });
        }
        session.wait(None)?;
        for command in pending(&inbox.queue) {
            run(&mut session, command, &volumes.borrow());
        }
    }
    Ok(())
}

/// Silence has no balance, so for what is silent now the last audible volume is kept.
fn remember(known: &mut HashMap<Target, ChannelVolumes>, now: HashMap<Target, ChannelVolumes>) {
    known.retain(|target, _| now.contains_key(target));
    for (target, volume) in now {
        let silent = volume.max() == Volume::MUTED;
        if !silent || known.get(&target).is_none_or(|old| old.len() != volume.len()) {
            known.insert(target, volume);
        }
    }
}

/// Takes everything from the queue; of several volumes for one target only the last matters.
fn pending(queue: &async_channel::Receiver<Command>) -> Vec<Command> {
    let mut commands: Vec<Command> = vec![];
    while let Ok(command) = queue.try_recv() {
        if let Command::SetVolume(target, _) = command {
            commands.retain(|old| !matches!(old, Command::SetVolume(other, _) if *other == target));
        }
        commands.push(command);
    }
    commands
}

/// Failures need no handling: the next report shows how things really are.
fn run(session: &mut Session, command: Command, volumes: &HashMap<Target, ChannelVolumes>) {
    let mut introspect = session.context.introspect();
    match command {
        Command::Activate(name) => {
            session.context.set_default_sink(&name, |_| {});
        }
        Command::SetMuted(Target::Output(index), muted) => {
            introspect.set_sink_mute_by_index(index, muted, None);
        }
        Command::SetMuted(Target::Stream(index), muted) => {
            introspect.set_sink_input_mute(index, muted, None);
        }
        Command::SetVolume(target, volume) => {
            let Some(mut channels) = volumes.get(&target).copied() else { return };
            let volume = (volume * f64::from(Volume::NORMAL.0)).round() as u32;
            channels.scale(Volume(volume.min(Volume::MAX.0)));
            match target {
                Target::Output(index) => {
                    introspect.set_sink_volume_by_index(index, &channels, None)
                }
                Target::Stream(index) => introspect.set_sink_input_volume(index, &channels, None),
            };
        }
    }
}

/// Asks for everything at once; the answers come in the order of the questions.
fn read(session: &Session, done: impl FnOnce(Mixer, HashMap<Target, ChannelVolumes>) + 'static) {
    let introspect = session.context.introspect();
    let default = Rc::new(RefCell::new(None));
    let found = Rc::new(RefCell::new((Mixer::default(), HashMap::new())));
    introspect.get_server_info({
        let default = default.clone();
        move |info| {
            *default.borrow_mut() = info.default_sink_name.as_ref().map(|name| name.to_string());
        }
    });
    introspect.get_sink_info_list({
        let found = found.clone();
        move |result| {
            if let ListResult::Item(sink) = result {
                let (mixer, volumes) = &mut *found.borrow_mut();
                let output = output(sink);
                if default.borrow().as_ref() == Some(&output.name) {
                    mixer.active = Some(output.index);
                }
                volumes.insert(Target::Output(sink.index), sink.volume);
                mixer.outputs.push(output);
            }
        }
    });
    let mut done = Some(done);
    introspect.get_sink_input_info_list(move |result| match result {
        ListResult::Item(input) => {
            if let Some(stream) = stream(input) {
                let (mixer, volumes) = &mut *found.borrow_mut();
                volumes.insert(Target::Stream(input.index), input.volume);
                mixer.streams.push(stream);
            }
        }
        ListResult::End | ListResult::Error => {
            if let Some(done) = done.take() {
                let (mixer, volumes) = found.take();
                done(mixer, volumes);
            }
        }
    });
}

fn output(sink: &SinkInfo) -> Output {
    let name = sink.name.as_deref().unwrap_or_default().to_owned();
    let title = sink.description.as_deref().filter(|title| !title.is_empty());
    Output {
        index: sink.index,
        title: title.unwrap_or(&name).to_owned(),
        level: Level::new(&sink.volume, sink.mute),
        name,
    }
}

/// `None` for what is not a program playing: links between devices, and short event sounds.
fn stream(input: &SinkInputInfo) -> Option<Stream> {
    let text = |key: &str| input.proplist.get_str(key).filter(|text| !text.is_empty());
    input.client?;
    if !input.has_volume
        || !input.volume_writable
        || text(properties::MEDIA_ROLE).as_deref() == Some("event")
    {
        return None;
    }
    let title = text(properties::MEDIA_NAME);
    let name = text(properties::APPLICATION_NAME);
    let binary = text(properties::APPLICATION_PROCESS_BINARY);
    let app = name.clone().or_else(|| binary.clone()).or_else(|| title.clone());
    let app = app.unwrap_or_else(|| "Unknown".into());
    let ids =
        [text(properties::APPLICATION_ID), text(properties::APPLICATION_ICON_NAME), binary, name];
    Some(Stream {
        index: input.index,
        title: title.filter(|title| *title != app),
        app,
        ids: ids.into_iter().flatten().collect(),
        level: Level::new(&input.volume, input.mute),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_follows_volume() {
        let icon = |volume, muted| Level { volume, muted }.icon();
        assert_eq!(icon(0.5, true), "audio-volume-muted-symbolic");
        assert_eq!(icon(0.0, false), "audio-volume-muted-symbolic");
        assert_eq!(icon(0.2, false), "audio-volume-low-symbolic");
        assert_eq!(icon(0.5, false), "audio-volume-medium-symbolic");
        assert_eq!(icon(1.00001, false), "audio-volume-high-symbolic");
        assert_eq!(icon(1.53, false), "audio-volume-overamplified-symbolic");
    }

    #[test]
    fn only_the_last_volume_of_a_target_is_sent() {
        let (sender, queue) = async_channel::unbounded();
        let (one, two) = (Target::Output(1), Target::Stream(1));
        for command in [
            Command::SetVolume(one, 0.1),
            Command::SetMuted(one, false),
            Command::SetVolume(two, 0.5),
            Command::SetVolume(one, 0.2),
        ] {
            sender.try_send(command).unwrap();
        }
        let expected = [
            Command::SetMuted(one, false),
            Command::SetVolume(two, 0.5),
            Command::SetVolume(one, 0.2),
        ];
        assert_eq!(pending(&queue), expected);
        assert_eq!(pending(&queue), []);
    }

    #[test]
    fn balance_survives_silence() {
        let target = Target::Output(1);
        let mut balanced = ChannelVolumes::default();
        balanced.set(2, Volume::NORMAL);
        balanced.get_mut()[1] = Volume(Volume::NORMAL.0 / 2);
        let mut silent = ChannelVolumes::default();
        silent.set(2, Volume::MUTED);

        let mut known = HashMap::new();
        remember(&mut known, HashMap::from([(target, balanced)]));
        remember(&mut known, HashMap::from([(target, silent)]));
        assert_eq!(known[&target].get()[1].0, Volume::NORMAL.0 / 2);
        remember(&mut known, HashMap::new());
        assert!(known.is_empty());
    }
}
