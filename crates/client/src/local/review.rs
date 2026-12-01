use remote_codex_adapter::events;
use serde_json::{Value, json};

/// Tracks the native review turn while the app-server reports its wrapper turn.
/// The tracker is owned by one event pump and reset whenever its generation changes.
#[derive(Default)]
pub(super) struct ReviewTurn {
    id: Option<String>,
}

impl ReviewTurn {
    pub(super) fn project(&mut self, event: &mut Value, bound_thread: &str) {
        if events::thread_id(event) != Some(bound_thread) {
            return;
        }

        match event["method"].as_str() {
            Some("item/started")
                if event.pointer("/params/item/type").and_then(Value::as_str)
                    == Some("enteredReviewMode") =>
            {
                self.id = event
                    .pointer("/params/turnId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned);
            }
            Some("turn/started") => {
                let Some(review_turn) = self.id.as_deref() else {
                    return;
                };
                if event
                    .pointer("/params/turn/rootTurnId")
                    .and_then(Value::as_str)
                    == Some(review_turn)
                {
                    event["params"]["turn"]["id"] = json!(review_turn);
                }
            }
            Some("turn/completed")
                if event.pointer("/params/turn/id").and_then(Value::as_str)
                    == self.id.as_deref() =>
            {
                self.id = None;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ReviewTurn;
    use serde_json::json;

    #[test]
    fn projects_only_the_wrapper_turn_rooted_in_the_entered_review() {
        let mut review = ReviewTurn::default();
        let mut entered = json!({
            "method":"item/started",
            "params":{
                "threadId":"bound-thread",
                "turnId":"review-turn",
                "item":{"id":"review-item","type":"enteredReviewMode"}
            }
        });
        review.project(&mut entered, "bound-thread");

        let native = json!({
            "method":"turn/started",
            "params":{
                "threadId":"bound-thread",
                "turn":{"id":"wrapper-turn","rootTurnId":"review-turn","status":"inProgress"}
            }
        });
        let mut projected = native.clone();
        review.project(&mut projected, "bound-thread");
        assert_eq!(native["params"]["turn"]["id"], "wrapper-turn");
        assert_eq!(projected["params"]["turn"]["id"], "review-turn");

        let mut unrelated = json!({
            "method":"turn/started",
            "params":{
                "threadId":"bound-thread",
                "turn":{"id":"other-turn","rootTurnId":"other-root","status":"inProgress"}
            }
        });
        review.project(&mut unrelated, "bound-thread");
        assert_eq!(unrelated["params"]["turn"]["id"], "other-turn");
    }

    #[test]
    fn ignores_other_threads_and_clears_the_review_anchor_on_completion() {
        let mut review = ReviewTurn::default();
        let mut other_thread = json!({
            "method":"item/started",
            "params":{
                "threadId":"child-thread",
                "turnId":"review-turn",
                "item":{"id":"review-item","type":"enteredReviewMode"}
            }
        });
        review.project(&mut other_thread, "bound-thread");

        let mut normal = json!({
            "method":"turn/started",
            "params":{
                "threadId":"bound-thread",
                "turn":{"id":"wrapper-turn","rootTurnId":"review-turn","status":"inProgress"}
            }
        });
        review.project(&mut normal, "bound-thread");
        assert_eq!(normal["params"]["turn"]["id"], "wrapper-turn");

        let mut entered = json!({
            "method":"item/started",
            "params":{
                "threadId":"bound-thread",
                "turnId":"review-turn",
                "item":{"id":"review-item","type":"enteredReviewMode"}
            }
        });
        review.project(&mut entered, "bound-thread");
        let mut completed = json!({
            "method":"turn/completed",
            "params":{
                "threadId":"bound-thread",
                "turn":{"id":"review-turn","rootTurnId":"review-turn","status":"completed"}
            }
        });
        review.project(&mut completed, "bound-thread");

        let mut after = json!({
            "method":"turn/started",
            "params":{
                "threadId":"bound-thread",
                "turn":{"id":"later-turn","rootTurnId":"review-turn","status":"inProgress"}
            }
        });
        review.project(&mut after, "bound-thread");
        assert_eq!(after["params"]["turn"]["id"], "later-turn");
    }

    #[test]
    fn normalized_review_lifecycle_clears_the_session_active_turn() {
        let mut review = ReviewTurn::default();
        let mut intent = super::super::intent::Intent::default();
        let mut entered = json!({
            "method":"item/started",
            "params":{
                "threadId":"bound-thread",
                "turnId":"review-turn",
                "item":{"id":"review-item","type":"enteredReviewMode"}
            }
        });
        review.project(&mut entered, "bound-thread");

        let mut started = json!({
            "method":"turn/started",
            "params":{
                "threadId":"bound-thread",
                "turn":{"id":"wrapper-turn","rootTurnId":"review-turn","status":"inProgress"}
            }
        });
        review.project(&mut started, "bound-thread");
        let public = remote_codex_adapter::events::session_event(&started, "bound-thread");
        if let Some(event) = public {
            intent.observe(&event);
        }
        assert_eq!(intent.active.as_deref(), Some("review-turn"));

        let mut completed = json!({
            "method":"turn/completed",
            "params":{
                "threadId":"bound-thread",
                "turn":{"id":"review-turn","rootTurnId":"review-turn","status":"completed"}
            }
        });
        review.project(&mut completed, "bound-thread");
        if let Some(event) = remote_codex_adapter::events::session_event(&completed, "bound-thread")
        {
            intent.observe(&event);
        }
        assert!(intent.active.is_none());
        assert_eq!(
            intent.current_turn.as_ref().map(|turn| turn.id.as_str()),
            Some("review-turn")
        );
        assert_eq!(
            intent
                .current_turn
                .as_ref()
                .map(|turn| turn.status.as_str()),
            Some("completed")
        );
    }
}
