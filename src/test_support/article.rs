pub(crate) const INTRO: &str =
    "Rust's ownership system gives each value an owner. When that owner goes out of scope,
the value is dropped. References allow functions to borrow a value without taking ownership.";
pub(crate) const OUTRO: &str =
    "The borrow checker checks the lifetime of each reference. A reference cannot outlive
the value it points to, so the compiler can reject a dangling reference before execution.";

pub(crate) fn readable_article(title: &str, heading: &str, author: &str, payload: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html><head><title>{title}</title></head><body>
<nav>Site navigation: Navigation links</nav>
<article><h1>{heading}</h1><p class="author">{author}</p>
<p>{INTRO}</p>{payload}<p>{OUTRO}</p>
</article><footer>Site footer</footer></body></html>"#
    )
}
