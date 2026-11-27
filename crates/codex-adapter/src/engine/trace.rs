use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    fmt,
    hash::{BuildHasher, RandomState},
    io::{self, Write},
    sync::OnceLock,
    time::Instant,
};

const TRACE_WINDOW: usize = 64;

pub fn start() -> Option<Instant> {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    ENABLED
        .get_or_init(|| std::env::var_os("REMOTE_CODEX_TRACE_TTFT").is_some_and(|v| v == "1"))
        .then(Instant::now)
}

// IDs from the frontend and native protocol are arbitrary strings. Keep raw IDs
// out of diagnostics while providing stable correlation within this process.
pub fn fingerprint(id: &str) -> u64 {
    static KEYS: OnceLock<RandomState> = OnceLock::new();
    KEYS.get_or_init(RandomState::new).hash_one(id)
}

pub fn log(fields: fmt::Arguments<'_>) {
    let _ = writeln!(io::stderr().lock(), "remote-codex ttft {fields}");
}

pub struct Turn {
    started: Instant,
    generation: u64,
    client: Option<u64>,
    thread: u64,
}

impl Turn {
    pub fn new(started: Instant, generation: u64, client: Option<&str>, thread: &str) -> Self {
        let turn = Self {
            started,
            generation,
            client: client.map(fingerprint),
            thread: fingerprint(thread),
        };
        turn.record("client_ingress", Instant::now(), None, None, None);
        turn
    }

    fn record(
        &self,
        stage: &'static str,
        at: Instant,
        request: Option<u64>,
        turn: Option<u64>,
        item: Option<u64>,
    ) {
        let elapsed = at.duration_since(self.started).as_micros();
        log(format_args!(
            "stage={stage} generation_id={} client_id={:?} thread_id={} engine_request_id={request:?} turn_id={turn:?} item_id={item:?} elapsed_us={elapsed}",
            self.generation, self.client, self.thread,
        ));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TurnKey {
    pub thread: u64,
    pub turn: u64,
}

impl TurnKey {
    pub fn from_event(event: &Value, turn_id: &str) -> Option<Self> {
        Some(Self {
            thread: fingerprint(crate::events::thread_id(event)?),
            turn: fingerprint(turn_id),
        })
    }
}

pub struct Delta {
    pub key: TurnKey,
    pub item: u64,
}

impl Delta {
    pub fn from_event(event: &Value) -> Option<Self> {
        if event["method"] != "item/agentMessage/delta" {
            return None;
        }
        let params = &event["params"];
        if params["delta"].as_str()?.is_empty() {
            return None;
        }
        Some(Self {
            key: TurnKey::from_event(event, params["turnId"].as_str()?)?,
            item: fingerprint(params["itemId"].as_str()?),
        })
    }
}

#[derive(Default)]
pub(super) struct DriverTrace {
    pending: HashMap<u64, (Turn, Instant)>,
    active: VecDeque<(u64, TurnKey, Turn)>,
    early: VecDeque<(Delta, Instant)>,
}

impl DriverTrace {
    pub(super) fn retain_pending(&mut self, mut keep: impl FnMut(&u64) -> bool) {
        self.pending.retain(|id, _| keep(id));
    }

    pub(super) fn written(&mut self, request: u64, turn: Turn) {
        let at = Instant::now();
        turn.record("turn_start_write", at, Some(request), None, None);
        self.pending.insert(request, (turn, at));
    }

    pub(super) fn response(&mut self, request: u64, result: Option<&Value>) {
        let Some((turn, written)) = self.pending.remove(&request) else {
            return;
        };
        let key = result
            .and_then(|value| value["turn"]["id"].as_str())
            .filter(|id| !id.is_empty())
            .map(|id| TurnKey {
                thread: turn.thread,
                turn: fingerprint(id),
            });
        turn.record(
            "turn_start_response_decode",
            Instant::now(),
            Some(request),
            key.map(|key| key.turn),
            None,
        );
        if let Some(key) = key {
            // Native notifications can be decoded before the turn/start reply.
            // Match only after the reply supplies the authoritative turn ID.
            let early = self
                .early
                .iter()
                .position(|(delta, at)| delta.key == key && *at >= written);
            if let Some((delta, at)) = early.and_then(|index| self.early.remove(index)) {
                first_delta(&turn, request, &delta, at);
            } else {
                if self.active.len() == TRACE_WINDOW {
                    self.active.pop_front();
                }
                self.active.push_back((request, key, turn));
            }
        }
        if self.pending.is_empty() {
            self.early.clear();
        }
    }

    pub(super) fn notification(&mut self, event: &Value) {
        if self.pending.is_empty() && self.active.is_empty() {
            return;
        }
        if event["method"] == "turn/completed"
            && let Some(id) = event["params"]["turn"]["id"].as_str()
            && let Some(key) = TurnKey::from_event(event, id)
        {
            self.active.retain(|(_, active, _)| *active != key);
        }
        let Some(delta) = Delta::from_event(event) else {
            return;
        };
        let at = Instant::now();
        if let Some(index) = self.active.iter().position(|(_, key, _)| *key == delta.key)
            && let Some((request, _, turn)) = self.active.remove(index)
        {
            first_delta(&turn, request, &delta, at);
        } else if self
            .pending
            .values()
            .any(|(turn, _)| turn.thread == delta.key.thread)
            && !self.early.iter().any(|(early, _)| early.key == delta.key)
        {
            if self.early.len() == TRACE_WINDOW {
                self.early.pop_front();
            }
            self.early.push_back((delta, at));
        }
    }
}

fn first_delta(turn: &Turn, request: u64, delta: &Delta, at: Instant) {
    turn.record(
        "first_assistant_delta_decode",
        at,
        Some(request),
        Some(delta.key.turn),
        Some(delta.item),
    );
}
