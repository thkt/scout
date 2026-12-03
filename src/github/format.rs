use std::fmt::Write;

use super::RepoRef;
use super::types::{IssueInfo, PullInfo, ReleaseInfo, RepoInfo, TreeResponse, UserInfo};
use crate::envelope::Degradation;
use crate::markdown::{
    escape_md_inline, fence_delimiter, line_bounded_prefix, md_link, shift_headings,
    truncation_note,
};
use crate::yaml::{ReportBody, finish_report_body};

const MAX_README_BYTES: usize = 24_000;
const ISO_DATE_LEN: usize = "YYYY-MM-DD".len();

fn lang_for_path(path: &str) -> &str {
    let ext = path.rsplit_once('.').map_or_default(|(_, e)| e);
    match ext {
        "rs" => "rust",
        "ts" => "typescript",
        "js" => "javascript",
        "py" => "python",
        "rb" => "ruby",
        "h" => "c",
        "hpp" => "cpp",
        "md" => "markdown",
        "yml" => "yaml",
        "sh" => "bash",
        "tsx" | "jsx" | "go" | "java" | "c" | "cpp" | "json" | "yaml" | "toml" | "bash" | "sql"
        | "html" | "css" => ext,
        _ => "",
    }
}

pub(crate) fn format_file_content(
    path: &str,
    total: usize,
    content: &str,
    encoding: Option<&str>,
) -> String {
    let lang = lang_for_path(path);
    let fence = fence_delimiter([content]);
    let header = match encoding {
        Some(enc) => format!("{path} ({total} lines) [encoding: {enc}]"),
        None => format!("{path} ({total} lines)"),
    };
    format!("{header}\n\n{fence}{lang}\n{content}\n{fence}")
}

impl TreeResponse {
    pub(crate) fn markdown(&self, repo: RepoRef<'_>, ref_: &str) -> String {
        let mut out = format!("{repo} (ref: {ref_})\n");
        let _ = write!(out, "files: {}", self.tree.len());
        if self.truncated {
            out.push_str(" (tree truncated by GitHub — repository exceeds API limits)");
        }
        out.push_str("\n\n");

        let fence = fence_delimiter(self.tree.iter().map(|entry| entry.path.as_str()));
        let _ = writeln!(out, "{fence}");
        for entry in &self.tree {
            out.push_str(&entry.path);
            if let Some(bytes) = entry.size {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "preserve the rounded binary-unit display for all wire sizes"
                )]
                let _ = match bytes {
                    0..1024 => write!(out, " ({bytes} B)"),
                    1024..1_048_576 => write!(out, " ({:.1} KB)", bytes as f64 / 1024.0),
                    _ => write!(out, " ({:.1} MB)", bytes as f64 / 1_048_576.0),
                };
            }
            out.push('\n');
        }
        let _ = writeln!(out, "{fence}");

        out
    }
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
        format_list(&mut out, "Recent Issues", &self.issues, write_issue);
        format_list(&mut out, "Recent Pull Requests", &self.pulls, write_pull);
        format_list(&mut out, "Recent Releases", &self.releases, write_release);
        if !self.degradation.is_empty() {
            let _ = writeln!(out, "\n> Note: {}.", self.degradation.notes().join(". "));
        }
        format_readme_section(self.readme.as_deref(), &mut out);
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
    let shown = line_bounded_prefix(content, MAX_README_BYTES);
    let mut body = shift_headings(shown, 2);
    if shown.len() < content.len() {
        let note = truncation_note(shown.len(), content.len());
        let body = body.to_mut();
        body.push_str(if body.ends_with('\n') {
            &note[1..]
        } else {
            &note
        });
    }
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
    let mut labels = String::new();
    for label in &issue.labels {
        labels.push_str(if labels.is_empty() { r" \(" } else { ", " });
        labels.push_str(&escape_md_inline(&label.name));
    }
    if !labels.is_empty() {
        labels.push_str(r"\)");
    }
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
    let name = release
        .name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&release.tag_name);
    let date = release
        .published_at
        .as_deref()
        .and_then(|d| d.get(..ISO_DATE_LEN))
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
