"""The only place that reads the time, so that tests can replace it."""

import time


def now():
    return time.monotonic()
