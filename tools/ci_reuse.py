"""Decide whether a text edit of a pull request may reuse a green CI run of the same commit.

Writes `reuse=true` or `reuse=false` to GITHUB_OUTPUT. The answer is true only for an edit that keeps the base, when the
newest earlier full run of the same commit, pull request and base branch ended green and no full run failed when started again.
A run that was itself a reuse is no proof. A run started again runs everything; when only some of its jobs start again,
`ci-ok` refuses the earlier answer. The whole search has one time limit. In any doubt the answer is false and everything
runs.
"""

import json
import os
import sys
import threading
import time
import urllib.parse
import urllib.request

# The API shows the current base of a pull request, not the one a run used, and names no pull request for a run of a
# fork. This step name records both, the number and the base, in each run.
STEP_NAME = "Reaproveitar a execução verde deste commit (PR %s, base %s)"
# Jobs that every full run has and a reuse skips.
PROOF_JOBS = ("rust", "secrets")
# Limit of one request and of the whole search. The job `changes` still has to filter the paths after it.
TIMEOUT_SECONDS = 15
SEARCH_SECONDS = 60


def within(seconds, action):
    """Result of the action, or TimeoutError after the time. The limit of `urlopen` covers each read, not the sum."""
    ended = []

    def run():
        try:
            ended.append((action(), None))
        except Exception as error:
            ended.append((None, error))

    # A thread left behind does not hold the end of the script.
    thread = threading.Thread(target=run, daemon=True)
    thread.start()
    thread.join(seconds)
    if not ended:
        raise TimeoutError
    result, error = ended[0]
    if error:
        raise error
    return result


def with_deadline(fetch):
    """The same question to the API, with one deadline for all the requests together."""
    end = time.monotonic() + SEARCH_SECONDS

    def ask(path):
        left = end - time.monotonic()
        if left <= 0:
            raise TimeoutError
        return fetch(path, min(left, TIMEOUT_SECONDS))

    return ask


def api(path, timeout):
    request = urllib.request.Request(
        f"{os.environ['GITHUB_API_URL']}/repos/{os.environ['GITHUB_REPOSITORY']}/{path}",
        headers={"Authorization": f"Bearer {os.environ['GITHUB_TOKEN']}", "Accept": "application/vnd.github+json"},
    )

    def load():
        with urllib.request.urlopen(request, timeout=timeout) as answer:
            return json.load(answer)

    return within(timeout, load)


def jobs_of(run, fetch):
    answer = fetch(f"actions/runs/{run['id']}/jobs?per_page=100")
    if answer["total_count"] != len(answer["jobs"]):
        raise ValueError("lista de jobs incompleta")
    return answer["jobs"]


def results_of(jobs):
    return {job["name"]: job["conclusion"] for job in jobs}


def is_reuse(jobs):
    """Whether the run only trusted an earlier one: it decided, and skipped the jobs that every full run has."""
    results = results_of(jobs)
    return [results.get(name) for name in ("changes", *PROOF_JOBS)] == ["success", "skipped", "skipped"]


def green_run(env, fetch):
    """The full run to reuse, or None, and the reason."""
    sha, branch, current = env["HEAD_SHA"], env["HEAD_REF"], int(env["GITHUB_RUN_ID"])
    # Two forks may use the same branch name, and one branch may have had another pull request.
    pull, repository = int(env["PR_NUMBER"]), int(env["HEAD_REPO_ID"])
    query = urllib.parse.urlencode({"event": "pull_request", "head_sha": sha, "per_page": 100})
    answer = fetch(f"actions/workflows/ci.yml/runs?{query}")
    if answer["total_count"] != len(answer["workflow_runs"]):
        return None, "lista de execuções incompleta"
    runs = [
        run
        for run in answer["workflow_runs"]
        if run["id"] != current
        and (run["head_sha"], run["head_branch"], run["event"]) == (sha, branch, "pull_request")
        and run["head_repository"]["id"] == repository
    ]
    proof = None
    for run in sorted(runs, key=lambda run: run["id"], reverse=True):
        label, newer = f"execução {run['id']}", run["id"] > current
        passed, again = run["conclusion"] == "success", run["run_attempt"] > 1
        if run["status"] != "completed":
            if newer:
                continue  # It waits for this one.
            return None, f"{label} ainda não terminou"
        # Closed pull request: no job started, so it says nothing about the commit.
        if run["conclusion"] == "skipped":
            continue
        # A run started again keeps its id, so a failed later attempt counts even when it is older than the proof.
        if (newer and passed) or (proof and (passed or not again)):
            continue
        jobs = jobs_of(run, fetch)
        # Replaced while it waited. In a later attempt, the result of the earlier one is unknown.
        if run["conclusion"] == "cancelled" and not jobs and not again:
            continue
        if run["conclusion"] in ("success", "failure") and is_reuse(jobs):
            continue
        if not passed:
            return None, f"{label} terminou em {run['conclusion']}"
        results = results_of(jobs)
        for name in ("ci-ok", *PROOF_JOBS):
            if results.get(name) != "success":
                return None, f"{label} sem {name} verde"
        steps = [step["name"] for job in jobs if job["name"] == "changes" for step in job["steps"]]
        if STEP_NAME % (pull, env["BASE_REF"]) not in steps:
            return None, f"{label} não registra o mesmo PR e a mesma base"
        proof = run
    if proof:
        return proof, f"execução {proof['id']} verde"
    return None, "nenhuma execução completa deste commit"


def decide(env, fetch, log):
    if env.get("SAME_COMMIT_EDIT") != "true":
        print("Não é uma edição de texto: roda tudo.", file=log)
        return False
    # The attempt before this one may have failed, and `green_run` leaves this run out of the search.
    if env.get("GITHUB_RUN_ATTEMPT") != "1":
        print("Execução iniciada de novo: roda tudo.", file=log)
        return False
    try:
        run, reason = green_run(env, with_deadline(fetch))
    except Exception as error:  # Any failure of the question means "run everything", never "skip".
        run, reason = None, f"a pergunta à API falhou ({type(error).__name__})"
    print(f"{reason}: {'reaproveita' if run else 'roda tudo'}.", file=log)
    return run is not None


if __name__ == "__main__":
    answer = decide(os.environ, api, sys.stdout)
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        output.write(f"reuse={str(answer).lower()}\n")
