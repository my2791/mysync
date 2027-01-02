# mysync on Apple devices

Choose **Account → Theme** in any app to set the appearance for all nine
apps and the web. **System** follows iOS by default. **Light** and **Dark**
override it. Other apps pick up the change when they sync.

## Myfiles

The Myfiles target uses the same Keychain session and encrypted replica as
the other apps, with a separate local database. Rebuild the Swift package on
a Mac with `sh scripts/build-apple.sh`, select the Myfiles scheme and configure
the same team and Keychain group as the other targets. See the
[storage setup](../server/deploy/files.md) before attempting uploads.

Use the menu to upload a document, import a folder from iCloud Drive,
create folders or open the recycle bin.
Tap a file to preview it with Quick Look. The app downloads and decrypts a
temporary copy, then removes it when the preview closes. Long press and
choose Export to save a copy, including for formats Quick Look cannot open.
Long press also offers rename, favorite and recycle actions. Tapping a binned
item restores it at the root. History, attachment linking and offline selection
are currently web features. Verify imports, previews, exports, sign-out and background sync on iOS
before shipping.

### Background folder imports

Build with Xcode 26 for continued processing on iOS 26. Sign the embedded
MyfilesImport widget with the app team using `xyz.matasci.myfiles.import`.
On iOS 26 the system can grant extra execution time and show progress on the
Lock Screen and Dynamic Island. If the request is refused or the OS is older,
myfiles requests a Live Activity on iOS 16.2 and later when enabled. It shows
counts without paths. Background time is limited and progress may pause.
Tap the activity to return to myfiles for Pause, Resume and Cancel.

The app scans the folder first. Progress covers missing files and uses
byte sizes when the provider supplies them. Pause keeps the source bookmark.
The system stop button or task expiration also pauses the import. Cancel
discards the bookmark. Files already copied stay in place in either case.
After unexpected termination, reopen myfiles with the same session to retry.
The bookmark is encrypted for this login and excluded from backup. The
app scans the source again, including new files, skips existing names and
restarts an interrupted file from its first chunk. If access expires, pick
the original folder again under the same destination. Check failures, skips
and sync status before removing originals.

The app uses its normal connection during continued processing. When
background time is about to run out, it can hand a sealed chunk to iOS
using a single-use ticket from the updated server. The ticket expires in
15 minutes and requires a live session on redemption. The system transfer
queue never receives an account token. Older servers returning 404 or 405
use the usual in-app transport.

The importer runs up to three files concurrently, with one chunk per
file in flight. It uses one file at a time if the server does not advertise
a transfer queue or the capability check fails. It asks iCloud for upcoming
files while reading current ones. Concurrent workers can share a durable
SQLite commit. Each waits
for its chunk journal before sending, and for the record before counting
a file as copied. The destination index includes new names immediately.
The list refreshes after the import and when remote changes arrive.

In Console, filter by subsystem `xyz.matasci.myfiles` and category `Import`
for aggregate times in milliseconds. Compare wall time on the same files
and connection using empty destinations. Read time includes file provider
waits, store time measures shared commits, and upload includes network
retries. Final sync measures the last drain. Concurrent times overlap.
No filenames, paths or keys are logged. See [server timing and optional S3
connection reuse](../server/deploy/files.md#optional-persistent-s3-uploads).

Device regression checks

- On battery and cellular, import a nested folder with fewer than 50 items
  and a file over 4 MiB. Lock the phone during upload. With continued
  processing granted, check that progress advances and all files appear
  on the web before reopening myfiles.
- Allow chunk uploads but interrupt the final record sync. Check that
  myfiles reports pending changes and that they sync after reconnection.
- Pause during a cloud read. Check for “Pausing…” until the read returns,
  then reopen and verify that the import stays paused. Repeat the import
  with Live Activities disabled and after force-quitting during upload.
  Check that signing out clears the saved import.

### Apple Files on iPhone and iPad

Sign **Myfiles** and its embedded **MyfilesProvider** extension with the same
team. Enable the App Group `group.xyz.matasci.myfiles` and the existing
shared Keychain group on both App IDs. Launch myfiles and sign in. In
Files → Browse → … → Edit, enable **myfiles** under Locations.

Use Copy and Paste in either direction between iCloud Drive and myfiles.
The provider supports browsing, downloads and additions. Use the app or web
client for edits, replacements and deletions. A same-name destination is a
collision. Rename one copy first. Files submits a folder before its children.
Each item is acknowledged separately after server sync. If a copy stops,
already confirmed items remain. Check for missing children before retrying
or removing the source. A lost response can leave a committed item on the
server. Refresh before retrying. The limit is 256 GiB per file.

If a listing looks stale, open myfiles and choose **… → Sync now**. After
the server sync finishes, the extension expires the next working-set sync
anchor once, even if nothing changed. This asks iPadOS to read a fresh
listing without importing local copies back into myfiles.
A refresh request that fails appears separately from the sync status.

**Privacy and availability.** The extension uses a separate in-memory replica.
Its protected cache keeps the last two working-set listings per account
as opaque item IDs and version hashes so it can report changes after a restart.
File names and chunk keys are inside encrypted sync records. Only sealed chunks
go to object storage. New listings and transfers require a reachable server,
the current shared session and an unlocked device. The extension decrypts
downloads one chunk at a time into a randomly named, fully protected file in
the system provider temporary directory. It removes partial files on failure.
After handoff, iOS manages local plaintext, including downloaded files, names,
search indexes and previews. Files can show cached items offline or without
calling the extension again. Use Remove Download where available. Copies
exported to iCloud Drive or other apps follow their own storage policies.

Signing out in myfiles revokes provider access and requests removal of the
account's location. Signing out in a sibling app blocks new provider requests
as soon as the shared session disappears. Reopen myfiles to remove the old
location. Sign-out does not erase independent copies or guarantee secure
erasure of system caches. Finish pending Files uploads before signing out.

### Testing the provider

Start the test server described below with `MYSYNC_OBJECTS` set to a writable
temporary directory. From the repository root with Rust and Swift installed,
run `MYSYNC_TEST_SERVER=http://127.0.0.1:3199 sh scripts/test-file-provider.sh`.
It creates a disposable account and checks nested imports, downloads from
another replica, collisions, a short source, denied access and an offline server.

On a signed device, also verify the system integration.

1. In iCloud Drive prepare a folder containing an empty folder, a nested
   folder, a zero-byte file and a binary file larger than 4 MiB. Record the
   relative paths and SHA-256 hashes on a Mac.
2. Copy the folder to myfiles in Files. Sync the web app on a second device.
   Compare its paths and download and hash the files. Copy the tree from
   myfiles to a fresh directory in iCloud Drive and compare all paths and
   hashes again. Check that a duplicate paste leaves the originals intact.
3. In airplane mode try an uncached download and a paste. Verify Files shows
   a pending transfer or error. Reconnect and check the actual server state.
   Lock during a large transfer and verify new provider reads fail while locked.
   Unlock and reopen myfiles. Sign out and verify the location disappears.
   Sign in as a different account and check that no previous items appear.
4. Browse the root and a nested folder in Files. In myfiles import a folder,
   rename a file, then bin and restore an item.
   After each sync check both listings in Files without manual refresh.
   Repeat with the extension stopped between browsing and editing. Verify
   moves made on the web appear in both folders after myfiles syncs.
   With both downloaded and cloud-only files, tap **Sync now** twice when
   nothing is pending. Check for one anchor expiration per completed refresh
   and verify on the web that no duplicates or binned items appeared. Repeat
   with a stale filename and confirm only the new name remains.

`MysyncCore/` is a Swift package holding the mysync core: the same Rust code
the web app runs, with a Swift interface generated from `native/src/lib.rs`.
Everything that must be the same on every device (encryption, sync, conflicts,
searches, the bin, tables, what to ask the server) is in there. An app adds
three things: the screens, somewhere to store the records the core hands it,
and the few lines in `Transport.swift` that carry a request to the server.

## Building the package

On a Mac with Xcode and [Rust](https://rustup.rs):

```sh
sh scripts/build-apple.sh        # iPhone, simulator and Mac; a few minutes the first time
sh scripts/build-apple.sh mac    # this Mac only: enough for the tests
```

This writes `MysyncCore/MysyncCoreFFI.xcframework` and
`MysyncCore/Sources/MysyncCore/Generated.swift`. Neither is in the repository;
run the script again after pulling changes to `core/` or `native/`.

## Testing it

```sh
cd apple/MysyncCore && swift test
```

One test runs a whole account against a real server. Start one that takes new
accounts and point the test at it:

```sh
MYSYNC_LISTEN=127.0.0.1:3199 MYSYNC_DATA=/tmp/mysync-test.sqlite MYSYNC_OBJECTS=/tmp/mysync-test-objects MYSYNC_REGISTRATION=open cargo run -p mysync-server &
MYSYNC_TEST_SERVER=http://127.0.0.1:3199 swift test
```

With the same server, this shows the notes app's editor in an iPhone and an
iPad simulator and checks that its text stays where it is on the screen while
the sync works, while it is typed in and when another device changed it. It
needs the built package. From the root of the repository:

```sh
MYSYNC_TEST_SERVER=http://127.0.0.1:3199 sh scripts/test-note-editor.sh
```

## The iOS apps

`Mysync/` holds nine apps in one Xcode project: **Mynotes**, the notes,
**Myvault**, the password vault, **Mytasks**, the tasks, **Mycontacts**,
the contacts, **Myrepos**, the overview of git repositories, **Myfiles**,
encrypted file storage, **Mybooks**, the reading log, **Myfinance**, the financial planner, and **Myrecipes**, the
recipes that Claude or ChatGPT reads from a photo, text or a link. All are SwiftUI,
iOS 16 or later. The project file is written by hand (no generator): it names
its folders, so a new Swift file needs no change to it.

- `Notes/` is the notes app, `Vault/` the vault, `Tasks/` the tasks,
  `Contacts/` the contacts, `Repos/` the repositories, `Files/` the encrypted files,
  `Books/` the books, `Finance/` the financial planner and `Recipes/` the recipes.
- `Shared/` is in all nine: the replica on this device and its sync
  (`SyncedModel`, under each app's own model), the sign-in screen, the account screen (password,
  two-step sign-in, signing out) and the colours.
- `Store/` is in all nine and in the three extensions: the Keychain and
  the record store.
- `FileProvider/` adds the myfiles location to Apple Files. `FileLibrary/` shares
  the account check and encrypted transfers with Myfiles.
- `ContactsProvider/` is the extension that hands the contacts to the
  iPhone's own Contacts app; see below.
- `AutoFill/` is the extension that fills in the vault's passwords in
  Safari and in other apps; see below.

Build the package first, then open `Mysync/Mysync.xcodeproj`, choose the
scheme (Mynotes, Myvault, Mytasks, Mycontacts, Myrepos, Myfiles, Mybooks, Myfinance or Myrecipes) and run it on a simulator, or:

```sh
xcodebuild build -project apple/Mysync/Mysync.xcodeproj -scheme Myvault \
  -destination 'generic/platform=iOS Simulator' CODE_SIGNING_ALLOWED=NO
```

That unsigned build is what CI makes; it compiles everything but cannot
use the Keychain, so signing in fails with error -34018. To run an app, let
Xcode sign it (the default when you press Run), or leave out
`CODE_SIGNING_ALLOWED=NO`.

Each app keeps the encrypted records in one SQLite file per account, under
its own Application Support, and syncs on its own. The session (token and
key) is one for all: it is in a Keychain group they share
(`Mysync.entitlements`), so signing in to one signs the others in, and signing
out of one signs the others out. The app that was signed out from afar keeps
its records on the device, unsent changes included; without the key nobody
can read them, and signing in again brings them back.

All the apps open the same account screen from their settings: changing the
password, two-step sign-in, the list of every device and browser signed in
(each of the others can be signed out from it, or all of them at once) and
signing out are there and nowhere else. Each
app syncs once more when it leaves the screen.

While an app is out of sight it syncs now and then by iOS's background
refresh (`Shared/BackgroundSync.swift`): the system wakes it for a moment,
at times of its own choosing, more often for an app that is opened often
and less on a low battery. It does not while Background App Refresh is off
in the iPhone's Settings, in Low Power Mode, after the app was swiped away
in the app switcher, or after a restart before the iPhone is first unlocked.
To try it from Xcode, pause the app and enter
`e -l objc -- (void)[[BGTaskScheduler sharedScheduler] _simulateLaunchForTaskWithIdentifier:@"xyz.matasci.mynotes.refresh"]`
(the app's bundle identifier with `.refresh` after it).

The vault has a lock of its own: it opens with Face ID, Touch ID or the
device's passcode, and locks again when the app has been out of sight for a
minute. The lock is a door, not a second key: the key is in the Keychain
either way, because the notes app needs it without asking. A device with no
passcode cannot lock the vault. A password or code copied from a login
leaves the clipboard after a minute and is not handed to other devices.

### Filling in passwords from the vault (AutoFill)

Myvault carries a Credential Provider extension (`AutoFill/`, target
**MyvaultAutoFill**). Turn it on in the iPhone's or iPad's Settings →
General → AutoFill & Passwords → **myvault** (the vault's settings say
whether it is on, and from iOS 17 have a button that leads there). After
that:

- On a sign-in form, the key over the keyboard opens the vault's logins,
  those of the site first, with a search field.
- The logins of the site are suggested right over the keyboard. For that
  the vault hands iOS the website and user name of every login with a
  website, after every change and every sync; iOS keeps that list itself,
  as it does for every password manager. Passwords and keys for one-time
  codes are never in it. Signing out empties it.
- From iOS 18, a field that asks for a one-time code is offered the code of
  a login that has a key for one.
- Only logins and passkeys are offered: no cards, identities or notes.
- From iOS 17, the vault keeps **passkeys**. Where a site offers to make
  one, iOS asks where to save it; choose myvault, confirm, and the passkey
  is an entry of the vault. Where a site asks for one, the vault's passkeys
  for that site are suggested like its logins, and signing in is Face ID.
  The key is made and used in the core and stays there; iOS is handed the
  site, the account's name and the passkey's id, to suggest it with.

Every fill asks for Face ID, Touch ID or the passcode first, like the
vault's own lock, also for a suggestion tapped over the keyboard; the
extension reads neither the key nor a record before that. It then reads
what the app keeps: the encrypted records, which the vault now stores in
the folder the two share (the App Group `group.xyz.matasci.mysync`, in a
`vault` folder of its own; the app moves them there when it is first
opened after the update), and the key from the shared Keychain group. They
are decrypted in the extension's memory, on the device; nothing readable
is written anywhere. The extension never changes a login and never talks
to the server: it fills in what the app last synced.

The one thing the extension writes is a passkey a site has just made: one
new record, encrypted like the others, in the shared folder. The site is
told only once it is stored. The app takes it in when it next comes to the
front (or is next woken out of sight) and sends it to the server then, so
a new passkey is on this device only until myvault has been opened once.

Myvault and MyvaultAutoFill are signed with `Myvault.entitlements`: the
Keychain group, the App Group and AutoFill Credential Provider. Without
the App Group (an unsigned build, or a team that cannot register it) the
vault works as before and the extension says to open myvault first.

### A shell on an SSH key's server

An SSH key in the vault that names a server has a **Connect** button: it
opens a terminal on that server inside myvault, signed in with the entry's
private key. The connection goes from the iPhone or iPad straight to the
server; nothing of it passes through the mysync server, and the key stays in
the app. (On the web there is no such shell: a web page cannot open a
connection to port 22, so the web vault keeps its `ssh://` link and the
command to copy.)

- Double-tap a word or long-press and choose **Select**, drag the handles,
  then choose **Copy**. Selection starts in local mode even when tmux has
  mouse mode on. The hand button above the keyboard switches between local
  selection and sending mouse input to the remote program. Copy uses the
  standard iOS clipboard without the vault's one-minute expiry or restriction
  to this device. The server cannot put text on the clipboard itself.
- The key must be in OpenSSH's format, Ed25519 (what the vault makes) or
  ECDSA P-256/P-384. **RSA keys are not signed with**, and the server must
  have an Ed25519 or ECDSA key of its own. The line is encrypted with
  AES-GCM where the server has it (OpenSSH) and otherwise with AES in
  counter mode and HMAC-SHA-256, which every server has, dropbear too;
  that second way is `Vault/SSHCiphers.swift`, on the system's AES. A key behind a passphrase
  works; the passphrase is asked for at every connect and kept nowhere.
  Signing in with a password is not offered.
- The first time, the server's key is shown by its fingerprint (as `ssh`
  does) and asked about. Once trusted it is kept in the entry, in the line
  **Server key**, and so on every device; a server that then shows another
  key is refused. After setting a server up anew, empty that line. The line
  can also be filled in by hand beforehand, with the server's
  `/etc/ssh/ssh_host_ed25519_key.pub`.
- Over the keyboard is a row with Esc, Ctrl, Tab and the arrows. Text a
  server asks to put on the clipboard is not put there.
- The shell lives while it is on the screen: closing it, or the vault
  locking (a minute out of sight), ends it, and iOS cuts the connection of
  an app in the background sooner or later anyway. For work that must
  survive that, run `tmux` or `screen` on the server.
- "Open in another SSH app" is what Connect used to do: it hands
  `ssh://user@host` to an SSH app, which needs its own copy of the key.

Two libraries do the work, both fetched by Xcode (Swift Package Manager)
at a fixed version, for the Myvault target only: Apple's
[SwiftNIO SSH](https://github.com/apple/swift-nio-ssh) 0.15.4 (Apache 2.0;
it brings Apple's swift-nio, swift-crypto and swift-atomics, also Apache
2.0) for the SSH, and [SwiftTerm](https://github.com/migueldeicaza/SwiftTerm)
1.99.6 (MIT) for the terminal. `Vault/SSHSession.swift` is the connection,
`Vault/SSHShell.swift` the screen, `Vault/SSHTerminalView.swift` the one
file that knows SwiftTerm. The first build after this fetches them, so it
needs the internet once. When Xcode prompts, review and enable
`SwiftTermBuildInfoPlugin` for myvault. The Apple and TestFlight workflows
use `apple/plugins.json` to trust this plugin at the pinned commit. Review
the plugin and update its fingerprint when changing SwiftTerm versions.

The tasks app opens on what is due today, and what shows from today or a day before. A tick can be taken back for a few
seconds, also for a task that repeats. It does not alert: what is due shows
when the app is opened.

The books app opens on what is being read. A book is added by looking it up
by its ISBN or its title, or by typing it in. Looking up sends what was
typed to openlibrary.org and nothing else, straight from the phone; the
cover of the book that is then chosen is fetched from there too, made small
(480 pixels at most) and kept encrypted like the rest. A cover can also be
chosen from the photo library, through the system's picker, which hands the
app that one picture and asks for no permission. Starting, finishing and
putting back a book can be taken back for a few seconds, as can a deletion.
The tick at the top of a list chooses several books, to delete them together;
that is taken back as one.
A book that is looked up comes with up to three genres, the ones most of
what Open Library says of it name; they can be changed on the form like
anything else, and each genre has its list beside the tags. Every list can
be put in another order (title, author, year, pages, rating, date added,
date finished, either way round), which the phone remembers for each kind of
list; nothing a book says is kept with it. Search puts conditions on what
the books say together with AND, OR and NOT, shows what they find as they
are set, and keeps a search under a name as a view. A view syncs like the
books, with the order its books are shown in.

A book is rated by tapping a star. With **Half stars** turned on in the
settings, which is a setting of the account and so the same on every device,
tapping the star a book already has makes it half a star less, and again
makes it whole. Photos are added on a book's screen, from the photo library
through the system's picker (no permission asked) or with the camera, which
asks for the camera the first time. A photo is sealed on the phone and sent
to the server in chunks, as Myfiles sends a file, so adding one needs the
server and its file storage. The grids show small pictures that every device
has; a photo itself is fetched when it is opened, pinched larger, and kept in
the app's cache, still sealed, so that it shows again offline. JPEG, PNG, GIF
and WebP pictures are kept as they are; anything else, such as HEIC, becomes
a JPEG of the same size, which the web app can show too. **Photos** in the
sidebar has every book's photos in one grid, each leading to its book.

The recipes app opens on all the recipes. **+** adds one, and what it is for
is having a model read it from photos of a recipe on paper (up to eight
pages, from the photo library or the camera), from a photo of a finished
dish, from a text or from the address of a web page. What is read fills the
form in, with uncertain details listed on top, and nothing is
stored until the form is saved; a recipe can also be typed in. A recipe
suggested from a photo of a dish is marked as that: it is a guess at how
the dish is made.

Choose a Claude or ChatGPT model under **Settings → Model** and enter
your own API key for the selected provider. API usage is billed separately
from chat subscriptions. Both keys are encrypted and synced independently,
and neither is exported. The output language and model sync too.
The phone sends the selected material directly to `api.anthropic.com` or
`api.openai.com` with the corresponding key over HTTPS, without cookies
or redirects. Claude uses web fetch for links and OpenAI uses web search.
If a page cannot be read, paste the text instead.
The models to choose from are those each provider says it has: the app asks
when **Settings** or **+** is opened and when a key is kept, and keeps the
last list for when it gets no answer. A chosen model that is gone stays
chosen, marked as no longer available, until you choose another.

On a recipe's screen the ingredients can be shown for more or fewer
servings: the core works the amounts out, and what is no number stays as it
is written. What a serving holds (kcal, protein, carbohydrates, fat) is an
estimate from the ingredients until a number is changed by hand. The photos
a recipe was read from stay with it, unless the form is told otherwise, and
more can be added; they are kept as the books' photos are, on the server's
file storage, and one of them is the picture the recipe shows in the lists.
Tags, the search with AND, OR and NOT, the saved views, the order of the
lists, the bin and the export work as in the books app.

### The contacts in the iPhone's own Contacts app

Mycontacts carries a Contact Provider extension (iOS 18 or later;
`ContactsProvider/`). Turned on in the app's settings ("Show in the Contacts
app"), it hands every contact to the system, so that the Contacts app, Phone,
Messages and Mail show them. It can be turned off again there, or in the
iPhone's Settings.

- The contacts are decrypted on the phone: the extension reads the same
  encrypted records as the app, from a folder the two share (the App Group
  `group.xyz.matasci.mysync`), and the key from the shared Keychain group.
- The system's copy is read-only: that is how Apple made contact providers.
  A contact is changed in Mycontacts or on the web, and the system follows:
  the app tells the extension after every change, and the system asks it
  again by itself overnight.
- They appear as a group of their own, apart from the contacts of iCloud.
- A contact's notes and photo are not handed over: iOS keeps notes from
  apps without Apple's permission, and mysync has no photos yet.
- Signing out removes them from the Contacts app.

The targets **Mycontacts** and **MycontactsProvider** are signed with
`Mycontacts.entitlements`, which names the App Group. If you change the
bundle identifiers to your own, keep the extension's the app's with
`.provider` after it, and if Xcode cannot register the group, change it to
one of your own in `Mycontacts.entitlements` and in `SharedFolder`
(`Store/RecordStore.swift`). Without the group the app works as before and
the switch is greyed out.

### On your own iPhone, with a free Apple account

No paid developer account is needed. With a free one the app stops opening
after 7 days; running it again from Xcode renews it and keeps the notes.

1. `sh scripts/build-apple.sh`, once, and again when `core/` or `native/` change.
2. Xcode → Settings → Accounts → **+** → Apple Account: sign in with your
   Apple ID. This makes a free "Personal Team".
3. Open `apple/Mysync/Mysync.xcodeproj`. Click the blue **Mysync** project at
   the top of the left column → target **Mynotes** → **Signing & Capabilities**.
   Leave "Automatically manage signing" ticked and choose your Personal Team.
   If Xcode says the bundle identifier is not available, change
   `xyz.matasci.mynotes` to something of your own, such as
   `xyz.matasci.mynotes.dev`. Do the same for the targets **Myvault**,
   **Mytasks**, **Mycontacts**, **Myrepos**, **Myfiles**, **Mybooks**, **Myrecipes**, **Myfinance**, **MycontactsProvider** and **MyvaultAutoFill**, with the same team: the apps share a sign-in only when one
   team signs them all.
4. Connect the iPhone by cable, unlock it and tap **Trust**.
5. On the iPhone: Settings → Privacy & Security → **Developer Mode** → on. It
   restarts. (The switch appears only after the phone has been connected to
   Xcode once.)
6. In Xcode choose the iPhone in the bar at the top and press **Run** (⌘R). The
   first build for a new phone takes a few minutes. To put another app on
   the phone, choose its scheme next to the iPhone in that bar and run again.
7. The first time, the iPhone refuses to open the app. Settings → General →
   **VPN & Device Management** → your Apple ID → **Trust**, then open it again.

Do not commit the team that step 3 writes into `project.pbxproj`
(`DEVELOPMENT_TEAM`); it is yours alone.

### To TestFlight

This needs a paid Apple Developer account whose team owns the bundle
identifiers (or your own identifiers, as above).

1. Once, in [App Store Connect](https://appstoreconnect.apple.com) → Apps →
   **+** → New App: one record for each of the nine apps, platform iOS, with
   the app's bundle identifier (`xyz.matasci.mynotes`, `.myvault`, `.mytasks`,
   `.mycontacts`, `.myrepos`, `.myfiles`, `.mybooks`, `.myrecipes`, `.myfinance`). The extensions need no record. A name must be free in the
   whole App Store, so it may have to differ from the name under the icon.
2. `sh scripts/build-apple.sh`
3. `MYSYNC_TEAM=XXXXXXXXXX sh scripts/testflight.sh upload` archives the nine
   and uploads them; without `upload` it only archives, into
   `target/testflight`, and nothing leaves the Mac. The top of the script
   says how it signs in and how builds are numbered.
4. Some minutes later the builds show under TestFlight in App Store Connect.
   Add yourself to an internal testing group there and install them with the
   TestFlight app.

The team is given on the command line, so nothing of yours is written into
the project.

Without a Mac: the **TestFlight** workflow on GitHub (Actions → TestFlight →
Run workflow) does steps 2 and 3, for all nine or for one. It signs in with
an App Store Connect API key; the top of `.github/workflows/testflight.yml`
names the four settings it needs.

## Using it in an app

In Xcode: File → Add Package Dependencies → Add Local… → `apple/MysyncCore`,
then `import MysyncCore`. `Tests/MysyncCoreTests` shows signing in, storing,
syncing and searching from start to end.

Stretching a password (`registerRequest`, `SignIn.loginRequest`,
`Session.passwordRequest`) takes a second or two: call those off the main
thread.

## Checking myfiles folder import on iPhone and iPad

1. In iCloud Drive, make an Archive folder containing `same.txt`,
   `Nested/same.txt` with different contents, `Nested/Empty/` and a file
   larger than 4 MiB but smaller than 128 MiB. Record the files' SHA-256
   hashes. Use Remove Download on one file and confirm the cloud icon.
2. In myfiles, open a destination folder and choose **Import folder**.
   Pick Archive. Check the displayed paths and counts. Interrupt the
   connection after a file finishes, then restore it and use **Retry import**.
3. Check that Archive appears once under the destination, both copies of
   same.txt appear in their own folders, and Empty exists. Existing folders
   are reused. Files with matching names are reported as skipped, even if
   their contents differ. After a restart, select the same source and
   destination again to resume.
4. After sync, download the files on another device. Compare their hashes
   with the originals and confirm the originals remain in iCloud Drive.
