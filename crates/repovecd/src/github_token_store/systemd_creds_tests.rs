//! Real `systemd-creds` boundary tests for the encrypted token store.
//!
//! They drive the production encryptor against real `systemd-creds` processes.
//! On a host without non-interactive system-scope key material, a rootless
//! user-and-mount namespace binds a private credential-secret directory over
//! `/var/lib/systemd`; this exercises the same system-scope encrypt/decrypt
//! boundary without privileged host configuration.

#[cfg(target_os = "linux")]
use std::{
    ffi::{OsStr, OsString},
    io,
    time::Duration,
};

#[cfg(target_os = "linux")]
use camino::{Utf8Path, Utf8PathBuf};
#[cfg(target_os = "linux")]
use cap_std::{ambient_authority, fs_utf8::Dir};
#[cfg(target_os = "linux")]
use repovec_core::github_oauth::lifecycle::{CredentialGeneration, CredentialStatus};

#[cfg(target_os = "linux")]
use crate::{
    github_token_lifecycle::{CredentialSession, LoadedCredential},
    github_token_store::{
        CommandInvocation,
        CommandOutput,
        CommandRunner,
        CredentialEncryptor,
        EncryptedGitHubTokenStore,
        LeaseSession,
        SystemCommandRunner,
        SystemdCredsEncryptor,
        support::{RecordShape, TEST_TIMEOUT, read_root_file, stored},
    },
};

#[cfg(target_os = "linux")]
const CREDENTIAL_FILE: &str = "github-oauth-token.cred";

#[cfg(target_os = "linux")]
const SYSTEMD_CREDS: &str = "systemd-creds";

#[cfg(target_os = "linux")]
const UNSHARE: &str = "unshare";

/// Path of the systemd host-secret directory whose key material is bound.
#[cfg(target_os = "linux")]
const SYSTEMD_HOST_DIR: &str = "/var/lib/systemd";

/// Mount failure code used when a required mount point does not exist.
#[cfg(target_os = "linux")]
const ENOENT: i32 = 2;

/// Script that bind-mounts the supplied key directory over the systemd host
/// directory and then execs the remaining arguments.
#[cfg(target_os = "linux")]
const MOUNT_AND_EXEC: &str = concat!(
    "mount --bind \"$1\" \"$2\" || exit \"$3\"; ",
    "shift 3; ",
    "exec \"$@\"",
);

/// Command runner that binds a private host-secret directory over
/// `/var/lib/systemd` in a rootless user-and-mount namespace before invoking
/// `systemd-creds` at the real system scope.
#[cfg(target_os = "linux")]
#[derive(Clone, Debug)]
struct NamespacedSystemdCredsRunner {
    /// Directory holding the namespace's synthetic `credential.secret`.
    key_directory: Utf8PathBuf,
}

#[cfg(target_os = "linux")]
impl CommandRunner for NamespacedSystemdCredsRunner {
    type Error = io::Error;

    fn run<I, S>(&self, invocation: CommandInvocation<'_, I>) -> Result<CommandOutput, Self::Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let collected: Vec<OsString> = invocation
            .args
            .into_iter()
            .map(|arg| arg.as_ref().to_owned())
            .collect();
        let Some((operation, rest)) = collected.split_first() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "systemd-creds needs an operation",
            ));
        };
        let mut args: Vec<OsString> = vec![
            OsString::from("-r"),
            OsString::from("-m"),
            OsString::from("sh"),
            OsString::from("-c"),
            OsString::from(MOUNT_AND_EXEC),
            OsString::from("sh"),
            self.key_directory.as_std_path().as_os_str().to_owned(),
            OsString::from(SYSTEMD_HOST_DIR),
            OsString::from(ENOENT.to_string()),
            OsString::from(SYSTEMD_CREDS),
            operation.clone(),
        ];
        args.extend(rest.iter().cloned());
        SystemCommandRunner.run(CommandInvocation {
            command: Utf8Path::new(UNSHARE),
            args,
            stdin: invocation.stdin,
            timeout: invocation.timeout,
        })
    }
}

/// Returns whether this host can bind the private host-secret directory and
/// invoke `systemd-creds` at system scope inside a rootless namespace.
///
/// A host that forbids unprivileged user namespaces or lacks the
/// `/var/lib/systemd` mount point cannot produce the bound key directory; the
/// test then records that capability outcome by returning early, while the
/// direct host-key test remains the explicit unsupported-host check.
#[cfg(target_os = "linux")]
fn namespace_is_usable(key_directory: &Utf8Path) -> bool {
    let encryptor = SystemdCredsEncryptor::new(NamespacedSystemdCredsRunner {
        key_directory: key_directory.to_path_buf(),
    });
    encryptor.encrypt(b"probe", Duration::from_secs(10)).is_ok()
}

#[cfg(target_os = "linux")]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible round-trip helpers report assertion failures together with store errors"
)]
fn run_round_trip<R>(
    root: &Utf8Path,
    encryptor: SystemdCredsEncryptor<R>,
    expected_secret: &str,
) -> Result<(), Box<dyn std::error::Error>>
where
    R: CommandRunner + Send + Sync + 'static,
    R::Error: std::error::Error + Send + Sync + 'static,
{
    let store = EncryptedGitHubTokenStore::open(root, encryptor)?;
    let lease = store.acquire_lease()?;
    lease.commit_record(
        &stored(
            CredentialStatus::Ready,
            RecordShape::plain(expected_secret, 1, 100),
        ),
        TEST_TIMEOUT,
    )?;
    drop(lease);
    let ciphertext = read_root_file(root, CREDENTIAL_FILE)?;
    assert!(
        !String::from_utf8_lossy(&ciphertext).contains(expected_secret),
        "the real systemd-creds ciphertext must not contain the access secret"
    );
    let reloaded = store.acquire_lease()?;
    let loaded = LeaseSession::new(&reloaded).load(TEST_TIMEOUT)?;
    let LoadedCredential::Versioned {
        status,
        credential,
        metadata,
    } = loaded
    else {
        return Err(io::Error::other(
            "the real systemd-creds round trip must return a versioned record",
        )
        .into());
    };
    assert_eq!(
        status,
        CredentialStatus::Ready,
        "the round trip must preserve the durable status"
    );
    assert_eq!(
        credential.access_token.secret(),
        expected_secret,
        "the round trip must preserve the access secret"
    );
    assert_eq!(
        credential.refresh_token, None,
        "the round trip must preserve the absent refresh token"
    );
    assert_eq!(
        metadata.generation,
        CredentialGeneration::from_u128(1),
        "the round trip must preserve the generation"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn real_systemd_creds_system_scope_round_trips_in_rootless_namespace() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let root = Utf8Path::from_path(directory.path()).expect("the temporary path is UTF-8");
    let broker = Dir::open_ambient_dir(root, ambient_authority())
        .expect("the temporary directory should open");
    broker
        .create_dir("systemd-keys")
        .expect("the namespace key directory should be created");
    let key_directory = root.join("systemd-keys");
    if !namespace_is_usable(&key_directory) {
        return;
    }
    let encryptor = SystemdCredsEncryptor::new(NamespacedSystemdCredsRunner {
        key_directory: key_directory.clone(),
    });

    run_round_trip(root, encryptor, "gho_namespaced_secret")
        .expect("the real system-scope systemd-creds round trip should succeed");
    let key = Dir::open_ambient_dir(&key_directory, ambient_authority())
        .expect("the namespace key directory should remain readable");
    assert!(
        key.exists("credential.secret"),
        "the round trip must create the system-scope credential secret in the bound directory"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn real_systemd_creds_host_round_trips_when_host_key_is_usable() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let root = Utf8Path::from_path(directory.path()).expect("the temporary path is UTF-8");
    let encryptor = SystemdCredsEncryptor::new(SystemCommandRunner);
    match run_round_trip(root, encryptor, "gho_host_secret") {
        Ok(()) => {}
        Err(error) => {
            let diagnostic = format!("{error:?}");
            assert!(
                is_unsupported_host_failure(&diagnostic),
                "unexpected systemd-creds host failure: {diagnostic}"
            );
            assert!(
                !diagnostic.contains("gho_host_secret"),
                "systemd-creds diagnostics must stay redacted: {diagnostic}"
            );
        }
    }
}

/// Classifies only the explicit system-scope host-capability failures accepted
/// as an unsupported-host outcome.
#[cfg(target_os = "linux")]
fn is_unsupported_host_failure(diagnostic: &str) -> bool {
    let lowered = diagnostic.to_ascii_lowercase();
    [
        "interactiveauthenticationrequired",
        "failed to create new key",
        "no such file or directory",
        "not supported",
        "failed to determine local credential host secret",
    ]
    .iter()
    .any(|marker| lowered.contains(marker))
}
