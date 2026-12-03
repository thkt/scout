use super::{Reply, take_ready_reply};
use serde_json::Value;
use stateright::{Checker, Model, Property};
use std::collections::HashSet;

const COMMAND: u64 = 1;
const INTERCEPTS: [u64; 2] = [2, 3];
const SESSION: Option<&str> = Some("page");

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Request {
    Idle,
    Checking,
    AwaitingAck,
    Done,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    Pause(usize),
    CheckFinished(usize),
    Ack(usize, bool),
    ForeignAck(usize),
    CommandReply(bool),
    WrongId,
    WrongSession,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Outcome {
    Waiting,
    Returned(Value),
    Failed,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct State {
    requests: [Request; 2],
    saw_success_reply: bool,
    saved: Option<Value>,
    outcome: Outcome,
    agrees: bool,
}

struct CommandWait;

impl Model for CommandWait {
    type State = State;
    type Action = Action;

    fn init_states(&self) -> Vec<State> {
        vec![State {
            requests: [Request::Idle; 2],
            saw_success_reply: false,
            saved: None,
            outcome: Outcome::Waiting,
            agrees: true,
        }]
    }

    fn actions(&self, state: &State, actions: &mut Vec<Action>) {
        if state.outcome != Outcome::Waiting {
            return;
        }
        if !state.saw_success_reply {
            actions.extend([Action::CommandReply(true), Action::CommandReply(false)]);
        }
        actions.extend([Action::WrongId, Action::WrongSession]);
        for (slot, request) in state.requests.iter().enumerate() {
            match request {
                Request::Idle => actions.push(Action::Pause(slot)),
                Request::Checking => actions.push(Action::CheckFinished(slot)),
                Request::AwaitingAck => actions.extend([
                    Action::Ack(slot, true),
                    Action::Ack(slot, false),
                    Action::ForeignAck(slot),
                ]),
                Request::Done => {}
            }
        }
    }

    fn next_state(&self, state: &State, action: Action) -> Option<State> {
        let mut next = state.clone();
        let mut pending: HashSet<_> = INTERCEPTS
            .into_iter()
            .zip(state.requests)
            .filter_map(|(id, request)| (request == Request::AwaitingAck).then_some(id))
            .collect();
        // Requests describe the peer's event history, independently of how Rust handles the reply.
        let wire = match action {
            Action::Pause(i) => {
                next.requests[i] = Request::Checking;
                None
            }
            Action::CheckFinished(i) => {
                next.requests[i] = Request::AwaitingAck;
                pending.insert(INTERCEPTS[i]);
                None
            }
            Action::Ack(i, ok) => {
                next.requests[i] = Request::Done;
                Some((INTERCEPTS[i], SESSION, ok))
            }
            Action::ForeignAck(i) => Some((INTERCEPTS[i], Some("other"), false)),
            Action::CommandReply(ok) => {
                next.saw_success_reply = ok;
                Some((COMMAND, SESSION, ok))
            }
            Action::WrongId => Some((99, SESSION, true)),
            Action::WrongSession => Some((COMMAND, Some("other"), true)),
        };

        if let Some((id, session, ok)) = wire {
            // Distinguish a foreign payload from the expected command's payload.
            let result = Value::from(id == COMMAND && session == SESSION);
            let reply = Reply {
                id,
                session_id: session.map(str::to_owned),
                result: ok.then_some(result),
                error: (!ok).then_some(Value::Null),
            };
            if reply
                .process_interception(SESSION, &mut pending)
                .and_then(|()| {
                    reply.save_for_command(COMMAND, SESSION, "Page.enable", &mut next.saved)
                })
                .is_err()
            {
                next.outcome = Outcome::Failed;
            }
        }
        let checks = next
            .requests
            .iter()
            .filter(|&&r| r == Request::Checking)
            .count();
        // A finished check sends an interception command inside receive(), which
        // keeps polling until a socket message returns control to command().
        if !matches!(action, Action::CheckFinished(_))
            && next.outcome == Outcome::Waiting
            && let Some(value) = take_ready_reply(&mut next.saved, checks, pending.len())
        {
            next.outcome = Outcome::Returned(value);
        }

        let expected = if matches!(action, Action::CommandReply(false) | Action::Ack(_, false)) {
            Outcome::Failed
        } else if next.saw_success_reply
            && next
                .requests
                .iter()
                .all(|r| matches!(r, Request::Idle | Request::Done))
        {
            Outcome::Returned(Value::Bool(true))
        } else {
            Outcome::Waiting
        };
        next.agrees = next.outcome == expected
            && INTERCEPTS
                .iter()
                .zip(next.requests)
                .all(|(id, r)| pending.contains(id) == (r == Request::AwaitingAck))
            && (expected != Outcome::Waiting
                || next.saved == next.saw_success_reply.then_some(Value::Bool(true)));
        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always(
                "reply and outstanding work agree with peer events",
                |_, s: &State| s.agrees,
            ),
            Property::sometimes(
                "interception fails after a saved command reply",
                |_, s: &State| s.saw_success_reply && s.outcome == Outcome::Failed,
            ),
            Property::sometimes(
                "both interceptions acknowledged before return",
                |_, s: &State| {
                    s.requests == [Request::Done; 2] && matches!(s.outcome, Outcome::Returned(_))
                },
            ),
        ]
    }
}

#[test]
fn command_reply_event_orderings() {
    let checker = CommandWait.checker().threads(1).spawn_bfs().join();
    checker.assert_properties();
    eprintln!(
        "{} reachable command-wait states",
        checker.unique_state_count()
    );
}
