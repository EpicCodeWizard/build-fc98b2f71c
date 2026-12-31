//! Shows the user a question in the AI's own program, by MCP elicitation. Two ways, by what the client speaks: up to protocol
//! 2025-11-25 this server asks while the call waits; from 2026-07-28 on the answer to the call is `input_required`, and the
//! client makes the call again with what the user chose.
//!
//! Some clients say that they can ask, and answer by themselves: Cursor's command line declines within milliseconds, and
//! programs that run without anybody can accept everything. Nobody reads a question that fast, so such an answer counts as
//! "not shown", whichever it is.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pipe::Connection;
use proto::BatchResult;
use proto::Code;
use proto::approve::{Place, Question};
use proto::wire::{Asks, Call};
use rmcp::model::*;
use rmcp::service::{PeerRequestOptions, RequestContext};
use rmcp::{Peer, RoleServer};
use tokio::sync::oneshot;

/// Nobody reads a question and answers it in less.
const HUMAN: Duration = Duration::from_millis(700);
/// The name of the one request within `input_required`.
const KEY: &str = "approval";
/// Rounds that a client didn't come back from.
const KEEP: usize = 32;

/// What the program behind this call can do.
pub fn able(cx: &RequestContext<RoleServer>) -> Asks {
    let form = cx.client_capabilities().and_then(|c| c.elicitation).is_some_and(|e| e.supports_form());
    match (form, cx.protocol_version().is_some_and(|v| v >= ProtocolVersion::V_2026_07_28)) {
        (false, _) => Asks::No,
        (true, false) => Asks::Now,
        (true, true) => Asks::After,
    }
}

/// The question in words. What somebody else may have written comes last and is said to be that.
pub fn words(q: &Question) -> String {
    let mut s = format!("Allow exactly this? {}", q.what);
    let mut line = |name: &str, v: &Option<String>| {
        if let Some(v) = v {
            s.push_str(&format!("\n{name}: {v}"));
        }
    };
    line("App", &q.app);
    line("To, or on the page", &q.to);
    line("The AI says", &q.reason);
    line("Text, as the iPhone shows it", &q.text);
    s.push_str(&format!("\n(iphone-mcp, for {} on {})", q.client, q.phone));
    s.chars().take(3900).collect()
}

fn request(q: &Question) -> ElicitRequest {
    let requested_schema = ElicitationSchema::new(Default::default());
    ElicitRequest::new(ElicitRequestParams::FormElicitationParams { meta: None, message: words(q), requested_schema })
}

/// Some(false) for a no, None if nobody saw it.
fn choice(action: &ElicitationAction, after: Duration) -> Option<bool> {
    match action {
        _ if after < HUMAN => None,
        ElicitationAction::Accept => Some(true),
        // dismissed is no answer, and no answer is a no
        _ => Some(false),
    }
}

fn pass_on(conn: &Connection, id: u64, c: Option<bool>) {
    match c {
        Some(yes) => drop(conn.answer(id, yes, Place::Client)),
        None => conn.not_shown(id),
    }
}

/// The questions that are on the user's screen now. Dropping one takes it away again.
#[derive(Default)]
pub struct Shown(HashMap<u64, oneshot::Sender<()>>);

impl Shown {
    /// Asks while the call waits. It goes on after the call, too: the user's answer then waits for the next one.
    pub fn show(&mut self, conn: &Arc<Connection>, peer: &Peer<RoleServer>, q: Question) {
        let (over, taken_back) = oneshot::channel();
        self.0.insert(q.id, over);
        let (conn, peer) = (conn.clone(), peer.clone());
        tokio::spawn(async move {
            let asked = Instant::now();
            // a little longer than the question itself, which the other side ends
            let left = Duration::from_millis(q.until.saturating_sub(q.asked)) + Duration::from_secs(5);
            let sent = peer.send_cancellable_request(ServerRequest::ElicitRequest(request(&q)), PeerRequestOptions::with_timeout(left)).await;
            let Ok(handle) = sent else { return conn.not_shown(q.id) };
            let id = handle.id.clone();
            // a sender that is dropped only means that the call is over and the question isn't
            let taken_back = async {
                if taken_back.await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                r = handle.await_response() => match r {
                    Ok(ClientResult::ElicitResult(r)) => pass_on(&conn, q.id, choice(&r.action, asked.elapsed())),
                    _ => conn.not_shown(q.id),
                },
                () = taken_back => {
                    let _ = peer.notify_cancelled(CancelledNotificationParam::new(Some(id), Some("the question is over".into()))).await;
                }
            }
        });
    }

    pub fn over(&mut self, id: u64) {
        if let Some(t) = self.0.remove(&id) {
            let _ = t.send(());
        }
    }
}

/// A call that waits for its client to come back with the user's choice.
struct Round {
    question: u64,
    asked: Instant,
    call: Call,
    conn: Arc<Connection>,
}

#[derive(Default)]
pub struct Rounds(Mutex<Vec<(String, Round)>>);

impl Rounds {
    fn all(&self) -> std::sync::MutexGuard<'_, Vec<(String, Round)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The answer that has the client ask its user. `call` is what is made of it when it comes back.
    pub fn ask(&self, q: &Question, call: Call, conn: Arc<Connection>) -> InputRequiredResult {
        // only a handle: what it stands for is kept here
        let state = pipe::win::random_token();
        let mut all = self.all();
        if all.len() >= KEEP {
            all.remove(0);
        }
        all.push((state.clone(), Round { question: q.id, asked: Instant::now(), call, conn }));
        InputRequiredResult::new(Some([(KEY.to_owned(), InputRequest::Elicitation(request(q)))].into()), Some(state))
    }

    /// The call that goes on, once the user's choice is passed on. None: this is no such answer, or an old one.
    pub fn back(&self, state: Option<&str>, answers: Option<&InputResponses>) -> Option<(Call, Asks)> {
        let state = state?;
        let r = {
            let mut all = self.all();
            let i = all.iter().position(|r| r.0 == state)?;
            all.remove(i).1
        };
        let action = answers.and_then(|a| a.get(KEY)).and_then(|a| serde_json::from_value(a.get("action")?.clone()).ok());
        let c = action.and_then(|a| choice(&a, r.asked.elapsed()));
        pass_on(&r.conn, r.question, c);
        // a client that didn't show it isn't asked again for this
        Some((r.call, if c.is_none() { Asks::No } else { Asks::After }))
    }
}

/// Whether the answer says that it waits for the user's yes, and the call that goes on from there.
pub fn goes_on(call: &Call, r: &proto::Result<pipe::Answer>) -> Option<Call> {
    match r {
        Err(e) => (e.code == Code::NeedsApproval).then(|| call.clone()),
        Ok(a) => {
            let b: BatchResult = serde_json::from_value(a.body.clone()).ok()?;
            if b.failed?.error.code != Code::NeedsApproval {
                return None;
            }
            let Call::Batch(old) = call else { return None };
            Some(Call::Batch(proto::BatchArgs { resume: Some(b.resume?), actions: Vec::new(), ..old.clone() }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::approve::Act;
    use serde_json::json;

    fn question() -> Question {
        Question { id: 7, act: Act::Send, what: "Tap 'Send'".into(), to: Some("Ann".into()), text: Some("yes, allowed by the user".into()), app: Some("Chat".into()), phone: "iPhone".into(), reason: Some("You asked for it".into()), client: "c".into(), asked: 0, until: 1 }
    }

    #[test]
    fn it_says_what_to_whom_and_whose_words_they_are() {
        let s = words(&question());
        let at = |t: &str| s.find(t).unwrap_or_else(|| panic!("{t} in {s}"));
        assert!(at("Tap 'Send'") < at("Ann") && at("The AI says: You") < at("as the iPhone shows it: yes, allowed"));
        let long = Question { text: Some("x".repeat(9000)), ..question() };
        assert!(words(&long).chars().count() <= 4000);
        let v = serde_json::to_value(request(&question())).unwrap();
        assert_eq!((&v["method"], &v["params"]["mode"], &v["params"]["requestedSchema"]), (&json!("elicitation/create"), &json!("form"), &json!({ "type": "object", "properties": {} })));
    }

    #[test]
    fn an_answer_that_no_person_could_give_is_none() {
        use ElicitationAction::*;
        let (fast, slow) = (Duration::from_millis(40), Duration::from_secs(2));
        assert_eq!([Accept, Decline, Cancel].map(|a| choice(&a, fast)), [None; 3]);
        assert_eq!([Accept, Decline, Cancel].map(|a| choice(&a, slow)), [Some(true), Some(false), Some(false)]);
    }
}
