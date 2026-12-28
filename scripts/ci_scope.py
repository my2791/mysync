"""Select app checks for GitHub's pull request merge commit."""
import os
import subprocess

APPS = ("Notes", "Vault", "Tasks", "Contacts", "Books", "Recipes", "Repos", "Finance", "Files")
IOS = {name: "My" + name.lower() for name in APPS}
IOS["Notes"] = "Mysync"
WEB = [name.lower() for name in APPS] + ["account"]
# Other apps importing code or assets from these folders.
CONSUMERS = {
    "files": {"books", "recipes", "notes", "tasks", "contacts"},  # includes attachments.js
    "tasks": {"books"},
    "notes": {"account"},
}


def select(paths):
    ios, web = set(), set()
    for path in paths:
        parts = path.split("/")
        if len(parts) < 4:
            return None
        app = parts[2]
        if parts[:2] == ["apple", "Mysync"] and app in IOS:
            ios.add(app)
        elif parts[:2] == ["app-web", "src"] and app in WEB:
            web.add(app)
        else:
            return None  # Shared or unfamiliar paths require the full suite.

    if not (ios or web):
        return None
    pending = list(web)
    while pending:
        for app in CONSUMERS.get(pending.pop(), ()):
            if app not in web:
                web.add(app)
                pending.append(app)
    return ios, web


def scope():
    if os.environ.get("GITHUB_EVENT_NAME") != "pull_request":
        return None
    # Checkout fetches both parents. Compare the tested merge tree to the
    # base tree, including both sides of moves across app boundaries.
    parents = subprocess.check_output(["git", "rev-list", "--parents", "-1", "HEAD"]).split()
    if len(parents) != 3:
        return None
    diff = subprocess.check_output(["git", "diff", "--no-renames", "--name-only", "-z", "HEAD^1", "HEAD"])
    return select(os.fsdecode(diff).split("\0")[:-1])


if __name__ == "__main__":
    selected = scope()
    ios, web = selected or (IOS, WEB)
    print("full=" + ("true" if selected is None else "false"))
    print("schemes=" + " ".join(IOS[name] for name in IOS if name in ios))
    print("browser=" + " ".join("e2e.mjs" if name == "notes" else name + "-e2e.mjs"
                                for name in WEB if name in web))
