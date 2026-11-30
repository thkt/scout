use std::fmt::Write;

use super::RepoRef;
use super::types::{IssueInfo, PullInfo, ReleaseInfo, RepoInfo, TreeEntry, UserInfo};
use crate::envelope::Degradation;
use crate::markdown::{
    escape_md_inline, fence_delimiter, line_bounded_prefix, md_link, shift_headings,
    truncation_note,
};
use crate::yaml::{ReportBody, finish_report_body};

const MAX_README_BYTES: usize = 24_000;

/// The f64 cast is exact below 8 PB; GitHub blobs are capped at 100 MB.
#[expect(
    clippy::cast_precision_loss,
    reason = "sizes come from the GitHub API and stay far below 2^53 bytes"
)]
fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn lang_for_path(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map_or_default(|(_, e)| e);
    match ext {
        "rs" => "rust",
        "ts" => "typescript",
        "tsx" => "tsx",
        "js" => "javascript",
        "jsx" => "jsx",
        "py" => "python",
        "rb" => "ruby",
        "go" => "go",
        "java" => "java",
        "c" | "h" => "c",
        "cpp" | "hpp" => "cpp",
        "md" => "markdown",
        "json" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "sh" | "bash" => "bash",
        "sql" => "sql",
        "html" => "html",
        "css" => "css",
        _ => "",
    }
}

/// Format file content as a fenced Markdown code block with a path header.
///
/// `encoding` is shown in the header when the file uses a non-default encoding
/// (e.g. `Some("shift_jis")`). Pass `None` for plain UTF-8 files.
pub(crate) fn format_file_content(
    path: &str,
    total: usize,
    content: &str,
    encoding: Option<&str>,
) -> String {
    let lang = lang_for_path(path);
    let fence = fence_delimiter(content);
    let header = match encoding {
        Some(enc) => format!("{path} ({total} lines) [encoding: {enc}]"),
        None => format!("{path} ({total} lines)"),
    };
    format!("{header}\n\n{fence}{lang}\n{content}\n{fence}")
}

/// Fence API-provided paths without escaping: escaped paths would break repo-read.
/// `parse_repo` and `GitRef::parse` reject link syntax in header inputs.
pub(crate) fn format_tree(
    repo: RepoRef<'_>,
    ref_: &str,
    entries: &[&TreeEntry],
    truncated: bool,
) -> String {
    let mut out = format!("{repo} (ref: {ref_})\n");
    let _ = write!(out, "files: {}", entries.len());
    if truncated {
        out.push_str(" (tree truncated by GitHub — repository exceeds API limits)");
    }
    out.push_str("\n\n");

    let mut paths = String::new();
    for entry in entries {
        paths.push_str(&entry.path);
        if let Some(size) = entry.size {
            let _ = write!(paths, " ({})", format_size(size));
        }
        paths.push('\n');
    }
    let fence = fence_delimiter(&paths);
    let _ = write!(out, "{fence}\n{paths}{fence}\n");

    out
}

#[derive(serde::Serialize)]
pub(crate) struct Overview {
    pub(crate) repository: RepoInfo,
    pub(crate) readme: Option<String>,
    pub(crate) issues: Vec<IssueInfo>,
    pub(crate) pulls: Vec<PullInfo>,
    pub(crate) releases: Vec<ReleaseInfo>,
    #[serde(skip)]
    pub(crate) degradation: Degradation,
}

impl Overview {
    pub(crate) fn markdown(&self) -> String {
        let repo = &self.repository;
        let mut out = format!("# {}\n\n", escape_md_inline(&repo.full_name));
        if let Some(ref desc) = repo.description {
            let _ = writeln!(out, "{}\n", escape_md_inline(desc));
        }
        format_metadata_table(repo, &mut out);
        format_readme_section(self.readme.as_deref(), &mut out);
        format_list(&mut out, "Recent Issues", &self.issues, write_issue);
        format_list(&mut out, "Recent Pull Requests", &self.pulls, write_pull);
        format_list(&mut out, "Recent Releases", &self.releases, write_release);
        if !self.degradation.is_empty() {
            let _ = writeln!(out, "\n> Note: {}.", self.degradation.notes().join(". "));
        }
        out
    }
}

fn format_metadata_table(repo: &RepoInfo, out: &mut String) {
    out.push_str("| Attribute | Value |\n|-----------|-------|\n");
    if let Some(ref lang) = repo.language {
        let _ = writeln!(out, "| Language | {} |", escape_md_inline(lang));
    }
    let _ = writeln!(out, "| Stars | {} |", repo.stargazers_count);
    let _ = writeln!(out, "| Forks | {} |", repo.forks_count);
    let _ = writeln!(out, "| Open Issues | {} |", repo.open_issues_count);
    if let Some(ref license) = repo.license {
        let name = license.spdx_id.as_deref().unwrap_or(&license.name);
        let _ = writeln!(out, "| License | {} |", escape_md_inline(name));
    }
    let _ = writeln!(
        out,
        "| Default Branch | {} |",
        escape_md_inline(&repo.default_branch)
    );
    if !repo.topics.is_empty() {
        let _ = writeln!(
            out,
            "| Topics | {} |",
            escape_md_inline(&repo.topics.join(", "))
        );
    }
    let _ = writeln!(out, "| URL | {} |\n", escape_md_inline(&repo.html_url));
}

fn format_readme_section(readme: Option<&str>, out: &mut String) {
    let Some(content) = readme else { return };
    out.push_str("## README\n\n");
    // Cut before heading shifts; count retained source bytes in the note.
    let shown = line_bounded_prefix(content, MAX_README_BYTES);
    let mut body = shift_headings(shown, 2);
    if shown.len() < content.len() {
        body.push_str(&truncation_note(shown.len(), content.len()));
    }
    // Close only after neutralization, preserving the unclosed-fence defense.
    out.push_str(&finish_report_body(&body, ReportBody::Readme));
    out.push_str("\n\n");
}

fn format_list<T>(out: &mut String, heading: &str, items: &[T], write_row: fn(&mut String, &T)) {
    if items.is_empty() {
        return;
    }
    let _ = writeln!(out, "## {heading}\n");
    for item in items {
        out.push_str("- ");
        write_row(out, item);
        out.push('\n');
    }
    out.push('\n');
}

fn write_numbered_item(
    out: &mut String,
    number: u64,
    url: &str,
    title: &str,
    suffix: &str,
    user: Option<&UserInfo>,
) {
    let link = md_link(&format!("#{number}"), url);
    let title = escape_md_inline(title);
    let _ = write!(out, "{link} {title}{suffix}");
    if let Some(user) = user {
        let _ = write!(out, " — @{}", escape_md_inline(&user.login));
    }
}

fn write_issue(out: &mut String, issue: &IssueInfo) {
    let labels = if issue.labels.is_empty() {
        String::new()
    } else {
        let names: Vec<_> = issue
            .labels
            .iter()
            .map(|label| label.name.as_str())
            .collect();
        escape_md_inline(&format!(" ({})", names.join(", ")))
    };
    write_numbered_item(
        out,
        issue.number,
        &issue.html_url,
        &issue.title,
        &labels,
        issue.user.as_ref(),
    );
}

fn write_pull(out: &mut String, pr: &PullInfo) {
    let draft = if pr.draft.unwrap_or(false) {
        " [draft]"
    } else {
        ""
    };
    write_numbered_item(
        out,
        pr.number,
        &pr.html_url,
        &pr.title,
        draft,
        pr.user.as_ref(),
    );
}

fn write_release(out: &mut String, release: &ReleaseInfo) {
    let name = release.name.as_deref().unwrap_or(&release.tag_name);
    let date = release
        .published_at
        .as_deref()
        .and_then(|d| d.get(..10))
        .unwrap_or("—");
    let pre = if release.prerelease {
        " (pre-release)"
    } else {
        ""
    };
    let _ = write!(out, "{} — {date}{pre}", md_link(name, &release.html_url));
}

#[cfg(test)]
mod file_content_tests;
#[cfg(test)]
mod overview_tests;
#[cfg(test)]
mod size_tests;
#[cfg(test)]
mod tree_tests;
