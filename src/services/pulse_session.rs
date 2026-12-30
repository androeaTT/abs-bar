//! A blocking connection to PulseAudio or PipeWire's stand-in, for use from a worker thread.

use std::cell::{Cell, RefCell};
use std::os::fd::RawFd;
use std::rc::Rc;

use libpulse_binding as pulse;
use pulse::context::{Context, FlagSet, State};
use pulse::error::PAErr;
use pulse::mainloop::api::Mainloop as _;
use pulse::mainloop::events::io::{FlagSet as IoEvents, IoEvent};
use pulse::mainloop::standard::Mainloop;
use pulse::time::MicroSeconds;

/// `PAErr` has a `to_string` of its own, which returns an `Option`.
pub fn message(error: PAErr) -> String {
    format!("{error}")
}

pub struct Session {
    // Declared first, so that it is dropped before the loop it runs on.
    pub context: Context,
    /// Also dropped before the loop.
    events: Vec<IoEvent<<Mainloop as pulse::mainloop::api::Mainloop>::MI>>,
    mainloop: Mainloop,
}

impl Session {
    pub fn connect(name: &str) -> Result<Self, String> {
        let mainloop = Mainloop::new().ok_or("no main loop")?;
        let mut context = Context::new(&mainloop, name).ok_or("no context")?;
        context.connect(None, FlagSet::NOAUTOSPAWN, None).map_err(message)?;
        let mut session = Self { context, events: vec![], mainloop };
        while session.context.get_state() != State::Ready {
            session.wait(None)?;
        }
        Ok(session)
    }

    /// Handles what the server sent, waiting for it no longer than `timeout`.
    pub fn wait(&mut self, timeout: Option<MicroSeconds>) -> Result<(), String> {
        self.mainloop
            .prepare(timeout)
            .and_then(|()| self.mainloop.poll())
            .and_then(|_| self.mainloop.dispatch())
            .map_err(message)?;
        match self.context.get_state() {
            State::Failed | State::Terminated => Err("disconnected from the audio server".into()),
            _ => Ok(()),
        }
    }

    /// Makes [`Session::wait`] return, after calling `f`, when there is something to read in `fd`,
    /// which has to stay open for as long as the session lives.
    pub fn on_readable(&mut self, fd: RawFd, mut f: impl FnMut() + 'static) -> Result<(), String> {
        let event = self.mainloop.new_io_event(fd, IoEvents::INPUT, Box::new(move |_, _, _| f()));
        self.events.push(event.ok_or("cannot watch a file")?);
        Ok(())
    }

    pub fn default_sink(&mut self) -> Result<String, String> {
        let (done, name) = (Rc::new(Cell::new(false)), Rc::new(RefCell::new(None)));
        self.context.introspect().get_server_info({
            let (done, name) = (done.clone(), name.clone());
            move |info| {
                *name.borrow_mut() = info.default_sink_name.as_ref().map(|name| name.to_string());
                done.set(true);
            }
        });
        while !done.get() {
            self.wait(None)?;
        }
        name.take().ok_or("no default output".into())
    }
}
