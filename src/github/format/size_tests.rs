use super::*;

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
    ] {
        assert_eq!(format_size(bytes), expected, "{bytes}");
    }
}
