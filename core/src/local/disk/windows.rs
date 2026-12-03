//! The calls on Windows, through Rust's standard library. Windows has no
//! calls relative to an open folder, so each name is looked at just before
//! it's used, and any reparse point counts as a link: symbolic links,
//! junctions, and the rest (`FILE_ATTRIBUTE_REPARSE_POINT`). A file is
//! opened with `FILE_FLAG_OPEN_REPARSE_POINT`, so a link is never followed,
//! and checked again on the open handle. What's made inherits the app's
//! folder's access list, as accounts' folders do: from `%LOCALAPPDATA%`,
//! the person, SYSTEM, and the Administrators group.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::{not_ours, How, Kind};

const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const ERROR_SHARING_VIOLATION: i32 = 32;

/// A folder, by its path, looked at as it was opened.
pub(super) struct Folder(PathBuf);

fn kind_of(meta: &fs::Metadata) -> Kind {
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        Kind::Other
    } else if meta.is_dir() {
        Kind::Folder
    } else if meta.is_file() {
        Kind::File
    } else {
        Kind::Other
    }
}

pub(super) fn make_folder(path: &Path) -> io::Result<()> {
    fs::create_dir(path)
}

/// Nothing: Windows can't flush a folder. What's made in it is flushed with
/// the first file made after it ("What each flush does").
pub(super) fn flush_path(_path: &Path) -> io::Result<()> {
    Ok(())
}

impl Folder {
    pub(super) fn open(path: &Path) -> io::Result<Folder> {
        match kind_of(&fs::symlink_metadata(path)?) {
            Kind::Folder => Ok(Folder(path.to_owned())),
            _ => Err(not_ours()),
        }
    }

    /// The folder at `path` the person chose to save a backup in, as its
    /// path reaches it (a link or junction the person made on the way
    /// included).
    pub(super) fn open_chosen(path: &Path) -> io::Result<Folder> {
        if fs::metadata(path)?.is_dir() {
            Ok(Folder(path.to_owned()))
        } else {
            Err(not_ours())
        }
    }

    pub(super) fn open_at(&self, name: &OsStr) -> io::Result<Folder> {
        Folder::open(&self.0.join(name))
    }

    pub(super) fn keep_private(&self) -> io::Result<()> {
        Ok(())
    }

    pub(super) fn make_at(&self, name: &OsStr) -> io::Result<()> {
        fs::create_dir(self.0.join(name))
    }

    pub(super) fn kind_at(&self, name: &OsStr) -> io::Result<Kind> {
        match fs::symlink_metadata(self.0.join(name)) {
            Ok(meta) => Ok(kind_of(&meta)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Kind::Missing),
            Err(error) => Err(error),
        }
    }

    pub(super) fn open_file_at(&self, name: &OsStr, how: How) -> io::Result<File> {
        // A folder or a reparse point at the name isn't opened at all.
        if matches!(self.kind_at(name)?, Kind::Folder | Kind::Other) {
            return Err(not_ours());
        }
        let mut options = OpenOptions::new();
        match how {
            How::Read => options.read(true),
            How::New => options.write(true).create_new(true),
            How::NewToReadBack => options.read(true).write(true).create_new(true),
            How::Lock => options.read(true).write(true).create(true),
        };
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        let file = options.open(self.0.join(name))?;
        if kind_of(&file.metadata()?) != Kind::File {
            return Err(not_ours());
        }
        Ok(file)
    }

    /// Whether `name` is still a plain file. Windows can tell whether it's
    /// the same file only with calls of its own (`GetFileInformationByHandle`),
    /// so a name looked at just before it's used is as far as this goes, as
    /// for every name here.
    pub(super) fn is_same_file(&self, name: &OsStr, _file: &File) -> io::Result<bool> {
        Ok(self.kind_at(name)? == Kind::File)
    }

    /// `CreateHardLinkW`.
    pub(super) fn link_at(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        fs::hard_link(self.0.join(from), self.0.join(to))
    }

    /// `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`, then, if that's
    /// refused as access denied, `FileRenameInfoEx` with POSIX semantics
    /// (Rust 1.99.0's `std::fs::rename`).
    pub(super) fn rename_at(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        fs::rename(self.0.join(from), self.0.join(to))
    }

    pub(super) fn remove_at(&self, name: &OsStr, folder: bool) -> io::Result<()> {
        if folder {
            fs::remove_dir(self.0.join(name))
        } else {
            fs::remove_file(self.0.join(name))
        }
    }

    /// `FlushFileBuffers` on `after`, the file whose last change is the one
    /// to keep: NTFS writes its log at least that far. Windows has no flush
    /// for a folder short of the whole volume, which needs an administrator.
    pub(super) fn flush(&self, after: Option<&OsStr>) -> io::Result<()> {
        let Some(after) = after else {
            return Ok(());
        };
        let file = OpenOptions::new()
            .write(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.0.join(after))?;
        if kind_of(&file.metadata()?) != Kind::File {
            return Err(not_ours());
        }
        file.sync_all()
    }

    /// Every name in the folder, which has to still be a folder and not a
    /// reparse point before and after.
    pub(super) fn names(&self, path: &Path) -> io::Result<Vec<OsString>> {
        let same = |path: &Path| fs::symlink_metadata(path).map(|it| kind_of(&it) == Kind::Folder);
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

pub(super) fn is_sharing_violation(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
}

/// Windows has no call that drops a file from memory without opening it
/// unbuffered, so what's read back may come from it.
pub(super) fn drop_cache(_file: &File) {}
