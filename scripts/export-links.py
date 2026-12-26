#!/usr/bin/env python3
"""Read explicit GitHub closing links with gh. Only a timestamp and public IDs are exported."""
import argparse
import datetime as dt
import json
import re
import subprocess

QUERY = """
query Links($owner: String!, $repo: String!, $states: [PullRequestState!], $cursor: String) {
  repository(owner: $owner, name: $repo) {
    isPrivate
    nameWithOwner
    pullRequests(first: 100, states: $states, after: $cursor, orderBy: {field:UPDATED_AT, direction:DESC}) {
      nodes {
        number
        closingIssuesReferences(first: 50) {
          nodes { number repository { nameWithOwner } }
        }
      }
      pageInfo { hasNextPage endCursor }
    }
  }
}
"""


def export(repo):
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo):
        raise ValueError("expected owner/repository")
    owner, name = repo.split("/")
    pairs = set()
    for states, pages in [(["OPEN"], 2), (["CLOSED", "MERGED"], 1)]:
        cursor = None
        for _ in range(pages):
            variables = dict(owner=owner, repo=name, states=states, cursor=cursor)
            result = subprocess.run(
                ["gh", "api", "--hostname", "github.com", "graphql", "--input", "-"],
                input=json.dumps(dict(query=QUERY, variables=variables)),
                text=True, stdout=subprocess.PIPE, check=True, timeout=45,
            )
            payload = json.loads(result.stdout)
            if payload.get("errors"):
                raise ValueError("incomplete GitHub response")
            data = payload["data"]["repository"]
            if data["isPrivate"] or data["nameWithOwner"].lower() != repo.lower():
                raise ValueError("expected this public repository")
            prs = data["pullRequests"]
            for pr in prs["nodes"]:
                for issue in pr["closingIssuesReferences"]["nodes"]:
                    if issue["repository"]["nameWithOwner"].lower() == repo.lower():
                        pairs.add((issue["number"], pr["number"]))
            if not prs["pageInfo"]["hasNextPage"]:
                break
            cursor = prs["pageInfo"]["endCursor"]
    return sorted(pairs)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("repository", nargs="+")
    args = parser.parse_args()
    links = {repo: export(repo) for repo in args.repository}
    print(json.dumps(dict(at=dt.datetime.now(dt.timezone.utc).isoformat(), links=links)))
