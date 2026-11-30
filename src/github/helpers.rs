use std::fmt;

use globset::Glob;
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};

use super::GitHubError;
use super::encoding::DecodeResult;
use super::types::{EntryType, TreeEntry};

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
    .add(b'\\');

pub(super) fn encode_path(s: &str) -> String {
    utf8_percent_encode(s, PATH_ENCODE_SET).to_string()
}

fn is_valid_github_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && s != ".."
        && s != "."
}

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

#[derive(Debug, Clone)]
pub(crate) struct GitRef(String);

impl GitRef {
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

    pub(super) fn from_api(ref_: String) -> Self {
        Self(ref_)
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RepoPath(String);

impl RepoPath {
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

pub(crate) fn decode_content(
    encoded: &str,
    hint: Option<&str>,
) -> Result<DecodeResult, GitHubError> {
    let bytes = super::encoding::decode_base64(encoded)?;
    super::encoding::decode_bytes(&bytes, hint)
}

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
        .filter(|e| matcher.as_ref().is_none_or(|m| m.is_match(&e.path)))
        .collect())
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod path_encoding_tests {
    use super::encode_path;

    #[test]
    fn encode_path_leaves_colons_for_github_to_read() {
        assert_eq!(encode_path("refs/heads/a:b"), "refs/heads/a:b");
    }
}
