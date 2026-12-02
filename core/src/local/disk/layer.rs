//! The layer under every file operation in disk.rs, for the unit tests
//! alone: this file is `#[cfg(test)]`, so no other build has it, and the
//! calls to it in disk.rs are `#[cfg(test)]` too. Its marker below is how a
//! test of a release build tells (local/tests/saving.rs).
//!
//! It does nothing until a test gives its thread a plan. Then each operation
//! is counted, and the plan can stop the run before or after any of them,
//! or halfway through a write (every later operation then does nothing, as
//! if the process had ended), make one fail, change a file just before one,
//! and write down what each did, for the model of a power cut.

use std::cell::RefCell;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// In every build that has this layer, and in no other.
#[used]
pub(crate) static MARKER: [u8; 40] = *b"passbundle local vault test layer v1 \x00\x01\x02";

/// One of the operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Op {
    Lock,
    MakeFolder,
    Create,
    Write,
    Copy,
    Flush,
    Read,
    Link,
    Rename,
    FlushFolder,
    Delete,
    RemoveFolder,
}

/// Where a run stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum When {
    Before,
    After,
    /// After half the bytes of a write or a copy.
    Halfway,
}

/// What an operation did, in order.
#[derive(Clone, Debug)]
pub(crate) enum Done {
    Lock(PathBuf),
    MakeFolder(PathBuf),
    /// A new file, and the number its writes and flush go by.
    Create(PathBuf, usize),
    Write(usize, Vec<u8>),
    Flush(usize),
    Read(PathBuf),
    /// From, to.
    Link(PathBuf, PathBuf),
    Rename(PathBuf, PathBuf),
    FlushFolder(PathBuf),
    Delete(PathBuf),
    RemoveFolder(PathBuf),
}

/// A failure given in an operation's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// Out of space.
    Full,
    ReadOnly,
    Denied,
    /// The disk failed (EIO).
    Broken,
    /// Windows' sharing violation.
    Sharing,
    /// The file system doesn't do it (hard links on FAT, Android's rules).
    Unsupported,
}

impl Fault {
    pub(crate) fn error(self) -> io::Error {
        match self {
            Fault::Full => io::ErrorKind::StorageFull.into(),
            Fault::ReadOnly => io::ErrorKind::ReadOnlyFilesystem.into(),
            Fault::Denied => io::ErrorKind::PermissionDenied.into(),
            Fault::Broken => io::Error::other("the disk failed"),
            Fault::Sharing => io::Error::other(Sharing),
            Fault::Unsupported => io::ErrorKind::Unsupported.into(),
        }
    }
}

/// What a test plans for its thread's next run.
#[derive(Default)]
pub(crate) struct Plan {
    pub(crate) stop: Option<(usize, When)>,
    pub(crate) fail: Option<(usize, Fault)>,
    /// The nth operation is done, then says it failed.
    pub(crate) fail_after: Option<(usize, Fault)>,
    /// Every operation of this kind fails this way until then.
    pub(crate) fail_until: Option<(Op, Fault, Instant)>,
    /// Run on an operation's path just before it, the nth.
    #[allow(clippy::type_complexity)]
    pub(crate) tamper: Option<(usize, Box<dyn FnMut(&Path)>)>,
    /// Keep what each operation did, the bytes written included.
    pub(crate) record: bool,
}

/// What a run did.
#[derive(Debug, Default)]
pub(crate) struct Run {
    /// Each operation it came to, in order, and the path it was for.
    pub(crate) seen: Vec<(Op, PathBuf)>,
    /// When each began.
    pub(crate) times: Vec<Instant>,
    /// The ones that did what they do: not the ones stopped before they
    /// did, or that failed, whether the plan or the system made them fail
    /// (a hard link on Android, say).
    pub(crate) finished: Vec<usize>,
    /// What each that finished did, when recorded.
    pub(crate) done: Vec<Done>,
    /// Whether it stopped.
    pub(crate) stopped: bool,
}

struct State {
    plan: Plan,
    run: Run,
    /// The operation under way.
    current: usize,
    files: usize,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Runs `test` under `plan`, on this thread, and gives what it answered and
/// what the run did. Nothing outside it is touched by the plan.
pub(crate) fn run<T>(plan: Plan, test: impl FnOnce() -> T) -> (T, Run) {
    STATE.set(Some(State {
        plan,
        run: Run::default(),
        current: 0,
        files: 0,
    }));
    let answer = test();
    let state = STATE.take().expect("the plan is there until the run ends");
    (answer, state.run)
}

/// The run stopped here: as if the process had ended.
#[derive(Debug)]
struct Stopped;

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("stopped by the test")
    }
}

impl std::error::Error for Stopped {}

/// Windows' sharing violation, given by a plan on any system.
#[derive(Debug)]
struct Sharing;

impl fmt::Display for Sharing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a sharing violation")
    }
}

impl std::error::Error for Sharing {}

pub(super) fn is_sharing(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Sharing>())
}

fn stopped() -> io::Error {
    io::Error::other(Stopped)
}

/// Before an operation: an error if the run has stopped, stops here, or
/// this one fails. True if a write is to stop halfway.
pub(super) fn before(op: Op, path: &Path) -> io::Result<bool> {
    STATE.with_borrow_mut(|state| {
        let Some(state) = state else {
            return Ok(false);
        };
        if state.run.stopped {
            return Err(stopped());
        }
        let at = state.run.seen.len();
        state.current = at;
        state.run.seen.push((op, path.to_owned()));
        state.run.times.push(Instant::now());
        if let Some((when, tamper)) = &mut state.plan.tamper {
            if *when == at {
                tamper(path);
            }
        }
        match state.plan.stop {
            Some((when, When::Before)) if when == at => {
                state.run.stopped = true;
                return Err(stopped());
            }
            Some((when, When::Halfway)) if when == at && matches!(op, Op::Write | Op::Copy) => {
                return Ok(true)
            }
            _ => {}
        }
        if let Some((when, fault)) = state.plan.fail {
            if when == at {
                return Err(fault.error());
            }
        }
        if let Some((kind, fault, until)) = state.plan.fail_until {
            if kind == op && Instant::now() < until {
                return Err(fault.error());
            }
        }
        Ok(false)
    })
}

/// After an operation did what it does: writes down `done` if the plan
/// records, and stops the run here if that's the plan.
pub(super) fn after(done: impl FnOnce() -> Done) -> io::Result<()> {
    STATE.with_borrow_mut(|state| {
        let Some(state) = state else {
            return Ok(());
        };
        state.run.finished.push(state.current);
        if state.plan.record {
            state.run.done.push(done());
        }
        if state.plan.stop == Some((state.current, When::After)) {
            state.run.stopped = true;
            return Err(stopped());
        }
        if let Some((when, fault)) = state.plan.fail_after {
            if when == state.current {
                return Err(fault.error());
            }
        }
        Ok(())
    })
}

/// A write stopped halfway: the run is over.
pub(super) fn halfway() -> io::Error {
    STATE.with_borrow_mut(|state| {
        if let Some(state) = state {
            state.run.stopped = true;
        }
    });
    stopped()
}

/// Whether what's written is being kept.
pub(super) fn recording() -> bool {
    STATE.with_borrow(|state| state.as_ref().is_some_and(|state| state.plan.record))
}

/// The number a new file's writes go by.
pub(super) fn new_file() -> usize {
    STATE.with_borrow_mut(|state| {
        state.as_mut().map_or(0, |state| {
            state.files += 1;
            state.files
        })
    })
}
