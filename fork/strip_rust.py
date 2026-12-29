#!/usr/bin/env python3
"""Remove Rust code that only compiles with the proprietary Windmill features.

Every `#[cfg(...)]` is evaluated with `enterprise` and `private` off and every other
predicate unknown. An item whose cfg is certainly false is deleted together with its
attributes and doc comments. A cfg that is certainly true loses only the attribute.
Anything undecided is kept unchanged.

Usage: strip_rust.py [--check] PATH...
  --check  change nothing, exit 1 if a file still holds code to remove
"""

import re
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import tree_sitter_rust
from tree_sitter import Language, Parser

OFF = {"enterprise", "private"}
RUST = Language(tree_sitter_rust.language())
TOKEN = re.compile(r'\s*(?:([A-Za-z_][A-Za-z0-9_]*)|("(?:[^"\\]|\\.)*")|([(),=]))')


def tokenize(text):
    text = re.sub(r"//[^\n]*|/\*.*?\*/", " ", text, flags=re.S).strip()
    pos, out = 0, []
    while pos < len(text):
        m = TOKEN.match(text, pos)
        if not m:
            raise ValueError(f"cannot read cfg predicate: {text!r}")
        out.append(m.group(1) or m.group(2) or m.group(3))
        pos = m.end()
    return out


def evaluate(text):
    """True, False, or None when the answer depends on a feature we do not decide."""
    toks = tokenize(text)
    pos = 0

    def peek():
        return toks[pos] if pos < len(toks) else None

    def take(expected=None):
        nonlocal pos
        tok = peek()
        if tok is None or (expected and tok != expected):
            raise ValueError(f"expected {expected!r}, got {tok!r} in {text!r}")
        pos += 1
        return tok

    def pred():
        name = take()
        if peek() == "(":
            take("(")
            args = []
            while peek() != ")":
                args.append(pred())
                if peek() == ",":
                    take(",")
            take(")")
            if name == "not":
                return None if args[0] is None else not args[0]
            if name == "all":
                return False if False in args else (None if None in args else True)
            if name == "any":
                return True if True in args else (None if None in args else False)
            return None
        if peek() == "=":
            take("=")
            value = take()[1:-1]
            return False if name == "feature" and value in OFF else None
        return None

    result = pred()
    if peek() is not None:
        raise ValueError(f"trailing tokens in {text!r}")
    return result


def cfg_predicate(attr, src):
    """The predicate text of `#[cfg(..)]` or `#![cfg(..)]`, else None."""
    body = src[attr.start_byte : attr.end_byte].decode()
    m = re.fullmatch(r"#\s*!?\s*\[\s*cfg\s*\((.*)\)\s*\]", body, flags=re.S)
    return m.group(1) if m else None


# Nodes that hold their own attributes as leading children instead of preceding siblings.
OWNS_ATTRIBUTES = {
    "match_arm", "last_match_arm", "field_initializer", "shorthand_field_initializer",
    "field_pattern", "closure_expression",
}


def own_verdicts(node, src):
    """(attribute, verdict) for the cfgs a node of OWNS_ATTRIBUTES starts with."""
    out = []
    for child in node.children:
        if child.type in ("line_comment", "block_comment"):
            continue
        if child.type != "attribute_item":
            break
        p = cfg_predicate(child, src)
        if p is not None:
            out.append((child, evaluate(p)))
    return out


def edits_for(src):
    """Byte ranges to delete, and descriptions of what could not be handled."""
    root = Parser(RUST).parse(src).root_node
    cuts, problems = [], []

    def line_of(node):
        return node.start_point[0] + 1

    def cut_if(node):
        """`if cfg!(..) { a } else { b }` with a decided cfg keeps only the live branch."""
        cond = node.child_by_field_name("condition")
        m = re.fullmatch(rb"cfg!\s*\((.*)\)", src[cond.start_byte : cond.end_byte], flags=re.S)
        verdict = evaluate(m.group(1).decode()) if m else None
        if verdict is None:
            return False
        body = node.child_by_field_name("consequence")
        other = node.child_by_field_name("alternative")
        live = body if verdict else (other.children[-1] if other else None)
        if live is None:
            # As the else branch of another `if`, the `else` has to go too.
            parent = node.parent
            cut = parent if parent.type == "else_clause" else node
            cuts.append((cut.start_byte, cut.end_byte))
        else:
            cuts.append((node.start_byte, live.start_byte))
            cuts.append((live.end_byte, node.end_byte))
        return True

    def visit_tokens(node):
        """Inside a macro call there are only tokens: `#`, `[cfg(..)]`, then the item."""
        kids = node.children
        i = 0
        while i < len(kids):
            text = src[kids[i].start_byte : kids[i].end_byte]
            is_attr = (text == b"#" and i + 1 < len(kids) and kids[i + 1].type == "token_tree")
            m = re.fullmatch(rb"\[\s*cfg\s*\((.*)\)\s*\]",
                             src[kids[i + 1].start_byte : kids[i + 1].end_byte],
                             flags=re.S) if is_attr else None
            verdict = evaluate(m.group(1).decode()) if m else None
            if verdict is True:
                cuts.append((kids[i].start_byte, kids[i + 1].end_byte))
                i += 2
                continue
            if verdict is None:
                if kids[i].type == "token_tree":
                    visit_tokens(kids[i])
                i += 1
                continue
            j = i + 2
            while j < len(kids):
                tok = src[kids[j].start_byte : kids[j].end_byte]
                after = src[kids[j + 1].start_byte : kids[j + 1].end_byte] if j + 1 < len(kids) else b""
                if tok in (b",", b";"):
                    break
                if tok in (b"}", b")", b"]"):
                    j -= 1
                    break
                if tok.startswith(b"{") and after not in (b",", b";", b"else", b".", b"?"):
                    break
                j += 1
            j = min(j, len(kids) - 1)
            cuts.append((kids[i].start_byte, kids[j].end_byte))
            i = j + 1

    def visit(node):
        if node.type == "token_tree":
            visit_tokens(node)
            return
        kids = node.children
        i = 0
        while i < len(kids):
            kid = kids[i]
            if kid.type == "inner_attribute_item":
                p = cfg_predicate(kid, src)
                if p is not None and evaluate(p) is False:
                    # The whole file or block is switched off.
                    cuts.append((node.start_byte, node.end_byte) if node is root
                                else (kid.end_byte, node.end_byte - 1))
                    return
                i += 1
                continue
            if kid.type in OWNS_ATTRIBUTES:
                own = own_verdicts(kid, src)
                if any(v is False for _, v in own):
                    end = kid.end_byte
                    if i + 1 < len(kids) and kids[i + 1].type == ",":
                        end = kids[i + 1].end_byte
                        i += 1
                    cuts.append((kid.start_byte, end))
                    i += 1
                    continue
                cuts.extend((a.start_byte, a.end_byte) for a, v in own if v is True)
            if kid.type == "if_expression" and cut_if(kid):
                i += 1
                continue
            if kid.type != "attribute_item":
                visit(kid)
                i += 1
                continue

            # An item's run of attributes, with comments between them.
            first = i
            attrs = []
            while i < len(kids) and kids[i].type in (
                "attribute_item", "line_comment", "block_comment",
            ):
                if kids[i].type == "attribute_item":
                    attrs.append(kids[i])
                i += 1
            verdicts = []
            for a in attrs:
                p = cfg_predicate(a, src)
                verdicts.append(evaluate(p) if p is not None else None)
            target = kids[i] if i < len(kids) else None
            if False not in verdicts:
                for a, v in zip(attrs, verdicts):
                    if v is True:
                        cuts.append((a.start_byte, a.end_byte))
                continue  # the target is visited on the next turn

            if target is None or target.type in ("}", ")", "]"):
                problems.append(f"line {line_of(attrs[0])}: cfg without an item")
                continue
            # Doc comments directly above belong to the removed item.
            start_node = kids[first]
            j = first - 1
            while j >= 0 and kids[j].type in ("line_comment", "block_comment"):
                text = src[kids[j].start_byte : kids[j].end_byte]
                if not text.startswith((b"///", b"/**")):
                    break
                start_node = kids[j]
                j -= 1
            end = target.end_byte
            i += 1
            # `#[cfg] a: 1,` and `#[cfg] stmt;`: the separator goes with the item.
            if i < len(kids) and kids[i].type in (",", ";"):
                end = kids[i].end_byte
                i += 1
            cuts.append((start_node.start_byte, end))

    visit(root)
    return cuts, problems


def widen(src, start, end):
    """Take the whole lines when nothing else is on them."""
    a = start
    while a > 0 and src[a - 1 : a] in (b" ", b"\t"):
        a -= 1
    b = end
    while b < len(src) and src[b : b + 1] in (b" ", b"\t"):
        b += 1
    if (a == 0 or src[a - 1 : a] == b"\n") and src[b : b + 1] == b"\n":
        return a, b + 1
    return start, end


def strip(src):
    problems = []
    # Removing an attribute exposes nothing new, but nested blocks need another pass.
    for _ in range(20):
        cuts, found = edits_for(src)
        problems = found
        if not cuts:
            return src, problems
        out, last = [], 0
        for start, end in sorted(widen(src, *c) for c in cuts if c[0] < c[1]):
            if start < last:
                continue
            out.append(src[last:start])
            last = end
        out.append(src[last:])
        src = b"".join(out)
    raise RuntimeError("no fixed point after 20 passes")


ATTR = re.compile(rb"#\s*!?\s*\[\s*cfg\s*\(")


def leftovers(src):
    """Lines with a cfg that is certainly false, found by text and not by syntax tree."""
    found = []
    for m in ATTR.finditer(src):
        line_start = src.rfind(b"\n", 0, m.start()) + 1
        if src[line_start : m.start()].lstrip().startswith((b"//", b"*")):
            continue
        depth, pos = 1, m.end()
        while depth and pos < len(src):
            depth += {40: 1, 41: -1}.get(src[pos], 0)
            pos += 1
        try:
            verdict = evaluate(src[m.end() : pos - 1].decode())
        except (ValueError, IndexError):
            continue  # quoted in a string
        if verdict is False:
            found.append(src.count(b"\n", 0, m.start()) + 1)
    return found


def process(args):
    path, check = args
    src = path.read_bytes()
    if b"cfg" not in src or not any(f.encode() in src for f in OFF):
        return str(path), False, []
    try:
        before = Parser(RUST).parse(src).root_node.has_error
        out, problems = strip(src)
        if not before and Parser(RUST).parse(out).root_node.has_error:
            tree = Parser(RUST).parse(out)
            node = tree.root_node
            while True:
                bad = next((c for c in node.children if c.has_error or c.is_missing), None)
                if bad is None:
                    break
                node = bad
            row = node.start_point[0]
            near = out.split(b"\n")[max(0, row - 3) : row + 3]
            problems.append("no longer parses after stripping, near:\n    "
                            + b"\n    ".join(near).decode(errors="replace"))
        problems += [f"line {n}: proprietary cfg left in place" for n in leftovers(out)]
    except (ValueError, RuntimeError) as e:
        return str(path), False, [str(e)]
    changed = out != src
    if changed and not check and not problems:
        path.write_bytes(out)
    return str(path), changed, problems


def main():
    args = sys.argv[1:]
    check = "--check" in args
    files = []
    for a in (x for x in args if x != "--check"):
        p = Path(a)
        files += [p] if p.is_file() else [
            f for f in p.rglob("*.rs") if "target" not in f.parts and not f.is_symlink()
        ]
    changed = failed = 0
    with ProcessPoolExecutor(max_workers=6) as pool:
        for name, did, problems in pool.map(process, [(f, check) for f in files], chunksize=8):
            changed += did
            if did and check:
                print(f"{name}: holds code to remove")
            for p in problems:
                failed += 1
                print(f"{name}: {p}", file=sys.stderr)
    print(f"{len(files)} files read, {changed} {'to change' if check else 'changed'}, {failed} problems")
    sys.exit(1 if failed or (check and changed) else 0)


if __name__ == "__main__":
    main()
