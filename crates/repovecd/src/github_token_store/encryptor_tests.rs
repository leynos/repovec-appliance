//! Tests for the credential command boundary and its redaction contract.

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

#[test]
fn token_store_write_metrics_are_emitted_as_events() {
    let ((), logs) = capture_info_logs(|| {
        super::observability::info_token_store_write(std::time::Instant::now());
    })
    .expect("capturing tracing logs should succeed");

    assert!(logs.contains("metric.github_token_store_write_duration_ms"));
    assert!(logs.contains("elapsed_ms="));
    assert!(logs.contains("metric.github_token_store_write_total"));
}

#[test]
fn token_store_load_metrics_are_emitted_as_events() {
    let ((), logs) = capture_info_logs(|| {
        super::observability::info_token_store_load(std::time::Instant::now());
    })
    .expect("capturing tracing logs should succeed");

    assert!(logs.contains("metric.github_token_store_load_duration_ms"));
    assert!(logs.contains("elapsed_ms="));
    assert!(logs.contains("metric.github_token_store_load_total"));
}

#[test]
fn systemd_creds_encryptor_does_not_pass_token_as_an_argument() {
    let runner = RecordingRunner::new();
    let encryptor = SystemdCredsEncryptor::new(runner.clone());

    let encrypted = encryptor
        .encrypt(b"gho_secret")
        .expect("token should encrypt");

    assert_eq!(encrypted, b"ciphertext");
    assert!(
        runner
            .calls()
            .iter()
            .flatten()
            .all(|arg| !arg.contains("gho_secret"))
    );
    assert_eq!(runner.stdins(), [b"gho_secret".to_vec()]);
}

#[test]
fn systemd_creds_encryptor_reads_input_from_stdin() {
    let runner = RecordingRunner::new();
    let encryptor = SystemdCredsEncryptor::new(runner.clone());

    encryptor
        .encrypt(b"gho_secret")
        .expect("token should encrypt");

    assert_eq!(
        runner.calls(),
        [vec![
            "encrypt".to_owned(),
            "--name=repovec-github-oauth-token".to_owned(),
            "-".to_owned(),
            "-".to_owned(),
        ]]
    );
}

#[test]
fn systemd_creds_decrypt_uses_the_credential_name_binding() {
    let runner = RecordingRunner::new();
    let encryptor = SystemdCredsEncryptor::new(runner.clone());

    let decrypted = encryptor
        .decrypt(b"ciphertext")
        .expect("token should decrypt");

    assert_eq!(decrypted, b"ciphertext");
    assert!(runner.calls().iter().any(|args| {
        args.iter()
            .any(|arg| arg == "--name=repovec-github-oauth-token")
    }));
}

#[test]
fn systemd_creds_error_display_redacts_token() {
    let error = SystemdCredsError::<Infallible>::CommandFailed {
        operation: "encrypt",
        status: Some(1),
        stderr: super::LossyStderr("failure for gho_secret".to_owned()),
    };
    let message = error.to_string();

    assert!(!message.contains("gho_secret"));
    assert!(message.contains("[redacted]"));
    insta::assert_snapshot!(
        message,
        @"systemd-creds encrypt failed with status Some(1): failure for [redacted]"
    );
}

#[test]
fn systemd_creds_error_debug_redacts_token() {
    let error = SystemdCredsError::<Infallible>::CommandFailed {
        operation: "encrypt",
        status: Some(1),
        stderr: super::LossyStderr("failure for gho_secret".to_owned()),
    };
    let message = format!("{error:?}");

    assert!(!message.contains("gho_secret"));
    assert!(message.contains("[redacted]"));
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

    assert!(!message.contains(token));
    assert!(message.contains("[redacted]"));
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
                let opened_root = Dir::open_ambient_dir(&writer_root_path, ambient_authority())
                    .expect("temporary root should open");
                writer_start_barrier.wait();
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

    assert!((0..8).any(|index| text == format!("ciphertext-{index}")));
}
