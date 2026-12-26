use serde_json::{Value, json};

use super::{Candidate, Work, candidates, doi_of};

const DOI: &str = "10.1234/Paper.42";

fn work(value: Value) -> Work {
    serde_json::from_value(value).unwrap()
}

fn location(is_oa: Option<bool>, pdf_url: Option<&str>, landing_page_url: Option<&str>) -> Value {
    json!({"is_oa": is_oa, "pdf_url": pdf_url, "landing_page_url": landing_page_url})
}

fn pdf(url: &str) -> Candidate {
    Candidate {
        url: url.into(),
        version: None,
        pdf: true,
    }
}

fn landing(url: &str) -> Candidate {
    Candidate {
        url: url.into(),
        version: None,
        pdf: false,
    }
}

fn blocked() -> Vec<String> {
    vec!["doi.org".into(), "publisher.example".into()]
}

#[test]
fn only_doi_org_and_dx_doi_org_urls_with_a_10_prefix_yield_a_doi() {
    for (url, expected) in [
        ("https://doi.org/10.1234/Paper.42", Some(DOI)),
        ("http://doi.org/10.1234/Paper.42", Some(DOI)),
        ("https://dx.doi.org/10.1234/Paper.42", Some(DOI)),
        ("https://DOI.org/10.1234/Paper.42", Some(DOI)),
        (
            "https://doi.org/10.1002/%28SICI%291097",
            Some("10.1002/(SICI)1097"),
        ),
        ("http://dx.doi.org/10.1234/Paper.42", None),
        ("https://www.doi.org/10.1234/Paper.42", None),
        ("https://publisher.example/10.1234/Paper.42", None),
        ("https://doi.org/11.1234/x", None),
        ("https://doi.org/10.0.0.1/path", None),
        ("https://doi.org/10.1234/", None),
        ("https://doi.org/10.1234/a%20b", None),
        ("https://doi.org/10.1234.5/a/b", Some("10.1234.5/a/b")),
        ("https://doi.org/", None),
        ("ftp://doi.org/10.1234/x", None),
        ("not a url", None),
    ] {
        assert_eq!(doi_of(url).as_deref(), expected, "{url}");
    }
}

#[test]
fn open_locations_give_pdf_then_landing_urls_without_blocked_hosts_or_duplicates() {
    let found = work(json!({
        "doi": "https://doi.org/10.1234/paper.42",
        "best_oa_location": location(Some(true), None, Some("https://doi.org/10.1234/paper.42")),
        "locations": [
            location(Some(true), None, Some("https://doi.org/10.1234/paper.42")),
            location(Some(false), Some("https://closed.example/a.pdf"), Some("https://closed.example/a")),
            location(None, Some("https://unknown.example/a.pdf"), None),
            location(Some(true), None, Some("https://publisher.example/article")),
            location(Some(true), Some("https://repo.example/a.pdf"), Some("https://repo.example/a")),
            location(Some(true), Some("https://repo.example/a.pdf"), None),
            location(Some(true), Some("https://preprint.example/b.pdf"), Some("https://preprint.example/b")),
        ],
    }));
    assert_eq!(
        candidates(found, DOI, &blocked()),
        [
            pdf("https://repo.example/a.pdf"),
            landing("https://repo.example/a"),
            pdf("https://preprint.example/b.pdf"),
        ]
    );
}

#[test]
fn best_oa_location_comes_before_locations() {
    let found = work(json!({
        "doi": "https://doi.org/10.1234/PAPER.42",
        "best_oa_location": location(Some(true), Some("https://best.example/p.pdf"), None),
        "locations": [location(Some(true), Some("https://other.example/p.pdf"), None)],
    }));
    assert_eq!(
        candidates(found, DOI, &blocked()),
        [
            pdf("https://best.example/p.pdf"),
            pdf("https://other.example/p.pdf")
        ]
    );
}

#[test]
fn a_work_with_another_doi_or_a_doi_not_in_doi_url_form_gives_no_candidates() {
    for doi in [
        json!("https://doi.org/10.1234/paper.43"),
        json!("10.1234/paper.42"),
        json!("https://dx.doi.org/10.1234/paper.42"),
        Value::Null,
    ] {
        let found = work(json!({
            "doi": doi,
            "best_oa_location": location(Some(true), Some("https://repo.example/a.pdf"), None),
            "locations": null,
        }));
        assert!(candidates(found, DOI, &blocked()).is_empty(), "{doi}");
    }
}
