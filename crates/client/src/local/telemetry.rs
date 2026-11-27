pub(super) use remote_codex_adapter::engine::trace::start;
use remote_codex_adapter::engine::trace::{Delta, TurnKey, fingerprint, log};
use serde_json::Value;
use std::{collections::VecDeque, time::Instant};

pub(super) fn summary_span(
    stage: &'static str,
    generation: u64,
    thread: &str,
    started: Option<Instant>,
) {
    if let Some(started) = started {
        log(format_args!(
            "stage={stage} generation_id={generation} thread_id={} elapsed_us={}",
            fingerprint(thread),
            started.elapsed().as_micros(),
        ));
    }
}

pub(super) fn lag(generation: u64, thread: &str, skipped: u64) {
    if start().is_some() {
        log(format_args!(
            "stage=native_lag generation_id={generation} thread_id={} skipped={skipped}",
            fingerprint(thread),
        ));
    }
}

#[derive(Default)]
pub(super) struct EventIngress {
    seen: VecDeque<TurnKey>,
}

impl EventIngress {
    pub(super) fn observe(
        &mut self,
        generation: u64,
        thread: &str,
        event: &Value,
        started: Option<Instant>,
    ) {
        let Some(started) = started else { return };
        let Some(delta) = Delta::from_event(event) else {
            return;
        };
        if delta.key.thread != fingerprint(thread) || self.seen.contains(&delta.key) {
            return;
        }
        if self.seen.len() == 64 {
            self.seen.pop_front();
        }
        self.seen.push_back(delta.key);
        log(format_args!(
            "stage=first_assistant_delta_ingress generation_id={generation} thread_id={} turn_id={} item_id={} receive_wait_us={}",
            delta.key.thread,
            delta.key.turn,
            delta.item,
            started.elapsed().as_micros(),
        ));
    }
}
