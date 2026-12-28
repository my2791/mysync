import unittest

from retry_xcode import PICKUP_FAILURE, retry


class RetryTests(unittest.TestCase):
    def setUp(self):
        self.run_info = dict(name="Apple", path=".github/workflows/apple.yml", event="pull_request",
                             id=42, workflow_id=7, run_attempt=1, conclusion="failure", head_sha="abc",
                             head_branch="feature/one", head_repository={"owner": {"login": "owner"}})
        self.job = dict(name="Swift", labels=["xcode-27"], id=100, run_attempt=1,
                        conclusion="cancelled", steps=[], runner_id=0, runner_name="")
        self.jobs = [self.job]
        self.annotations = [dict(annotation_level="failure", message=PICKUP_FAILURE)]
        self.current = dict(run_attempt=1, status="completed", conclusion="failure")
        self.latest = 42
        self.head = "abc"
        self.posts = []

    def request(self, path, method="GET"):
        if method == "POST":
            self.posts.append(path)
        elif path == "actions/runs/42/jobs?filter=all&per_page=100":
            return dict(total_count=len(self.jobs), jobs=self.jobs)
        elif path == "check-runs/100/annotations":
            return self.annotations
        elif path == "pulls?state=open&head=owner%3Afeature%2Fone":
            return [dict(head=dict(sha=self.head))]
        elif path in ("actions/workflows/7/runs?per_page=1", "actions/workflows/7/runs?per_page=1&branch=main"):
            return dict(workflow_runs=[dict(id=self.latest)])
        elif path == "actions/runs/42":
            return self.current
        else:
            self.fail(path)

    def test_apple_pr_and_main(self):
        retry(self.run_info, self.request)
        self.assertEqual(self.posts, ["actions/jobs/100/rerun"])
        self.posts.clear()
        retry(dict(self.run_info, event="push", head_branch="main"), self.request)
        self.assertEqual(self.posts, ["actions/jobs/100/rerun"])

    def test_testflight_retries_the_latest_job_only_and_stops_after_three_retries(self):
        self.run_info.update(name="TestFlight", path=".github/workflows/testflight.yml", event="workflow_dispatch")
        self.job.update(name="Upload")
        for attempt in range(1, 5):
            self.run_info.update(run_attempt=attempt)
            self.current.update(run_attempt=attempt)
            self.job.update(run_attempt=attempt)
            self.jobs = [self.job] + [dict(self.job, id=n, run_attempt=n) for n in range(1, attempt)]
            retry(self.run_info, self.request)
        self.assertEqual(self.posts, ["actions/jobs/100/rerun"] * 3)
        self.posts.clear()
        self.latest = 43
        self.jobs = [dict(self.job, run_attempt=1)]
        self.current.update(run_attempt=1)
        retry(dict(self.run_info, run_attempt=1), self.request)
        self.assertEqual(self.posts, [])

    def test_no_retry_for_started_jobs_other_failures_or_user_cancellations(self):
        for change in [dict(steps=[{"name": "Set up job"}]), dict(runner_name="Mac"), dict(runner_id=1),
                       dict(conclusion="failure"), dict(labels=["ubuntu-latest"]), dict(name="Other")]:
            self.jobs = [dict(self.job, **change)]
            retry(self.run_info, self.request)
        self.jobs = [self.job]
        retry(dict(self.run_info, conclusion="cancelled"), self.request)
        retry(dict(self.run_info, path=".github/workflows/other.yml"), self.request)
        self.annotations = [dict(annotation_level="failure", message="The operation was canceled.")]
        retry(self.run_info, self.request)
        self.annotations = []
        retry(self.run_info, self.request)
        self.assertEqual(self.posts, [])

    def test_prior_execution_and_stale_events(self):
        self.head = "newer"
        retry(self.run_info, self.request)
        self.head = "abc"
        self.current.update(run_attempt=2)
        retry(self.run_info, self.request)
        self.jobs.append(dict(self.job, run_attempt=2, id=101))
        self.job.update(steps=[{"name": "Build"}])
        retry(dict(self.run_info, run_attempt=2), self.request)
        self.assertEqual(self.posts, [])


if __name__ == "__main__":
    unittest.main()
