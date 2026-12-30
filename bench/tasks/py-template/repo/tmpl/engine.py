"""A very small template engine."""

import re


class TemplateError(Exception):
    def __init__(self, message, line=1):
        super().__init__(f"line {line}: {message}")
        self.line = line


def render(template, context):
    """Replaces {{ name }} by the value of name in context."""
    return re.sub(r"\{\{\s*(\w+)\s*\}\}", lambda m: str(context.get(m.group(1), "")), template)
