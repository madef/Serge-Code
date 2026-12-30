import unittest

from tmpl import TemplateError, render


class Thing:
    def __init__(self):
        self.label = "obj"
        self.inner = {"deep": 7}


class HiddenTest(unittest.TestCase):
    def test_dotted(self):
        ctx = {"user": {"name": "Ada", "address": {"city": "Paris"}}, "thing": Thing()}
        self.assertEqual(render("{{ user.name }} / {{ user.address.city }} / {{ thing.label }} / {{ thing.inner.deep }}", ctx), "Ada / Paris / obj / 7")

    def test_missing_is_empty(self):
        self.assertEqual(render("[{{ nope }}][{{ user.nope.deeper }}][{{ none }}]", {"user": {}, "none": None}), "[][][]")

    def test_escape_by_default(self):
        self.assertEqual(render("{{ x }}", {"x": "<a href=\"u\">Tom & 'Jerry'</a>"}), "&lt;a href=&quot;u&quot;&gt;Tom &amp; &#x27;Jerry&#x27;&lt;/a&gt;")

    def test_safe(self):
        self.assertEqual(render("{{ x|safe }} {{ x|upper|safe }}", {"x": "<b>hi</b>"}), "<b>hi</b> <B>HI</B>")

    def test_filters(self):
        ctx = {"name": "ada lovelace", "items": ["a", "b", "c"], "n": 3}
        self.assertEqual(render("{{ name|upper }}|{{ name|title }}|{{ items|length }}|{{ items|join:\", \" }}", ctx), "ADA LOVELACE|Ada Lovelace|3|a, b, c")

    def test_truncate(self):
        self.assertEqual(render("{{ a|truncate:5 }} {{ b|truncate:5 }} {{ a|truncate:n }}", {"a": "abcdefgh", "b": "abcde", "n": 2}), "abcde… abcde ab…")

    def test_default(self):
        self.assertEqual(render("{{ a|default:\"none\" }} {{ b|default:\"none\" }} {{ c|default:\"x\"|upper }} {{ d|default:fallback }}", {"a": "", "c": None, "d": "set", "fallback": "f"}), "none none X set")

    def test_join_escapes(self):
        self.assertEqual(render("{{ items|join:\" & \" }}", {"items": ["<a>", "b"]}), "&lt;a&gt; &amp; b")

    def test_unknown_filter(self):
        with self.assertRaises(TemplateError):
            render("{{ x|shout }}", {"x": "a"})

    def test_if_else(self):
        template = "{% if n > 10 %}big{% elif n > 5 %}medium{% else %}small{% endif %}"
        self.assertEqual([render(template, {"n": n}) for n in (20, 7, 1)], ["big", "medium", "small"])

    def test_if_truthiness_and_not(self):
        template = "{% if items %}has{% endif %}{% if not items %}none{% endif %}"
        self.assertEqual(render(template, {"items": [1]}), "has")
        self.assertEqual(render(template, {"items": []}), "none")
        self.assertEqual(render(template, {}), "none")

    def test_comparisons(self):
        ctx = {"role": "admin", "a": 3, "b": 3, "name": "x"}
        self.assertEqual(render("{% if role == \"admin\" %}1{% endif %}{% if role != 'user' %}2{% endif %}{% if a == b %}3{% endif %}{% if a >= 3 %}4{% endif %}{% if a < 3 %}5{% endif %}{% if a <= b %}6{% endif %}", ctx), "12346")

    def test_and_binds_tighter_than_or(self):
        template = "{% if a or b and c %}yes{% else %}no{% endif %}"
        self.assertEqual(render(template, {"a": True, "b": False, "c": False}), "yes")
        self.assertEqual(render(template, {"a": False, "b": True, "c": False}), "no")
        self.assertEqual(render("{% if not a and b %}yes{% else %}no{% endif %}", {"a": False, "b": True}), "yes")

    def test_for(self):
        self.assertEqual(render("{% for x in items %}{{ loop.index }}:{{ x }}{% if not loop.last %}, {% endif %}{% endfor %}", {"items": ["a", "b", "c"]}), "1:a, 2:b, 3:c")

    def test_for_loop_vars(self):
        self.assertEqual(render("{% for x in items %}{% if loop.first %}[{% endif %}{{ x }}/{{ loop.length }}{% if loop.last %}]{% endif %}{% endfor %}", {"items": [1, 2]}), "[1/22/2]")

    def test_for_else(self):
        template = "{% for x in items %}{{ x }}{% else %}empty{% endfor %}"
        self.assertEqual(render(template, {"items": []}), "empty")
        self.assertEqual(render(template, {}), "empty")
        self.assertEqual(render(template, {"items": ["a"]}), "a")

    def test_nested_for(self):
        ctx = {"rows": [{"name": "r1", "cells": [1, 2]}, {"name": "r2", "cells": [3]}]}
        self.assertEqual(render("{% for row in rows %}{{ row.name }}({% for c in row.cells %}{{ loop.index }}={{ c }};{% endfor %}){{ loop.index }} {% endfor %}", ctx), "r1(1=1;2=2;)1 r2(1=3;)2 ")

    def test_loop_variable_does_not_leak(self):
        self.assertEqual(render("{% for x in items %}{{ x }}{% endfor %}[{{ x }}]", {"items": ["a"], "x": "outer"}), "a[outer]")

    def test_escaped_in_blocks(self):
        self.assertEqual(render("{% for x in items %}{{ x }}{% endfor %}", {"items": ["<i>"]}), "&lt;i&gt;")

    def test_text_is_kept_as_is(self):
        self.assertEqual(render("a < b & c\n  {{ x }}\n", {"x": 1}), "a < b & c\n  1\n")

    def test_unknown_tag(self):
        with self.assertRaises(TemplateError) as caught:
            render("line one\n{% include \"x\" %}", {})
        self.assertEqual(caught.exception.line, 2)

    def test_unclosed_block(self):
        with self.assertRaises(TemplateError) as caught:
            render("a\nb\n{% if x %}\nnever closed\n", {"x": 1})
        self.assertEqual(caught.exception.line, 3)

    def test_unexpected_closing(self):
        with self.assertRaises(TemplateError) as caught:
            render("ok\n\n{% endfor %}", {})
        self.assertEqual(caught.exception.line, 3)
        with self.assertRaises(TemplateError):
            render("{% if a %}x{% endfor %}", {"a": 1})


if __name__ == "__main__":
    unittest.main()
