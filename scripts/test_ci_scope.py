import unittest
from ci_scope import select


class ScopeTests(unittest.TestCase):
    def test_icons(self):
        self.assertEqual(select(["apple/Mysync/Finance/Assets.xcassets/AppIcon.appiconset/icon.png",
                                 "app-web/src/finance/icon.svg"]), ({"Finance"}, {"finance"}))

    def test_multiple_apps(self):
        self.assertEqual(select(["apple/Mysync/Notes/Main.swift", "apple/Mysync/Tasks/Main.swift"]),
                         ({"Notes", "Tasks"}, set()))

    def test_web_consumers(self):
        self.assertEqual(select(["app-web/src/tasks/tasks.js"]), (set(), {"tasks", "books"}))
        self.assertEqual(select(["app-web/src/files/files.js"]),
                         (set(), {"files", "notes", "recipes", "books", "account", "tasks", "contacts"}))

    def test_shared_or_unknown_runs_everything(self):
        self.assertIsNone(select([]))
        for path in ["apple/Mysync/Shared/View.swift", "apple/Mysync/FileProvider/FileTree.swift",
                     "app-web/src/account.js", "app-web/src/new/main.js", "core/src/lib.rs",
                     "Cargo.lock", ".github/workflows/apple.yml", "scripts/ci_scope.py"]:
            self.assertIsNone(select(["app-web/src/finance/icon.svg", path]), path)


if __name__ == "__main__":
    unittest.main()
