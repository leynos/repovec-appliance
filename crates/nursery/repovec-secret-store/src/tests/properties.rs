//! Compare store transitions with an optional plaintext value after each operation.

use proptest::prelude::*;

use super::{
    Failures,
    ProtectedSecret,
    ProtectionPolicy,
    SecretBytes,
    SecretName,
    SecretStore,
    store,
};

proptest! {
    #[test]
    fn replacement_and_removal_preserve_the_last_successful_write(
        key in any::<String>(),
        operations in proptest::collection::vec(
            proptest::option::of((proptest::collection::vec(any::<u8>(), 0..128), prop_oneof![
                Just(ProtectionPolicy::Host), Just(ProtectionPolicy::Tpm2),
                Just(ProtectionPolicy::HostAndTpm2), Just(ProtectionPolicy::BackendDefault)
            ])), 1..16
        )
    ) {
        let (store, _) = store(Failures::default());
        let name = SecretName::new(key);
        for operation in operations {
            let expected = if let Some((bytes, policy)) = operation {
                let secret = SecretBytes::new(bytes.clone());
                prop_assert!(store.store(&name, &secret, policy).is_ok());
                prop_assert_eq!(*store.codec().policy.borrow(), Some(policy));
                let protected = ProtectedSecret::new([b"protected:".as_slice(), &bytes].concat());
                prop_assert_eq!(store.repository().value.borrow().clone(), Some(protected));
                Some(bytes)
            } else {
                prop_assert!(store.remove(&name).is_ok());
                None
            };
            let actual = store.load(&name).map(|value| value.map(SecretBytes::into_exposed));
            prop_assert_eq!(actual, Ok(expected));
        }
        prop_assert!(store.codec().names.borrow().iter().all(|seen| seen == &name));
        prop_assert!(store.repository().names.borrow().iter().all(|seen| seen == &name));
    }

    #[test]
    fn debug_omits_contents(bytes in proptest::collection::vec(any::<u8>(), 0..1024)) {
        let other = vec![0; bytes.len()];
        prop_assert_eq!(format!("{:?}", SecretBytes::new(bytes.clone())), format!("{:?}", SecretBytes::new(other.clone())));
        prop_assert_eq!(format!("{:?}", ProtectedSecret::new(bytes)), format!("{:?}", ProtectedSecret::new(other)));
    }
}
