//! Production adapters for the lifecycle's wall clock and random source.
//!
//! Both fail closed: an unusable system clock or an unavailable random source
//! ends the operation with a typed error instead of inventing a value.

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
        let elapsed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| ClockError::BeforeEpoch)?;
        let seconds = i64::try_from(elapsed.as_secs()).map_err(|_| ClockError::OutOfRange)?;
        Ok(UnixSeconds::new(seconds))
    }
}

/// Generation source backed by the operating system's random source.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsGenerationSource;

impl GenerationSource for OsGenerationSource {
    fn next_generation(&self) -> Result<CredentialGeneration, GenerationError> {
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| GenerationError::Unavailable)?;
        // Fold the bytes explicitly rather than using an endian-specific
        // conversion: the value is an opaque label, not a number with meaning.
        let value = bytes.iter().fold(0_u128, |accumulator, byte| {
            (accumulator << 8) | u128::from(*byte)
        });
        Ok(CredentialGeneration::from_u128(value))
    }
}
