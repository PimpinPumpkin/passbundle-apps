//! Argon2id's memory for a local vault: at least 64 MiB, which a phone may
//! not have free. `Argon2::hash_password_into` takes its memory by a call
//! that stops the app when there isn't enough; this reserves it by one that
//! can fail, and says so instead. Every other Argon2id in the core (an
//! account's, a PIN's, an export's) takes this memory too, through kdf.rs.

use argon2::Block;
use zeroize::Zeroize;

use super::{FileError, Result};

/// Memory for Argon2id, every byte of it overwritten when it's dropped: it
/// holds what the password's key was made from. (argon2's own `zeroize`
/// feature overwrites only its first and last hashes, not this.)
pub(crate) struct Memory(Vec<Block>);

impl Memory {
    /// Room for this many blocks (1 KiB each), or `NoMemory`.
    pub(crate) fn reserve(blocks: usize) -> Result<Memory> {
        #[cfg(test)]
        if super::tests::no_memory() {
            return Err(FileError::NoMemory);
        }
        let mut memory = Vec::new();
        memory
            .try_reserve_exact(blocks)
            .map_err(|_| FileError::NoMemory)?;
        // Within what was reserved, so nothing moves.
        memory.resize(blocks, Block::default());
        Ok(Memory(memory))
    }

    pub(crate) fn blocks(&mut self) -> &mut [Block] {
        &mut self.0
    }

    fn wipe(&mut self) {
        for block in &mut self.0 {
            block.zeroize();
        }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        self.wipe();
    }
}

/// Runs `run` with every reservation on this thread failing, as on a device
/// without the memory: the tests' hook (`tests::no_memory`), for the core's
/// other tests. Only where the core is built for tests.
#[cfg(test)]
pub(crate) fn without<T>(run: impl FnOnce() -> T) -> T {
    super::tests::without_memory(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_zero(memory: &Memory) -> bool {
        memory
            .0
            .iter()
            .all(|block| block.as_ref().iter().all(|word| *word == 0))
    }

    #[test]
    fn more_than_there_is_fails_instead_of_stopping() {
        // More than one allocation may be, so it fails on any computer.
        for blocks in [usize::MAX, usize::MAX / 1024, isize::MAX as usize / 512] {
            assert_eq!(
                Memory::reserve(blocks).err(),
                Some(FileError::NoMemory),
                "{blocks} blocks"
            );
        }
    }

    #[test]
    fn its_all_there_from_the_start_and_wiping_it_clears_every_block() {
        let mut memory = Memory::reserve(64).unwrap();
        assert_eq!(memory.0.len(), 64);
        assert!(memory.0.capacity() >= 64);
        assert!(is_zero(&memory));
        for block in memory.blocks() {
            for word in block.as_mut() {
                *word = u64::MAX;
            }
        }
        assert!(!is_zero(&memory));
        memory.wipe();
        assert!(is_zero(&memory));
        // That a drop does this too, after the KDF, is checked on the
        // memory as it's freed: tests/local_vault.rs.
    }
}
