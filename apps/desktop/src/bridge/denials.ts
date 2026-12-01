export interface GuardianDeniedAction {
  review_id: string;
  target_item_id: string;
  turn_id: string;
  received_at_ms: number;
  risk_level: string;
  user_authorization: string;
  rationale: string;
  action_kind: string;
  action_summary: string;
}
