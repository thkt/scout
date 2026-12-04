use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, Debug)]
pub(crate) struct RepoInfo {
    pub(super) full_name: String,
    pub(super) description: Option<String>,
    pub(super) html_url: String,
    pub(crate) default_branch: String,
    pub(super) language: Option<String>,
    pub(super) stargazers_count: u64,
    pub(super) forks_count: u64,
    pub(super) open_issues_count: u64,
    #[serde(default, deserialize_with = "null_as_empty_vec")]
    pub(super) topics: Vec<String>,
    pub(super) license: Option<LicenseInfo>,
}

fn null_as_empty_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<Vec<String>>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Deserialize, Serialize, Debug)]
pub(super) struct LicenseInfo {
    pub(super) spdx_id: Option<String>,
    pub(super) name: String,
}

#[derive(Deserialize, Debug)]
pub(crate) struct TreeResponse {
    pub(crate) tree: Vec<TreeEntry>,
    pub(crate) truncated: bool,
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum EntryType {
    Blob,
    #[serde(other)]
    Other,
}

#[derive(Deserialize, Serialize, Debug)]
pub(crate) struct TreeEntry {
    pub(crate) path: String,
    #[serde(rename = "type")]
    pub(crate) entry_type: EntryType,
    pub(super) size: Option<u64>,
}

#[derive(Deserialize, Debug)]
pub(crate) struct ContentsResponse {
    pub(crate) sha: String,
    pub(crate) content: Option<String>,
}

#[derive(Deserialize, Debug)]
#[serde(untagged)]
pub(super) enum ContentsPayload {
    File(ContentsResponse),
    Directory(
        #[expect(
            dead_code,
            reason = "after a file fails to decode, only the array shape matters"
        )]
        Vec<IgnoredAny>,
    ),
}

#[derive(Deserialize, Debug)]
pub(crate) struct BlobResponse {
    pub(crate) content: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub(crate) struct IssueInfo {
    pub(super) number: u64,
    pub(super) title: String,
    pub(super) html_url: String,
    pub(super) labels: Vec<LabelInfo>,
    pub(super) user: Option<UserInfo>,
    #[serde(skip_serializing)]
    pub(super) pull_request: Option<IgnoredAny>,
}

#[derive(Deserialize, Serialize, Debug)]
pub(super) struct LabelInfo {
    pub(super) name: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub(crate) struct PullInfo {
    pub(super) number: u64,
    pub(super) title: String,
    pub(super) html_url: String,
    pub(super) draft: Option<bool>,
    pub(super) user: Option<UserInfo>,
}

#[derive(Deserialize, Serialize, Debug)]
pub(super) struct UserInfo {
    pub(super) login: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub(crate) struct ReleaseInfo {
    pub(super) tag_name: String,
    pub(super) name: Option<String>,
    pub(super) html_url: String,
    pub(super) published_at: Option<String>,
    pub(super) prerelease: bool,
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[test]
    fn non_blob_tree_entries_are_validated_before_selection() {
        for row in [
            r#"{"type":"tree","size":0}"#,
            r#"{"path":"dir","type":"tree","size":"0"}"#,
            r#"{"path":1,"type":"future-kind"}"#,
        ] {
            let body = format!(r#"{{"tree":[{row}],"truncated":true}}"#);
            assert!(
                serde_json::from_str::<TreeResponse>(&body).is_err(),
                "{row}"
            );
        }
        let body = r#"{"tree":[{"path":"dir","type":"future-kind"}],"truncated":true}"#;
        let response: TreeResponse = serde_json::from_str(body).unwrap();
        assert_eq!(response.tree[0].entry_type, EntryType::Other);
    }

    #[test]
    fn issue_filter_reads_only_the_presence_of_a_nonnull_pull_request_marker() {
        use serde_json::json;

        let issue = json!({"number": 1, "title": "Title", "html_url": "https://github.com/o/r/issues/1", "labels": [], "user": null});
        for (marker, is_pull) in [
            (None, false),
            (Some(json!(null)), false),
            (Some(json!({})), true),
            (
                Some(json!({"url": "https://api.github.com/repos/o/r/pulls/1", "merged_at": null})),
                true,
            ),
        ] {
            let mut input = issue.clone();
            if let Some(marker) = marker {
                input["pull_request"] = marker;
            }
            let item: IssueInfo = serde_json::from_value(input).unwrap();
            assert_eq!(item.pull_request.is_some(), is_pull);
            assert_eq!(serde_json::to_value(item).unwrap(), issue);
        }
    }

    #[test]
    fn a_null_topics_field_serializes_as_an_empty_array() {
        let absent = r#"{"full_name":"o/r","description":null,"html_url":"https://github.com/o/r","default_branch":"main","language":null,"stargazers_count":0,"forks_count":0,"open_issues_count":0,"license":null}"#;
        let explicit_null = r#"{"full_name":"o/r","description":null,"html_url":"https://github.com/o/r","default_branch":"main","language":null,"stargazers_count":0,"forks_count":0,"open_issues_count":0,"topics":null,"license":null}"#;

        for body in [absent, explicit_null] {
            let info: RepoInfo = serde_json::from_str(body)
                .expect("a missing or null topics field must deserialize");
            let json = serde_json::to_value(&info).expect("RepoInfo must serialize");
            assert_eq!(
                json["topics"],
                serde_json::json!([]),
                "topics must serialize as [], got {} for {body}",
                json["topics"]
            );
        }
    }

    #[test]
    fn contents_and_blobs_decode_object_and_positional_payloads() {
        for (body, file, blob) in [
            (r#"{"content":"aGk="}"#, None, Some("aGk=")),
            (r#"{"sha":"abc"}"#, Some(("abc", None)), None),
            (
                r#"{"sha":"abc","content":"aGk="}"#,
                Some(("abc", Some("aGk="))),
                Some("aGk="),
            ),
            (r#"["sha","aGk="]"#, Some(("sha", Some("aGk="))), None),
            (r#"["aGk="]"#, None, Some("aGk=")),
        ] {
            let decoded = serde_json::from_str::<ContentsResponse>(body).ok();
            let fields = |f: &ContentsResponse| (f.sha.clone(), f.content.clone());
            let expected = file.map(|(sha, text)| (String::from(sha), text.map(String::from)));
            assert_eq!(decoded.as_ref().map(fields), expected, "{body}");
            match serde_json::from_str::<ContentsPayload>(body) {
                Ok(ContentsPayload::File(f)) => assert_eq!(Some(fields(&f)), expected, "{body}"),
                Err(_) => assert!(expected.is_none() && !body.starts_with('['), "{body}"),
                Ok(ContentsPayload::Directory(_)) => assert_eq!(body, r#"["aGk="]"#),
            }
            let decoded = serde_json::from_str::<BlobResponse>(body).ok();
            assert_eq!(decoded.as_ref().map(|b| b.content.as_str()), blob, "{body}");
        }
        assert_matches!(
            serde_json::from_str::<ContentsPayload>(r#"[{"name":"a.rs"},{"name":"b.rs"}]"#),
            Ok(ContentsPayload::Directory(_))
        );
        for body in [
            r#"{"message":"Not Found","status":"404"}"#,
            r#"{"unexpected":"shape"}"#,
            r#""just a string""#,
            "42",
            "null",
        ] {
            assert!(
                serde_json::from_str::<ContentsPayload>(body).is_err(),
                "{body}"
            );
        }
    }
}
