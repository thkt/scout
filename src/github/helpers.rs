use std::fmt;

use globset::Glob;
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};

use super::GitHubError;
use super::encoding::DecodeResult;
use super::types::{EntryType, TreeEntry};

/// Characters to percent-encode in URL path segments.
///
/// Preserves `/` for path structure but encodes query/fragment delimiters and special chars.
/// `:` is intentionally NOT in this set because GitHub API paths may legitimately contain
/// it (e.g., refs in URL form). `GitRef::parse` separately rejects `:` in ref-only positions
/// per `git-check-ref-format`. The asymmetry reflects two distinct rule surfaces:
/// URL path encoding (this set) vs git ref name validation (`GitRef::parse`).
const PATH_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'?')
    .add(b'#')
    .add(b'%')
    .add(b'&')
    .add(b'+')
    .add(b'@')
    .add(b'[')
    .add(b']')
    .add(b';')
    .add(b'=')
    // The `url` crate reads `\` as `/` in an https URL and then resolves `..`,
    // which would step around `RepoPath::parse`.
    .add(b'\\');

pub(super) fn encode_path(s: &str) -> String {
    utf8_percent_encode(s, PATH_ENCODE_SET).to_string()
}

/// Whether `s` may stand as an owner or repo name in a request path.
///
/// This is the only guard on those two: `get_*` interpolates them into
/// `/repos/{owner}/{repo}` without [`encode_path`], which is safe precisely
/// because the alphabet here needs no escaping in a path segment — every
/// delimiter that would need it (`/ ? # % &`) is rejected.
///
/// `..` and `.` are refused as whole segments because those two are the ones a
/// URL normalizer acts on: `/repos/../x` can resolve to `/x`. Names that merely
/// contain dots (`...`, `..a`) carry no such meaning and are left to GitHub to
/// 404, which keeps this from guessing at an account-name policy it does not
/// own.
fn is_valid_github_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && s != ".."
        && s != "."
}

/// An owner and repository name that both passed [`is_valid_github_name`].
/// `Display` renders `owner/repo`, which is safe to place in a request path
/// without [`encode_path`]. Only [`parse_repo`] builds one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RepoRef<'a> {
    owner: &'a str,
    name: &'a str,
}

impl<'a> RepoRef<'a> {
    pub(crate) fn owner(self) -> &'a str {
        self.owner
    }

    pub(crate) fn name(self) -> &'a str {
        self.name
    }
}

impl fmt::Display for RepoRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// Parse a repository identifier into a [`RepoRef`].
///
/// Accepts `"owner/repo"`, full GitHub URLs, and `.git` suffixed URLs.
pub(crate) fn parse_repo(repository: &str) -> Result<RepoRef<'_>, GitHubError> {
    let stripped = repository
        .strip_prefix("https://github.com/")
        .or_else(|| repository.strip_prefix("http://github.com/"))
        .unwrap_or(repository)
        .trim_end_matches('/');
    let repo_str = stripped.trim_suffix(".git");

    let parts: Vec<&str> = repo_str.splitn(3, '/').collect();
    if parts.len() < 2 || !is_valid_github_name(parts[0]) || !is_valid_github_name(parts[1]) {
        return Err(GitHubError::InvalidRepo(repository.to_owned()));
    }
    Ok(RepoRef {
        owner: parts[0],
        name: parts[1],
    })
}

/// A git ref (branch, tag, or SHA) that a request may carry. A caller-supplied
/// ref goes through [`GitRef::parse`]; only a ref GitHub itself returned skips
/// it, via [`GitRef::from_api`].
#[derive(Debug, Clone)]
pub(crate) struct GitRef(String);

impl GitRef {
    /// Rejects empty, control characters, and `..` sequences (git-check-ref-format).
    pub(crate) fn parse(ref_: &str) -> Result<Self, GitHubError> {
        if ref_.is_empty()
            || ref_.contains(['\0', '\n', '\r', ' ', '~', '^', ':', '\\', '*', '?', '['])
            || ref_.contains("..")
            || ref_.ends_with('.')
            || ref_.ends_with(".lock")
        {
            return Err(GitHubError::InvalidRef(ref_.to_owned()));
        }
        Ok(Self(ref_.to_owned()))
    }

    /// Wraps a ref the GitHub API returned, such as a repository's
    /// `default_branch`, without the caller-input checks of [`GitRef::parse`].
    pub(super) fn from_api(ref_: String) -> Self {
        Self(ref_)
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// A file or directory path within a repository that passed [`RepoPath::parse`].
#[derive(Debug, Clone)]
pub(crate) struct RepoPath(String);

impl RepoPath {
    /// Rejects empty, absolute paths, control characters, and `..` path traversal.
    pub(crate) fn parse(path: &str) -> Result<Self, GitHubError> {
        if path.is_empty()
            || path.starts_with('/')
            || path.contains(['\0', '\n', '\r'])
            || path.split('/').any(|s| s == "..")
        {
            return Err(GitHubError::InvalidPath(path.to_owned()));
        }
        Ok(Self(path.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// Decode base64-encoded content from the GitHub Contents/Blob API.
///
/// `hint` is an optional encoding label (e.g. `"shift_jis"`) passed by the caller.
/// Without a hint, a BOM takes precedence over reliability-gated detection.
///
/// Returns a [`DecodeResult`] containing the decoded text, encoding label, and detection source.
pub(crate) fn decode_content(
    encoded: &str,
    hint: Option<&str>,
) -> Result<DecodeResult, GitHubError> {
    let bytes = super::encoding::decode_base64(encoded)?;
    super::encoding::decode_bytes(&bytes, hint)
}

/// Parse a line range string: `"1-80"` (range), `"50-"` (open end), `"100"` (first N lines).
pub(crate) fn parse_line_range(range: &str) -> Result<(usize, Option<usize>), GitHubError> {
    let range = range.trim();
    let err = || GitHubError::InvalidLineRange(range.to_owned());

    let (start, end) = match range.split_once('-') {
        Some((start, end)) => (start.trim(), end.trim()),
        None if !range.is_empty() => ("1", range),
        None => return Err(err()),
    };
    let start = start.parse().map_err(|_| err())?;
    let end = if end.is_empty() {
        None
    } else {
        Some(end.parse().map_err(|_| err())?)
    };
    if start == 0 || end.is_some_and(|end| end < start) {
        return Err(err());
    }
    Ok((start, end))
}

/// Return the file's total line count and the numbered 1-based inclusive range.
pub(crate) fn apply_line_range(content: &str, start: usize, end: Option<usize>) -> (usize, String) {
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let start_idx = start.saturating_sub(1);
    if start_idx >= total {
        return (
            total,
            format!("(file has {total} lines, requested start at {start})"),
        );
    }
    let end_idx = end.unwrap_or(total).clamp(start_idx, total);
    let width = total.to_string().len().max(5);
    let numbered = lines[start_idx..end_idx]
        .iter()
        .enumerate()
        .map(|(i, line)| format!("{:>width$}\t{}", start_idx + i + 1, line))
        .collect::<Vec<_>>()
        .join("\n");
    (total, numbered)
}

/// Filter tree entries to blobs matching an optional path prefix and glob pattern.
pub(crate) fn filter_tree_entries<'a>(
    entries: &'a [TreeEntry],
    path: Option<&RepoPath>,
    pattern: Option<&str>,
) -> Result<Vec<&'a TreeEntry>, GitHubError> {
    let path = path.map(RepoPath::as_str);
    let matcher = pattern
        .map(Glob::new)
        .transpose()
        .map_err(|e| GitHubError::InvalidPattern(e.to_string()))?
        .map(|glob| glob.compile_matcher());
    Ok(entries
        .iter()
        .filter(|e| e.entry_type == EntryType::Blob)
        .filter(|e| {
            path.is_none_or(|prefix| {
                e.path.strip_prefix(prefix).is_some_and(|rest| {
                    rest.is_empty() || prefix.ends_with('/') || rest.starts_with('/')
                })
            })
        })
        // The glob matches the full repo-relative path (ADR-0004 Rule 3).
        .filter(|e| matcher.as_ref().is_none_or(|m| m.is_match(&e.path)))
        .collect())
}

#[cfg(test)]
mod tests;
