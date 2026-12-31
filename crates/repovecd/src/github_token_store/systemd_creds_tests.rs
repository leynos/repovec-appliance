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
    io::{self, ErrorKind, Write},
    time::{Duration, Instant},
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
        SystemdCredsError,
        support::{RecordShape, read_root_file, stored, test_deadline},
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
            deadline: invocation.deadline,
            cancelled: invocation.cancelled,
        })
    }
}

/// Outcome of probing the rootless namespace capability.
#[cfg(target_os = "linux")]
#[derive(Debug)]
enum NamespaceProbe {
    /// The namespace can bind the key directory and run `systemd-creds`.
    Usable,
    /// This host lacks the namespace or mount capability, with its diagnostic.
    Unsupported(String),
}

/// Probes whether this host can bind the private host-secret directory and
/// invoke `systemd-creds` at system scope inside a rootless namespace.
///
/// # Errors
///
/// Returns an error for any probe failure that is not an explicit missing
/// unprivileged-user-namespace or bind-mount capability, so an unexpected
/// encryption defect fails the test instead of skipping it.
#[cfg(target_os = "linux")]
fn namespace_probe(key_directory: &Utf8Path) -> Result<NamespaceProbe, Box<dyn std::error::Error>> {
    let encryptor = SystemdCredsEncryptor::new(NamespacedSystemdCredsRunner {
        key_directory: key_directory.to_path_buf(),
    });
    match encryptor.encrypt(b"probe", Instant::now() + Duration::from_secs(10)) {
        Ok(_) => Ok(NamespaceProbe::Usable),
        Err(SystemdCredsError::Run(error)) if error.kind() == ErrorKind::NotFound => {
            Ok(NamespaceProbe::Unsupported(format!(
                "the namespace probe could not execute its command: {error}"
            )))
        }
        Err(error) => {
            let diagnostic = format!("{error:?}");
            if is_unsupported_namespace_failure(&diagnostic) {
                Ok(NamespaceProbe::Unsupported(diagnostic))
            } else {
                Err(format!("unexpected namespace probe failure: {diagnostic}").into())
            }
        }
    }
}

/// Classifies only explicit rootless-namespace and bind-mount capability
/// failures as unsupported-host outcomes for the namespace probe. Missing
/// commands are classified separately at the probe; unrelated transform errors
/// are not classified here and therefore fail the probe.
#[cfg(target_os = "linux")]
fn is_unsupported_namespace_failure(diagnostic: &str) -> bool {
    let lowered = diagnostic.to_ascii_lowercase();
    [
        "unshare: unshare failed: operation not permitted",
        "unshare: unshare failed: permission denied",
        "unshare: operation not permitted",
        "unshare: permission denied",
        "unshare: mount: ",
        "unshare: cannot open /proc",
        "unshare: failed to execute sh",
        "mount: permission denied",
        "mount: operation not permitted",
        "setting up uid map: permission denied",
        "write failed /proc/self/uid_map: operation not permitted",
    ]
    .iter()
    .any(|marker| lowered.contains(marker))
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
    lease.commit_record_by(
        &stored(
            CredentialStatus::Ready,
            RecordShape::plain(expected_secret, 1, 100),
        ),
        test_deadline(),
    )?;
    drop(lease);
    let ciphertext = read_root_file(root, CREDENTIAL_FILE)?;
    assert!(
        !String::from_utf8_lossy(&ciphertext).contains(expected_secret),
        "the real systemd-creds ciphertext must not contain the access secret"
    );
    let reloaded = store.acquire_lease()?;
    let loaded = LeaseSession::new(&reloaded).load(test_deadline())?;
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
    match namespace_probe(&key_directory)
        .expect("the namespace probe must not hit an unexpected error")
    {
        NamespaceProbe::Usable => {}
        NamespaceProbe::Unsupported(diagnostic) => {
            writeln!(
                io::stderr().lock(),
                "systemd-creds namespace round trip skipped on unsupported host: {diagnostic}"
            )
            .expect("the skip diagnostic should be writable");
            return;
        }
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

#[cfg(target_os = "linux")]
#[test]
fn the_namespace_probe_classifies_only_explicit_namespace_denials() {
    assert!(
        is_unsupported_namespace_failure(
            "CommandFailed { stderr: LossyStderr(\"unshare: write failed /proc/self/uid_map: \
             Operation not permitted\") }"
        ),
        "a uid_map write denial must classify as an unsupported namespace capability"
    );
    assert!(
        !is_unsupported_namespace_failure(
            "CommandFailed { stderr: LossyStderr(\"Failed to decrypt: Invalid argument\") }"
        ),
        "an unrelated transform failure must not be classified as an unsupported namespace"
    );
}
