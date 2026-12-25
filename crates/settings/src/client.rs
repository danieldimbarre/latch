//! Talks to the daemon on a thread of its own, so that the window never waits.

use std::{
    fs::{File, OpenOptions},
    io,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    time::Duration,
};

use eframe::egui::Context;
use latch_core::ipc::{self, PROTOCOL, Request, Response, State, Status};

pub enum Event {
    State(Box<State>),
    Status(Status),
    /// A request without an answer worth showing has succeeded.
    Done,
    Failed(String),
    /// The daemon does not run, or has just quit. With `other`, one of another
    /// version of Latch runs.
    Offline {
        other: bool,
    },
}

pub struct Client {
    requests: Sender<Request>,
    events: Receiver<Event>,
}

impl Client {
    pub fn new(ctx: Context) -> Self {
        let (requests, inbox) = channel();
        let (outbox, events) = channel();
        std::thread::spawn(move || {
            let emit = |event| {
                let open = outbox.send(event).is_ok();
                ctx.request_repaint();
                open
            };
            run(&inbox, &emit)
        });
        Self { requests, events }
    }

    pub fn send(&self, request: Request) {
        let _ = self.requests.send(request);
    }

    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

fn run(inbox: &Receiver<Request>, emit: &dyn Fn(Event) -> bool) {
    let mut told = None;
    loop {
        let mut pipe = match connect() {
            Ok(pipe) => pipe,
            Err(e) => {
                let other = e.kind() == io::ErrorKind::Unsupported;
                if told != Some(other) && !emit(Event::Offline { other }) {
                    return;
                }
                told = Some(other);
                // Requests for a daemon that is gone are dropped.
                match inbox.recv_timeout(Duration::from_secs(1)) {
                    Err(RecvTimeoutError::Disconnected) => return,
                    _ => continue,
                }
            }
        };
        told = None;
        let mut next = Some(Request::GetState);
        loop {
            let request = match next.take() {
                Some(request) => request,
                None => match inbox.recv() {
                    Ok(request) => request,
                    Err(_) => return,
                },
            };
            let event = match ask(&mut pipe, &request) {
                Ok(Response::State(state)) => Event::State(state),
                Ok(Response::Status(status)) => Event::Status(status),
                Ok(Response::Error(e)) => Event::Failed(e),
                Ok(_) => {
                    // The daemon may have corrected some of the values.
                    if matches!(request, Request::SetConfig(_)) {
                        next = Some(Request::GetState);
                    }
                    Event::Done
                }
                Err(_) => break,
            };
            if !emit(event) {
                return;
            }
        }
    }
}

fn connect() -> io::Result<File> {
    let mut pipe = OpenOptions::new().read(true).write(true).open(ipc::pipe_name())?;
    match ask(&mut pipe, &Request::Hello { protocol: PROTOCOL })? {
        Response::Hello { protocol: PROTOCOL } => Ok(pipe),
        _ => Err(io::ErrorKind::Unsupported.into()),
    }
}

fn ask(pipe: &mut File, request: &Request) -> io::Result<Response> {
    ipc::send(pipe, request)?;
    ipc::receive(pipe)
}
