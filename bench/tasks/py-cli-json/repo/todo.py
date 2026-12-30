#!/usr/bin/env python3
"""A tiny to-do list kept in a JSON file."""

import argparse
import json
import os
import sys


def load(path):
    if not os.path.exists(path):
        return []
    with open(path, encoding="utf-8") as handle:
        return json.load(handle)


def save(path, tasks):
    with open(path, "w", encoding="utf-8") as handle:
        json.dump(tasks, handle, indent=2)


def cmd_add(args):
    tasks = load(args.file)
    task = {"id": max((t["id"] for t in tasks), default=0) + 1, "title": args.title, "done": False}
    tasks.append(task)
    save(args.file, tasks)
    print(f"added {task['id']}")
    return 0


def cmd_done(args):
    tasks = load(args.file)
    for task in tasks:
        if task["id"] == args.id:
            task["done"] = True
            save(args.file, tasks)
            print(f"done {task['id']}")
            return 0
    print(f"no task {args.id}", file=sys.stderr)
    return 1


def cmd_list(args):
    for task in load(args.file):
        mark = "x" if task["done"] else " "
        print(f"[{mark}] {task['id']} {task['title']}")
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(prog="todo")
    parser.add_argument("--file", default="todo.json")
    commands = parser.add_subparsers(dest="command", required=True)
    add = commands.add_parser("add")
    add.add_argument("title")
    add.set_defaults(run=cmd_add)
    done = commands.add_parser("done")
    done.add_argument("id", type=int)
    done.set_defaults(run=cmd_done)
    listing = commands.add_parser("list")
    listing.set_defaults(run=cmd_list)
    args = parser.parse_args(argv)
    return args.run(args)


if __name__ == "__main__":
    sys.exit(main())
