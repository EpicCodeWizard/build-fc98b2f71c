//! The way to the background process, for one call at a time. Ctrl+C ends that call and closes the connection: the other
//! side then lets go of every key and finger at once, also in the middle of a stroke, and nobody holds the phone any more.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use pipe::client::Patience;
use pipe::{Answer, Connection, Event, Hello, connect_or_start};
use proto::approve::{Place, Question, Settled};
use proto::wire::{Asks, Call};
use proto::{Code, Error};
use windows::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};
use windows::core::BOOL;

/// The program goes on after Ctrl+C.
static STAYS: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
static PRESSED: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn pressed(what: u32) -> BOOL {
    // a closed window ends the process, and with it the connection
    if !matches!(what, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        return false.into();
    }
    if !RUNNING.load(SeqCst) {
        if STAYS.load(SeqCst) {
            // a line may be on its way to run
            PRESSED.fetch_add(1, SeqCst);
        }
        return STAYS.load(SeqCst).into();
    }
    // the second one ends the program, whatever hangs
    (PRESSED.fetch_add(1, SeqCst) == 0).into()
}

/// Ctrl+C ends what runs, from now on. `stays`: and only that.
pub fn listen(stays: bool) {
    STAYS.store(stays, SeqCst);
    // SAFETY: a function that lives as long as the program.
    unsafe {
        // whoever started us may ignore Ctrl+C, and Windows hands that on: no handler would ever be called
        let _ = SetConsoleCtrlHandler(None, false);
        let _ = SetConsoleCtrlHandler(Some(pressed), true);
    }
}

/// Before a line is typed: what was pressed until now was for the one before.
pub fn fresh() {
    PRESSED.store(0, SeqCst);
}

/// What `run` tells and asks meanwhile.
pub trait Screen {
    fn progress(&mut self, note: &str);
    /// Nothing new, a few times in a second.
    fn waiting(&mut self);
    /// None: nobody was there to answer.
    fn ask(&mut self, q: &Question, stopped: &dyn Fn() -> bool) -> Option<bool>;
    fn settled(&mut self, how: Settled, by: Option<Place>);
}

type Start = Box<dyn Fn() -> proto::Result<()> + Send + Sync>;

pub struct Link {
    pub pipe: String,
    pub build: u64,
    pub client: String,
    pub start: Start,
    conn: Option<Arc<Connection>>,
}

pub fn stopped() -> Error {
    Error::new(Code::Cancelled, "The iPhone is let go of. Part of this step may have been done")
}

/// While this is there, Ctrl+C is for what runs: all of a line, also between two of its commands.
pub struct Busy(());

impl Busy {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Busy {
        if !STAYS.load(SeqCst) {
            fresh();
        }
        RUNNING.store(true, SeqCst);
        crate::console::hear_ctrl_c();
        // one from before that is still a key
        if crate::console::ctrl_c_waits() {
            PRESSED.fetch_add(1, SeqCst);
        }
        Busy(())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        RUNNING.store(false, SeqCst);
    }
}

impl Link {
    pub fn new(pipe: String, build: u64, client: &str, start: impl Fn() -> proto::Result<()> + Send + Sync + 'static) -> Link {
        Link { pipe, build, client: client.into(), start: Box::new(start), conn: None }
    }

    fn connect(&mut self) -> proto::Result<Arc<Connection>> {
        if let Some(c) = self.conn.as_ref().filter(|c| c.is_open()) {
            return Ok(c.clone());
        }
        self.conn = None;
        let hello = Hello { client: self.client.clone(), build: self.build };
        let c = Arc::new(connect_or_start(&self.pipe, &hello, Patience::default(), &*self.start)?);
        self.conn = Some(c.clone());
        Ok(c)
    }

    pub fn hang_up(&mut self) {
        self.conn = None;
    }

    /// Asks for something in the background, over the connection that is there. None: there is none.
    pub fn quietly(&self, call: Call) -> Option<Receiver<proto::Result<Answer>>> {
        let c = self.conn.as_ref().filter(|c| c.is_open())?;
        let (tx, rx) = channel();
        let sink = Box::new(move |e| {
            if let Event::Done(r) = e {
                let _ = tx.send(r);
            }
        });
        c.start(call, sink).ok().map(|_| rx)
    }

    /// Makes sure that there is a connection, starting the background process if it has to.
    pub fn open(&mut self) -> proto::Result<()> {
        self.connect().map(drop)
    }

    pub fn run(&mut self, call: Call, asks: Asks, screen: &mut dyn Screen) -> proto::Result<Answer> {
        let again = mcp::tools::is_read(&call);
        if PRESSED.load(SeqCst) > 0 {
            self.conn = None;
            return Err(Error::new(Code::Cancelled, "Nothing of this step was sent"));
        }
        for last in [false, true] {
            let c = self.connect()?;
            let (tx, rx) = channel();
            let sent = c.start_asking(call.clone(), asks, Box::new(move |e| drop(tx.send(e))));
            let Ok(id) = sent else {
                self.conn = None;
                continue;
            };
            loop {
                if PRESSED.load(SeqCst) > 0 {
                    c.cancel(id);
                    // closes when the last of the two is gone
                    self.conn = None;
                    return Err(stopped());
                }
                match rx.recv_timeout(Duration::from_millis(20)) {
                    Ok(Event::Progress { note, .. }) => screen.progress(&note),
                    Ok(Event::Ask(q)) => match screen.ask(&q, &|| PRESSED.load(SeqCst) > 0) {
                        Some(yes) => {
                            // whoever asks and answers over one connection is this program's own user
                            let _ = c.answer(q.id, yes, Place::Client);
                        }
                        None if PRESSED.load(SeqCst) == 0 => c.not_shown(q.id),
                        None => {}
                    },
                    Ok(Event::Settled { how, by, .. }) => screen.settled(how, by),
                    // it is leaving, and refused before anything ran
                    Ok(Event::Done(Err(e))) if e.code == Code::ObserverUnavailable && !last => {
                        c.wait_exit(Patience::default().retire);
                        self.conn = None;
                        break;
                    }
                    Ok(Event::Done(r)) => return r,
                    Ok(Event::Lost) | Err(RecvTimeoutError::Disconnected) => {
                        self.conn = None;
                        if again && !last {
                            break;
                        }
                        return Err(Error::new(Code::ObserverUnavailable, "The background process ended in the middle, so part of this may have been done. Look at the iPhone before you go on"));
                    }
                    Err(RecvTimeoutError::Timeout) => screen.waiting(),
                }
            }
        }
        Err(Error::new(Code::ObserverUnavailable, "The background process keeps closing the connection"))
    }
}

/// As if Ctrl+C had been pressed. For tests, where the keys belong to whoever runs them.
#[doc(hidden)]
pub fn press_ctrl_c() {
    PRESSED.fetch_add(1, SeqCst);
}
