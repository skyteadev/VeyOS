//! VDFS Path Parsing, Normalization, and Tokenization.
//!
//! Compliant with VeyOS-native hierarchical path layout.

use crate::vdfs::dir::VDFS_NAME_MAX;

/// Iterator over non-empty path components separated by `/`.
pub struct PathComponents<'a> {
    remaining: &'a str,
}

impl<'a> PathComponents<'a> {
    pub fn new(path: &'a str) -> Self {
        Self {
            remaining: path.trim_start_matches('/'),
        }
    }
}

impl<'a> Iterator for PathComponents<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.remaining.is_empty() {
            if let Some(slash_idx) = self.remaining.find('/') {
                let comp = &self.remaining[..slash_idx];
                self.remaining = self.remaining[slash_idx + 1..].trim_start_matches('/');
                if !comp.is_empty() {
                    return Some(comp);
                }
            } else {
                let comp = self.remaining;
                self.remaining = "";
                if !comp.is_empty() {
                    return Some(comp);
                }
            }
        }
        None
    }
}

/// Split a full path into (parent_path_opt, basename).
/// e.g. "/usrs/guest/file.txt" -> (Some("/usrs/guest"), "file.txt")
/// e.g. "file.txt" -> (None, "file.txt")
/// e.g. "/" -> (None, "")
pub fn split_path(path: &str) -> (Option<&str>, &str) {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return (None, "");
    }
    if let Some(last_slash) = trimmed.rfind('/') {
        let parent = &trimmed[..last_slash];
        let basename = &trimmed[last_slash + 1..];
        let effective_parent = if parent.is_empty() { "/" } else { parent };
        (Some(effective_parent), basename)
    } else {
        (None, trimmed)
    }
}

/// Validate if a single path component is valid (not empty, <= VDFS_NAME_MAX, no invalid characters).
pub fn is_valid_component(name: &str) -> bool {
    !name.is_empty() && name.len() <= VDFS_NAME_MAX && !name.contains('/')
}
