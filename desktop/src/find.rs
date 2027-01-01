//! Finds the installed `imkr`, which starts and is the server. This program
//! only shows sessions, and must never be started in its place.

use std::env;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// How to get it, as the README says.
pub const INSTALL: &str =
    "curl -fsSL https://raw.githubusercontent.com/bastianhenneberg/imkr/main/install.sh | sh";

pub fn imkr() -> Option<PathBuf> {
    imkr_in(
        env::var_os("PATH").as_deref(),
        env::home_dir().as_deref(),
        env::current_exe().ok().as_deref(),
    )
}

/// Where the command above puts it.
pub fn usual() -> Option<PathBuf> {
    Some(env::home_dir()?.join(".local/bin/imkr"))
}

/// Started from the desktop's menu, `PATH` may lack the folders imkr is
/// installed in, so those come after it. Only whole paths count: one from
/// the folder this was started in could be anybody's.
fn imkr_in(path: Option<&OsStr>, home: Option<&Path>, own: Option<&Path>) -> Option<PathBuf> {
    let listed = path.into_iter().flat_map(env::split_paths);
    let usual = home
        .into_iter()
        .flat_map(|home| [home.join(".local/bin"), home.join(".cargo/bin")]);
    let own = own.and_then(|own| own.canonicalize().ok());
    listed
        .chain(usual)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("imkr"))
        .find(|file| runs(file) && file.canonicalize().ok() != own)
}

fn runs(file: &Path) -> bool {
    file.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::imkr_in;
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};

    fn program(dir: &Path, mode: u32) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let file = dir.join("imkr");
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        file
    }

    #[test]
    fn imkr_is_found_where_it_is_installed_and_is_never_this_program() {
        let root = crate::testdir("find");
        let home = root.join("home");
        let listed = root.join("bin");
        let path = Some(listed.as_os_str());
        let found = |path: Option<&OsStr>| imkr_in(path, Some(&home), None);
        assert_eq!(found(path), None, "nowhere");

        let cargo = program(&home.join(".cargo/bin"), 0o755);
        assert_eq!(found(path), Some(cargo.clone()), "not on PATH");
        let local = program(&home.join(".local/bin"), 0o755);
        assert_eq!(found(None), Some(local.clone()));
        program(&listed, 0o644);
        assert_eq!(found(path), Some(local.clone()), "one that does not run");
        let first = program(&listed, 0o755);
        assert_eq!(found(path), Some(first.clone()), "PATH comes first");

        // This program under imkr's name, also by a link.
        let own = imkr_in(path, Some(&home), Some(&first));
        assert_eq!(own, Some(local.clone()));
        fs::remove_file(&first).unwrap();
        symlink(&local, &first).unwrap();
        assert_eq!(imkr_in(path, Some(&home), Some(&local)), Some(cargo));
    }

    /// What lies in the folder the program was started from is not run.
    #[test]
    fn a_folder_named_in_passing_does_not_count() {
        let bin = crate::testdir("find-passing");
        program(&bin, 0o755);
        let here = std::env::current_dir().unwrap();
        let up: PathBuf = here.components().skip(1).map(|_| "..").collect();
        let passing = up.join(bin.strip_prefix("/").unwrap());
        assert!(passing.join("imkr").is_file(), "{}", passing.display());
        assert_eq!(imkr_in(Some(passing.as_os_str()), None, None), None);
        assert!(imkr_in(Some(bin.as_os_str()), None, None).is_some());
    }
}
