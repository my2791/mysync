# Fix an issue with Claude and review it with Codex

In an open mysync issue, comment `/pair-fix` on its own. Alternatively, run
[Pair fix](https://github.com/my2791/mysync/actions/workflows/pair-fix.yml)
on main with an issue number. Use one trigger per issue. Only
`davide-matasci` can start the workflow. It ignores comments on PRs.

## Enable once

1. With the GitHub account `davide-matasci`, confirm `my2791/mysync` is connected
   in [Codex code review settings](https://chatgpt.com/settings/code-review).
   Use on-demand reviews. Disable automatic reviews for this repo to avoid
   duplicate runs. Each pass posts its own review request.
2. Run `claude setup-token` locally and sign in with the Claude subscription.
   Save the result as `CLAUDE_CODE_OAUTH_TOKEN` in
   [Actions repository secrets](https://github.com/my2791/mysync/settings/secrets/actions).
3. Create a [fine-grained GitHub token](https://github.com/settings/personal-access-tokens/new)
   as the same account, resource owner `my2791`, only repository `mysync`.
   Set **Contents** and **Pull requests** to **Read and write**. Leave Metadata
   at its default. Obtain organization approval if required. Save the token
   as `PAIR_GITHUB_TOKEN` in the same Actions secrets. It authenticates the push,
   PR and review requests as the connected account, so ordinary PR CI runs.
   Do not grant workflow write access.
4. Keep Actions enabled with GitHub-owned actions allowed. No write access
   for the built-in Actions token or Claude GitHub App installation is required.
   Use the workflow once it is on main. Never paste either token into an issue.

## What to expect

Claude gets file tools only. A separate job checks the patch and opens a regular
PR. Existing PR workflows run the builds and tests. Claude cannot run shell
commands or regenerate Apple bindings. Inspect CI before merging, especially
for changes to core or native. Never run this on an issue you have not vetted.

The workflow requests a Codex review and waits up to 24 minutes for the
connector's completed review summary for that exact commit. Confirmed inline
findings allow one correction pass and one more review. There is no third pass,
no automatic CI repair, and no merge. Both subscriptions' usage limits apply.

Check the Actions summary and the PR. A missing or changed review summary,
unavailable quota, stale head, empty patch or outstanding second-round findings
stop automation for manual inspection. The connector's summary format is not a
guaranteed API. A green pair run does not replace passing CI. If a run stops,
inspect any existing PR before starting a fresh run. Re-running jobs is disabled.

Run `node --test .github/pair.test.mjs` to check the review decisions locally.
