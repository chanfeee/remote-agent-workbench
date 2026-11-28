use remote_codex_client::application::SessionEvent;
use std::{collections::VecDeque, time::Duration};
use tokio::time::Instant;

const MAX_ENTRIES: usize = 256;
pub(super) const MAX_BYTES: usize = 1024 * 1024;
const MAX_CONTROL_ENTRIES: usize = 256;
const MAX_CONTROL_BYTES: usize = 512 * 1024;
const BATCH_ENTRIES: usize = 32;
const BATCH_BYTES: usize = 64 * 1024;
const FLUSH: Duration = Duration::from_millis(8);

#[derive(Default)]
pub(super) struct Replay {
    entries: VecDeque<Entry>,
    bytes: usize,
    assistant_turn: Option<String>,
    pub(super) through: u64,
    pub(super) closed: Option<u64>,
    controls: VecDeque<Control>,
    control_bytes: usize,
}

struct Control {
    seq: u64,
    event: SessionEvent,
    bytes: usize,
}

struct Entry {
    seq: u64,
    event: SessionEvent,
    bytes: usize,
    at: Instant,
    immediate: bool,
}

pub(super) enum Next {
    Batch {
        first: u64,
        last: u64,
        entries: Vec<SessionEvent>,
    },
    Wait(Instant),
    Checkpoint,
    Idle,
}

impl Replay {
    pub(super) fn push(&mut self, event: SessionEvent, now: Instant) -> serde_json::Result<()> {
        let bytes = serde_json::to_vec(&event)?.len() + 1;
        let seq = self.through + 1;
        self.through = seq;
        let assistant_turn = match &event {
            SessionEvent::Message {
                turn_id,
                complete: false,
                text,
                ..
            }
            | SessionEvent::PlanMessage {
                turn_id,
                complete: false,
                text,
                ..
            } if !text.is_empty() => Some(turn_id),
            _ => None,
        };
        let first = assistant_turn.is_some_and(|turn| self.assistant_turn.as_ref() != Some(turn));
        if first {
            self.assistant_turn = assistant_turn.cloned();
        }
        let immediate = first || !delta(&event);
        if matches!(event, SessionEvent::Closed { .. }) {
            self.closed = Some(seq);
        }
        if matches!(
            event,
            SessionEvent::ApprovalRequested { .. }
                | SessionEvent::InteractionRequested { .. }
                | SessionEvent::InteractionRequired { .. }
                | SessionEvent::InteractionResolved { .. }
                | SessionEvent::TurnCompleted { .. }
                | SessionEvent::SessionUpdated { .. }
                | SessionEvent::Closed { .. }
        ) {
            self.push_control(seq, &event, bytes)?;
        }
        self.entries.push_back(Entry {
            seq,
            event,
            bytes,
            at: now,
            immediate,
        });
        self.bytes += bytes;
        while (self.entries.len() > MAX_ENTRIES || self.bytes > MAX_BYTES)
            && let Some(entry) = self.entries.pop_front()
        {
            self.bytes -= entry.bytes;
        }
        Ok(())
    }

    fn push_control(
        &mut self,
        seq: u64,
        event: &SessionEvent,
        bytes: usize,
    ) -> serde_json::Result<()> {
        match event {
            SessionEvent::SessionUpdated { .. } => self.remove_controls(|queued| {
                matches!(queued, SessionEvent::SessionUpdated { .. })
            }),
            SessionEvent::InteractionResolved { request_id } => self.remove_controls(|queued| {
                matches!(queued, SessionEvent::ApprovalRequested { request_id: old, .. }
                    | SessionEvent::InteractionRequested { request_id: old, .. } if old == request_id)
            }),
            SessionEvent::Closed { .. } => self.remove_controls(is_closed),
            _ => {}
        }
        let (event, bytes) = if bytes < MAX_CONTROL_BYTES {
            (event.clone(), bytes)
        } else if is_closed(event) {
            // Always replay the terminal state, even if its reason cannot fit.
            let closed = SessionEvent::Closed { reason: None };
            let bytes = serde_json::to_vec(&closed)?.len() + 1;
            (closed, bytes)
        } else {
            return Ok(());
        };
        self.controls.push_back(Control { seq, event, bytes });
        self.control_bytes += bytes;
        // Per-entry sizes include a comma. One extra byte accounts for the JSON array.
        while self.controls.len() > MAX_CONTROL_ENTRIES || self.control_bytes >= MAX_CONTROL_BYTES {
            if let Some(index) = self
                .controls
                .iter()
                .position(|control| !is_closed(&control.event))
                && let Some(control) = self.controls.remove(index)
            {
                self.control_bytes -= control.bytes;
            } else {
                break;
            }
        }
        Ok(())
    }

    fn remove_controls(&mut self, mut remove: impl FnMut(&SessionEvent) -> bool) {
        self.controls.retain(|control| {
            if remove(&control.event) {
                self.control_bytes -= control.bytes;
                return false;
            }
            true
        });
    }

    pub(super) fn lose_events(&mut self) {
        self.entries.clear();
        self.bytes = 0;
        self.through += 1;
    }

    pub(super) fn controls(&self) -> Vec<SessionEvent> {
        self.controls
            .iter()
            .map(|control| control.event.clone())
            .collect()
    }

    pub(super) fn acknowledge(&mut self, through: u64) {
        while self
            .controls
            .front()
            .is_some_and(|control| control.seq <= through)
            && let Some(control) = self.controls.pop_front()
        {
            self.control_bytes -= control.bytes;
        }
    }

    pub(super) fn next(&self, after: u64, now: Instant) -> Next {
        if after == self.through {
            return Next::Idle;
        }
        let first = after + 1;
        let Some(front) = self.entries.front() else {
            return Next::Checkpoint;
        };
        let Some(offset) = first.checked_sub(front.seq) else {
            return Next::Checkpoint;
        };
        let mut input = self.entries.iter().skip(offset as usize).peekable();
        let Some(head) = input.peek() else {
            return Next::Checkpoint;
        };
        let deadline = head.at + FLUSH;
        let mut count = 0;
        let mut bytes = 0;
        let mut immediate = false;
        let mut last = after;
        for entry in input.clone() {
            if count != 0 && bytes + entry.bytes > BATCH_BYTES {
                immediate = true;
                break;
            }
            count += 1;
            bytes += entry.bytes;
            last = entry.seq;
            if entry.immediate || count == BATCH_ENTRIES || bytes >= BATCH_BYTES {
                immediate = true;
                break;
            }
        }
        if !immediate && now < deadline {
            return Next::Wait(deadline);
        }
        let mut entries = Vec::new();
        for entry in input.take(count) {
            if let Some(text) = entries
                .last_mut()
                .and_then(|last| matching_text(last, &entry.event))
            {
                text.push_str(delta_text(&entry.event));
            } else {
                entries.push(entry.event.clone());
            }
        }
        Next::Batch {
            first,
            last,
            entries,
        }
    }
}

fn is_closed(event: &SessionEvent) -> bool {
    matches!(event, SessionEvent::Closed { .. })
}

fn delta(event: &SessionEvent) -> bool {
    matches!(
        event,
        SessionEvent::Message { complete: false, questions, .. } if questions.is_empty()
    ) || matches!(
        event,
        SessionEvent::PlanMessage {
            complete: false,
            ..
        } | SessionEvent::ToolOutput { .. }
    )
}

fn delta_text(event: &SessionEvent) -> &str {
    match event {
        SessionEvent::Message { text, .. }
        | SessionEvent::PlanMessage { text, .. }
        | SessionEvent::ToolOutput { text, .. } => text,
        _ => unreachable!(),
    }
}

fn matching_text<'a>(last: &'a mut SessionEvent, next: &SessionEvent) -> Option<&'a mut String> {
    if !delta(last) || !delta(next) {
        return None;
    }
    match (last, next) {
        (
            SessionEvent::Message {
                item_id,
                turn_id,
                phase,
                delivery,
                text,
                ..
            },
            SessionEvent::Message {
                item_id: id,
                turn_id: turn,
                phase: p,
                delivery: d,
                ..
            },
        ) if item_id == id && turn_id == turn && phase == p && delivery == d => Some(text),
        (
            SessionEvent::PlanMessage {
                item_id,
                turn_id,
                text,
                ..
            },
            SessionEvent::PlanMessage {
                item_id: id,
                turn_id: turn,
                ..
            },
        )
        | (
            SessionEvent::ToolOutput {
                item_id,
                turn_id,
                text,
            },
            SessionEvent::ToolOutput {
                item_id: id,
                turn_id: turn,
                ..
            },
        ) if item_id == id && turn_id == turn => Some(text),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(text: &str, complete: bool) -> SessionEvent {
        SessionEvent::Message {
            item_id: "item".into(),
            turn_id: "turn".into(),
            phase: None,
            text: text.into(),
            complete,
            delivery: None,
            questions: vec![],
        }
    }

    #[test]
    fn first_text_and_barriers_flush_immediately_and_deltas_coalesce()
    -> Result<(), Box<dyn std::error::Error>> {
        let now = Instant::now();
        let mut replay = Replay::default();
        replay.push(message("a", false), now)?;
        assert!(matches!(
            replay.next(0, now),
            Next::Batch {
                first: 1,
                last: 1,
                ..
            }
        ));
        replay.push(message("b", false), now)?;
        replay.push(message("c", false), now)?;
        assert!(matches!(replay.next(1, now), Next::Wait(until) if until == now + FLUSH));
        let Next::Batch {
            entries,
            first: 2,
            last: 3,
        } = replay.next(1, now + FLUSH)
        else {
            return Err("expected timed flush".into());
        };
        assert!(matches!(&entries[..], [SessionEvent::Message { text, .. }] if text == "bc"));
        replay.push(message("abc", true), now)?;
        let Next::Batch {
            entries,
            first: 2,
            last: 4,
        } = replay.next(1, now)
        else {
            return Err("expected immediate barrier".into());
        };
        assert!(
            matches!(&entries[..], [SessionEvent::Message { text, complete: false, .. },
            SessionEvent::Message { complete: true, .. }] if text == "bc")
        );
        Ok(())
    }

    #[test]
    fn overflowing_replay_preserves_unacknowledged_controls() -> serde_json::Result<()> {
        let now = Instant::now();
        let mut replay = Replay::default();
        replay.push(
            SessionEvent::InteractionResolved {
                request_id: "approval".into(),
            },
            now,
        )?;
        for _ in 0..MAX_ENTRIES {
            replay.push(message("chunk", false), now)?;
        }
        assert!(matches!(replay.next(0, now), Next::Checkpoint));
        assert!(matches!(replay.next(1, now), Next::Batch { first: 2, .. }));
        assert_eq!(replay.controls().len(), 1);
        replay.acknowledge(1);
        assert!(replay.controls().is_empty());
        Ok(())
    }

    #[test]
    fn session_updates_coalesce_to_the_latest() -> serde_json::Result<()> {
        use remote_codex_client::application::Session;
        let now = Instant::now();
        let mut replay = Replay::default();
        for title in ["before", "after"] {
            replay.push(
                SessionEvent::SessionUpdated {
                    session: Session {
                        id: "session".into(),
                        title: title.into(),
                        cwd: "/workspace".into(),
                        created_at: 0,
                        updated_at: 1,
                        archived: false,
                        state: "idle".into(),
                    },
                },
                now,
            )?;
        }
        replay.acknowledge(1);
        assert!(
            matches!(replay.controls().as_slice(), [SessionEvent::SessionUpdated { session }] if session.title == "after")
        );
        assert_eq!(
            replay.control_bytes + 1,
            serde_json::to_vec(&replay.controls())?.len()
        );
        replay.acknowledge(2);
        assert_eq!(replay.control_bytes, 0);
        Ok(())
    }

    #[test]
    fn resolution_removes_only_matching_pending_prompts() -> serde_json::Result<()> {
        use remote_codex_client::application::Interaction;
        let now = Instant::now();
        let mut replay = Replay::default();
        for request_id in ["same", "other"] {
            replay.push(
                SessionEvent::ApprovalRequested {
                    request_id: request_id.into(),
                    description: "Review".into(),
                    thread_id: None,
                    subagent: false,
                },
                now,
            )?;
        }
        replay.push(
            SessionEvent::InteractionRequested {
                request_id: "same".into(),
                interaction: Interaction::Questions { fields: vec![] },
                thread_id: None,
                subagent: false,
            },
            now,
        )?;
        replay.push(
            SessionEvent::InteractionResolved {
                request_id: "same".into(),
            },
            now,
        )?;
        assert!(
            matches!(replay.controls().as_slice(), [SessionEvent::ApprovalRequested { request_id: other, .. }, SessionEvent::InteractionResolved { request_id }] if other == "other" && request_id == "same")
        );
        assert_eq!(
            replay.control_bytes + 1,
            serde_json::to_vec(&replay.controls())?.len()
        );
        Ok(())
    }

    #[test]
    fn controls_evict_oldest_entries_to_fit_both_budgets_and_keep_close() -> serde_json::Result<()>
    {
        let now = Instant::now();
        let mut replay = Replay::default();
        replay.push(
            SessionEvent::Closed {
                reason: Some("x".repeat(MAX_CONTROL_BYTES)),
            },
            now,
        )?;
        for index in 0..MAX_CONTROL_ENTRIES {
            replay.push(
                SessionEvent::InteractionResolved {
                    request_id: index.to_string(),
                },
                now,
            )?;
        }
        assert_eq!(replay.controls.len(), MAX_CONTROL_ENTRIES);
        assert!(matches!(
            replay.controls[0].event,
            SessionEvent::Closed { .. }
        ));
        assert!(
            matches!(&replay.controls[1].event, SessionEvent::InteractionResolved { request_id } if request_id == "1")
        );

        for index in 0..3 {
            replay.push(
                SessionEvent::ApprovalRequested {
                    request_id: index.to_string(),
                    description: "x".repeat(MAX_CONTROL_BYTES / 3),
                    thread_id: None,
                    subagent: false,
                },
                now,
            )?;
        }
        let controls = replay.controls();
        assert!(matches!(
            controls.first(),
            Some(SessionEvent::Closed { .. })
        ));
        assert!(
            matches!(controls.last(), Some(SessionEvent::ApprovalRequested { request_id, .. }) if request_id == "2")
        );
        assert_eq!(
            controls
                .iter()
                .filter(|event| matches!(event, SessionEvent::ApprovalRequested { .. }))
                .count(),
            2
        );
        let bytes = serde_json::to_vec(&controls)?.len();
        assert_eq!(replay.control_bytes + 1, bytes);
        assert!(bytes <= MAX_CONTROL_BYTES);
        replay.acknowledge(replay.through);
        assert_eq!(replay.control_bytes, 0);
        assert!(replay.controls().is_empty());
        Ok(())
    }
}
