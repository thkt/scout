use super::{Reply, take_ready_reply};
use serde_json::Value;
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
    ForeignAck(usize, bool),
    CommandReply(bool),
    WrongId(bool),
    WrongSession(bool),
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
}

impl State {
    fn awaiting_acks(&self) -> HashSet<u64> {
        INTERCEPTS
            .into_iter()
            .zip(self.requests)
            .filter_map(|(id, request)| (request == Request::AwaitingAck).then_some(id))
            .collect()
    }

    fn actions(&self) -> Vec<Action> {
        let mut actions = Vec::new();
        for ok in [false, true] {
            if !self.saw_success_reply {
                actions.push(Action::CommandReply(ok));
            }
            actions.extend([Action::WrongId(ok), Action::WrongSession(ok)]);
        }
        for (slot, request) in self.requests.iter().enumerate() {
            match request {
                Request::Idle => actions.push(Action::Pause(slot)),
                Request::Checking => actions.push(Action::CheckFinished(slot)),
                Request::AwaitingAck => actions.extend([
                    Action::Ack(slot, true),
                    Action::Ack(slot, false),
                    Action::ForeignAck(slot, false),
                    Action::ForeignAck(slot, true),
                ]),
                Request::Done => {}
            }
        }
        actions
    }

    fn step(&self, action: Action) -> Self {
        let mut next = self.clone();
        let mut pending = self.awaiting_acks();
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
            Action::ForeignAck(i, ok) => Some((INTERCEPTS[i], Some("other"), ok)),
            Action::CommandReply(ok) => {
                next.saw_success_reply = ok;
                Some((COMMAND, SESSION, ok))
            }
            Action::WrongId(ok) => Some((99, SESSION, ok)),
            Action::WrongSession(ok) => Some((COMMAND, Some("other"), ok)),
        };

        if let Some((id, session, ok)) = wire {
            let answers_the_command = id == COMMAND && session == SESSION;
            let reply = Reply {
                id,
                session_id: session.map(str::to_owned),
                result: ok.then_some(Value::from(answers_the_command)),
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
        let receive_keeps_polling_after_its_own_command =
            matches!(action, Action::CheckFinished(_));
        if !receive_keeps_polling_after_its_own_command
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
        assert_eq!(next.outcome, expected, "{self:?} + {action:?}");
        assert_eq!(pending, next.awaiting_acks(), "{self:?} + {action:?}");
        if expected == Outcome::Waiting {
            assert_eq!(
                next.saved,
                next.saw_success_reply.then_some(Value::Bool(true)),
                "{self:?} + {action:?}"
            );
        }
        next
    }
}

#[test]
fn command_reply_event_orderings() {
    let mut work = vec![State {
        requests: [Request::Idle; 2],
        saw_success_reply: false,
        saved: None,
        outcome: Outcome::Waiting,
    }];
    let mut seen = HashSet::new();
    while let Some(state) = work.pop() {
        if seen.insert(state.clone()) && state.outcome == Outcome::Waiting {
            work.extend(state.actions().into_iter().map(|action| state.step(action)));
        }
    }

    assert!(seen.iter().any(|s| s.saved.is_some()
        && s.requests.contains(&Request::Checking)
        && s.requests.contains(&Request::AwaitingAck)
        && s.outcome == Outcome::Waiting));
    assert!(
        seen.iter()
            .any(|s| s.saw_success_reply && s.outcome == Outcome::Failed)
    );
    assert!(
        seen.iter()
            .any(|s| s.requests == [Request::Done; 2] && matches!(s.outcome, Outcome::Returned(_)))
    );
    assert_eq!(seen.len(), 55, "reachable command-wait states");
}
