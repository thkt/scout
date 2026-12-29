"""Collect one live Parallel fast run. Review the saved bodies before scoring."""
import json
import subprocess
import sys
from datetime import datetime
from pathlib import Path


def run(scout, *args):
    return subprocess.run([scout, *args], capture_output=True, text=True, timeout=120)


def collect(scout, directory):
    directory.mkdir(parents=True)
    cases = Path(__file__).with_name("cases.json").read_text()
    (directory / "cases.json").write_text(cases)
    result = dict(started=datetime.now().astimezone().isoformat(timespec="seconds"),
                  version=run(scout, "--version").stdout.strip(), known=[], explore=[])
    for group, tasks in json.loads(cases).items():
        for i, task in enumerate(tasks, 1):
            args = ([task["query"]] if group == "known" else
                    [*task["queries"], "--objective", task["objective"]])
            search = run(scout, "search", "--json", *args)
            if search.returncode:
                sys.exit(search.stderr)
            urls = [s["url"] for s in json.loads(search.stdout)["data"]["sources"][:5]]
            print(group, i, *urls, sep="\n", flush=True)
            if group == "known":
                result[group].append(dict(urls=urls, rank="review"))
                continue
            pages = []
            result[group].append(pages)
            for rank, url in enumerate(urls, 1):
                page = dict(url=url)
                pages.append(page)
                try:
                    fetch = run(scout, "fetch", "--json", url)
                except subprocess.TimeoutExpired:
                    page["failure"] = "timeout (120s)"
                    continue
                if fetch.returncode:
                    error = json.loads(fetch.stderr)["error"]
                    page["failure"] = f'{error["code"]}: {error["message"]}'
                    continue
                body = json.loads(fetch.stdout)["data"]["markdown"]
                if not body.strip():
                    page["failure"] = "empty"
                    continue
                (directory / f"{i}-{rank}.md").write_text(body)
                page.update(source="review", criteria=[])
    (directory / "run.json").write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")


if __name__ == "__main__":
    collect(sys.argv[1], Path(sys.argv[2]))
