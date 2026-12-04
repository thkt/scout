use super::*;

#[tokio::test]
async fn browser_request_policy_with_public_and_private_dns_answers() {
    let public_dns = StaticDnsResolver::public();
    let private_dns = StaticDnsResolver::single("10.0.0.1");
    for (url, public, private) in [
        ("https://evil.example/secret", true, false),
        ("http://127.0.0.1/secret", false, false),
        ("https://example.com/page", true, false),
        ("data:text/html,<p>test</p>", true, true),
        ("about:blank", true, true),
        ("chrome://settings", true, true),
        ("blob:https://example.com/uuid", true, true),
        ("file:///etc/passwd", false, false),
        ("ftp://internal/data", false, false),
        ("gopher://x", false, false),
        ("ws://127.0.0.1:8080/ws", false, false),
        ("wss://localhost/ws", false, false),
        ("ws://evil.example/ws", true, false),
    ] {
        for (dns, expected, answer) in [
            (&public_dns, public, "public"),
            (&private_dns, private, "private"),
        ] {
            assert_eq!(
                check_browser_request(url, dns).await,
                expected,
                "{url}, {answer} DNS"
            );
        }
    }
}
