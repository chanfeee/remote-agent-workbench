use super::interaction::AuthenticationKind;

pub(crate) const MAX_KEYBOARD_INTERACTIVE_ROUNDS: usize = 8;

pub(crate) struct ChallengePrompt {
    pub text: String,
    pub echo: bool,
}

pub(crate) enum PromptDecision {
    RespondEmpty,
    Prompt(AuthenticationKind),
    Stop,
}

#[derive(Default)]
pub(crate) struct AttemptState {
    saved_password_rejected: bool,
}

impl AttemptState {
    pub(crate) fn record_saved_password_failure(&mut self, partial_success: bool) {
        self.saved_password_rejected = !partial_success;
    }

    pub(crate) fn failure_code(&self) -> &'static str {
        if self.saved_password_rejected {
            "SSH_SAVED_PASSWORD_REJECTED"
        } else {
            "SSH_AUTH_REQUIRED"
        }
    }
}

pub(crate) fn challenge_kind(prompts: &[ChallengePrompt]) -> AuthenticationKind {
    if let [prompt] = prompts
        && !prompt.echo
        && is_password_prompt(&prompt.text)
    {
        AuthenticationKind::Password
    } else {
        AuthenticationKind::Challenge
    }
}

pub(crate) fn prompt_decision(
    batch: bool,
    has_handler: bool,
    prompts: &[ChallengePrompt],
    round: usize,
) -> PromptDecision {
    if round >= MAX_KEYBOARD_INTERACTIVE_ROUNDS {
        PromptDecision::Stop
    } else if prompts.is_empty() {
        PromptDecision::RespondEmpty
    } else if batch || !has_handler {
        PromptDecision::Stop
    } else {
        PromptDecision::Prompt(challenge_kind(prompts))
    }
}

fn is_password_prompt(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.contains("password")
        && ![
            "otp",
            "one-time",
            "one time",
            "verification",
            "verify",
            "passcode",
            "token",
            "2fa",
            "mfa",
        ]
        .iter()
        .any(|marker| text.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_password_otp_and_multi_prompt_rounds() {
        assert!(matches!(
            challenge_kind(&[ChallengePrompt {
                text: "Password:".into(),
                echo: false,
            }]),
            AuthenticationKind::Password
        ));
        for prompts in [
            vec![ChallengePrompt {
                text: "Verification code:".into(),
                echo: false,
            }],
            vec![ChallengePrompt {
                text: "Password:".into(),
                echo: true,
            }],
            vec![
                ChallengePrompt {
                    text: "Password:".into(),
                    echo: false,
                },
                ChallengePrompt {
                    text: "Security code:".into(),
                    echo: false,
                },
            ],
        ] {
            assert!(matches!(
                challenge_kind(&prompts),
                AuthenticationKind::Challenge
            ));
        }
    }

    #[test]
    fn saved_password_rejection_is_reported_only_after_a_rejected_attempt() {
        assert_eq!(AttemptState::default().failure_code(), "SSH_AUTH_REQUIRED");
        let mut rejected = AttemptState::default();
        rejected.record_saved_password_failure(false);
        assert_eq!(rejected.failure_code(), "SSH_SAVED_PASSWORD_REJECTED");
        let mut accepted_as_first_factor = AttemptState::default();
        accepted_as_first_factor.record_saved_password_failure(true);
        assert_eq!(accepted_as_first_factor.failure_code(), "SSH_AUTH_REQUIRED");
    }

    #[test]
    fn keyboard_interactive_decisions_allow_information_rounds_but_never_prompt_in_batch() {
        assert!(matches!(
            prompt_decision(false, false, &[], 0),
            PromptDecision::RespondEmpty
        ));
        let password = [ChallengePrompt {
            text: "Password:".into(),
            echo: false,
        }];
        assert!(matches!(
            prompt_decision(false, true, &password, 0),
            PromptDecision::Prompt(AuthenticationKind::Password)
        ));
        assert!(matches!(
            prompt_decision(true, true, &password, 0),
            PromptDecision::Stop
        ));
        assert!(matches!(
            prompt_decision(false, false, &password, 0),
            PromptDecision::Stop
        ));
        assert!(matches!(
            prompt_decision(false, true, &password, MAX_KEYBOARD_INTERACTIVE_ROUNDS),
            PromptDecision::Stop
        ));
    }
}
