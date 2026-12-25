"""Decide whether a text edit of a pull request may reuse a green CI run of the same commit.

Writes `reuse=true` or `reuse=false` to GITHUB_OUTPUT. The answer is true only for an edit that keeps the base, when the
newest earlier run of the same commit, branch and base branch ended green. In any doubt it is false and everything runs.
"""

import json
import os
import sys
import urllib.parse
import urllib.request

# The API shows the current base of a pull request, not the one a run used. This step name records it in each run.
STEP_NAME = "Reaproveitar a execução verde deste commit (base %s)"
TIMEOUT_SECONDS = 15


def api(path):
    request = urllib.request.Request(
        f"{os.environ['GITHUB_API_URL']}/repos/{os.environ['GITHUB_REPOSITORY']}/{path}",
        headers={"Authorization": f"Bearer {os.environ['GITHUB_TOKEN']}", "Accept": "application/vnd.github+json"},
    )
    with urllib.request.urlopen(request, timeout=TIMEOUT_SECONDS) as answer:
        return json.load(answer)


def jobs_of(run, fetch):
    answer = fetch(f"actions/runs/{run['id']}/jobs?per_page=100")
    if answer["total_count"] != len(answer["jobs"]):
        raise ValueError("lista de jobs incompleta")
    return answer["jobs"]


def green_run(env, fetch):
    """The earlier run to reuse, or None, and the reason."""
    sha, branch, current = env["HEAD_SHA"], env["HEAD_REF"], int(env["GITHUB_RUN_ID"])
    query = urllib.parse.urlencode({"event": "pull_request", "head_sha": sha, "per_page": 100})
    runs = [
        run
        for run in fetch(f"actions/workflows/ci.yml/runs?{query}")["workflow_runs"]
        if run["id"] < current
        and (run["head_sha"], run["head_branch"], run["event"]) == (sha, branch, "pull_request")
    ]
    for run in sorted(runs, key=lambda run: run["id"], reverse=True):
        label = f"execução {run['id']}"
        if run["status"] != "completed":
            return None, f"{label} ainda não terminou"
        # Closed pull request, or a run replaced while it waited: no job started, so it says nothing about the commit.
        if run["conclusion"] == "skipped" or (run["conclusion"] == "cancelled" and not jobs_of(run, fetch)):
            continue
        if run["conclusion"] != "success":
            return None, f"{label} terminou em {run['conclusion']}"
        jobs = {job["name"]: job for job in jobs_of(run, fetch)}
        if jobs.get("ci-ok", {}).get("conclusion") != "success":
            return None, f"{label} sem ci-ok verde"
        if STEP_NAME % env["BASE_REF"] not in [step["name"] for step in jobs.get("changes", {}).get("steps", [])]:
            return None, f"{label} não registra a mesma base"
        return run, f"{label} verde"
    return None, "nenhuma execução anterior deste commit"


def decide(env, fetch, log):
    if env.get("SAME_COMMIT_EDIT") != "true":
        print("Não é uma edição de texto: roda tudo.", file=log)
        return False
    try:
        run, reason = green_run(env, fetch)
    except Exception as error:  # Any failure of the question means "run everything", never "skip".
        run, reason = None, f"a pergunta à API falhou ({type(error).__name__})"
    print(f"{reason}: {'reaproveita' if run else 'roda tudo'}.", file=log)
    return run is not None


if __name__ == "__main__":
    answer = decide(os.environ, api, sys.stdout)
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        output.write(f"reuse={str(answer).lower()}\n")
