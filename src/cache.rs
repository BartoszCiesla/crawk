//! Parse cache for reusing parsed `syn::File` ASTs across a single analysis run.
//!
//! [`ParseCache`] is the one place a `.rs` file is read and parsed:
//! [`ParseCache::get_or_read`] reads it (size-guarded by [`MAX_FILE_BYTES`]),
//! parses it and keeps the AST, so the same file is never read or parsed twice.
//! `Rc` is used instead of `Arc` because `syn::File` is not `Send + Sync`
//! and the analyzer is single-threaded.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use thiserror::Error;
use tracing::debug;

/// Maximum source file size accepted by the analyzer (10 MiB).
pub(crate) const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// Error returned by [`ParseCache::get_or_read`]: why a source file could not
/// be read or parsed.
///
/// A leaf error: discovery converts it into `CrateInfoError`, the parser into
/// `AnalyzerError`, keeping their variants and messages.
#[derive(Debug, Error)]
pub(crate) enum ParseSourceError {
    /// The file could not be read from disk.
    #[error("Failed to read file '{path}': {source}")]
    Io {
        /// Path to the file that could not be read.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The file exceeds [`MAX_FILE_BYTES`] and was not read.
    #[error("File too large '{path}': {size} bytes (limit {limit} bytes)")]
    TooLarge {
        /// Path to the oversized file.
        path: PathBuf,
        /// Actual file size in bytes.
        size: u64,
        /// Maximum allowed size in bytes.
        limit: u64,
    },

    /// The file is not valid Rust syntax.
    #[error("Failed to parse file '{path}': {message}")]
    Parse {
        /// Path to the file that failed to parse.
        path: PathBuf,
        /// Description of the parse error from `syn`.
        message: String,
    },
}

/// Cache mapping source file paths to their parsed `syn::File` representations.
#[derive(Clone, Default)]
pub(crate) struct ParseCache(HashMap<PathBuf, Rc<syn::File>>);

impl ParseCache {
    /// Creates an empty cache.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self(HashMap::new())
    }

    /// Returns the number of entries in the cache.
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if the cache contains no entries.
    #[must_use]
    #[allow(dead_code)]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the parsed file at `path`, reading and parsing it on first access.
    ///
    /// A cached file is returned as a clone of its `Rc`, without any I/O. A
    /// file that fails to read or parse is not cached, so the next call tries
    /// again.
    ///
    /// # Errors
    ///
    /// [`ParseSourceError::Io`] if the file cannot be read,
    /// [`ParseSourceError::TooLarge`] if it exceeds [`MAX_FILE_BYTES`],
    /// [`ParseSourceError::Parse`] if it is not valid Rust.
    pub(crate) fn get_or_read(&mut self, path: &Path) -> Result<Rc<syn::File>, ParseSourceError> {
        if let Some(cached) = self.0.get(path) {
            debug!("Cache hit: {}", path.display());
            return Ok(Rc::clone(cached));
        }
        debug!("Cache miss: {}", path.display());
        let content = read_source_file(path)?;
        let file = syn::parse_file(&content).map_err(|e| ParseSourceError::Parse {
            path: path.to_path_buf(),
            message: e.to_string(),
        })?;
        let rc = Rc::new(file);
        self.0.insert(path.to_path_buf(), Rc::clone(&rc));
        Ok(rc)
    }
}

/// Reads a source file, rejecting files larger than [`MAX_FILE_BYTES`].
fn read_source_file(path: &Path) -> Result<String, ParseSourceError> {
    let io = |source| ParseSourceError::Io {
        path: path.to_path_buf(),
        source,
    };
    let size = std::fs::metadata(path).map_err(io)?.len();
    if size > MAX_FILE_BYTES {
        return Err(ParseSourceError::TooLarge {
            path: path.to_path_buf(),
            size,
            limit: MAX_FILE_BYTES,
        });
    }
    std::fs::read_to_string(path).map_err(io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn source_file(code: &str) -> NamedTempFile {
        let mut file = NamedTempFile::new().expect("create temp file");
        file.write_all(code.as_bytes()).expect("write temp file");
        file.flush().expect("flush temp file");
        file
    }

    #[test]
    fn new_cache_is_empty() {
        let cache = ParseCache::new();
        assert!(cache.is_empty());
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn len_and_is_empty_reflect_cached_files() {
        let mut cache = ParseCache::new();
        let file = source_file("struct A;");
        cache.get_or_read(file.path()).expect("reads");
        assert_eq!(cache.len(), 1);
        assert!(!cache.is_empty());
    }

    #[test]
    fn get_or_read_does_not_reread_a_cached_path() {
        let mut cache = ParseCache::new();
        let file = source_file("pub struct Cached;");
        let path = file.path().to_path_buf();

        let first = cache.get_or_read(&path).expect("first call reads the file");
        file.close().expect("delete temp file");
        assert!(
            !path.exists(),
            "the file must be gone before the second call"
        );

        let second = cache
            .get_or_read(&path)
            .expect("second call is served from the cache");
        assert!(
            Rc::ptr_eq(&first, &second),
            "both calls must return the same Rc allocation"
        );
    }

    #[test]
    fn get_or_read_reports_io_error_with_path() {
        let mut cache = ParseCache::new();
        let path = Path::new("/nonexistent/file.rs");
        let err = cache.get_or_read(path).err().expect("read must fail");
        assert!(matches!(err, ParseSourceError::Io { path: p, .. } if p == path));
    }

    #[test]
    fn get_or_read_rejects_file_exceeding_limit() {
        let mut cache = ParseCache::new();
        let file = NamedTempFile::new().expect("create temp file");
        file.as_file()
            .set_len(MAX_FILE_BYTES + 1)
            .expect("set file length");
        let err = cache
            .get_or_read(file.path())
            .err()
            .expect("read must fail");
        assert!(matches!(
            err,
            ParseSourceError::TooLarge { path, size, limit }
                if path == file.path() && size == MAX_FILE_BYTES + 1 && limit == MAX_FILE_BYTES
        ));
    }

    #[test]
    fn get_or_read_reports_parse_error_with_path() {
        let mut cache = ParseCache::new();
        let file = source_file("fn (");
        let err = cache
            .get_or_read(file.path())
            .err()
            .expect("read must fail");
        assert!(matches!(err, ParseSourceError::Parse { path, .. } if path == file.path()));
    }

    #[test]
    fn failed_read_is_not_cached() {
        let mut cache = ParseCache::new();
        let file = source_file("fn (");
        assert!(cache.get_or_read(file.path()).is_err());
        assert!(cache.is_empty());
    }
}
