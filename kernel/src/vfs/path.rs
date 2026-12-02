//! VFS Path Canonicalization, Resolution, and Tokenization.
//!
//! Provides zero-allocation path resolution enforcing VeyOS namespace rules and root containment.

use crate::vfs::error::VfsError;

pub const MAX_PATH: usize = 256;
pub const MAX_NAME: usize = 54;

/// Normalize a path string given an optional CWD, expanding `~`, `.`, and `..` into a canonical absolute path.
pub fn normalize_path<'a>(
    path: &str,
    cwd: &str,
    out_buf: &'a mut [u8; MAX_PATH],
) -> Result<&'a str, VfsError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(VfsError::InvalidPath);
    }

    let mut temp = [0u8; MAX_PATH];
    let temp_len: usize;

    // 1. Expand `~` to `/usrs/guest`
    if trimmed == "~" {
        let guest_home = b"/usrs/guest";
        out_buf[..guest_home.len()].copy_from_slice(guest_home);
        return core::str::from_utf8(&out_buf[..guest_home.len()])
            .map_err(|_| VfsError::InvalidPath);
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        let prefix = b"/usrs/guest/";
        if prefix.len() + rest.len() >= MAX_PATH {
            return Err(VfsError::NameTooLong);
        }
        temp[..prefix.len()].copy_from_slice(prefix);
        temp[prefix.len()..prefix.len() + rest.len()].copy_from_slice(rest.as_bytes());
        temp_len = prefix.len() + rest.len();
    } else if trimmed.starts_with('/') {
        if trimmed.len() >= MAX_PATH {
            return Err(VfsError::NameTooLong);
        }
        temp[..trimmed.len()].copy_from_slice(trimmed.as_bytes());
        temp_len = trimmed.len();
    } else {
        // Relative path: prepend CWD
        let clean_cwd = if cwd.is_empty() { "/" } else { cwd };
        let clean_cwd_bytes = clean_cwd.as_bytes();
        let needs_slash = !clean_cwd.ends_with('/');

        let total_needed = clean_cwd_bytes.len() + if needs_slash { 1 } else { 0 } + trimmed.len();
        if total_needed >= MAX_PATH {
            return Err(VfsError::NameTooLong);
        }

        temp[..clean_cwd_bytes.len()].copy_from_slice(clean_cwd_bytes);
        let mut pos = clean_cwd_bytes.len();
        if needs_slash {
            temp[pos] = b'/';
            pos += 1;
        }
        temp[pos..pos + trimmed.len()].copy_from_slice(trimmed.as_bytes());
        temp_len = pos + trimmed.len();
    }

    let full_raw = core::str::from_utf8(&temp[..temp_len]).map_err(|_| VfsError::InvalidPath)?;

    // 2. Tokenize components and resolve `.` and `..`
    // Max 32 nested components
    let mut component_slices: [&str; 32] = [""; 32];
    let mut comp_count = 0usize;

    for part in full_raw.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            comp_count = comp_count.saturating_sub(1);
        } else {
            if part.len() > MAX_NAME {
                return Err(VfsError::NameTooLong);
            }
            if comp_count >= component_slices.len() {
                return Err(VfsError::InvalidPath);
            }
            component_slices[comp_count] = part;
            comp_count += 1;
        }
    }

    // 3. Rebuild canonical path
    if comp_count == 0 {
        out_buf[0] = b'/';
        return core::str::from_utf8(&out_buf[..1]).map_err(|_| VfsError::InvalidPath);
    }

    let mut out_len = 0usize;
    for &comp in &component_slices[..comp_count] {
        if out_len + 1 + comp.len() >= MAX_PATH {
            return Err(VfsError::NameTooLong);
        }
        out_buf[out_len] = b'/';
        out_len += 1;
        out_buf[out_len..out_len + comp.len()].copy_from_slice(comp.as_bytes());
        out_len += comp.len();
    }

    core::str::from_utf8(&out_buf[..out_len]).map_err(|_| VfsError::InvalidPath)
}

/// Split a canonical path into (parent_opt, basename).
pub fn split_path(path: &str) -> (Option<&str>, &str) {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return (None, "/");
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

/// Check if a name is a valid filename component.
pub fn is_valid_component(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && !name.contains('/') && name != "." && name != ".."
}
