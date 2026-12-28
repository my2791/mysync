"""Retry only hosted Xcode jobs that never reached a runner."""
import json
import os
import subprocess
from urllib.parse import urlencode

MAX_RETRIES = 3
PICKUP_FAILURE = "The job was not acquired by Runner of type hosted even after multiple attempts"
WORKFLOWS = {
    ("Apple", ".github/workflows/apple.yml"): "Swift",
    ("TestFlight", ".github/workflows/testflight.yml"): "Upload",
}


def api(path, method="GET"):
    endpoint = f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"
    data = subprocess.check_output(["gh", "api", "--method", method, endpoint])
    return json.loads(data) if data else None


def retry(run, request=api):
    job_name = WORKFLOWS.get((run["name"], run["path"]))
    attempt = run["run_attempt"]
    if not job_name or run["conclusion"] != "failure" or not 1 <= attempt <= MAX_RETRIES:
        return "Not eligible or retry budget exhausted."
    if job_name == "Upload" and run["event"] != "workflow_dispatch":
        return "TestFlight must start with a manual dispatch."

    path = f"actions/runs/{run['id']}"
    # Both workflows have a single job. Never replay a run that began work
    # on an earlier attempt, even if a later manual retry failed in the queue.
    history = request(f"{path}/jobs?filter=all&per_page=100")
    jobs = history["jobs"]
    if history["total_count"] != attempt or sorted(j["run_attempt"] for j in jobs) != list(range(1, attempt + 1)):
        return "Unexpected job history."
    for job in jobs:
        if (job["name"] != job_name or job["labels"] != ["xcode-27"]
                or job["conclusion"] != "cancelled" or job["steps"] != []
                or job["runner_id"] or job["runner_name"]):
            return "A job ran, was assigned or did not match the expected Xcode job."

    job = max(jobs, key=lambda j: j["run_attempt"])
    annotations = request(f"check-runs/{job['id']}/annotations")
    if not any(a["annotation_level"] == "failure" and a["message"] == PICKUP_FAILURE for a in annotations):
        return "No hosted runner pickup failure."

    # Avoid displacing a newer run in the source workflow's concurrency group.
    if run["event"] == "pull_request":
        if not run["head_repository"]:
            return "Pull request source no longer exists."
        head = run["head_repository"]["owner"]["login"] + ":" + run["head_branch"]
        pulls = request("pulls?" + urlencode({"state": "open", "head": head}))
        if not any(pr["head"]["sha"] == run["head_sha"] for pr in pulls):
            return "Pull request closed or updated."
    else:
        query = {"per_page": 1}
        if job_name == "Swift":
            query["branch"] = run["head_branch"]
        latest = request(f"actions/workflows/{run['workflow_id']}/runs?" + urlencode(query))
        if not latest["workflow_runs"] or latest["workflow_runs"][0]["id"] != run["id"]:
            return "Superseded by another run."

    current = request(path)
    if current["run_attempt"] != attempt or current["status"] != "completed" or current["conclusion"] != "failure":
        return "Run already retried or no longer failed."
    request(f"actions/jobs/{job['id']}/rerun", "POST")
    return f"Requested retry {attempt} of {MAX_RETRIES} for {run['name']} run {run['id']}."


if __name__ == "__main__":
    with open(os.environ["GITHUB_EVENT_PATH"]) as event:
        print(retry(json.load(event)["workflow_run"]))
