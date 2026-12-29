"""Score a reviewed run offline. IDs in criteria are one-based."""
import json
import sys
from pathlib import Path


def score(cases, run):
    ranks = []
    for task, result in zip(cases["known"], run["known"], strict=True):
        rank = result["rank"]
        if rank is not None and (type(rank) is not int or not 1 <= rank <= len(result["urls"]) <= 5):
            raise ValueError(task["query"])
        ranks.append(rank)
    print(run["version"], run["started"])
    print("Known ranks:", *("-" if r is None else r for r in ranks))
    print("First:", ranks.count(1), "Top 5:", len(ranks) - ranks.count(None), "of", len(ranks))

    read = missing = covered = total = 0
    for i, (task, pages) in enumerate(zip(cases["explore"], run["explore"], strict=True), 1):
        sources = [set() for _ in task["criteria"]]
        if len(pages) > 5:
            raise ValueError("More than five results")
        missing += 5 - len(pages)
        failures = []
        for rank, page in enumerate(pages, 1):
            if page.get("failure"):
                failures.append(f'{rank}: {page["failure"]}')
                continue
            source = page["source"]
            if not source or source == "review" or not page.get("note"):
                raise ValueError(f"Review {i}-{rank}")
            for n in page["criteria"]:
                if type(n) is not int or not 1 <= n <= len(sources):
                    raise ValueError(f"Invalid criterion at {i}-{rank}")
                sources[n - 1].add(source)
        readable = len(pages) - len(failures)
        read += readable
        total += len(sources)
        covered += sum(bool(s) for s in sources)
        print(f"{i}: read {readable}/{len(pages)}, missing {5-len(pages)},",
              "independent sources:", *map(len, sources), *failures)
    slots = 5 * len(run["explore"])
    print(f"Read {read}/{slots}, failed {slots-missing-read}, missing {missing}, covered {covered}/{total}")


if __name__ == "__main__":
    path = Path(sys.argv[1])
    score(json.loads(path.with_name("cases.json").read_text()), json.loads(path.read_text()))
