use super::*;
use crate::github::parse_repo;

#[test]
fn size_units_and_rounded_boundaries() {
    for (bytes, expected) in [
        (0, "0 B"),
        (500, "500 B"),
        (1023, "1023 B"),
        (1024, "1.0 KB"),
        (1536, "1.5 KB"),
        (1_048_575, "1024.0 KB"),
        (1_048_576, "1.0 MB"),
        (2_621_440, "2.5 MB"),
        (u64::MAX - 1, "17592186044416.0 MB"),
        (u64::MAX, "17592186044416.0 MB"),
    ] {
        let tree: TreeResponse = serde_json::from_value(serde_json::json!({
            "truncated": false, "tree": [{"type": "blob", "path": "a", "size": bytes}]
        }))
        .unwrap();
        assert_eq!(
            tree.markdown(parse_repo("o/r").unwrap(), "main"),
            format!("o/r (ref: main)\nfiles: 1\n\n```\na ({expected})\n```\n")
        );
    }
}
