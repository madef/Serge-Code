"""Free time in a working day. Times are minutes since midnight."""

from .core import merge


def free_slots(meetings, day_start, day_end):
    """The free (start, end) slots between day_start and day_end."""
    slots = []
    cursor = day_start
    for start, end in merge(meetings):
        start, end = max(start, day_start), min(end, day_end)
        if start >= end:
            continue
        if start > cursor:
            slots.append((cursor, start))
        cursor = max(cursor, end)
    if cursor < day_end:
        slots.append((cursor, day_end))
    return slots
