use std::fmt::{self, Write};
use std::ops::RangeInclusive;

use globset::{Glob, GlobMatcher};
use percent_encoding::{AsciiSet, CONTROLS, PercentEncode, utf8_percent_encode};

use super::GitHubError;
use super::types::{EntryType, TreeResponse};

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

pub(super) fn encode_path(s: &str) -> PercentEncode<'_> {
    utf8_percent_encode(s, PATH_ENCODE_SET)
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

    let mut parts = repo_str.split('/');
    let owner = parts.next().unwrap_or_default();
    let name = parts.next().unwrap_or_default();
    if !is_valid_github_name(owner) || !is_valid_github_name(name) {
        return Err(GitHubError::InvalidRepo(repository.to_owned()));
    }
    Ok(RepoRef { owner, name })
}

#[derive(Debug)]
pub(crate) struct GitRef(String);

impl GitRef {
    pub(crate) fn parse(ref_: String) -> Result<Self, GitHubError> {
        if ref_.is_empty()
            || ref_.contains(['\0', '\n', '\r', ' ', '~', '^', ':', '\\', '*', '?', '['])
            || ref_.contains("..")
            || ref_.ends_with('.')
            || ref_.ends_with(".lock")
        {
            return Err(GitHubError::InvalidRef(ref_));
        }
        Ok(Self(ref_))
    }

    pub(super) fn from_api(ref_: String) -> Self {
        Self(ref_)
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RepoPath<'a>(&'a str);

impl<'a> RepoPath<'a> {
    pub(crate) fn accepts(path: &str) -> bool {
        !path.is_empty()
            && !path.starts_with('/')
            && !path.contains(['\0', '\n', '\r'])
            && !path.split('/').any(|s| s == "..")
    }

    pub(crate) fn parse(path: &'a str) -> Result<Self, GitHubError> {
        if Self::accepts(path) {
            Ok(Self(path))
        } else {
            Err(GitHubError::InvalidPath(path.to_owned()))
        }
    }

    pub(crate) fn as_str(self) -> &'a str {
        self.0
    }
}

pub(crate) fn parse_line_range(range: &str) -> Result<RangeInclusive<usize>, GitHubError> {
    let range = range.trim();
    let err = || GitHubError::InvalidLineRange(range.to_owned());

    let number = |value: &str| value.trim().parse::<usize>().map_err(|_| err());
    let bounds = match range.split_once('-') {
        None => 1..=number(range)?,
        Some((start, end)) if end.trim().is_empty() => number(start)?..=usize::MAX,
        Some((start, end)) => number(start)?..=number(end)?,
    };
    if *bounds.start() == 0 || bounds.is_empty() {
        return Err(err());
    }
    Ok(bounds)
}

pub(crate) fn apply_line_range(content: &str, range: RangeInclusive<usize>) -> (usize, String) {
    let lines = content.lines();
    let total = lines.clone().count();
    let (start, end) = range.into_inner();
    let start_idx = start.saturating_sub(1);
    if start_idx >= total {
        return (
            total,
            format!("(file has {total} lines, requested start at {start})"),
        );
    }
    let width = total.to_string().len().max(5);
    let mut numbered = String::new();
    for (i, line) in lines.take(end).enumerate().skip(start_idx) {
        let separator = if i == start_idx { "" } else { "\n" };
        let _ = write!(numbered, "{separator}{:>width$}\t{line}", i + 1);
    }
    (total, numbered)
}

pub(crate) fn parse_pattern(pattern: &str) -> Result<GlobMatcher, GitHubError> {
    Glob::new(pattern)
        .map(|glob| glob.compile_matcher())
        .map_err(|e| GitHubError::InvalidPattern(e.to_string()))
}

impl TreeResponse {
    pub(crate) fn retain_files(
        &mut self,
        path: Option<RepoPath<'_>>,
        matcher: Option<&GlobMatcher>,
    ) {
        self.tree.retain(|entry| {
            entry.entry_type == EntryType::Blob
                && path.is_none_or(|RepoPath(prefix)| {
                    entry.path.strip_prefix(prefix).is_some_and(|rest| {
                        rest.is_empty() || prefix.ends_with('/') || rest.starts_with('/')
                    })
                })
                && matcher.is_none_or(|m| m.is_match(&entry.path))
        });
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod path_encoding_tests {
    use super::encode_path;

    #[test]
    fn encode_path_leaves_colons_for_github_to_read() {
        assert_eq!(encode_path("refs/heads/a:b").to_string(), "refs/heads/a:b");
    }
}
