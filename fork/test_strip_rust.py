"""Run: python -m unittest test_strip_rust"""
import unittest
from strip_rust import evaluate, leftovers, strip


def s(text):
    out, problems = strip(text.encode())
    assert not problems, problems
    return out.decode()


class Evaluate(unittest.TestCase):
    def test_logic(self):
        for text, want in [
            ('feature = "enterprise"', False),
            ('not(feature = "enterprise")', True),
            ('all(feature = "enterprise", feature = "parquet")', False),
            ('all(not(feature = "private"), feature = "oauth2")', None),
            ('not(all(feature = "private", feature = "x"))', True),
            ('any(feature = "enterprise", feature = "x")', None),
            ('any(not(feature = "x"), feature = "enterprise")', None),
            ('all(test, windows)', None),
        ]:
            self.assertIs(evaluate(text), want, text)


class Strip(unittest.TestCase):
    def test_item_with_docs_and_attributes(self):
        self.assertEqual(
            s('fn a() {}\n/// doc\n#[derive(Debug)]\n#[cfg(feature = "enterprise")]\nstruct X { a: i32 }\nfn b() {}\n'),
            "fn a() {}\nfn b() {}\n")

    def test_true_cfg_loses_only_the_attribute(self):
        self.assertEqual(s('#[cfg(not(feature = "private"))]\nfn a() {}\n'), "fn a() {}\n")

    def test_undecided_is_kept(self):
        t = '#[cfg(all(feature = "oauth2", not(feature = "private")))]\nfn a() {}\n'
        self.assertEqual(s(t), t)

    def test_statements_fields_arms_args(self):
        self.assertEqual(s('fn f() {\n    #[cfg(feature = "enterprise")]\n    let x = 1;\n    g();\n}\n'),
                         "fn f() {\n    g();\n}\n")
        self.assertEqual(s('struct S {\n    a: i32,\n    #[cfg(feature = "private")]\n    b: i32,\n}\n'),
                         "struct S {\n    a: i32,\n}\n")
        self.assertEqual(s('fn f() {\n    match x {\n        #[cfg(feature = "enterprise")]\n        1 => a(),\n        _ => b(),\n    }\n}\n'),
                         "fn f() {\n    match x {\n        _ => b(),\n    }\n}\n")
        self.assertEqual(s('fn f() {\n    #[cfg(feature = "enterprise")]\n    {\n        a();\n    }\n    #[cfg(not(feature = "enterprise"))]\n    {\n        b();\n    }\n}\n'),
                         "fn f() {\n    {\n        b();\n    }\n}\n")
        self.assertEqual(s('fn f() {\n    #[cfg(feature = "enterprise")]\n    if a {\n        b();\n    } else {\n        c();\n    }\n    d();\n}\n'),
                         "fn f() {\n    d();\n}\n")

    def test_method_chain_after_item_is_not_split(self):
        self.assertEqual(s('fn f() {\n    #[cfg(feature = "enterprise")]\n    a.b().c(|x| { y }).await?;\n    d()\n}\n'),
                         "fn f() {\n    d()\n}\n")

    def test_initializer_field(self):
        self.assertEqual(s('fn f() -> S {\n    S {\n        a: 1,\n        #[cfg(feature = "enterprise")]\n        b: 2,\n        #[cfg(feature = "private")]\n        c,\n    }\n}\n'),
                         "fn f() -> S {\n    S {\n        a: 1,\n    }\n}\n")

    def test_if_cfg_macro(self):
        self.assertEqual(s('fn f() {\n    if cfg!(feature = "enterprise") {\n        a();\n    }\n    b();\n}\n'),
                         "fn f() {\n    b();\n}\n")
        self.assertEqual(s('fn f() {\n    if cfg!(feature = "enterprise") {\n        a()\n    } else {\n        b()\n    }\n}\n'),
                         "fn f() {\n    {\n        b()\n    }\n}\n")
        self.assertEqual(s('fn f() {\n    if x {\n        a()\n    } else if cfg!(feature = "enterprise") {\n        b()\n    }\n}\n').split(),
                         "fn f() { if x { a() } }".split())

    def test_inside_macros(self):
        self.assertEqual(s('lazy_static! {\n    #[cfg(feature = "enterprise")]\n    static ref A: X = { f(1, 2) };\n    static ref B: X = g();\n}\n'),
                         "lazy_static! {\n    static ref B: X = g();\n}\n")
        self.assertEqual(s('fn f() {\n    m! {\n        a = b() => {\n            #[cfg(feature = "enterprise")]\n            x(1, 2).await;\n            #[cfg(not(feature = "enterprise"))]\n            y();\n        }\n    }\n}\n').split(),
                         "fn f() { m! { a = b() => { y(); } } }".split())

    def test_leftovers_are_found_by_text(self):
        self.assertEqual(leftovers(b'a\n#[cfg(feature = "enterprise")]\nb'), [2])
        self.assertEqual(leftovers(b'// #[cfg(feature = "enterprise")]\n#[cfg(feature = "x")]'), [])

    def test_nested(self):
        self.assertEqual(s('mod m {\n    #[cfg(not(feature = "private"))]\n    fn a() {\n        #[cfg(feature = "private")]\n        b();\n    }\n}\n'),
                         "mod m {\n    fn a() {\n    }\n}\n")

    def test_strings_and_comments_are_not_code(self):
        t = 'const A: &str = "#[cfg(feature = \\"enterprise\\")]";\n// #[cfg(feature = "enterprise")]\nfn a() {}\n'
        self.assertEqual(s(t), t)

    def test_whole_file(self):
        self.assertEqual(s('#![cfg(feature = "enterprise")]\nfn a() {}\n').strip(), "")


if __name__ == "__main__":
    unittest.main()
