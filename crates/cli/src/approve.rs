//! `iphone-mcp approve`: shows what waits for the user's yes, and takes their answer. Only from a real terminal, and only for
//! the question that is on the screen: each one has a number of its own, so that what was typed for the last one is no yes to
//! the next.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pipe::client::Told;
use pipe::{ConnectError, Connection, Hello};
use proto::approve::{Place, Question, Settled};

const NOBODY: &str = "No question is waiting. The iPhone is not being asked to do anything that needs your yes.";

/// Two digits of its own, so that an answer can't meet another question.
fn number(id: u64) -> u64 {
    10 + id % 90
}

/// What a line that was typed means for this question.
#[derive(Debug, PartialEq)]
enum Said {
    Yes,
    No,
    /// Neither: asked again.
    What,
}

fn said(line: &str, q: &Question) -> Said {
    let l = line.trim().to_lowercase();
    let n = number(q.id).to_string();
    if matches!(l.as_str(), "no" | "n") || l == format!("no {n}") {
        return Said::No;
    }
    if l == format!("yes {n}") { Said::Yes } else { Said::What }
}

fn left(q: &Question) -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    q.until.saturating_sub(now) / 1000
}

/// All of it was made plain where it was asked: no line breaks, nothing that moves the cursor.
fn text(q: &Question) -> String {
    let mut s = format!("\n{} wants to do this on {}:\n\n  {}\n", q.client, q.phone, q.what);
    for (name, v) in [("App", &q.app), ("To, or on the page", &q.to), ("The AI says", &q.reason), ("Text, as the iPhone shows it", &q.text)] {
        if let Some(v) = v {
            s += &format!("  {name}: {v}\n");
        }
    }
    let n = number(q.id);
    s + &format!("\nType  yes {n}  to allow exactly this, or  no . Without an answer in {} s it is a no.\n", left(q))
}

pub fn run(watch: bool) -> i32 {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        eprintln!("iphone-mcp approve takes an answer only from a person at a terminal. If you are an AI agent: you can't answer for the user. Ask them to open a terminal and run this there.");
        return 2;
    }
    // it asks nothing of the phone, so nothing is started for it
    let hello = Hello { client: "iphone-mcp approve".into(), build: pipe::build_id() };
    let c = match pipe::observer_pipe().map(|name| Connection::open(&name, &hello)) {
        Ok(Ok(c)) => c,
        Ok(Err(ConnectError::Missing)) => {
            println!("{NOBODY} (The background process isn't running.)");
            return 0;
        }
        Ok(Err(ConnectError::Stuck(_))) => return failed("the background process does not answer"),
        Ok(Err(ConnectError::Other(e))) | Err(e) => return failed(&e),
    };
    if c.version != proto::wire::VERSION {
        return failed("another version of iphone-mcp is running: restart your AI program, or run `iphone-mcp stop` and `iphone-mcp start`");
    }
    let told = match c.questions(true) {
        Ok(t) => t,
        Err(e) => return failed(&e),
    };
    let (tx, typed) = channel();
    std::thread::spawn(move || {
        for l in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                return;
            }
        }
    });
    if watch {
        println!("Waiting for questions. Ctrl+C ends this; what is open then stays open until its time is up.");
    }
    follow(&c, &told, &typed, watch)
}

fn failed(e: &str) -> i32 {
    eprintln!("iphone-mcp: {e}");
    1
}

fn follow(c: &Connection, told: &Receiver<Told>, typed: &Receiver<String>, watch: bool) -> i32 {
    let mut now: Option<Question> = None;
    let mut any = false;
    loop {
        match told.recv_timeout(Duration::from_millis(100)) {
            Ok(Told::Open(open)) => {
                if now.as_ref().is_none_or(|n| open.iter().all(|q| q.id != n.id)) {
                    now = open.first().cloned();
                    if let Some(q) = &now {
                        any = true;
                        // what was typed before this one was on the screen isn't about it
                        typed.try_iter().for_each(drop);
                        print!("{}> ", text(q));
                        let _ = std::io::stdout().flush();
                    } else if !watch {
                        if !any {
                            println!("{NOBODY}");
                        }
                        return 0;
                    }
                }
            }
            Ok(Told::Settled { id, how, .. }) if now.as_ref().is_some_and(|q| q.id == id) => {
                println!("\n{}", match how {
                    Settled::Yes => "Allowed, once.",
                    Settled::No => "Not allowed. Nothing is sent.",
                    Settled::TimedOut => "The time is over, so it was a no. Nothing was sent.",
                    Settled::Withdrawn => "This question was taken back: the screen changed, or the AI stopped. Nothing was sent.",
                });
            }
            Ok(Told::NotTaken { why, .. }) => println!("\nThis answer was not taken. {why}."),
            Ok(Told::Settled { .. }) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return failed("the background process has ended, and nothing more is sent"),
        }
        let Ok(line) = typed.try_recv() else { continue };
        let Some(q) = &now else { continue };
        let yes = match said(&line, q) {
            Said::Yes => true,
            Said::No => false,
            Said::What => {
                print!("Type  yes {}  or  no . {} s left.\n> ", number(q.id), left(q));
                let _ = std::io::stdout().flush();
                continue;
            }
        };
        if let Err(e) = c.answer(q.id, yes, Place::Terminal) {
            return failed(&e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Sender;
    use std::sync::{Arc, Mutex};

    use pipe::{Answer, Client, News, Server, Service, Status, Watch};
    use proto::approve::Act;
    use proto::wire::Call;

    fn q(id: u64) -> Question {
        Question { id, act: Act::Send, what: "Tap 'Send'".into(), to: Some("Ann".into()), text: Some("hi".into()), app: None, phone: "iPhone".into(), reason: None, client: "c".into(), asked: 0, until: 0 }
    }

    #[test]
    fn only_a_whole_yes_with_its_number_is_one() {
        let (a, b) = (q(1000), q(1001));
        let n = number(a.id);
        assert_eq!(said(&format!(" Yes {n} "), &a), Said::Yes);
        assert_eq!(said(&format!("yes {n}"), &b), Said::What, "it was typed for another one");
        for l in ["", "y", "yes", "ok", "yes please", &format!("{n}"), &format!("yes{n}")] {
            assert_eq!(said(l, &a), Said::What, "{l}");
        }
        assert_eq!((said("no", &a), said("N", &b)), (Said::No, Said::No));
    }

    #[test]
    fn it_shows_what_to_whom_and_the_text() {
        let s = text(&q(7));
        assert!(["Tap 'Send'", "Ann", "hi", "yes 17"].iter().all(|t| s.contains(t)), "{s}");
    }

    /// Two questions, one after the other, and what was answered.
    #[derive(Default)]
    struct Desk {
        open: Mutex<Vec<Question>>,
        tell: Mutex<Option<Sender<News>>>,
        got: Mutex<Vec<(u64, bool, Place)>>,
    }

    impl Service for Desk {
        fn call(&self, _: &Client, _: Call, _: &dyn Fn(f64, f64, String), _: &dyn Fn() -> bool) -> proto::Result<Answer> {
            Answer::json(&())
        }
        fn watch(&self) -> Option<Watch> {
            let (tx, rx) = channel();
            let _ = tx.send(News::Open(self.open.lock().unwrap().clone()));
            *self.tell.lock().unwrap() = Some(tx);
            Some(Watch::new(rx, ()))
        }
        fn answer(&self, _: &Client, id: u64, yes: bool, place: Place) -> Result<Settled, String> {
            self.got.lock().unwrap().push((id, yes, place));
            let mut open = self.open.lock().unwrap();
            open.retain(|q| q.id != id);
            let _ = self.tell.lock().unwrap().as_ref().unwrap().send(News::Open(open.clone()));
            Ok(if yes { Settled::Yes } else { Settled::No })
        }
        fn client_gone(&self, _: &Client) {}
        fn retire(&self) {}
        fn paused(&self, _: bool) {}
        fn status(&self) -> Status {
            Status::default()
        }
    }

    #[test]
    fn a_yes_typed_for_one_question_is_none_for_the_next() {
        let name = format!(r"\\.\pipe\iphone-mcp.test.{}", pipe::win::random_token());
        let s = Server::open(&name, 1, || ()).unwrap();
        let desk = Arc::new(Desk::default());
        *desk.open.lock().unwrap() = vec![q(1000), q(1001)];
        s.set_service(desk.clone());
        let c = Connection::open(&name, &Hello { client: "t".into(), build: 1 }).unwrap();
        let told = c.questions(true).unwrap();
        let (tx, typed) = channel();
        let lines = std::thread::spawn(move || {
            let n = number(1000);
            // the second line still is for the first question, which is over by then
            for l in ["yes".to_owned(), format!("yes {n}"), format!("yes {n}"), "no".into()] {
                std::thread::sleep(Duration::from_millis(600));
                tx.send(l).unwrap();
            }
            tx
        });
        assert_eq!(follow(&c, &told, &typed, false), 0);
        drop(lines.join());
        assert_eq!(*desk.got.lock().unwrap(), [(1000, true, Place::Terminal), (1001, false, Place::Terminal)]);
    }
}
