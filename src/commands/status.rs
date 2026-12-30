//! # Git Status Command Implementation
//!
//! This module implements the `grit status` porcelain command, which shows the
//! current state of the working directory, staging area, and repository. It
//! provides a comprehensive view of changes, untracked files, and repository status.
//!
//! ## Overview
//!
//! The status command displays:
//! - Current branch or detached HEAD header
//! - Changes staged for commit (index vs HEAD)
//! - Changes not staged for commit (working directory vs index)
//! - Untracked files not ignored by `.gritignore`
//!
//! ## Command Usage
//!
//! ```bash
//! grit status
//! ```
//!
//! ## Key Components
//!
//! - `show_status()`: Orchestrates index, HEAD, and working tree comparison
//! - Ignore pattern filtering via `.gritignore`

use crate::error::GritError;
use crate::plumbing::checkout::parse_tree_entries;
use crate::plumbing::commits::get_current_commit;
use crate::plumbing::ignores::{is_ignored, load_ignore_patterns};
use crate::plumbing::index::read_index;
use crate::plumbing::objects::read_object;
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Show the status of the working directory and staging area
///
/// Displays information about staged changes, unstaged changes, and untracked files.
/// This mimics the behavior of `git status` by comparing the working directory,
/// index (staging area), and HEAD commit.
///
/// # Arguments
///
/// * `repo_root` - The root directory of the Git repository
///
/// # Returns
///
/// Returns `Ok(())` after printing the status information.
///
/// # Errors
///
/// Returns `GritError` if:
/// - The repository is not initialized
/// - Index cannot be read
/// - HEAD commit cannot be read
/// - Tree objects cannot be parsed
///
/// # Output Format
///
/// The output includes three sections:
/// - **Changes to be committed**: Files staged for commit (index vs HEAD)
/// - **Changes not staged for commit**: Modified files (working vs index)
/// - **Untracked files**: New files not in index
///
/// If there are no changes, displays "nothing to commit, working tree clean".
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
/// use grit::commands::status::show_status;
///
/// let repo_root = Path::new("/path/to/repo");
/// show_status(repo_root).unwrap();
/// ```
///
/// Example output:
/// ```text
/// Changes to be committed:
///   new file: README.md
///   modified: src/main.rs
///
/// Changes not staged for commit:
///   modified: Cargo.toml
///
/// Untracked files:
///   notes.txt
/// ```
pub fn show_status(repo_root: &Path) -> Result<(), GritError> {
    let index = read_index(repo_root)?;
    let ignore_patterns = load_ignore_patterns(repo_root);
    let head_tree_entries = get_head_tree_entries(repo_root)?;

    let mut head_hashes = HashMap::new();
    for entry in head_tree_entries {
        head_hashes.insert(entry.name, entry.hash);
    }

    let mut working_files = HashMap::new();
    collect_working_files(repo_root, &mut working_files, repo_root)?;

    let mut staged_changes = Vec::new();
    let mut unstaged_changes = Vec::new();
    let mut untracked_files = Vec::new();

    // Staged changes: index vs HEAD
    for entry in &index.entries {
        let path = &entry.path;
        let head_hash = head_hashes.get(path).cloned();

        if head_hash != Some(entry.hash) {
            let change_type = if head_hash.is_none() {
                "new file:"
            } else {
                "modified:"
            };
            staged_changes.push(format!("{} {}", change_type, path));
        }
    }

    // Unstaged changes: working directory vs index
    for entry in &index.entries {
        let path = &entry.path;

        if let Some(working_hash) = working_files.get(path) {
            if *working_hash != entry.hash {
                unstaged_changes.push(format!("modified: {}", path));
            }
        } else {
            unstaged_changes.push(format!("deleted: {}", path));
        }
    }

    for path in working_files.keys() {
        if !index.entries.iter().any(|e| &e.path == path) {
            untracked_files.push(path.clone());
        }
    }

    untracked_files.retain(|path| !is_ignored(Path::new(path), &ignore_patterns));

    // Display branch header
    let head_path = repo_root.join(".grit").join("HEAD");
    if head_path.exists() {
        let head_content = fs::read_to_string(&head_path)?;
        let head_content = head_content.trim();
        if let Some(branch_name) = head_content.strip_prefix("ref: refs/heads/") {
            println!("On branch {}", branch_name);
            let branch_ref = repo_root
                .join(".grit")
                .join("refs")
                .join("heads")
                .join(branch_name);
            if !branch_ref.exists() {
                println!("\nNo commits yet\n");
            }
        } else if let Some(ref_name) = head_content.strip_prefix("ref: ") {
            println!("On ref {}", ref_name);
        } else {
            let short = if head_content.len() >= 7 {
                &head_content[..7]
            } else {
                head_content
            };
            println!("HEAD detached at {}", short);
        }
    }

    // Display results
    if !staged_changes.is_empty() {
        println!("Changes to be committed:");
        for change in &staged_changes {
            println!("  {}", change);
        }
        println!();
    }

    if !unstaged_changes.is_empty() {
        println!("Changes not staged for commit:");
        for change in &unstaged_changes {
            println!("  {}", change);
        }
        println!();
    }

    if !untracked_files.is_empty() {
        println!("Untracked files:");
        for file in &untracked_files {
            println!("  {}", file);
        }
        println!();
    }

    if staged_changes.is_empty() && unstaged_changes.is_empty() && untracked_files.is_empty() {
        println!("nothing to commit, working tree clean");
    }

    Ok(())
}

/// Retrieve the tree entries referenced by the current HEAD commit.
///
/// Handles symbolic HEADs (e.g., "ref: refs/heads/main") as well as direct
/// hash references. If there are no commits yet, returns an empty vector.
fn get_head_tree_entries(
    repo_root: &Path,
) -> Result<Vec<crate::plumbing::checkout::TreeEntry>, GritError> {
    let head_commit = get_current_commit(repo_root)?;

    if let Some(commit_hash) = head_commit {
        let commit_obj = read_object(&commit_hash, repo_root)?;
        let commit_content = String::from_utf8_lossy(&commit_obj.content);

        let tree_line = commit_content
            .lines()
            .find(|line| line.starts_with("tree "))
            .ok_or(GritError::repo("Invalid commit format"))?;
        let tree_hash = &tree_line[5..];

        let tree_obj = read_object(tree_hash, repo_root)?;
        parse_tree_entries(&tree_obj.content)
    } else {
        Ok(Vec::new())
    }
}

/// Walk the working directory and collect a mapping from repository-relative
/// path to the computed blob SHA-1 hash for the file contents.
///
/// This is used by `status` to compare the working tree against the index and HEAD.
fn collect_working_files(
    dir: &Path,
    files: &mut HashMap<String, [u8; 20]>,
    repo_root: &Path,
) -> Result<(), GritError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();

        // Skip the .grit directory
        if path.file_name().is_some_and(|n| n == ".grit") {
            continue;
        }

        if path.is_dir() {
            collect_working_files(&path, files, repo_root)?;
        } else if path.is_file() {
            let content = fs::read(&path)?;

            // Git hashes the header "blob <len>\0" followed by file contents.
            let header = format!("blob {}\0", content.len());
            let mut hasher = Sha1::new();
            hasher.update(header.as_bytes());
            hasher.update(&content);
            let hash = hasher.finalize();

            let mut hash_array = [0u8; 20];
            hash_array.copy_from_slice(&hash);

            let relative_path = path
                .strip_prefix(repo_root)
                .map_err(|_| GritError::file_outside_repo(path.to_path_buf()))?
                .to_string_lossy()
                .to_string();

            files.insert(relative_path, hash_array);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn setup_test_repo() -> TempDir {
        let temp_dir = TempDir::new().unwrap();
        let repo_root = temp_dir.path();
        crate::repository::initialize_repo(repo_root).unwrap();
        temp_dir
    }

    #[test]
    fn test_status_clean_repo() {
        let temp_dir = setup_test_repo();
        let repo_root = temp_dir.path();
        show_status(repo_root).unwrap();
    }

    #[test]
    fn test_status_with_untracked_file() {
        let temp_dir = setup_test_repo();
        let repo_root = temp_dir.path();
        fs::write(repo_root.join("untracked.txt"), b"content").unwrap();
        show_status(repo_root).unwrap();
    }

    #[test]
    fn test_status_with_ignored_files() {
        let temp_dir = setup_test_repo();
        let repo_root = temp_dir.path();

        fs::write(repo_root.join(".gritignore"), "*.tmp\nbuild/\n").unwrap();
        fs::write(repo_root.join("tracked.txt"), b"content").unwrap();
        fs::write(repo_root.join("untracked.txt"), b"content").unwrap();
        fs::write(repo_root.join("ignored.tmp"), b"temp content").unwrap();
        fs::create_dir(repo_root.join("build")).unwrap();
        fs::write(repo_root.join("build/file.txt"), b"build content").unwrap();

        show_status(repo_root).unwrap();
    }
}
