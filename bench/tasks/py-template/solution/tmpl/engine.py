"""A small template engine: variables, filters, conditions, loops."""

import html
import re


class TemplateError(Exception):
    def __init__(self, message, line=1):
        super().__init__(f"line {line}: {message}")
        self.line = line


TOKEN = re.compile(r"(\{\{.*?\}\}|\{%.*?%\})", re.S)
WORD = re.compile(r"\s*(\"(?:[^\"\\]|\\.)*\"|'(?:[^'\\]|\\.)*'|==|!=|<=|>=|<|>|[\w.]+)")


def _lookup(name, scopes):
    parts = name.split(".")
    current = None
    for scope in reversed(scopes):
        if parts[0] in scope:
            current = scope[parts[0]]
            break
    else:
        return None
    for part in parts[1:]:
        if isinstance(current, dict):
            current = current.get(part)
        else:
            current = getattr(current, part, None)
        if current is None:
            return None
    return current


def _operand(word, scopes):
    if word[0] in "\"'":
        return word[1:-1]
    if re.fullmatch(r"-?\d+", word):
        return int(word)
    if re.fullmatch(r"-?\d+\.\d+", word):
        return float(word)
    if word in ("true", "True"):
        return True
    if word in ("false", "False"):
        return False
    if word in ("none", "None"):
        return None
    return _lookup(word, scopes)


def _words(text, line):
    words, position = [], 0
    while position < len(text):
        if text[position:].strip() == "":
            break
        match = WORD.match(text, position)
        if not match:
            raise TemplateError(f"cannot read condition: {text}", line)
        words.append(match.group(1))
        position = match.end()
    return words


COMPARE = {
    "==": lambda a, b: a == b,
    "!=": lambda a, b: a != b,
    "<": lambda a, b: a < b,
    ">": lambda a, b: a > b,
    "<=": lambda a, b: a <= b,
    ">=": lambda a, b: a >= b,
}


def _condition(text, scopes, line):
    words = _words(text, line)

    def comparison(i):
        left = _operand(words[i], scopes)
        if i + 1 < len(words) and words[i + 1] in COMPARE:
            right = _operand(words[i + 2], scopes)
            try:
                return COMPARE[words[i + 1]](left, right), i + 3
            except TypeError:
                return False, i + 3
        return bool(left), i + 1

    def negation(i):
        if words[i] == "not":
            value, i = negation(i + 1)
            return not value, i
        return comparison(i)

    def conjunction(i):
        value, i = negation(i)
        while i < len(words) and words[i] == "and":
            other, i = negation(i + 1)
            value = value and other
        return value, i

    def disjunction(i):
        value, i = conjunction(i)
        while i < len(words) and words[i] == "or":
            other, i = conjunction(i + 1)
            value = value or other
        return value, i

    try:
        value, end = disjunction(0)
    except IndexError:
        raise TemplateError(f"incomplete condition: {text}", line)
    if end != len(words):
        raise TemplateError(f"cannot read condition: {text}", line)
    return value


def _split_filters(text):
    parts, current, quote = [], "", None
    for char in text:
        if quote:
            current += char
            if char == quote:
                quote = None
        elif char in "\"'":
            quote = char
            current += char
        elif char == "|":
            parts.append(current)
            current = ""
        else:
            current += char
    parts.append(current)
    return [part.strip() for part in parts]


def _output(text, scopes, line):
    parts = _split_filters(text)
    value = _operand(parts[0], scopes) if parts[0] else None
    safe = False
    for part in parts[1:]:
        name, _, raw = part.partition(":")
        name = name.strip()
        argument = _operand(raw.strip(), scopes) if raw.strip() else None
        if name == "safe":
            safe = True
        elif name == "upper":
            value = "" if value is None else str(value).upper()
        elif name == "lower":
            value = "" if value is None else str(value).lower()
        elif name == "title":
            value = "" if value is None else str(value).title()
        elif name == "length":
            value = 0 if value is None else len(value)
        elif name == "truncate":
            value = "" if value is None else str(value)
            if len(value) > int(argument):
                value = value[: int(argument)] + "…"
        elif name == "default":
            if value is None or value == "":
                value = argument
        elif name == "join":
            value = str(argument).join(str(item) for item in (value or []))
        else:
            raise TemplateError(f"unknown filter: {name}", line)
    text = "" if value is None else str(value)
    return text if safe else html.escape(text, quote=True)


def _parse(template):
    root = []
    stack = [("root", root, None, 1)]
    line = 1
    for piece in TOKEN.split(template):
        here = line
        line += piece.count("\n")
        body = stack[-1][1]
        if piece.startswith("{{"):
            body.append(("var", piece[2:-2].strip(), here))
        elif piece.startswith("{%"):
            words = piece[2:-2].strip().split(None, 1)
            tag = words[0] if words else ""
            rest = words[1] if len(words) > 1 else ""
            kind = stack[-1][0]
            if tag == "if":
                node = ["if", [(rest, [])], None, here]
                body.append(node)
                stack.append(("if", node[1][-1][1], node, here))
            elif tag == "elif" and kind == "if":
                node = stack.pop()[2]
                node[1].append((rest, []))
                stack.append(("if", node[1][-1][1], node, here))
            elif tag == "else" and kind == "if":
                node = stack.pop()[2]
                node[2] = []
                stack.append(("ifelse", node[2], node, here))
            elif tag == "endif" and kind in ("if", "ifelse"):
                stack.pop()
            elif tag == "for":
                match = re.fullmatch(r"(\w+)\s+in\s+([\w.]+)", rest.strip())
                if not match:
                    raise TemplateError(f"cannot read loop: {rest}", here)
                node = ["for", match.group(1), match.group(2), [], None, here]
                body.append(node)
                stack.append(("for", node[3], node, here))
            elif tag == "else" and kind == "for":
                node = stack.pop()[2]
                node[4] = []
                stack.append(("forelse", node[4], node, here))
            elif tag == "endfor" and kind in ("for", "forelse"):
                stack.pop()
            elif tag in ("elif", "else", "endif", "endfor"):
                raise TemplateError(f"unexpected {tag}", here)
            else:
                raise TemplateError(f"unknown tag: {tag}", here)
        elif piece:
            body.append(("text", piece))
    if len(stack) > 1:
        raise TemplateError("block never closed", stack[-1][2][-1])
    return root


def _render(nodes, scopes):
    out = []
    for node in nodes:
        if node[0] == "text":
            out.append(node[1])
        elif node[0] == "var":
            out.append(_output(node[1], scopes, node[2]))
        elif node[0] == "if":
            for condition, body in node[1]:
                if _condition(condition, scopes, node[3]):
                    out.append(_render(body, scopes))
                    break
            else:
                if node[2] is not None:
                    out.append(_render(node[2], scopes))
        elif node[0] == "for":
            items = list(_lookup(node[2], scopes) or [])
            if not items and node[4] is not None:
                out.append(_render(node[4], scopes))
            for index, item in enumerate(items):
                loop = {"index": index + 1, "first": index == 0, "last": index == len(items) - 1, "length": len(items)}
                out.append(_render(node[3], scopes + [{node[1]: item, "loop": loop}]))
    return "".join(out)


def render(template, context):
    return _render(_parse(template), [context])
