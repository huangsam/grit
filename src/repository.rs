//! # Repository Management and Initialization Module
//!
//! This module handles Grit repository creation, management, and core operations.
//! It provides the foundation for all repository-level functionality, ensuring
//! proper directory structure, configuration, and state management.
//!
//! ## Overview
//!
//! A Grit repository follows Git's directory structure with a `.grit/` hidden
//! directory containing all version control metadata. This module manages:
//! - Repository initialization and setup
//!
//! ## Repository Structure
//!
//! ```text
//! .grit/
//! ├── HEAD          # Current branch/commit reference
//! ├── refs/         # References
//! │   └── heads/    # Local branches
//! ├── objects/      # Object database (blobs, trees, commits)
//! └── index         # Staging area (binary format)
//! ```
//!
//! ## Components
//!
//! - `Repository`: Core struct representing a repository instance
//! - `initialize_repo()`: Creates a new `.grit/` repository structure

use crate::error::GritError;
use std::fs;
use std::path::{Path, PathBuf};

/// A Grit repository rooted at a directory containing `.grit/`.
#[derive(Debug, Clone)]
pub struct Repository {
    /// Root filesystem path of the repository working tree.
    pub root: PathBuf,
}

impl Repository {
    /// Creates a new Repository instance for the given root path
    ///
    /// This constructor creates a Repository struct that represents a Grit repository
    /// located at the specified root directory. The path is stored as a PathBuf for
    /// easy manipulation throughout the codebase.
    ///
    /// # Arguments
    ///
    /// * `root` - The root directory of the Grit repository
    ///
    /// # Returns
    ///
    /// Returns a new `Repository` instance.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// use std::path::Path;
    /// use grit::repository::Repository;
    ///
    /// let repo = Repository::new(Path::new("/path/to/repo"));
    /// assert_eq!(repo.root, Path::new("/path/to/repo"));
    /// ```
    pub fn new(root: &Path) -> Self {
        Repository {
            root: root.to_path_buf(),
        }
    }
}

/// Initializes a new Grit repository by creating the standard .grit directory structure.
/// This function sets up the basic directories and files needed for a Grit repository
/// to function, including objects storage, refs, and HEAD pointer.
///
/// # Arguments
/// * `repo_root` - The root directory of the repository to initialize
///
/// # Returns
/// - `Ok(())` if the repository was successfully initialized
/// - `Err(GritError)` if directory creation fails or the repository already exists
///
/// # Errors
/// This function will return an error if:
/// - The .grit directory already exists
/// - File system permissions prevent directory creation
/// - Any I/O operation fails during setup
pub fn initialize_repo(repo_root: &Path) -> Result<(), GritError> {
    let grit_dir = repo_root.join(".grit");

    if grit_dir.exists() {
        return Err(GritError::repo("Grit repository already exists"));
    }

    fs::create_dir(&grit_dir)?;
    fs::create_dir(grit_dir.join("objects"))?;
    fs::create_dir(grit_dir.join("refs"))?;
    fs::create_dir(grit_dir.join("refs").join("heads"))?;

    fs::write(grit_dir.join("HEAD"), "ref: refs/heads/main\n")?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn setup_test_dir() -> TempDir {
        TempDir::new().unwrap()
    }

    #[test]
    fn test_initialize_repo_success() {
        let test_dir = setup_test_dir();

        let result = initialize_repo(test_dir.path());
        assert!(result.is_ok());

        assert!(test_dir.path().join(".grit").exists());
        assert!(test_dir.path().join(".grit").join("objects").exists());
        assert!(test_dir.path().join(".grit").join("refs").exists());
        assert!(
            test_dir
                .path()
                .join(".grit")
                .join("refs")
                .join("heads")
                .exists()
        );

        let head_content = fs::read_to_string(test_dir.path().join(".grit").join("HEAD")).unwrap();
        assert_eq!(head_content, "ref: refs/heads/main\n");
    }

    #[test]
    fn test_initialize_repo_already_exists() {
        let test_dir = setup_test_dir();

        let result1 = initialize_repo(test_dir.path());
        assert!(result1.is_ok());

        let result2 = initialize_repo(test_dir.path());
        assert!(result2.is_err());

        assert!(matches!(
            result2,
            Err(GritError::RepositoryError(crate::error::RepoError::General(ref m))) if m == "Grit repository already exists"
        ));
    }
}
