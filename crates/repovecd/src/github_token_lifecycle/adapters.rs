//! Production adapters for the lifecycle's wall clock and random source.
//!
//! Both fail closed: an unusable system clock or an unavailable random source
//! ends the operation with a typed error instead of inventing a value.

use std::time::{Duration, SystemTime, SystemTimeError, UNIX_EPOCH};

use repovec_core::github_oauth::lifecycle::{
    ClockError,
    CredentialGeneration,
    GenerationError,
    GenerationSource,
    UnixSeconds,
    WallClock,
};

/// Wall clock backed by the operating system's current time.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemWallClock;

impl WallClock for SystemWallClock {
    fn now(&self) -> Result<UnixSeconds, ClockError> {
        wall_seconds(SystemTime::now().duration_since(UNIX_EPOCH))
    }
}

/// Maps an elapsed-since-epoch result onto representable Unix seconds.
fn wall_seconds(elapsed: Result<Duration, SystemTimeError>) -> Result<UnixSeconds, ClockError> {
    let post_epoch = elapsed.map_err(|_| ClockError::BeforeEpoch)?;
    let seconds = i64::try_from(post_epoch.as_secs()).map_err(|_| ClockError::OutOfRange)?;
    Ok(UnixSeconds::new(seconds))
}

/// Generation source backed by the operating system's random source.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsGenerationSource;

impl GenerationSource for OsGenerationSource {
    fn next_generation(&self) -> Result<CredentialGeneration, GenerationError> {
        next_generation_with(|bytes| getrandom::fill(bytes))
    }
}

/// Fills sixteen random bytes and folds them into a generation label.
///
/// Zero is reserved for the model's empty store, so a zero fold is rejected
/// rather than committed as a real generation.
fn next_generation_with<E>(
    fill: impl FnOnce(&mut [u8; 16]) -> Result<(), E>,
) -> Result<CredentialGeneration, GenerationError> {
    let mut bytes = [0_u8; 16];
    fill(&mut bytes).map_err(|_| GenerationError::Unavailable)?;
    let generation = fold_generation(bytes);
    if generation.to_u128() == 0 {
        return Err(GenerationError::Zero);
    }
    Ok(generation)
}

/// Folds sixteen bytes into an opaque generation value without endianness.
fn fold_generation(bytes: [u8; 16]) -> CredentialGeneration {
    // The value is an opaque label, not a number with meaning, so fold bytes
    // explicitly rather than using an endian-specific conversion.
    let value = bytes.iter().fold(0_u128, |accumulator, byte| {
        (accumulator << 8) | u128::from(*byte)
    });
    CredentialGeneration::from_u128(value)
}

#[cfg(test)]
mod tests {
    //! Unit tests for the production adapter mappings.
    //!
    //! The failure mappings are exercised through their pure helpers because
    //! an out-of-range OS clock or a failed random fill cannot be induced
    //! deterministically; the production entry points are also called once to
    //! prove they route through those helpers.

    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use repovec_core::github_oauth::lifecycle::{
        ClockError,
        CredentialGeneration,
        GenerationError,
        GenerationSource,
        UnixSeconds,
        WallClock,
    };

    use super::{
        OsGenerationSource,
        SystemWallClock,
        fold_generation,
        next_generation_with,
        wall_seconds,
    };

    #[test]
    fn production_adapters_read_the_os_sources() {
        let now = SystemWallClock
            .now()
            .expect("the system clock must supply a post-epoch instant");
        assert!(
            now.get() > 0,
            "a live system clock must be after the Unix epoch"
        );
        let _generation = OsGenerationSource
            .next_generation()
            .expect("the OS random source must supply a generation");
    }

    #[test]
    fn wall_seconds_maps_before_epoch_and_overflow() {
        let before_epoch = UNIX_EPOCH
            .duration_since(SystemTime::UNIX_EPOCH + Duration::from_secs(1))
            .expect_err("a later origin must produce a system time error");

        assert_eq!(
            wall_seconds(Err(before_epoch)),
            Err(ClockError::BeforeEpoch),
            "a clock before the Unix epoch must fail closed"
        );
        assert_eq!(
            wall_seconds(Ok(Duration::from_secs(
                i64::MAX.unsigned_abs().saturating_add(1)
            ))),
            Err(ClockError::OutOfRange),
            "an unrepresentable second count must map to OutOfRange"
        );
        assert_eq!(
            wall_seconds(Ok(Duration::from_secs(42))),
            Ok(UnixSeconds::new(42)),
            "a representable instant must round-trip to Unix seconds"
        );
    }

    #[test]
    fn generation_fold_is_explicit_and_big_endian() {
        let bytes = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
            0x0e, 0x0f,
        ];

        assert_eq!(
            fold_generation(bytes),
            CredentialGeneration::from_u128(0x0001_0203_0405_0607_0809_0a0b_0c0d_0e0f),
            "the fold must combine bytes in order"
        );
    }

    #[test]
    fn generation_source_rejects_the_zero_generation() {
        let zero: Result<CredentialGeneration, GenerationError> = next_generation_with(|bytes| {
            *bytes = [0_u8; 16];
            Ok::<(), ()>(())
        });

        assert_eq!(
            zero,
            Err(GenerationError::Zero),
            "a zero random fold must fail closed as Zero"
        );
    }

    #[test]
    fn generation_source_maps_fill_failure_to_unavailable() {
        let failure: Result<CredentialGeneration, GenerationError> =
            next_generation_with(|_bytes| Err(()));

        assert_eq!(
            failure,
            Err(GenerationError::Unavailable),
            "a failed random fill must fail closed as Unavailable"
        );
    }
}
