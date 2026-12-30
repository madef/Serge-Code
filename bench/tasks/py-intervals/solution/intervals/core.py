"""Interval arithmetic on (start, end) pairs, end excluded."""


def merge(intervals):
    """Merge overlapping or touching intervals. Returns them sorted by start."""
    merged = []
    for start, end in sorted(intervals):
        if merged and start <= merged[-1][1]:
            merged[-1] = (merged[-1][0], max(merged[-1][1], end))
        else:
            merged.append((start, end))
    return merged


def total_length(intervals):
    """Total time covered, counting overlaps once."""
    return sum(end - start for start, end in merge(intervals))
