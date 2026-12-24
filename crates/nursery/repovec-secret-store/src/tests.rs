//! Behavioural tests for secret storage ordering, failures, and redaction.

use std::{cell::RefCell, error::Error, fmt, rc::Rc};

mod properties;

use rstest::{fixture, rstest};

use super::{
    CodecBackedSecretStore,
    ProtectedSecret,
    ProtectionPolicy,
    SecretBytes,
    SecretCodec,
    SecretName,
    SecretRepository,
    SecretStore,
    SecretStoreError,
};

type Events = Rc<RefCell<Vec<&'static str>>>;

#[derive(Debug)]
struct AdapterError(&'static str);

impl fmt::Display for AdapterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result { formatter.write_str(self.0) }
}

impl Error for AdapterError {}

#[derive(Clone, Copy, Default)]
struct Failures {
    protect: bool,
    unprotect: bool,
    load: bool,
    replace: bool,
    remove: bool,
}

struct TestCodec {
    names: RefCell<Vec<SecretName>>,
    policy: RefCell<Option<ProtectionPolicy>>,
    events: Events,
    failures: Failures,
}

impl fmt::Debug for TestCodec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TestCodec { token: must-not-escape }")
    }
}

impl SecretCodec for TestCodec {
    type Error = AdapterError;

    fn protect(
        &self,
        name: &SecretName,
        plaintext: &SecretBytes,
        policy: ProtectionPolicy,
    ) -> Result<ProtectedSecret, Self::Error> {
        self.names.borrow_mut().push(name.clone());
        self.events.borrow_mut().push("protect");
        self.policy.replace(Some(policy));
        if self.failures.protect {
            return Err(AdapterError("adapter token=must-not-escape"));
        }
        let mut protected = b"protected:".to_vec();
        protected.extend_from_slice(plaintext.expose());
        Ok(ProtectedSecret::new(protected))
    }

    fn unprotect(
        &self,
        name: &SecretName,
        protected: &ProtectedSecret,
    ) -> Result<SecretBytes, Self::Error> {
        self.names.borrow_mut().push(name.clone());
        self.events.borrow_mut().push("unprotect");
        if self.failures.unprotect {
            return Err(AdapterError("adapter token=must-not-escape"));
        }
        match protected.expose().strip_prefix(b"protected:") {
            Some(plaintext) => Ok(SecretBytes::new(plaintext.to_vec())),
            None => Err(AdapterError("invalid protected value")),
        }
    }
}

struct TestRepository {
    names: RefCell<Vec<SecretName>>,
    events: Events,
    failures: Failures,
    value: RefCell<Option<ProtectedSecret>>,
}

impl fmt::Debug for TestRepository {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TestRepository { token: must-not-escape }")
    }
}

impl SecretRepository for TestRepository {
    type Error = AdapterError;

    fn load(&self, name: &SecretName) -> Result<Option<ProtectedSecret>, Self::Error> {
        self.names.borrow_mut().push(name.clone());
        self.events.borrow_mut().push("load");
        if self.failures.load {
            return Err(AdapterError("repository token=must-not-escape"));
        }
        Ok(self.value.borrow().clone())
    }

    fn replace(&self, name: &SecretName, protected: &ProtectedSecret) -> Result<(), Self::Error> {
        self.names.borrow_mut().push(name.clone());
        self.events.borrow_mut().push("replace");
        if self.failures.replace {
            return Err(AdapterError("repository token=must-not-escape"));
        }
        self.value.replace(Some(protected.clone()));
        Ok(())
    }

    fn remove(&self, name: &SecretName) -> Result<(), Self::Error> {
        self.names.borrow_mut().push(name.clone());
        self.events.borrow_mut().push("remove");
        if self.failures.remove {
            return Err(AdapterError("repository token=must-not-escape"));
        }
        self.value.replace(None);
        Ok(())
    }
}

type TestStore = (CodecBackedSecretStore<TestCodec, TestRepository>, Events);

#[fixture]
fn store(#[default(Failures::default())] failures: Failures) -> TestStore {
    let events: Events = Rc::default();
    let codec = TestCodec {
        names: RefCell::default(),
        policy: RefCell::default(),
        events: events.clone(),
        failures,
    };
    let repository = TestRepository {
        names: RefCell::default(),
        events: events.clone(),
        failures,
        value: RefCell::default(),
    };
    (CodecBackedSecretStore::new(codec, repository), events)
}

#[fixture]
fn name() -> SecretName {
    const TOKEN_NAME: &str = "oauth-token";
    SecretName::new(TOKEN_NAME)
}

#[fixture]
fn plaintext() -> SecretBytes {
    const PAYLOAD: &[u8] = b"example secret bytes";
    SecretBytes::new(PAYLOAD.to_vec())
}

#[rstest]
fn store_protects_before_replacing_the_repository_value(
    store: TestStore,
    name: SecretName,
    plaintext: SecretBytes,
) {
    let (store, events) = store;
    let result = store.store(&name, &plaintext, ProtectionPolicy::HostAndTpm2);

    assert!(
        result.is_ok(),
        "a working codec and repository should store the value"
    );
    assert_eq!(
        *events.borrow(),
        vec!["protect", "replace"],
        "protection must precede persistence"
    );
}

#[rstest]
fn absent_repository_value_is_returned_without_unprotecting(store: TestStore, name: SecretName) {
    let (store, events) = store;
    let result = store.load(&name);

    assert!(
        matches!(result, Ok(None)),
        "an absent secret should remain absent"
    );
    assert_eq!(
        *events.borrow(),
        vec!["load"],
        "an absent value must not reach the codec"
    );
}

#[rstest]
fn loading_a_value_reads_it_before_unprotecting(store: TestStore, name: SecretName) {
    let (store, events) = store;
    store
        .repository()
        .value
        .replace(Some(ProtectedSecret::new(b"protected:example".to_vec())));

    let result = store.load(&name);

    assert_eq!(
        *events.borrow(),
        vec!["load", "unprotect"],
        "the repository must supply the codec input"
    );
    assert!(
        matches!(result, Ok(Some(value)) if value.expose() == b"example"),
        "stored bytes should be recovered"
    );
}

#[rstest]
fn removing_a_value_makes_a_later_load_report_absence(store: TestStore, name: SecretName) {
    let (store, events) = store;
    store
        .repository()
        .value
        .replace(Some(ProtectedSecret::new(b"protected:example".to_vec())));

    let removed = store.remove(&name);
    let loaded = store.load(&name);

    assert!(
        removed.is_ok(),
        "removing an existing secret should succeed"
    );
    assert!(
        matches!(loaded, Ok(None)),
        "a removed secret should load as absent"
    );
    assert_eq!(
        *events.borrow(),
        vec!["remove", "load"],
        "removal and lookup should reach only the repository"
    );
}

#[rstest]
fn codec_protect_failure_prevents_repository_replacement(name: SecretName, plaintext: SecretBytes) {
    let (store, events) = store(Failures {
        protect: true,
        ..Failures::default()
    });

    let result = store.store(&name, &plaintext, ProtectionPolicy::BackendDefault);

    assert!(
        matches!(result, Err(SecretStoreError::Codec)),
        "protection failures should map to the codec category"
    );
    assert_eq!(
        *events.borrow(),
        vec!["protect"],
        "failed protection must not write protected data"
    );
}

#[rstest]
fn unavailable_repository_stops_each_operation_at_the_storage_boundary(
    name: SecretName,
    plaintext: SecretBytes,
) {
    let (store, events) = store(Failures {
        replace: true,
        load: true,
        remove: true,
        ..Failures::default()
    });
    let failure = SecretStoreError::Repository;

    assert_eq!(
        store.store(&name, &plaintext, ProtectionPolicy::Host),
        Err(failure),
        "failed replacement must return SecretStoreError::Repository"
    );
    assert_eq!(
        events.take(),
        ["protect", "replace"],
        "only protected bytes reach storage"
    );

    assert_eq!(
        store.load(&name),
        Err(failure),
        "failed load must return SecretStoreError::Repository"
    );
    assert_eq!(
        events.take(),
        ["load"],
        "a failed read must not invoke the codec"
    );

    assert_eq!(
        store.remove(&name),
        Err(failure),
        "failed removal must return SecretStoreError::Repository"
    );
    assert_eq!(
        events.take(),
        ["remove"],
        "removal must not invoke the codec"
    );
}

#[rstest]
fn codec_unprotect_failure_maps_to_codec_category(name: SecretName) {
    let (store, events) = store(Failures {
        unprotect: true,
        ..Failures::default()
    });
    store
        .repository()
        .value
        .replace(Some(ProtectedSecret::new(b"protected:value".to_vec())));

    let result = store.load(&name);

    assert!(
        matches!(result, Err(SecretStoreError::Codec)),
        "recovery failures should map to the codec category"
    );
    assert_eq!(
        *events.borrow(),
        vec!["load", "unprotect"],
        "the codec should run after a successful repository read"
    );
}

#[rstest]
fn store_errors_redact_adapter_details_from_all_standard_error_surfaces() {
    for (error, safe_message) in [
        (SecretStoreError::Codec, "secret codec failed"),
        (SecretStoreError::Repository, "secret repository failed"),
    ] {
        let debug = format!("{error:?}");
        let display = error.to_string();
        assert_eq!(
            display, safe_message,
            "display should identify only the failed adapter category"
        );
        assert!(
            !debug.contains("must-not-escape"),
            "debug must not reveal adapter error details"
        );
        assert!(
            !display.contains("must-not-escape"),
            "display must not reveal adapter error details"
        );
        assert!(
            Error::source(&error).is_none(),
            "the error source chain must not expose adapter details"
        );
    }
}

#[rstest]
fn composed_store_debug_does_not_format_adapter_internals(store: TestStore) {
    let (store, _) = store;

    let debug = format!("{store:?}");

    assert!(
        !debug.contains("must-not-escape"),
        "store debug must not format adapter internals"
    );
    assert!(
        debug.contains("REDACTED"),
        "store debug should identify adapters as redacted"
    );
}
