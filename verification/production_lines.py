# /// script
# dependencies = ["tree-sitter==0.27.0", "tree-sitter-rust==0.24.2"]
# ///
"""Count occupied production Rust source lines across platform and feature variants."""
from pathlib import Path
import re
import sys

from tree_sitter import Language, Parser
import tree_sitter_rust

parser = Parser(Language(tree_sitter_rust.language()))
src = Path(sys.argv[1] if len(sys.argv) > 1 else "src")
counts = {}


def measure(path, module_dir):
    if path in counts:
        return
    root = parser.parse(path.read_bytes()).root_node
    if root.has_error:
        raise ValueError(f"Could not parse {path}")
    lines = set()

    def scan(node):
        if node.type in {"line_comment", "block_comment"}:
            return
        if not node.children:
            for offset, part in enumerate(node.text.splitlines()):
                if part.strip():
                    lines.add(node.start_point.row + offset)
            return
        if node.type == "mod_item" and node.child_by_field_name("body") is None:
            name = node.child_by_field_name("name").text.decode()
            child = module_dir / name
            file = child.with_suffix(".rs")
            measure(file if file.exists() else child / "mod.rs", child)
        attributes = []
        excluded = False
        for child in node.children:
            if child.type == "attribute_item":
                attributes.append(child)
                continue
            if child.type in {"line_comment", "block_comment"}:
                continue
            # A field or match arm can leave its separator in the parent.
            if excluded and child.type == ",":
                continue
            excluded = any(re.match(rb"#\[cfg\((?:all\()?test\b", a.text) for a in attributes)
            if not excluded:
                for a in attributes:
                    if not a.text.startswith(b"#[cfg_attr(test,"):
                        scan(a)
                scan(child)
            attributes.clear()

    scan(root)
    counts[path] = len(lines)


for crate_root in ("lib.rs", "main.rs"):
    measure(src / crate_root, src)
print(f"{sum(counts.values())} production Rust lines in {len(counts)} files")
