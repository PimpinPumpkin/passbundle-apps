//! The calls on Apple systems, Linux, and Android. A folder is opened once,
//! as a folder that isn't a link (`O_DIRECTORY | O_NOFOLLOW`), and every
//! call after that names a file in it (`openat`, `mkdirat`, `fstatat`,
//! `linkat`, `renameat`, `unlinkat`), so nothing reaches past it, even if a
//! folder is swapped for a link partway through. A file is opened with
//! `O_NOFOLLOW`, and has to be a plain file.
//!
//! The `unsafe` is the C calls themselves, each given names that are
//! NUL-terminated and outlive the call, and a folder that's open.

use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::Path;

use super::{not_ours, How, Kind};

/// An open folder.
pub(super) struct Folder(OwnedFd);

/// A name or path as the calls take it.
fn c_text(text: &OsStr) -> io::Result<CString> {
    CString::new(text.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

/// The OS's error where a call answers -1.
fn checked(answer: libc::c_int) -> io::Result<libc::c_int> {
    if answer == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(answer)
    }
}

/// `O_NOFOLLOW` refuses a link with ELOOP, `O_DIRECTORY` a file where a
/// folder should be with ENOTDIR, and writing refuses a folder where a file
/// should be with EISDIR: none is the core's.
fn refused_as_not_ours(error: io::Error) -> io::Error {
    match error.raw_os_error() {
        Some(libc::ELOOP | libc::ENOTDIR | libc::EISDIR) => not_ours(),
        _ => error,
    }
}

const AS_FOLDER: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

/// A folder the person chose: its path as they gave it, links on the way
/// included.
const AS_CHOSEN: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;

/// Makes a folder at a path, 0700.
pub(super) fn make_folder(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(path)
}

/// Flushes a folder by its path (the app's own, which may be reached
/// through a link the person made): `sync_all`, which is `F_FULLFSYNC` on
/// Apple systems and `fsync` on Linux.
pub(super) fn flush_path(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

impl Folder {
    pub(super) fn open(path: &Path) -> io::Result<Folder> {
        let path = c_text(path.as_os_str())?;
        // SAFETY: `path` is NUL-terminated and outlives the call.
        let fd = checked(unsafe { libc::open(path.as_ptr(), AS_FOLDER) })
            .map_err(refused_as_not_ours)?;
        Folder::own(fd)
    }

    /// The folder at `path` the person chose to save a backup in, whoever's
    /// it is: never made private, or changed at all.
    pub(super) fn open_chosen(path: &Path) -> io::Result<Folder> {
        let path = c_text(path.as_os_str())?;
        // SAFETY: `path` is NUL-terminated and outlives the call.
        let fd = checked(unsafe { libc::open(path.as_ptr(), AS_CHOSEN) })?;
        // SAFETY: `fd` was just opened, and nothing else owns it.
        Ok(Folder(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    pub(super) fn open_at(&self, name: &OsStr) -> io::Result<Folder> {
        let name = c_text(name)?;
        // SAFETY: `self.0` is an open folder, and `name` is NUL-terminated
        // and outlives the call.
        let fd = checked(unsafe { libc::openat(self.0.as_raw_fd(), name.as_ptr(), AS_FOLDER) })
            .map_err(refused_as_not_ours)?;
        Folder::own(fd)
    }

    /// A folder just opened, if it's the person's own.
    fn own(fd: libc::c_int) -> io::Result<Folder> {
        // SAFETY: `fd` was just opened, and nothing else owns it.
        let folder = Folder(unsafe { OwnedFd::from_raw_fd(fd) });
        // SAFETY: geteuid has no preconditions and can't fail.
        if folder.file()?.metadata()?.uid() != unsafe { libc::geteuid() } {
            return Err(not_ours());
        }
        Ok(folder)
    }

    /// The folder as a `File`, for what the standard library does with one.
    fn file(&self) -> io::Result<File> {
        Ok(File::from(self.0.try_clone()?))
    }

    pub(super) fn keep_private(&self) -> io::Result<()> {
        let file = self.file()?;
        if file.metadata()?.mode() & 0o7777 != 0o700 {
            file.set_permissions(fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    pub(super) fn make_at(&self, name: &OsStr) -> io::Result<()> {
        let name = c_text(name)?;
        // SAFETY: as in `open_at`.
        checked(unsafe { libc::mkdirat(self.0.as_raw_fd(), name.as_ptr(), 0o700) })?;
        Ok(())
    }

    pub(super) fn kind_at(&self, name: &OsStr) -> io::Result<Kind> {
        let name = c_text(name)?;
        let mut stat = MaybeUninit::<libc::stat>::uninit();
        // SAFETY: as in `open_at`; `stat` has room for what fstatat writes.
        let answer = unsafe {
            libc::fstatat(
                self.0.as_raw_fd(),
                name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        match checked(answer) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Kind::Missing),
            Err(error) => return Err(error),
        }
        // SAFETY: fstatat succeeded, so it filled `stat`.
        let mode = unsafe { stat.assume_init() }.st_mode & libc::S_IFMT;
        Ok(match mode {
            libc::S_IFREG => Kind::File,
            libc::S_IFDIR => Kind::Folder,
            _ => Kind::Other,
        })
    }

    pub(super) fn open_file_at(&self, name: &OsStr, how: How) -> io::Result<File> {
        use libc::{
            O_CLOEXEC, O_CREAT, O_EXCL, O_NOFOLLOW, O_NONBLOCK, O_RDONLY, O_RDWR, O_WRONLY,
        };
        // O_NONBLOCK, so a pipe left at the name can't make the open wait;
        // it changes nothing for a plain file.
        let flags = match how {
            How::Read => O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC,
            How::New => O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
            How::NewToReadBack => O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
            How::Lock => O_RDWR | O_CREAT | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC,
        };
        let name = c_text(name)?;
        // SAFETY: as in `open_at`. The mode is the argument openat reads
        // when O_CREAT is set, passed as C passes a mode_t to it.
        let fd = checked(unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                name.as_ptr(),
                flags,
                0o600 as libc::c_uint,
            )
        })
        .map_err(refused_as_not_ours)?;
        // SAFETY: `fd` was just opened, and nothing else owns it.
        let file = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        if !file.metadata()?.is_file() {
            return Err(not_ours());
        }
        Ok(file)
    }

    /// Whether `name` is the file `file` is: a plain file on the same
    /// device with the same inode. Opened to look, never followed.
    pub(super) fn is_same_file(&self, name: &OsStr, file: &File) -> io::Result<bool> {
        let there = match self.open_file_at(name, How::Read) {
            Ok(there) => there.metadata()?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) if super::is_not_ours(&error) => return Ok(false),
            Err(error) => return Err(error),
        };
        let mine = file.metadata()?;
        Ok(there.dev() == mine.dev() && there.ino() == mine.ino())
    }

    pub(super) fn link_at(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let (from, to) = (c_text(from)?, c_text(to)?);
        let at = self.0.as_raw_fd();
        // SAFETY: as in `open_at`. No AT_SYMLINK_FOLLOW: a link is never
        // followed (and `from` has been looked at already).
        checked(unsafe { libc::linkat(at, from.as_ptr(), at, to.as_ptr(), 0) })?;
        Ok(())
    }

    pub(super) fn rename_at(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let (from, to) = (c_text(from)?, c_text(to)?);
        let at = self.0.as_raw_fd();
        // SAFETY: as in `open_at`.
        checked(unsafe { libc::renameat(at, from.as_ptr(), at, to.as_ptr()) })?;
        Ok(())
    }

    pub(super) fn remove_at(&self, name: &OsStr, folder: bool) -> io::Result<()> {
        let name = c_text(name)?;
        let flags = if folder { libc::AT_REMOVEDIR } else { 0 };
        // SAFETY: as in `open_at`.
        checked(unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), flags) })?;
        Ok(())
    }

    /// `sync_all` on the folder itself: `fcntl(F_FULLFSYNC)` on Apple
    /// systems, `fsync` on Linux. `after` is Windows'.
    pub(super) fn flush(&self, _after: Option<&OsStr>) -> io::Result<()> {
        self.file()?.sync_all()
    }

    /// Every name in the folder at `path`, which has to still be this one
    /// before and after: a folder swapped in meanwhile stops it.
    pub(super) fn names(&self, path: &Path) -> io::Result<Vec<OsString>> {
        let mine = self.file()?.metadata()?;
        let same = |path: &Path| {
            fs::symlink_metadata(path)
                .map(|it| it.is_dir() && it.dev() == mine.dev() && it.ino() == mine.ino())
        };
        if !same(path)? {
            return Err(not_ours());
        }
        let names = fs::read_dir(path)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        if !same(path)? {
            return Err(not_ours());
        }
        Ok(names)
    }
}

pub(super) fn is_sharing_violation(_error: &io::Error) -> bool {
    false
}

/// On Linux and Android: the file's pages, clean once it's flushed, are
/// dropped from memory, so reading it again comes from the disk.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn drop_cache(file: &File) {
    // SAFETY: `file` is open. It's only advice: its answer changes nothing
    // here, since every byte read back is compared either way.
    unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
}

/// Apple systems have no call that drops a file from memory, so what's
/// read back may come from it.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(super) fn drop_cache(_file: &File) {}
