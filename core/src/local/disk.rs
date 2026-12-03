//! Every file operation a local vault's folder is kept with, and nothing
//! else in the core touches the disk for one (the meta repo's DESIGN.md,
//! "The order of the calls, on each system"): opening a folder, looking at
//! a name, making a folder or a file, writing, flushing, reading, a second
//! name for a file, copying, renaming, flushing a folder, deleting, and the
//! lock. None of them follows a link. Each system's own calls are in
//! `unix.rs` and `windows.rs`, and their `unsafe` stays there.
//!
//! In the unit tests, and only there (`layer.rs` is `#[cfg(test)]`), a layer
//! sits under each operation: it can stop the run before or after any of
//! them, or halfway through a write, make one fail, change a file just
//! before one, and write down what each did.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(test)]
pub(super) mod layer;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as sys;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as sys;

#[cfg(test)]
use layer::{Done, Op};

/// How long Windows' sharing violations are waited out: something holding a
/// file open without sharing it, as antivirus and backup programs do.
const SHARING_WAIT: Duration = Duration::from_secs(2);
const SHARING_TRY: Duration = Duration::from_millis(50);

/// How often a held lock is tried again.
const LOCK_TRY: Duration = Duration::from_millis(25);

/// What's at a name. Nothing is followed to find out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Missing,
    File,
    Folder,
    /// A link, a junction or other reparse point, a pipe, a device: never
    /// opened, followed, renamed over, or deleted.
    Other,
}

/// How a file is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Read,
    /// Made new, 0600, where nothing has the name.
    New,
    /// Made new, as `New`, and read back through the same handle: a backup
    /// (backups.rs).
    NewToReadBack,
    /// Made if it isn't there, 0600, and never written.
    Lock,
}

/// Something that isn't the core's where one of its names is: a link, a
/// junction, a folder where a file should be, or a folder that isn't the
/// person's.
#[derive(Debug)]
struct NotOurs;

impl fmt::Display for NotOurs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not PassBundle's")
    }
}

impl std::error::Error for NotOurs {}

fn not_ours() -> io::Error {
    io::Error::other(NotOurs)
}

/// Whether an operation stopped at something that isn't the core's.
pub(super) fn is_not_ours(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<NotOurs>())
}

/// Whether Windows refused because something else has the file open.
fn is_sharing_violation(error: &io::Error) -> bool {
    #[cfg(test)]
    if layer::is_sharing(error) {
        return true;
    }
    sys::is_sharing_violation(error)
}

/// A folder that's open: every operation names a file in it.
pub(super) struct Folder {
    path: PathBuf,
    sys: sys::Folder,
}

impl Folder {
    /// The folder at `path`, which mustn't be a link and must be the
    /// person's own. Nothing about it changes.
    pub(super) fn open(path: &Path) -> io::Result<Folder> {
        Ok(Folder {
            path: path.to_owned(),
            sys: sys::Folder::open(path)?,
        })
    }

    /// The folder at `path` the person chose to save a backup in: reached as
    /// its path says, a link the person made on the way included, and
    /// whoever's it is. Nothing about it changes. Every call after this
    /// names a file in it, as in any other `Folder`.
    pub(super) fn open_chosen(path: &Path) -> io::Result<Folder> {
        Ok(Folder {
            path: path.to_owned(),
            sys: sys::Folder::open_chosen(path)?,
        })
    }

    /// As `open`, made first (0700) if it isn't there; and whether it was.
    pub(super) fn open_or_make(path: &Path) -> io::Result<(Folder, bool)> {
        match Folder::open(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            opened => return opened.map(|folder| (folder, false)),
        }
        #[cfg(test)]
        layer::before(Op::MakeFolder, path)?;
        let made = match sys::make_folder(path) {
            Ok(()) => true,
            // Made by someone else meanwhile: opened as it is.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
            Err(error) => return Err(error),
        };
        #[cfg(test)]
        if made {
            layer::after(|| Done::MakeFolder(path.to_owned()))?;
        }
        Ok((Folder::open(path)?, made))
    }

    /// Flushes the folder at `path`, which this doesn't open as a `Folder`
    /// (the app's own folder, above `local/`), so a folder just made in it
    /// stays made.
    pub(super) fn flush_path(path: &Path) -> io::Result<()> {
        #[cfg(test)]
        layer::before(Op::FlushFolder, path)?;
        sys::flush_path(path)?;
        #[cfg(test)]
        layer::after(|| Done::FlushFolder(path.to_owned()))?;
        Ok(())
    }

    /// A folder in this one, which mustn't be a link and must be the
    /// person's own.
    pub(super) fn folder(&self, name: impl AsRef<OsStr>) -> io::Result<Folder> {
        let name = name.as_ref();
        Ok(Folder {
            path: self.path.join(name),
            sys: self.sys.open_at(name)?,
        })
    }

    /// Closes it to everyone else (0700) if it's open to them. Nothing on
    /// Windows, where it has its folder's access list.
    pub(super) fn keep_private(&self) -> io::Result<()> {
        self.sys.keep_private()
    }

    /// What's at `name`, without following it.
    pub(super) fn kind(&self, name: impl AsRef<OsStr>) -> io::Result<Kind> {
        self.sys.kind_at(name.as_ref())
    }

    /// Every name in it. Nothing changes.
    pub(super) fn names(&self) -> io::Result<Vec<OsString>> {
        self.sys.names(&self.path)
    }

    /// Makes a folder in it (0700).
    pub(super) fn make_folder(&self, name: impl AsRef<OsStr>) -> io::Result<()> {
        let name = name.as_ref();
        #[cfg(test)]
        layer::before(Op::MakeFolder, &self.path.join(name))?;
        self.sys.make_at(name)?;
        #[cfg(test)]
        layer::after(|| Done::MakeFolder(self.path.join(name)))?;
        Ok(())
    }

    /// Opens a plain file to read it.
    pub(super) fn read(&self, name: impl AsRef<OsStr>) -> io::Result<File> {
        let name = name.as_ref();
        #[cfg(test)]
        layer::before(Op::Read, &self.path.join(name))?;
        let file = self.sys.open_file_at(name, How::Read)?;
        #[cfg(test)]
        layer::after(|| Done::Read(self.path.join(name)))?;
        Ok(file)
    }

    /// Makes a file new, 0600 from the start, where nothing has the name,
    /// not even a link.
    pub(super) fn create(&self, name: impl AsRef<OsStr>) -> io::Result<NewFile> {
        let name = name.as_ref();
        #[cfg(test)]
        let path = self.path.join(name);
        #[cfg(test)]
        layer::before(Op::Create, &path)?;
        let file = self.sys.open_file_at(name, How::New)?;
        #[cfg(test)]
        let id = layer::new_file();
        #[cfg(test)]
        layer::after(|| Done::Create(path.clone(), id))?;
        Ok(NewFile {
            file,
            #[cfg(test)]
            path,
            #[cfg(test)]
            id,
        })
    }

    /// As `create`, with the file open to be read back as well
    /// (`NewFile::reread`): a backup, in a folder others may write in, is
    /// read back through the handle that wrote it, never a name.
    pub(super) fn create_to_read_back(&self, name: impl AsRef<OsStr>) -> io::Result<NewFile> {
        let name = name.as_ref();
        #[cfg(test)]
        let path = self.path.join(name);
        #[cfg(test)]
        layer::before(Op::Create, &path)?;
        let file = self.sys.open_file_at(name, How::NewToReadBack)?;
        #[cfg(test)]
        let id = layer::new_file();
        #[cfg(test)]
        layer::after(|| Done::Create(path.clone(), id))?;
        Ok(NewFile {
            file,
            #[cfg(test)]
            path,
            #[cfg(test)]
            id,
        })
    }

    /// Deletes the file `made` is, at `name`, only while the name is still
    /// that file: on Apple systems and Linux, the same device and inode; on
    /// Windows, which can't tell without more of its own calls, while it's
    /// a plain file. Anything else at the name is left, and stops it.
    pub(super) fn remove_made(&self, name: impl AsRef<OsStr>, made: &NewFile) -> io::Result<()> {
        let name = name.as_ref();
        if !self.sys.is_same_file(name, &made.file)? {
            return Err(not_ours());
        }
        retrying(|| {
            #[cfg(test)]
            layer::before(Op::Delete, &self.path.join(name))?;
            self.sys.remove_at(name, false)
        })?;
        #[cfg(test)]
        layer::after(|| Done::Delete(self.path.join(name)))?;
        Ok(())
    }

    /// A second name for a plain file, which mustn't be there.
    pub(super) fn link(&self, from: impl AsRef<OsStr>, to: impl AsRef<OsStr>) -> io::Result<()> {
        let (from, to) = (from.as_ref(), to.as_ref());
        #[cfg(test)]
        layer::before(Op::Link, &self.path.join(to))?;
        self.sys.link_at(from, to)?;
        #[cfg(test)]
        layer::after(|| Done::Link(self.path.join(from), self.path.join(to)))?;
        Ok(())
    }

    /// Renames `from` as `to`, replacing what `to` is in one step. A sharing
    /// violation is tried again for up to 2 seconds.
    pub(super) fn rename(&self, from: impl AsRef<OsStr>, to: impl AsRef<OsStr>) -> io::Result<()> {
        let (from, to) = (from.as_ref(), to.as_ref());
        retrying(|| {
            #[cfg(test)]
            layer::before(Op::Rename, &self.path.join(to))?;
            self.sys.rename_at(from, to)
        })?;
        #[cfg(test)]
        layer::after(|| Done::Rename(self.path.join(from), self.path.join(to)))?;
        Ok(())
    }

    /// Flushes the folder, so what was made, renamed, or deleted in it stays
    /// that way past a power cut: the folder itself on Apple systems and
    /// Linux; on Windows, which can't flush a folder, the file `after`,
    /// whose last change is the one to keep (NTFS writes its log that far).
    /// Opening that file can meet a sharing violation, tried again for up
    /// to 2 seconds as a rename's is.
    pub(super) fn flush(&self, after: Option<&str>) -> io::Result<()> {
        retrying(|| {
            #[cfg(test)]
            layer::before(Op::FlushFolder, &self.path)?;
            self.sys.flush(after.map(OsStr::new))
        })?;
        #[cfg(test)]
        layer::after(|| Done::FlushFolder(self.path.clone()))?;
        Ok(())
    }

    /// Deletes a plain file, if one's there. Anything else at the name
    /// stops it, and is left. A sharing violation is tried again for up to
    /// 2 seconds.
    pub(super) fn remove(&self, name: impl AsRef<OsStr>) -> io::Result<()> {
        let name = name.as_ref();
        match self.kind(name)? {
            Kind::Missing => return Ok(()),
            Kind::File => {}
            Kind::Folder | Kind::Other => return Err(not_ours()),
        }
        retrying(|| {
            #[cfg(test)]
            layer::before(Op::Delete, &self.path.join(name))?;
            self.sys.remove_at(name, false)
        })?;
        #[cfg(test)]
        layer::after(|| Done::Delete(self.path.join(name)))?;
        Ok(())
    }

    /// Deletes an empty folder in it.
    pub(super) fn remove_folder(&self, name: impl AsRef<OsStr>) -> io::Result<()> {
        let name = name.as_ref();
        if self.kind(name)? != Kind::Folder {
            return Err(not_ours());
        }
        #[cfg(test)]
        layer::before(Op::RemoveFolder, &self.path.join(name))?;
        self.sys.remove_at(name, true)?;
        #[cfg(test)]
        layer::after(|| Done::RemoveFolder(self.path.join(name)))?;
        Ok(())
    }

    /// Takes the OS's lock on the plain file `name`, made if it isn't there,
    /// trying for up to `wait`. None if something else held it that long.
    /// It's let go when the `Lock` is dropped, or the process ends.
    pub(super) fn lock(&self, name: &str, wait: Duration) -> io::Result<Option<Lock>> {
        #[cfg(test)]
        layer::before(Op::Lock, &self.path.join(name))?;
        let file = self.sys.open_file_at(OsStr::new(name), How::Lock)?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < wait => {
                    thread::sleep(LOCK_TRY)
                }
                Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
            }
        }
        #[cfg(test)]
        layer::after(|| Done::Lock(self.path.join(name)))?;
        Ok(Some(Lock { _file: file }))
    }
}

/// Runs `call` again while it's refused by a sharing violation, for up to 2
/// seconds.
fn retrying(mut call: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let start = Instant::now();
    loop {
        match call() {
            Err(error) if is_sharing_violation(&error) && start.elapsed() < SHARING_WAIT => {
                thread::sleep(SHARING_TRY)
            }
            done => return done,
        }
    }
}

/// The OS's lock on a vault's `lock`, held until this is dropped.
pub(super) struct Lock {
    _file: File,
}

/// A file made new by `Folder::create`.
pub(super) struct NewFile {
    file: File,
    #[cfg(test)]
    path: PathBuf,
    #[cfg(test)]
    id: usize,
}

impl NewFile {
    pub(super) fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        #[cfg(test)]
        if layer::before(Op::Write, &self.path)? {
            self.file.write_all(&bytes[..bytes.len() / 2])?;
            return Err(layer::halfway());
        }
        self.file.write_all(bytes)?;
        #[cfg(test)]
        layer::after(|| Done::Write(self.id, bytes.to_vec()))?;
        Ok(())
    }

    /// Copies exactly `length` bytes from `from`, in pieces.
    pub(super) fn copy_from(&mut self, from: &mut impl Read, length: u64) -> io::Result<()> {
        #[cfg(test)]
        let half = layer::before(Op::Copy, &self.path)?;
        #[cfg(test)]
        let length = if half { length / 2 } else { length };
        #[cfg(test)]
        let mut copied = Vec::new();
        let mut piece = vec![0u8; 64 * 1024];
        let mut left = length;
        let mut from = from.take(length);
        while left > 0 {
            let read = match from.read(&mut piece) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            self.file.write_all(&piece[..read])?;
            #[cfg(test)]
            if layer::recording() {
                copied.extend_from_slice(&piece[..read]);
            }
            left -= read as u64;
        }
        #[cfg(test)]
        if half {
            return Err(layer::halfway());
        }
        #[cfg(test)]
        layer::after(|| Done::Write(self.id, copied))?;
        Ok(())
    }

    /// Writes it to the disk: `sync_all`, which is `fcntl(F_FULLFSYNC)` on
    /// Apple systems, `fsync` on Linux and Android, and `FlushFileBuffers`
    /// on Windows (Rust 1.99.0's standard library), with no weaker call
    /// tried if it fails.
    pub(super) fn flush(&mut self) -> io::Result<()> {
        #[cfg(test)]
        layer::before(Op::Flush, &self.path)?;
        self.file.sync_all()?;
        #[cfg(test)]
        layer::after(|| Done::Flush(self.id))?;
        Ok(())
    }

    /// The file from its start, through the handle that wrote it, to read it
    /// back: from the disk where the OS can be asked to (`drop_cache`). Only
    /// a file `Folder::create_to_read_back` made can be read.
    pub(super) fn reread(&mut self) -> io::Result<&mut File> {
        #[cfg(test)]
        layer::before(Op::Read, &self.path)?;
        drop_cache(&self.file);
        self.file.seek(SeekFrom::Start(0))?;
        #[cfg(test)]
        layer::after(|| Done::Read(self.path.clone()))?;
        Ok(&mut self.file)
    }
}

/// Asks the OS to forget what it has of a file in memory, so it's read from
/// the disk: on Linux and Android. Elsewhere there's no call for it.
pub(super) fn drop_cache(file: &File) {
    sys::drop_cache(file)
}
