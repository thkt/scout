use super::test_helpers::assert_bodies;

/// [T-FC041] [T-FC042] [T-FC043] [T-FC044] [T-FC045] [T-FC046] [T-FC047]
#[test]
fn whitespace_depends_on_its_enclosing_element() {
    assert_bodies(&[
        ("<p>line1\nline2</p>", "line1 line2"),
        ("<p>line1<br>line2</p>", "line1  \nline2"),
        ("<pre>line1\nline2</pre>", "```\nline1\nline2\n```"),
        ("<p>a <code>x   y</code> b</p>", "a `x   y` b"),
        (
            "<table><tr><td>line1<br>line2</td></tr></table>",
            "|  |\n| --- |\n| line1   line2 |",
        ),
        ("<ul><li>line1<br>line2</li></ul>", "*   line1\n    line2"),
        ("<h2>line1<br>line2</h2>", "## line1  \nline2"),
    ]);
}
