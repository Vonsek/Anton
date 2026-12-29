//! Every change to files that `swap` makes. The tests write each one down here, and play them back to
//! see what a power cut leaves.
use super::*;
use std::io;

#[cfg(test)]
use super::tests::power::{push, tree, Did};

macro_rules! tell {
    ($($did:tt)*) => {
        #[cfg(test)]
        push(Did::$($did)*);
    };
}

pub(super) fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    fs::rename(&from, &to)?;
    tell!(Moved(from.as_ref().to_owned(), to.as_ref().to_owned()));
    Ok(())
}

/// Moves a file or a folder to a name that is free. Unlike a rename it can never replace anything.
#[cfg(windows)]
pub(super) fn move_free(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    // Rust does this in its own calls. Without it Windows does not find a path over 260 characters.
    let long = |path: &Path| -> io::Result<Vec<u16>> {
        let full = std::path::absolute(path)?;
        let (start, skip) = match full.components().next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Disk(_) => (r"\\?\", 0),
                Prefix::UNC(..) => (r"\\?\UNC", 1),
                _ => ("", 0),
            },
            _ => ("", 0),
        };
        Ok(start.encode_utf16().chain(full.as_os_str().encode_wide().skip(skip)).chain([0]).collect())
    };
    let (old, new) = (long(from)?, long(to)?);
    // SAFETY: both paths end with a zero and live for the whole call.
    if unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), 0) } == 0 { return Err(io::Error::last_os_error()); }
    tell!(Moved(from.to_owned(), to.to_owned()));
    Ok(())
}

#[cfg(unix)]
pub(super) fn move_free(from: &Path, to: &Path) -> io::Result<()> {
    if swap::is_folder(from) {
        // Here a folder only ever takes the place of an empty one.
        if exists(to) { return Err(io::ErrorKind::AlreadyExists.into()); }
        return rename(from, to);
    }
    match fs::hard_link(from, to) {
        Ok(()) => swap::step(),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e),
        // Some disks have no hard links. An empty file of ours then takes the name first.
        Err(_) => {
            File::create_new(to)?;
            return rename(from, to).inspect_err(|_| { fs::remove_file(to).ok(); });
        }
    }
    fs::remove_file(from)?;
    tell!(Moved(from.to_owned(), to.to_owned()));
    Ok(())
}

pub(super) fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    fs::remove_file(&path)?;
    tell!(Removed(path.as_ref().to_owned()));
    Ok(())
}

pub(super) fn remove_dir(path: impl AsRef<Path>) -> io::Result<()> {
    fs::remove_dir(&path)?;
    tell!(NoFolder(path.as_ref().to_owned()));
    Ok(())
}

pub(super) fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    #[cfg(test)]
    let inside = tree(path.as_ref());
    fs::remove_dir_all(&path)?;
    #[cfg(test)]
    inside.into_iter().rev().for_each(|(path, folder)| push(if folder { Did::NoFolder(path) } else { Did::Removed(path) }));
    Ok(())
}

/// Fails when it is there already.
pub(super) fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    fs::create_dir(&path)?;
    tell!(Folder(path.as_ref().to_owned()));
    Ok(())
}

pub(super) fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    #[cfg(test)]
    let new: Vec<PathBuf> = path.as_ref().ancestors().take_while(|p| !p.exists()).map(Path::to_owned).collect();
    fs::create_dir_all(&path)?;
    #[cfg(test)]
    new.into_iter().rev().for_each(|path| push(Did::Folder(path)));
    Ok(())
}

pub(super) fn write(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    fs::write(&path, &bytes)?;
    tell!(Wrote(path.as_ref().to_owned(), bytes.as_ref().to_vec()));
    Ok(())
}

/// Waits until the bytes of a file are on the disk. `name` says for the tests which one of them it is.
pub(super) fn flush(name: &'static str, path: &Path) -> io::Result<()> {
    File::options().write(true).open(path)?.sync_all()?;
    tell!(Flushed(name, path.to_owned()));
    #[cfg(not(test))]
    let _ = name;
    Ok(())
}

/// The same for many files, eight at a time. One by one some thousand files take seconds.
pub(super) fn flush_all(name: &'static str, paths: &[&Path]) -> io::Result<()> {
    std::thread::scope(|s| {
        let work: Vec<_> = paths.chunks(paths.len().div_ceil(8).max(1))
            .map(|part| s.spawn(move || part.iter().try_for_each(|path| File::options().write(true).open(path)?.sync_all()))).collect();
        work.into_iter().try_for_each(|w| w.join().unwrap_or_else(|_| Err(io::Error::other("a flush stopped"))))
    })?;
    #[cfg(test)]
    paths.iter().for_each(|path| push(Did::Flushed(name, path.to_path_buf())));
    #[cfg(not(test))]
    let _ = name;
    Ok(())
}

/// Waits until everything that has got, changed or lost its name on a disk so far is there for good. A flush
/// of any file does that. This one has no name any more by then, so nothing is left of it.
pub(super) fn on_disk(name: &'static str, probe: &Path) -> io::Result<()> {
    let mut file = File::create(probe)?;
    file.write_all(b"anton\n")?;
    tell!(Wrote(probe.to_owned(), b"anton\n".to_vec()));
    remove_file(probe)?;
    file.sync_all()?;
    tell!(Flushed(name, probe.to_owned()));
    #[cfg(not(test))]
    let _ = name;
    Ok(())
}
