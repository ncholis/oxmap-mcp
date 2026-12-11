//! Parallel source file discovery that respects `.gitignore`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ignore::{WalkBuilder, WalkState};

use super::language::Lang;

/// Files larger than this are skipped: they are almost always generated or vendored.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Returns every supported source file under `root`, sorted for stable output.
///
/// Hidden files and anything matched by `.gitignore`, `.ignore` or the global git
/// excludes are skipped, with or without a git repository.
pub fn discover(root: &Path) -> Vec<PathBuf> {
    let found = Mutex::new(Vec::new());
    WalkBuilder::new(root)
        .require_git(false)
        .build_parallel()
        .run(|| {
            Box::new(|entry| {
                let Ok(entry) = entry else {
                    return WalkState::Continue;
                };
                let is_file = entry.file_type().is_some_and(|t| t.is_file());
                let small = entry.metadata().is_ok_and(|m| m.len() <= MAX_FILE_BYTES);
                if is_file && small && Lang::from_path(entry.path()).is_some() {
                    found
                        .lock()
                        .expect("walker mutex poisoned")
                        .push(entry.into_path());
                }
                WalkState::Continue
            })
        });
    let mut files = found.into_inner().expect("walker mutex poisoned");
    files.sort();
    files
}
