#!/bin/sh
# Compare two built binaries with the same basename, since clap prints argv[0].
set -eu
old=$1
new=$2
[ "${old##*/}" = "${new##*/}" ] || { echo 'binary names must match' >&2; exit 2; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export NO_COLOR=1
compare() {
    a=0 b=0
    "$old" "$@" </dev/null >"$tmp/a.out" 2>"$tmp/a.err" || a=$?
    "$new" "$@" </dev/null >"$tmp/b.out" 2>"$tmp/b.err" || b=$?
    if ! { [ "$a" = "$b" ] && cmp "$tmp/a.out" "$tmp/b.out" && cmp "$tmp/a.err" "$tmp/b.err"; }; then
        echo "CLI mismatch for $* (exit $a / $b)" >&2
        exit 1
    fi
}
compare --help
for cmd in search research; do
    compare help "$cmd"
    compare "$cmd" --help
    compare "$cmd" -h
    compare "$cmd" --provider
    compare "$cmd" --lang unknown
    compare "$cmd" --lang en --lang ja
    compare "$cmd" one two
    compare "$cmd" --depth 0
    compare "$cmd" --provider no -l yes
    compare "$cmd" --provider parallel --lang
    compare "$cmd" --json --unknown
    compare "$cmd" --depth 11
    compare "$cmd" --depth 4 --depth 2
    compare "$cmd" --provider=parallel --provider=brave
    compare "$cmd" --lang en --help
    compare "$cmd" --unexpected --help
done

# Version exits before timestamped application logs. Filter parse diagnostics
# are still emitted during startup and can be compared byte for byte.
for RUST_LOG in '' ',,,' 'scout=debug' ' s=off ' '3' 'foo=trace,,scout=' \
    ' reqwest=debug, off ' 'scout::fetch=warn' 'scout[span]=debug' \
    ' =debug ' ' scout=garbage , =bad , ' '　scout=error　' 'other[span{a=b}]=trace'; do
    export RUST_LOG
    compare --version
done
