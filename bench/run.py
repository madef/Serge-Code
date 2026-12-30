#!/usr/bin/env python3
"""Serge Code benchmark.

Runs every task under every configuration and reports, for each pair, whether
the task's check passes, what it cost and how long it took.

A task is a folder of bench/tasks: `task.toml` (prompt, check), `repo/` (the
project the agent works on) and optionally `hidden/` (files copied over the
project after the agent has finished, usually tests it never saw).

    bench/run.py                         # everything
    bench/run.py --configs team --tasks py-intervals --runs 3
"""
import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys
import time
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent


def sh(args, cwd, env=None, timeout=300):
    return subprocess.run(args, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout)


def run_one(binary, config, task_dir, base, timeout):
    task = tomllib.loads((task_dir / "task.toml").read_text())
    if base.exists():
        shutil.rmtree(base)
    project = base / "project"
    shutil.copytree(task_dir / "repo", project)
    git = ["git", "-c", "user.name=bench", "-c", "user.email=bench@example.org"]
    sh(git + ["init", "-q"], project)
    sh(git + ["add", "-A"], project)
    sh(git + ["commit", "-qm", "start"], project)

    home = base / "home"
    (home / "config").mkdir(parents=True)
    (home / "config" / "config.toml").write_text(config.read_text() + f'\n[[folders]]\npath = "{project}"\n')
    keys = pathlib.Path.home() / ".config" / "serge-code" / "keys.toml"
    if keys.exists():
        shutil.copy(keys, home / "config" / "keys.toml")
    env = dict(os.environ, SERGE_CODE_HOME=str(home))

    result = {"config": config.stem, "task": task_dir.name, "passed": False, "reason": "no answer", "cost_usd": None, "input_tokens": 0, "output_tokens": 0, "delegations": 0}
    started = time.time()
    try:
        run = sh([binary, "run", "--json", "--cwd", str(project), task["prompt"]], project, env, timeout)
        output = run.stdout
    except subprocess.TimeoutExpired as expired:
        output = expired.stdout.decode() if isinstance(expired.stdout, bytes) else (expired.stdout or "")
        result["reason"] = "timeout"
    result["seconds"] = round(time.time() - started)
    for line in output.splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get("kind") == "stage" and event.get("role") == "developer":
            result["delegations"] += 1
        if event.get("kind") == "error":
            result["error"] = event.get("message", "")[:300]
        if event.get("kind") == "turn_ended":
            result["reason"] = event["reason"]
            result["cost_usd"] = event.get("cost_usd")
            result["input_tokens"] = event["usage"]["input_tokens"]
            result["output_tokens"] = event["usage"]["output_tokens"]
            result["by_role"] = event.get("by_role", [])
    sh([binary, "stop"], project, env)

    hidden = task_dir / "hidden"
    if hidden.exists():
        shutil.copytree(hidden, project, dirs_exist_ok=True)
    try:
        check = subprocess.run(task["check"], shell=True, cwd=project, capture_output=True, text=True, timeout=300)
        result["passed"] = check.returncode == 0
        result["check_tail"] = (check.stdout + check.stderr)[-600:]
    except subprocess.TimeoutExpired:
        result["check_tail"] = "check timed out"
    return result


def validate(tasks, work):
    """The benchmark checks itself: a task must fail as given and pass with its solution."""
    sound = True
    for task_dir in tasks:
        task = tomllib.loads((task_dir / "task.toml").read_text())
        verdicts = []
        for with_solution in (False, True):
            project = work / f"validate--{task_dir.name}"
            if project.exists():
                shutil.rmtree(project)
            shutil.copytree(task_dir / "repo", project)
            if with_solution:
                shutil.copytree(task_dir / "solution", project, dirs_exist_ok=True)
            if (task_dir / "hidden").exists():
                shutil.copytree(task_dir / "hidden", project, dirs_exist_ok=True)
            check = subprocess.run(task["check"], shell=True, cwd=project, capture_output=True, text=True, timeout=300)
            verdicts.append(check.returncode == 0)
            shutil.rmtree(project)
        ok = verdicts == [False, True]
        sound = sound and ok
        print(f"{'ok  ' if ok else 'BAD '} {task_dir.name:20} as given: {'passes' if verdicts[0] else 'fails'}, with its solution: {'passes' if verdicts[1] else 'fails'}")
    return 0 if sound else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", default=str(ROOT.parent / "target" / "release" / "serge-code"))
    parser.add_argument("--configs", nargs="*", help="names of bench/configs (default: all)")
    parser.add_argument("--tasks", nargs="*", help="names of bench/tasks (default: all)")
    parser.add_argument("--runs", type=int, default=1, help="runs of each pair (models are not deterministic)")
    parser.add_argument("--work", default=str(pathlib.Path.home() / ".cache" / "serge-code-bench"), help="working folder, on disk")
    parser.add_argument("--timeout", type=int, default=900, help="seconds allowed to one run")
    parser.add_argument("--validate", action="store_true", help="check the tasks themselves, without any model")
    args = parser.parse_args()

    configs = sorted(p for p in (ROOT / "configs").glob("*.toml") if not args.configs or p.stem in args.configs)
    tasks = sorted(p for p in (ROOT / "tasks").iterdir() if p.is_dir() and (not args.tasks or p.name in args.tasks))
    work = pathlib.Path(args.work)
    work.mkdir(parents=True, exist_ok=True)
    if args.validate:
        return validate(tasks, work)
    results = []
    for config in configs:
        for task in tasks:
            for run in range(args.runs):
                result = run_one(args.binary, config, task, work / f"{config.stem}--{task.name}--{run}", args.timeout)
                results.append(result)
                cost = "?" if result["cost_usd"] is None else f"${result['cost_usd']:.4f}"
                print(f"{'PASS' if result['passed'] else 'FAIL'}  {config.stem:12} {task.name:20} {result['seconds']:4}s  {cost:>8}  {result['reason']}", flush=True)

    out = work / f"results-{time.strftime('%Y%m%d-%H%M%S')}.json"
    out.write_text(json.dumps(results, indent=1))
    print()
    print(f"{'configuration':14} {'passed':>8} {'cost':>9} {'time':>7}")
    for config in configs:
        mine = [r for r in results if r["config"] == config.stem]
        if not mine:
            continue
        passed = sum(r["passed"] for r in mine)
        cost = sum(r["cost_usd"] or 0 for r in mine)
        unknown = any(r["cost_usd"] is None for r in mine)
        seconds = sum(r["seconds"] for r in mine)
        print(f"{config.stem:14} {passed:>4}/{len(mine):<3} {'>' if unknown else ' '}${cost:>7.4f} {seconds:>6}s")
    print(f"\nDetails: {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
