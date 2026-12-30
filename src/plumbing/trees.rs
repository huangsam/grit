//! # Git Tree Object Management Module
//!
//! This module handles the creation and manipulation of Git tree objects, which represent
//! directory structures in the repository. Trees form the hierarchical structure that
//! connects files (blobs) to commits.
//!
//! ## Overview
//!
//! Tree objects store information about the contents of a directory, including filenames,
//! permissions, and references to blobs or subtrees. This module provides functionality to:
//! - Create tree objects from the current index state
//! - Parse tree object data into structured entries
//! - Build directory hierarchies from tree structures
//! - Support parallel processing for large directory trees
//!
//! ## Features
//!
//! - `TreeEntry`: Represents a single entry in a tree (file or subdirectory)
//! - `make_snapshot()`: Creates a tree from a directory path
//! - Tree serialization and deserialization functions
//! - Integration with the index for staging area snapshots
//! - Efficient sorting and deduplication of entries
//! - Buffered I/O for large tree operations
//!
//! ## Usage
//!
//! Trees are created during commit operations to capture the state of the working directory
//! at a specific point in time. They can also be used for comparing directory states.

use crate::error::GritError;
use crate::plumbing::checkout::parse_tree_entries;
use crate::plumbing::index::{Index, IndexEntry};
use crate::plumbing::objects::{ObjectType, read_object, store_object};
use std::path::Path;

/// Represents a single entry in a Git tree object.
/// Tree entries contain the metadata needed to reconstruct a directory structure,
/// including file/directory names, permissions, and content references.
#[derive(Debug, Clone)]
pub struct TreeEntry {
    /// The file mode/permissions as a string (e.g., "100644" for regular files,
    /// "40000" for directories). This follows Git's internal representation.
    pub mode: String,

    /// The name of the file or directory. This is the basename, not a full path.
    pub name: String,

    /// The 20-byte SHA-1 hash of the object this entry refers to.
    /// For files, this points to a blob object; for directories, to a tree object.
    /// Stored as raw bytes, not hex string, to match Git's internal format.
    pub hash: [u8; 20],
}

/// Creates a tree object from the Git index.
///
/// This function builds a tree structure reflecting the current state of the index.
/// It recursively constructs tree objects for subdirectories and creates a single
/// root tree object representing the entire staged file structure.
///
/// Used by `grit write-tree` and `grit commit` to create commits from the staging area.
/// The resulting tree hash can be used as the root of a commit.
///
/// # Arguments
///
/// * `index` - The Git index containing the staged files and their metadata
/// * `repo_root` - The root directory of the Git repository
///
/// # Returns
///
/// Returns `Ok(hash)` where `hash` is the 40-character hex SHA-1 hash of the created tree object.
///
/// # Errors
///
/// Returns `GritError` if:
/// - Index entries cannot be processed
/// - Tree objects cannot be stored
/// - Hash decoding fails
///
/// # Algorithm
///
/// 1. Groups index entries by directory level
/// 2. Recursively builds subtrees for directories
/// 3. Creates blob references for files
/// 4. Sorts entries lexicographically (Git standard)
/// 5. Stores the final tree object
///
/// # Examples
///
/// ```rust,no_run
/// use std::path::Path;
/// use grit::plumbing::index::read_index;
/// use grit::plumbing::trees::write_tree_from_index;
///
/// let repo_root = Path::new("/path/to/repo");
/// let index = read_index(repo_root).unwrap();
/// let tree_hash = write_tree_from_index(&index, repo_root).unwrap();
/// println!("Tree hash: {}", tree_hash);
/// ```
pub fn write_tree_from_index(index: &Index, repo_root: &Path) -> Result<String, GritError> {
    build_tree_recursive(&index.entries, 0, repo_root)
}

/// Recursively builds tree objects from a flat list of index entries.
///
/// The Git tree structure is hierarchical, but the index stores a flat list of all files.
/// This function converts that flat representation into nested tree objects by:
/// 1. Partitioning entries into groups (files at current level vs. directories)
/// 2. Recursing for each directory to create subtrees
/// 3. Caching each subtree as a Git object
/// 4. Building a tree object for the current level
///
/// # Arguments
/// * `entries` - Slice of all index entries (sorted by path)
/// * `prefix_len` - Number of characters to skip at the start of each path (for current level)
/// * `repo_root` - Root directory of the repository
///
/// # Returns
/// The hex-encoded SHA-1 hash of the created tree object for this level.
fn build_tree_recursive(
    entries: &[IndexEntry],
    prefix_len: usize,
    repo_root: &Path,
) -> Result<String, GritError> {
    let mut tree_entries = Vec::new();
    let mut i = 0;

    // Iterate through entries at the current directory level
    while i < entries.len() {
        let entry = &entries[i];
        let path = &entry.path;

        // Extract the path components relative to current directory level
        let relative_path = &path[prefix_len..];

        if let Some(slash_pos) = relative_path.find('/') {
            // This entry (and possibly others) belongs to a subdirectory
            let dir_name = &relative_path[..slash_pos];
            let full_dir_prefix = format!("{}{}/", &path[..prefix_len], dir_name);

            // Count how many entries belong to this subdirectory by finding the
            // last entry that starts with the directory prefix
            let mut j = i + 1;
            while j < entries.len() && entries[j].path.starts_with(&full_dir_prefix) {
                j += 1;
            }

            // Recursively create a tree for all entries in this subdirectory
            let subtree_hash_hex =
                build_tree_recursive(&entries[i..j], full_dir_prefix.len(), repo_root)?;
            let subtree_hash = hex::decode(&subtree_hash_hex)
                .map_err(|_| GritError::CorruptObject("Invalid hash".to_string()))?;

            let subtree_hash: [u8; 20] = subtree_hash
                .try_into()
                .map_err(|_| GritError::CorruptObject("Invalid hash length".to_string()))?;

            // Add this subdirectory as a tree entry (mode 40000 = directory)
            tree_entries.push(TreeEntry {
                mode: "40000".to_string(),
                name: dir_name.to_string(),
                hash: subtree_hash,
            });

            // Skip all entries we just processed
            i = j;
        } else {
            // This entry is a file at the current directory level (no '/'' in relative path)
            tree_entries.push(TreeEntry {
                mode: format!("{:o}", entry.mode),
                name: relative_path.to_string(),
                hash: entry.hash,
            });
            i += 1;
        }
    }

    // Sort entries by name, treating directories as if they end with '/'
    tree_entries.sort_by(|a, b| {
        let a_name = if a.mode == "40000" {
            format!("{}/", a.name)
        } else {
            a.name.clone()
        };
        let b_name = if b.mode == "40000" {
            format!("{}/", b.name)
        } else {
            b.name.clone()
        };
        a_name.cmp(&b_name)
    });

    // Format and store the tree object
    let mut content = Vec::new();
    for entry in tree_entries {
        content.extend_from_slice(format!("{} {}\0", entry.mode, entry.name).as_bytes());
        content.extend_from_slice(&entry.hash);
    }

    store_object(&content, ObjectType::Tree, repo_root)
}

/// Builds an in-memory Index from a tree object hash.
pub fn build_index_from_tree(tree_hash: &str, repo_root: &Path) -> Result<Index, GritError> {
    let mut index = Index::new();
    collect_index_entries(tree_hash, Path::new(""), &mut index, repo_root)?;
    Ok(index)
}

/// Recursively collects index entries from a tree object and its subtrees.
fn collect_index_entries(
    tree_hash: &str,
    current_path: &Path,
    index: &mut Index,
    repo_root: &Path,
) -> Result<(), GritError> {
    let tree_obj = read_object(tree_hash, repo_root)?;
    let entries = parse_tree_entries(&tree_obj.content)?;

    for entry in entries {
        let entry_path = current_path.join(&entry.name);

        if entry.mode == "40000" {
            // Directory
            let sub_tree_hash = hex::encode(entry.hash);
            collect_index_entries(&sub_tree_hash, &entry_path, index, repo_root)?;
        } else {
            // File
            let blob_hash = hex::encode(entry.hash);
            let blob_obj = read_object(&blob_hash, repo_root)?;
            let size = blob_obj.content.len() as u32;

            let index_entry = IndexEntry {
                ctime_sec: 0,
                ctime_nsec: 0,
                mtime_sec: 0,
                mtime_nsec: 0,
                dev: 0,
                ino: 0,
                mode: u32::from_str_radix(&entry.mode, 8).unwrap_or(0o100644),
                uid: 0,
                gid: 0,
                size,
                hash: entry.hash,
                flags: 0,
                path: entry_path.to_string_lossy().to_string(),
            };
            index.add_entry(index_entry);
        }
    }
    Ok(())
}

/// Creates a snapshot of a directory structure by recursively traversing it
/// and storing all files and subdirectories as Git objects.
///
/// This implements the Merkle tree concept where the hash of a directory
/// depends on the hashes of all its contents, creating a cryptographically
/// secure snapshot of the entire directory tree.
///
/// The process:
/// 1. Recursively walk the directory (ignoring .grit)
/// 2. For files: store as blobs and collect entries
/// 3. For directories: recursively create sub-trees
/// 4. Sort entries lexicographically by name
/// 5. Format and store the tree object
///
/// # Arguments
/// * `path` - The directory path to snapshot
/// * `repo_root` - The root directory of the repository
///
/// # Returns
/// * `Ok(hash)` - The 40-character hex hash of the created tree object
/// * `Err(GritError)` - If traversal or storage fails
///
/// # Validation
/// The returned hash should exactly match `git write-tree` for the same directory.
#[cfg(test)]
pub fn create_tree_for_testing(path: &Path, repo_root: &Path) -> Result<String, GritError> {
    let mut index = Index::new();
    add_to_index_recursive(path, repo_root, &mut index)?;
    write_tree_from_index(&index, repo_root)
}

#[cfg(test)]
fn add_to_index_recursive(
    path: &Path,
    repo_root: &Path,
    index: &mut Index,
) -> Result<(), GritError> {
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let file_name = entry.file_name().to_string_lossy().to_string();
        if file_name == ".grit" || file_name == "target" || file_name == ".git" {
            continue;
        }

        let file_path = entry.path();
        if file_path.is_dir() {
            add_to_index_recursive(&file_path, repo_root, index)?;
        } else if file_path.is_file() {
            let content = std::fs::read(&file_path)?;
            let hash = store_object(&content, ObjectType::Blob, repo_root)?;
            let hash_bytes = hex::decode(hash)?;
            let mut hash_array = [0u8; 20];
            hash_array.copy_from_slice(&hash_bytes);

            let index_entry =
                crate::plumbing::index::create_index_entry(&file_path, &hash_array, repo_root)?;
            index.add_entry(index_entry);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plumbing::objects::{ObjectType, read_object};
    use crate::repository::initialize_repo;
    use std::fs;
    use tempfile::TempDir;

    fn setup_test_repo() -> TempDir {
        let temp_dir = TempDir::new().unwrap();

        // Initialize repository
        initialize_repo(temp_dir.path()).unwrap();

        temp_dir
    }

    // Property-based tests
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn test_make_snapshot_with_random_files(
            files in prop::collection::vec(
                (prop::string::string_regex("[a-zA-Z0-9.-]{1,50}").unwrap()
                    .prop_filter("Exclude problematic filenames", |s| s != ".grit" && s != "target" && !s.starts_with('.')),
                 prop::collection::vec(any::<u8>(), 0..1000)),
                1..10
            ).prop_map(|mut files| {
                // Ensure unique filenames by appending index to duplicates
                let mut seen = std::collections::HashSet::new();
                for (i, (filename, _)) in files.iter_mut().enumerate() {
                    if !seen.insert(filename.to_lowercase()) {
                        *filename = format!("{}_{}", filename, i);
                    }
                }
                files
            })
        ) {
            let test_dir = setup_test_repo();

            // Create the random files
            for (filename, content) in &files {
                fs::write(test_dir.path().join(filename), content)?;
            }

            // Create tree snapshot
            let tree_hash = create_tree_for_testing(test_dir.path(), test_dir.path())?;

            // Verify tree was created
            let tree_object = read_object(&tree_hash, test_dir.path())?;
            prop_assert_eq!(tree_object.obj_type, ObjectType::Tree);

            // Parse tree entries
            let entries = crate::plumbing::checkout::parse_tree_entries(&tree_object.content)?;
            prop_assert_eq!(entries.len(), files.len());

            // Verify all files are in the tree
            let entry_names: std::collections::HashSet<_> = entries.iter().map(|e| e.name.as_str()).collect();
            let expected_names: std::collections::HashSet<_> = files.iter().map(|(name, _)| name.as_str()).collect();
            prop_assert_eq!(entry_names, expected_names);
        }
    }

    #[test]
    fn test_make_snapshot_single_file() {
        let test_dir = setup_test_repo();

        // Create a test file
        fs::write(test_dir.path().join("test.txt"), "Hello, World!").unwrap();

        // Create snapshot
        let tree_hash = create_tree_for_testing(test_dir.path(), test_dir.path()).unwrap();

        // Verify hash is 40 characters
        assert_eq!(tree_hash.len(), 40);
        assert!(tree_hash.chars().all(|c| c.is_ascii_hexdigit()));

        // Read back the tree object
        let tree_object = read_object(&tree_hash, test_dir.path()).unwrap();
        assert_eq!(tree_object.obj_type, ObjectType::Tree);

        // Tree content should contain file entry
        let content = String::from_utf8_lossy(&tree_object.content);
        assert!(content.contains("100644 test.txt"));
    }

    #[test]
    fn test_make_snapshot_multiple_files() {
        let test_dir = setup_test_repo();

        // Create multiple test files
        fs::write(test_dir.path().join("file1.txt"), "Content 1").unwrap();
        fs::write(test_dir.path().join("file2.txt"), "Content 2").unwrap();
        fs::write(test_dir.path().join("another.txt"), "Another content").unwrap();

        // Create snapshot
        let tree_hash = create_tree_for_testing(test_dir.path(), test_dir.path()).unwrap();

        // Read back the tree object
        let tree_object = read_object(&tree_hash, test_dir.path()).unwrap();
        assert_eq!(tree_object.obj_type, ObjectType::Tree);

        let content = String::from_utf8_lossy(&tree_object.content);

        // Should contain all files, sorted lexicographically
        assert!(content.contains("100644 another.txt"));
        assert!(content.contains("100644 file1.txt"));
        assert!(content.contains("100644 file2.txt"));

        // Check that entries are in sorted order by parsing the tree format
        let mut pos = 0;
        let mut entries = Vec::new();
        while pos < tree_object.content.len() {
            // Find the null byte
            if let Some(null_pos) = tree_object.content[pos..].iter().position(|&b| b == 0) {
                let entry_start = pos;
                let name_end = pos + null_pos;
                let hash_start = name_end + 1;
                let hash_end = hash_start + 20;

                if hash_end <= tree_object.content.len() {
                    let entry_str =
                        String::from_utf8_lossy(&tree_object.content[entry_start..name_end]);
                    entries.push(entry_str.to_string());
                    pos = hash_end;
                } else {
                    break;
                }
            } else {
                break;
            }
        }

        assert_eq!(entries.len(), 3);
        assert!(entries[0].starts_with("100644 another.txt"));
        assert!(entries[1].starts_with("100644 file1.txt"));
        assert!(entries[2].starts_with("100644 file2.txt"));
    }

    #[test]
    fn test_make_snapshot_with_subdirectory() {
        let test_dir = setup_test_repo();

        // Create directory structure
        fs::create_dir(test_dir.path().join("subdir")).unwrap();
        fs::write(
            test_dir.path().join("subdir").join("nested.txt"),
            "Nested content",
        )
        .unwrap();
        fs::write(test_dir.path().join("root.txt"), "Root content").unwrap();

        // Create snapshot
        let tree_hash = create_tree_for_testing(test_dir.path(), test_dir.path()).unwrap();

        // Read back the tree object
        let tree_object = read_object(&tree_hash, test_dir.path()).unwrap();
        assert_eq!(tree_object.obj_type, ObjectType::Tree);

        let content = String::from_utf8_lossy(&tree_object.content);

        // Should contain both file and directory
        assert!(content.contains("100644 root.txt"));
        assert!(content.contains("40000 subdir"));
    }

    #[test]
    fn test_make_snapshot_empty_directory() {
        let test_dir = setup_test_repo();

        // Create snapshot of empty directory
        let tree_hash = create_tree_for_testing(test_dir.path(), test_dir.path()).unwrap();

        // Read back the tree object
        let tree_object = read_object(&tree_hash, test_dir.path()).unwrap();
        assert_eq!(tree_object.obj_type, ObjectType::Tree);

        // Should be empty (only contains .grit which is ignored)
        assert!(tree_object.content.is_empty());
    }
}
