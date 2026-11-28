use super::{Handle, config::Config, failure};
use crate::{
    Result,
    connection::SshEndpoint,
    ssh::{
        ConnectOptions,
        authentication_flow::{self, AttemptState, ChallengePrompt},
        credentials::Credentials,
        interaction::{AuthenticationHandler, AuthenticationKind, AuthenticationPrompt},
    },
};
use russh::keys::{PrivateKeyWithHashAlg, load_secret_key};
use std::sync::Arc;
use zeroize::Zeroizing;

pub(super) async fn prompt(
    handler: Option<&AuthenticationHandler>,
    target: &str,
    kind: AuthenticationKind,
    message: String,
) -> Result<Zeroizing<String>> {
    if let Some(handler) = handler
        && let Some(value) = handler(AuthenticationPrompt {
            target: target.into(),
            kind,
            message,
        })
        .await?
    {
        return Ok(value);
    }
    Err(remote_codex_protocol::Fault::new(
        "SSH_AUTH_REQUIRED",
        "SSH authentication is required. Connect interactively to continue.",
    )
    .into())
}

pub(super) async fn authenticate(
    handle: &mut Handle,
    config: &Config,
    options: &ConnectOptions,
    endpoint: &SshEndpoint,
) -> Result<()> {
    let target = &config.target;
    let mut state = AttemptState::default();
    let password_only = options
        .credentials
        .as_ref()
        .is_some_and(Credentials::is_pending);
    let saved = match options
        .credentials
        .as_ref()
        .filter(|_| !options.verify_identity_only)
    {
        Some(credentials) => credentials
            .resolve(options, endpoint)
            .await?
            .map(|(_, value)| value),
        None => None,
    };
    if let Some(password) = &saved {
        match handle
            .authenticate_password(&target.user, password.as_str())
            .await
            .map_err(failure)?
        {
            russh::client::AuthResult::Success => return Ok(()),
            russh::client::AuthResult::Failure {
                partial_success, ..
            } => state.record_saved_password_failure(partial_success),
        }
    }
    if password_only {
        return Err(authentication_failure(&state));
    }
    let mut key_partial_success = false;
    for path in &config.identities {
        if !path.is_file() {
            continue;
        }
        remote_codex_platform::fs::check_private(path)?;
        let key = match load_secret_key(path, None) {
            Ok(key) => key,
            Err(russh::keys::Error::KeyIsEncrypted)
            | Err(russh::keys::Error::SshKey(russh::keys::ssh_key::Error::Encrypted)) => {
                if options.batch {
                    continue;
                }
                let passphrase = match prompt(
                    options.interaction.as_ref(),
                    &target.hostname,
                    AuthenticationKind::Passphrase,
                    format!("Passphrase for {}", path.display()),
                )
                .await
                {
                    Ok(passphrase) => passphrase,
                    Err(error) => return Err(map_prompt_error(error, &state)),
                };
                load_secret_key(path, Some(&passphrase)).map_err(invalid_key)?
            }
            Err(error) => return Err(invalid_key(error)),
        };
        if !matches!(
            key.algorithm(),
            russh::keys::ssh_key::Algorithm::Ed25519 | russh::keys::ssh_key::Algorithm::Rsa { .. }
        ) {
            return Err(crate::ClientError::Unsupported(
                "Windows SSH supports RSA and Ed25519 private keys",
            ));
        }
        let hash = handle
            .best_supported_rsa_hash()
            .await
            .map_err(failure)?
            .flatten();
        match handle
            .authenticate_publickey(
                &target.user,
                PrivateKeyWithHashAlg::new(Arc::new(key), hash),
            )
            .await
            .map_err(failure)?
        {
            russh::client::AuthResult::Success => return Ok(()),
            russh::client::AuthResult::Failure {
                partial_success: true,
                ..
            } if options.verify_identity_only => {
                key_partial_success = true;
                break;
            }
            russh::client::AuthResult::Failure { .. } => {}
        }
    }

    if options.verify_identity_only && !key_partial_success {
        return Err(authentication_failure(&state));
    }
    if keyboard_interactive(handle, target, options)
        .await
        .map_err(|error| map_prompt_error(error, &state))?
    {
        return Ok(());
    }

    if !options.verify_identity_only && !options.batch {
        for _ in 0..3 {
            let password = match prompt(
                options.interaction.as_ref(),
                &target.hostname,
                AuthenticationKind::Password,
                target.password_prompt(),
            )
            .await
            {
                Ok(password) => password,
                Err(error) => return Err(map_prompt_error(error, &state)),
            };
            match handle
                .authenticate_password(&target.user, password.as_str())
                .await
                .map_err(failure)?
            {
                russh::client::AuthResult::Success => return Ok(()),
                russh::client::AuthResult::Failure {
                    partial_success: true,
                    ..
                } => {
                    if keyboard_interactive(handle, target, options)
                        .await
                        .map_err(|error| map_prompt_error(error, &state))?
                    {
                        return Ok(());
                    }
                }
                russh::client::AuthResult::Failure { .. } => {}
            }
        }
    }
    Err(authentication_failure(&state))
}

async fn keyboard_interactive(
    handle: &mut Handle,
    target: &crate::ssh::target::Target,
    options: &ConnectOptions,
) -> Result<bool> {
    let mut response = handle
        .authenticate_keyboard_interactive_start(&target.user, None)
        .await
        .map_err(failure)?;
    for round in 0..=authentication_flow::MAX_KEYBOARD_INTERACTIVE_ROUNDS {
        match response {
            russh::client::KeyboardInteractiveAuthResponse::Success => return Ok(true),
            russh::client::KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            russh::client::KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                let challenge: Vec<_> = prompts
                    .iter()
                    .map(|prompt| ChallengePrompt {
                        text: prompt.prompt.clone(),
                        echo: prompt.echo,
                    })
                    .collect();
                match authentication_flow::prompt_decision(
                    options.batch,
                    options.interaction.is_some(),
                    &challenge,
                    round,
                ) {
                    authentication_flow::PromptDecision::RespondEmpty => {
                        response = handle
                            .authenticate_keyboard_interactive_respond(Vec::new())
                            .await
                            .map_err(failure)?;
                    }
                    authentication_flow::PromptDecision::Stop => return Ok(false),
                    authentication_flow::PromptDecision::Prompt(kind) => {
                        let mut responses = Vec::with_capacity(prompts.len());
                        for item in prompts {
                            let message =
                                [name.as_str(), instructions.as_str(), item.prompt.as_str()]
                                    .into_iter()
                                    .filter(|value| !value.trim().is_empty())
                                    .collect::<Vec<_>>()
                                    .join("\n");
                            responses.push(
                                prompt(
                                    options.interaction.as_ref(),
                                    &target.hostname,
                                    kind.clone(),
                                    message,
                                )
                                .await?
                                .to_string(),
                            );
                        }
                        response = handle
                            .authenticate_keyboard_interactive_respond(responses)
                            .await
                            .map_err(failure)?;
                    }
                }
            }
        }
    }
    Ok(false)
}

fn authentication_failure(state: &AttemptState) -> crate::ClientError {
    let saved_rejected = state.failure_code() == "SSH_SAVED_PASSWORD_REJECTED";
    remote_codex_protocol::Fault::new(
        state.failure_code(),
        if saved_rejected {
            "saved SSH password was rejected; update it with remote-codex server auth -n NAME, then reopen or resume the session"
        } else {
            "SSH authentication is required. Connect interactively to continue."
        },
    )
    .into()
}

fn map_prompt_error(error: crate::ClientError, state: &AttemptState) -> crate::ClientError {
    if error.code() == "SSH_AUTH_REQUIRED" && state.failure_code() == "SSH_SAVED_PASSWORD_REJECTED"
    {
        authentication_failure(state)
    } else {
        error
    }
}

fn invalid_key(error: russh::keys::Error) -> crate::ClientError {
    remote_codex_protocol::Fault::new(
        "SSH_IDENTITY_REQUIRED",
        &format!("Could not read or decrypt the SSH private key: {error}"),
    )
    .into()
}
