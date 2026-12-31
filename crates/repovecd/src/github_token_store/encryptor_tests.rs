//! Tests for the credential command boundary and its redaction contract.
//!
//! They cover bounded I/O, timeouts, overflow, and secret-free diagnostics.

use std::{
    convert::Infallible,
    sync::{Arc, Barrier},
    thread,
};

use cap_std::{ambient_authority, fs_utf8::Dir};
use rstest::rstest;

use super::{
    CredentialEncryptor,
    EncryptedGitHubTokenStore,
    SystemdCredsEncryptor,
    SystemdCredsError,
    support::{PrefixEncryptor, RecordingRunner, read_root_file},
};
use crate::tracing_test::capture_info_logs;

/// Asserts one store operation emitted its duration and counter metrics.
fn assert_store_metrics_logged(logs: &str, operation: &str) {
    let duration_metric = format!("metric.github_token_store_{operation}_duration_ms");
    assert!(
        logs.contains(&duration_metric),
        "the {operation} duration metric must be logged: {logs}"
    );
    assert!(
        logs.contains("elapsed_ms="),
        "the elapsed time field must be logged: {logs}"
    );
    let counter_metric = format!("metric.github_token_store_{operation}_total");
    assert!(
        logs.contains(&counter_metric),
        "the {operation} counter metric must be logged: {logs}"
    );
}

#[rstest]
#[case::write(
    crate::github_token_store::observability::info_token_store_write,
    "write"
)]
#[case::load(
    crate::github_token_store::observability::info_token_store_load,
    "load"
)]
fn token_store_metrics_are_emitted_as_events(
    #[case] emit: fn(std::time::Instant),
    #[case] operation: &str,
) {
    let ((), logs) = capture_info_logs(|| emit(std::time::Instant::now()))
        .expect("capturing tracing logs should succeed");

    assert_store_metrics_logged(&logs, operation);
}

#[test]
fn systemd_creds_encryptor_does_not_pass_token_as_an_argument() {
    let runner = RecordingRunner::new();
    let encryptor = SystemdCredsEncryptor::new(runner.clone());

    let encrypted = encryptor
        .encrypt(b"gho_secret", super::support::test_deadline())
        .expect("token should encrypt");

    assert_eq!(
        encrypted, b"ciphertext",
        "the recorded ciphertext must be returned"
    );
    assert!(
        runner
            .calls()
            .iter()
            .flatten()
            .all(|arg| !arg.contains("gho_secret")),
        "the secret must never appear in command arguments: {:?}",
        runner.calls()
    );
    assert_eq!(
        runner.stdins(),
        [b"gho_secret".to_vec()],
        "the secret must be written to standard input"
    );
}

#[test]
fn systemd_creds_encryptor_reads_input_from_stdin() {
    let runner = RecordingRunner::new();
    let encryptor = SystemdCredsEncryptor::new(runner.clone());

    encryptor
        .encrypt(b"gho_secret", super::support::test_deadline())
        .expect("token should encrypt");

    assert_eq!(
        runner.calls(),
        [vec![
            "encrypt".to_owned(),
            "--name=repovec-github-oauth-token".to_owned(),
            "-".to_owned(),
            "-".to_owned(),
        ]],
        "encrypt must bind the credential name and read stdin"
    );
}

#[test]
fn systemd_creds_decrypt_uses_the_credential_name_binding() {
    let runner = RecordingRunner::new();
    let encryptor = SystemdCredsEncryptor::new(runner.clone());

    let decrypted = encryptor
        .decrypt(b"ciphertext", super::support::test_deadline())
        .expect("token should decrypt");

    assert_eq!(
        decrypted, b"ciphertext",
        "the recorded plaintext must be returned"
    );
    assert!(
        runner.calls().iter().any(|args| {
            args.iter()
                .any(|arg| arg == "--name=repovec-github-oauth-token")
        }),
        "decrypt must bind the credential name: {:?}",
        runner.calls()
    );
}

/// Builds the `systemd-creds` failure whose stderr carries a token.
fn failing_encrypt_error() -> SystemdCredsError<Infallible> {
    SystemdCredsError::CommandFailed {
        operation: "encrypt",
        status: Some(1),
        stderr: super::LossyStderr("failure for gho_secret".to_owned()),
    }
}

/// Asserts rendered error text does not expose `secret` and marks redaction.
fn assert_redacted(message: &str, secret: &str) {
    assert!(
        !message.contains(secret),
        "the rendered error must redact {secret}: {message}"
    );
    assert!(
        message.contains("[redacted]"),
        "the rendered error must mark redaction: {message}"
    );
}

#[test]
fn systemd_creds_error_display_redacts_token() {
    let message = failing_encrypt_error().to_string();

    assert_redacted(&message, "gho_secret");
    insta::assert_snapshot!(
        message,
        @"systemd-creds encrypt failed with status Some(1): failure for [redacted]"
    );
}

#[test]
fn systemd_creds_error_debug_redacts_token() {
    let message = format!("{:?}", failing_encrypt_error());

    assert_redacted(&message, "gho_secret");
    insta::assert_snapshot!(
        message,
        @"CommandFailed { operation: \"encrypt\", status: Some(1), stderr: LossyStderr(\"failure for [redacted]\") }"
    );
}

#[rstest]
#[case("gho_secret")]
#[case("ghp_secret")]
#[case("ghs_secret")]
#[case("ghr_secret")]
#[case("ghu_secret")]
#[case("github_pat_secret")]
fn systemd_creds_error_display_redacts_github_token_prefixes(#[case] token: &str) {
    let error = SystemdCredsError::<Infallible>::CommandFailed {
        operation: "encrypt",
        status: Some(1),
        stderr: super::LossyStderr(format!("failure for {token}")),
    };
    let message = error.to_string();

    assert_redacted(&message, token);
}

#[test]
fn atomic_writes_use_unique_temporary_files_under_concurrency() {
    let tempdir = tempfile::tempdir().expect("tempdir should be created");
    let root_path = camino::Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf())
        .expect("temporary path should be UTF-8");
    let start_barrier = Arc::new(Barrier::new(8));
    let handles = (0..8)
        .map(|index| {
            let writer_root_path = root_path.clone();
            let writer_start_barrier = Arc::clone(&start_barrier);
            thread::spawn(move || {
                let opened_result = Dir::open_ambient_dir(&writer_root_path, ambient_authority());
                writer_start_barrier.wait();
                let opened_root = opened_result.expect("temporary root should open");
                let contents = format!("ciphertext-{index}");
                super::atomic_write::write_atomically(
                    &opened_root,
                    EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file(),
                    contents.as_bytes(),
                )
                .expect("atomic write should succeed");
            })
        })
        .collect::<Vec<_>>();

    for handle in handles {
        handle.join().expect("writer thread should not panic");
    }

    let contents = read_root_file(
        &root_path,
        EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file(),
    )
    .expect("encrypted credential should be readable");
    let text = String::from_utf8(contents).expect("test ciphertext should be UTF-8");

    assert!(
        (0..8).any(|index| text == format!("ciphertext-{index}")),
        "the final file must contain one complete ciphertext: {text}"
    );
}

/// Phase that declines before its mutation begins, simulating a deadline
/// abort with no filesystem side effects.
struct DeclinedPhase;

impl super::atomic_write::WritePhase for DeclinedPhase {
    fn run_mutation<T>(&mut self, _mutation: impl FnOnce() -> T) -> Option<T> { None }

    fn finish_mutation(&mut self) {}
}

#[test]
fn an_aborted_atomic_write_leaves_no_temporary_or_credential_file() {
    let tempdir = tempfile::tempdir().expect("tempdir should be created");
    let root_path = camino::Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf())
        .expect("temporary path should be UTF-8");
    let root =
        Dir::open_ambient_dir(&root_path, ambient_authority()).expect("temporary root should open");
    let committed = super::atomic_write::write_atomically_checked(
        &root,
        "github-oauth-token.cred",
        b"prepared-ciphertext",
        &mut DeclinedPhase,
    )
    .expect("an aborted atomic write should not fail");
    assert!(
        !committed,
        "a declined phase must report that nothing was committed"
    );
    let mut names: Vec<String> = root
        .entries()
        .expect("the temporary directory should be readable")
        .map(|entry| {
            entry
                .expect("directory entry should be readable")
                .file_name()
                .expect("entry name should be UTF-8")
        })
        .collect();
    names.sort();
    assert!(
        names.is_empty(),
        "an aborted atomic write must remove its temporary file, found {names:?}"
    );
}
