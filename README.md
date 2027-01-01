# mysync

Self-hosted, end-to-end-encrypted sync for personal data: notes, passwords,
tasks, contacts, books, recipes, finances and an overview of your git repositories. A calendar is meant to follow on the same foundation.

The server stores only encrypted blobs and cannot read them. The rule that
shapes everything else: **an edit is never silently lost.**

## Layout

| Folder | What it is |
| --- | --- |
| `core/` | Rust. The data model, the encryption and the sync rules. Used unchanged by the browser (as WebAssembly), by the iOS apps and by the server's tests. |
| `server/` | Rust. Accounts and an append-only store of encrypted items (SQLite), in one binary. Runs on your own machine. |
| `app-web/` | The browser apps: thin JavaScript interfaces over `core`. Each app has its own folder: the notes, with a Markdown editor (CodeMirror), in `app-web/src/notes`, the password vault in `app-web/src/vault`, the tasks in `app-web/src/tasks`, the contacts in `app-web/src/contacts`, the books in `app-web/src/books`, the recipes in `app-web/src/recipes`, the repositories in `app-web/src/repos`, the finances in `app-web/src/finance` and the account page in `app-web/src/account`; what they share (sign-in, storage, sync, the shell, the base styles) is directly in `app-web/src`. Static files, hosted anywhere (GitHub Pages, for one). |
| `native/` | Rust. The core's interface for Swift, from which `scripts/build-apple.sh` makes the Swift package. |
| `apple/` | The Swift package and iOS apps for notes, passwords, tasks, contacts, books, recipes, repositories, finances and files. See `apple/README.md`. |

## How it works

**Keys.** The password never leaves the device. Argon2id stretches it into two
keys: one proves to the server that you know the password, the other unwraps
the account's random master key, which the server holds only in wrapped form.
Every item is sealed with XChaCha20-Poly1305 under the master key, bound to its
own id. If the password is forgotten, the data cannot be recovered.

**Items.** Everything is an item: an id and an encrypted payload. The type
("note", "login", "task", "contact", "book"; later "event") is inside the payload, so the server does
not even know what kind of thing it is storing.

**Sync.** Each account has a counter; every accepted change gets the next
number. A device sends its changes together with the number each one was based
on, and asks for everything newer than what it has seen. Both directions go
a page at a time (500 items or 4 MiB, whichever is less), so a first sync or
a large import is many small requests, each saved before the next.

**Conflicts.** The server applies a change only if the item is still at the
version the edit started from. Otherwise the change comes back with the version
that got there first, and the device resolves it, since only it can read the
data:

- edits to different fields or different lines are merged;
- edits that collide are both kept, one of them as a "conflict copy";
- an edit beats a deletion made elsewhere, except that of a file deleted
  for good (see History).

**History.** The server keeps every version it ever accepted, deletions
included. The apps can show them and restore one. The one exception is a
file deleted for good from the Myfiles bin: once the server has that
deletion, the app has it remove the file's encrypted data, every version of
it, and the room it took is free again. That cannot be undone. Where
another device edits or restores the file without having heard, what the
server gets first decides. An edit it has before the deletion wins as
always: the file stays, with its data. Once it has the deletion, that
stands, even before the data is removed: the other device drops its restore,
its edit or its new version of the file when it syncs, and the Myfiles web
app says so of a new version. (An app from before this rule sends its edit
again all the same, and the file is then back, without content where its
data was already removed.) The photos of a book in Mybooks and of a recipe in
Myrecipes are kept the same way and go the same way: when one is deleted, or
when the bin its book or its recipe is in is emptied.

**Failures.** A change stays marked as unsent on the device until the server
confirms it, so a dropped connection or a crash only means sending it again.
If the server is restored from a backup (one made with `mysync backup`),
devices notice and send everything again.

**Closing a browser tab.** While an edit is waiting for IndexedDB, the web
app keeps a temporary copy of the encrypted records in localStorage. Reopening
the app recovers those changes even offline. The copy is removed after the
write succeeds or when you sign out. If storage is full or a form still has
unsaved changes, the browser may warn you before leaving. Some browsers skip
that warning, especially on mobile. Save open forms and keep the tab open
if the app reports a storage problem.

## Building and running

Needs Rust (with the `wasm32-unknown-unknown` target), `wasm-bindgen-cli`
0.2.130 and Node.js 22.

The server and the web apps are separate and are deployed separately;
`server/deploy/README.md` is a guide to running the server. The iOS apps are
in `apple/`.

**Server.** One binary, one database file:

```sh
cargo build --release -p mysync-server
MYSYNC_DATA=./mysync.sqlite target/release/mysync create-account USERNAME
MYSYNC_DATA=./mysync.sqlite target/release/mysync
```

`create-account` asks for the password and makes your account in the
database, here on the server's machine. Nobody can create one over the
network unless `MYSYNC_REGISTRATION` says so (`first` or `open`). Settings
are environment variables; `mysync --help` lists them.
Put the server behind a reverse proxy that provides HTTPS. Set
`MYSYNC_ORIGINS` to the address the web apps are served from, so that no other site's pages
can talk to the API from a browser.

The `Server` workflow builds a static Linux binary on every change to `main`
and publishes it under Releases.

**Web app.** Static files:

```sh
MYSYNC_SERVER=https://sync.example.org sh scripts/build-web.sh   # -> app-web/dist
```

`MYSYNC_SERVER` is optional; it is the server address the sign-in screens
start with. `app-web/dist` is one site: the notes at `notes/`, the password
vault at `vault/`, the tasks at `tasks/`, the contacts at `contacts/`, the books at `books/`, the recipes at `recipes/`, the repositories at `repos/`, finances at `finance/`, the account page at `account/`; the
address alone leads to the account page. It must be served over HTTPS, or from
localhost. All of them show one menu (Notes, Passwords, Tasks, Contacts, Books, Recipes, Repos, Files, Finance, Account;
`app-web/src/menu.js`). The notes, the vault, the tasks, the contacts, the books and the recipes share what is under
their screens: the sync (`sync.js`) and the
starting up, status line and leaving (`shell.js`).

**Account → Theme** applies to all nine apps on the web and iOS. **System**
is the default and follows each browser or device as its appearance changes.
Choose **Light** or **Dark** to use one appearance everywhere. The choice
syncs as an encrypted account setting. Open tabs in the same browser share
the saved choice immediately.

**Offline copies.** MyFinance does not yet support export. In apps that
support it, export from Settings after syncing. These are unencrypted
files you can read with a text editor even if the server is gone. They
cover current entries outside the bin and omit history.

- Notes writes Markdown files and `mysync-notes.json` with saved searches
  and the typing preference. Unzip the file first.
- Vault JSON includes passwords, one-time code secrets, structured cards,
  identities, secure notes, SSH keys and passkeys. The `passkeyKey` field
  is an unencrypted PKCS#8 private key encoded as base64url. Using it to
  sign in requires compatible software. CSV still omits passkeys.
- Tasks writes JSON with lists, dependencies and completed tasks.
- Contacts writes vCard with IDs, dates and a marker for the Me card.
- Books writes JSON with every book, its genres, its readings and its
  quotes, and the saved views. Covers and photos are left out.
- Recipes writes JSON with every recipe and the saved views. Photos are
  left out, and so is the API key.
- Repositories writes JSON with provider accounts, hosts and access tokens.
  Back up the Git repositories separately.

Anyone who can read the files can use the credentials. Keep copies on
storage you control. The account password does not protect exported files.

**Password vault.** `vault/` is a second web app. It keeps logins (username, email and
phone, all optional; password, website, the key for one-time codes, notes) in the same account as
the notes: same server, same password, same encryption. The notes apps do not
show logins and the vault does not show notes. **Reports** look through the
logins on the device and say what they find. *Duplicates*: logins saved more than once (same site and username, or email or phone when there is no username) and
passwords that more than one login uses. *Weak passwords*: logins with passwords shorter than 12 characters or scoring below 3, each with
its score from 0 to 4 and what makes it weak, the weakest first; the score is [zxcvbn](https://crates.io/crates/zxcvbn)'s, which
knows common passwords, words, names, dates and keyboard patterns and is told the login's own username and site.
No list of leaked passwords is asked, since that would mean contacting another service. Reports are worked out in the core
(`core/src/reports.rs`), so the web and iOS vaults show the same ones, and
nothing about them is sent to the server.

The vault also keeps **passkeys** (`core/src/passkeys.rs`): the key pair a
site makes in place of a password. A passkey is an entry beside the logins,
synced and encrypted like them, and the core does all of it: it makes the
key, tells the site the public half, and signs each sign-in; no app is
handed the private key during sign-in. The full vault JSON export explicitly
includes it after confirmation. Passkeys are made and used on
an iPhone or iPad, where the system asks the vault's AutoFill extension for
them (see `apple/README.md`); Bitwarden's `.json` export brings its passkeys
along. The web vault lists them, renames them and deletes them, and cannot
sign in with one: a web page is not something a browser asks for passkeys.

**Tasks.** `tasks/` is a third web app, over what the core knows about
tasks (`core/src/tasks.rs`); the iOS app **Mytasks** is the same on a phone. It shows what
is due today or overdue, what is coming, and each list; a tick can be taken
back while its message is on the screen. A task has a title, notes, a list and a day it is
due; one without a list is in the inbox. A task can repeat every so many
days, weeks, months or years, on fixed days or counted from the day it was
last done. Ticking a repeating task off moves it to its next time after
today, however many it missed, so it is one task for ever, and ticking it
off on two devices at once leaves one task, due at the later of the two
days. A task can have a day it shows from, for what cannot be done
before: until then it is kept out of today and its list, and is listed,
greyed, with what is coming and under "later" in its list; from that day on
it is among today's tasks, due or not. Ticking off a repeating task moves
that day on with the day it is due. Deleting a list puts its tasks in the bin. A task can wait for
others, in any list: it holds their ids, and whether it is still waiting is
worked out from what they are now, so one that is ticked off, binned or
deleted frees it on every device. A waiting task is shown greyed with what
it waits for, and can be ticked off all the same. Nothing waits for a task
that repeats, and a circle, which two devices can make between them, holds
nobody.

**Contacts.** `contacts/` is a fourth web app, over what the core knows
about contacts (`core/src/contacts.rs`). A contact has a name, a company
and job title, a middle name and a nickname, phone numbers, email addresses, postal addresses
and websites, each with a label ("mobile", "work", or one of your own), a
birthday, with or without its year, and notes. Numbers and addresses merge
entry by entry: one added on each of two devices at once leaves both. One
contact can be marked as yours ("This is me"); it leads the list, and saying
it of another takes it from the first. It
reads vCard files (`.vcf`, versions 2.1 to 4.0, as iPhone, Mac and Google
export them) and writes vCard 3.0; importing the same file twice adds
nothing. Photos are left out of contact imports. The iOS app
**Mycontacts** is the same on a phone, and on iOS 18 or later it can hand
the contacts to the iPhone's own Contacts app, read-only, through a Contact
Provider extension; see `apple/README.md`.

**Books.** `books/` is a reading log (`core/src/books.rs`): the books you
want to read, are reading and have read. A book has a title, authors,
publisher, year, pages, ISBN and language, genres, tags, a rating of one to five
stars, notes, a cover, and photos. Which of the three shelves it is on is not stored: it follows
from its readings. Every time a book is read is kept, with the day it began
and the day it was finished, so reading it again adds to the list; started
on two devices at once it is being read once, and finished on one device
while the other adds a quote, both hold. While a book is being read it has
the page you are at, and of two pages set at once the further one stays. Quotes
are entries of their own, each with its page, listed with the book and all
together. A deleted book waits in the bin with its quotes and its photos;
emptying the bin takes them and the cover for good. Several books of a list
can be chosen and deleted together, and taken back together.

Half stars are a setting of the account, off at first: turned on, on any
device, a book can be given three and a half stars on all of them. Turned
off again, the halves that books have stay and are shown; only new ones are
not given. The core takes a half either way, so a device that has not heard
of the setting yet loses nothing.

Photos (`core/src/books/photos.rs`) are kept as they were taken, which is
too much for every device to hold: a photo's bytes are sealed in 4 MiB
chunks that the server keeps, exactly as a file of Myfiles is, and fetched
when the photo is opened. So photos need the server's file storage
(`server/deploy/files.md`); without it adding one fails and nothing else
changes. What every device does have is a small picture of each photo (320
pixels, 48 KB at most) in the photo's own entry, so the grid on a book's
page and the one of all photos show without a network. A photo that was
opened once is kept on that device, sealed, and shows offline from then on;
adding one needs the server. A photo takes 64 MB at most. The web app keeps
the file that was chosen byte for byte; the iOS app does too for JPEG, PNG,
GIF and WebP, and turns anything else (the HEIC of an iPhone's camera) into
a JPEG of the same size so that a browser can show it. A photo is deleted
on its own for good, without the bin, and the server is then told to remove
its chunks, as it is for the photos of a book when the bin is emptied.

A photo's chunks are sent before there is an item to name them, so each is
written down on the device before it goes, and does not go unless that was
stored. If the server fills up, the connection drops or the app closes
mid-upload, Mybooks uses that list to ask the server to remove the
abandoned chunks without waiting for other photos to sync. It tries again
when the server refuses a sync. The server refuses cleanup until Mybooks
has seen the latest changes from other devices. If the account is full,
Mybooks can still fetch those changes without sending pending photos.
It then retries cleanup and syncs the photos once there is room.

A browser that has no room to keep an opened photo for
offline shows and downloads it all the same, and says that it will be
fetched again. A cover or a photo added to a book that another device
deleted for good in the same moment shows nowhere; the device that added it
removes it once it has seen that deletion. A book that is merely not on a
device yet, as on one that is still fetching, is never taken for a deleted
one.

A book is added by its ISBN or by some words of its title, looked up at
[Open Library](https://openlibrary.org), or typed in. What is found says
which language the edition is in, where Open Library knows; an ISBN is
asked of two of its addresses for that, the book and the search. It also says
what the book is: Open Library files a book under dozens of subjects, in any
language and of any kind, so the core (`core/src/books/genres.rs`) counts
which of some fifty genres they name and keeps the three named most. They
fill the book's genres, which are yours to change like the rest; a book that
was typed in has the genres you give it: ten at most, of 40 letters at most,
with commas between them. A genre is one genre whatever its capitals. The lookup goes
straight from your device to openlibrary.org, which is not your server: it
is sent what you typed in the lookup field and, as with any website, sees
your network address; a browser also names the site the request comes from.
Nothing of your account or of your other books goes with it, and nothing is
asked of Open Library unless you look a book up or choose to find covers. A cover is fetched once,
made small on the device (480 pixels and 120 KB at most) and kept as an
encrypted item like the rest, so covers show without a network. As items,
they are fetched by every mysync app on a device when it first syncs.

Every list of books can be put in another order: as shelved, or by title,
author (by family name), year, pages, rating, the day it was added or the
day it was finished, either way round; a book that lacks what the list is
sorted by comes last. The order of a shelf, of a tag or of a genre is kept on
the device. Besides the shelves, the sidebar has the genres and the tags, each
with its books, and a search (`core/src/books/search.rs`) put together as in
the notes: lines on the title, author, publisher, language, genre, tag,
notes, shelf, year, pages, stars and times read, joined by AND or OR, any of
them or a group of them turned round with NOT. A search can be saved under a
name as a view. A view is an item like a book: it syncs, and it keeps the
order its books are shown in. Groups go into groups eight deep, and a search
that goes deeper is refused rather than read in part.

The form of a book, and that of a view, writes what was changed on it and
nothing else. What another device changed while the form was open stays as
that device left it, and where both changed the same thing the form says so
once before it writes over it. The iOS app **Mybooks** is the same on a phone.

In **Settings → Import books**, choose a Goodreads library export (.csv).
The web and iOS apps preview the shelves before importing. A UTF-8 CSV with
Title and Author columns also works. A matching Goodreads book ID or ISBN
is skipped, including in the bin. When either ISBN is missing, the title
and primary author identify the book. Custom shelves become tags. Reviews
and private notes go into book notes, along with exact ratings when rounded
to half stars and previous read counts for books on To read. The file is
read on the device. Only the imported books sync, like books added by hand.

For books already imported from Goodreads, choose **Settings → Find missing
covers**. You can also request covers for just the new books when confirming
an import. MyBooks asks Open Library for each ISBN, falling back to the title
and primary author if necessary. It skips the bin and books that already have
covers. A match can be a different edition, and some books have no match.
Keep MyBooks open while it works. You can close Settings, check progress
there later or stop the search. Saved covers sync and stay in place on a retry.
Older imports without a Goodreads Book Id have no import marker to identify them.

**Recipes.** `recipes/` keeps cooking recipes (`core/src/recipes.rs`).
Claude or ChatGPT can read up to eight photos of handwritten or printed
pages, pasted text or a public web page. You can also upload a photo of
a finished dish to get a suggested recipe. Suggestions stay marked as
estimates. Review the filled form and any uncertain details before saving.
Closing the form discards the suggestion. A recipe you type yourself is
sent to neither provider.

In **Settings → Provider**, choose **Claude** (Opus by default) or
**ChatGPT (OpenAI)**, and one of the provider's models. Enter your own
API key from the [Claude Console](https://platform.claude.com/) or
[OpenAI Platform](https://platform.openai.com/api-keys). API usage is
billed separately from chat subscriptions. The model and output language
sync across devices. Each provider has its own encrypted key. Settings
shows only the last four characters, and exports omit both keys. Select
the provider and choose **Forget the key** to remove its key across devices.

When you choose **Read it**, the device sends the selected photos (up to
2576 pixels on the longer side), text or URL, any photo hint, the language
and the matching key directly to `api.anthropic.com` or `api.openai.com`
over HTTPS. Only use the web app on a host and device you trust, since
the browser needs the key to make the request. The mysync server receives
no copy of that request. The selected provider's API data terms apply.
The core builds the request and parses the answer (`core/src/recipes/scan.rs`).
The apps send it without cookies and refuse redirects. For a URL, Claude
uses web fetch and OpenAI uses web search. If the page is inaccessible
or the requested source cannot be verified, paste the text instead.

Which models there are to choose from comes from the providers
(`core/src/recipes/models.rs`): when Settings or **Add a recipe** opens and
when a key is kept, the device asks each provider with a key for its list
(`GET /v1/models`) with that key and nothing else. It offers the models that
can do what reading takes. Anthropic says so of each model; OpenAI does not,
so its general models from GPT-5 on are taken by their names. The last list
stays on the device, encrypted, and is used when a provider cannot be reached.
Without one, the models that came with the app are offered. If the chosen
model is no longer in its provider's list, or the list says that it cannot
read recipes, the app asks for another before it reads anything, and never
changes it by itself.

Ingredients are kept as lines of an amount, a unit, a name and a note, with
headings over groups of them, so a recipe can be shown for more or fewer
servings (`core/src/recipes/amounts.rs`): every number in an amount is
worked out again, fractions come out as a cook measures them (1 ½, not
1.5), and what is no number stays as written. Each line is stored as a
line of text, so two devices that change different lines at once both keep
their change and every line its place under its heading; the same line
changed on both keeps both recipes. What a serving holds (kcal,
protein, carbohydrates, fat) is the model's estimate from the ingredients and
is marked as one until a number is changed by hand.

The photos a recipe was read from stay with it unless you untick that, and
more can be added on its page. They are kept as they were taken, exactly as
the books' photos are (`core/src/recipes/photos.rs`): sealed in chunks on
the server's file storage, a small picture of each on every device, and
**Photos** in the sidebar shows them all. One of a recipe's photos is the
picture it shows in the lists. Recipes carry tags, each with its list; the
lists can be ordered by title, date added, time or calories; and a search
(`core/src/recipes/search.rs`) put together as in the notes (title,
ingredient, steps, tag, source, notes, where it came from, minutes,
servings, calories, number of photos, with AND, OR and NOT) can be kept as
a view. Deleting goes to the bin; the form writes only what was changed on
it, as the books' does. The iOS app **Myrecipes** is the same on a phone,
with the camera.

**Repositories.** `repos/` is a fifth web app: one overview of the git
repositories kept with GitHub and GitLab (`core/src/repos.rs`). Add as many
accounts as you have, each with a read-only token, on the providers' own
sites or on a server of your own. The repositories are matched by name,
whoever owns them, and each shows its copies side by side: the latest commit
of the default branch, when it was pushed, open pull or merge requests and
how the checks went, and whether a copy is up to date, behind or missing.
It only informs, but for the one thing below. An account is an
encrypted item like any other, so the tokens sync between your devices
sealed, and the mysync server never sees one; the repositories are asked of
GitHub and GitLab straight from the browser. What they last said is kept on
the device, sealed with the account's key, so that the app opens with the
list at once and asks again only after ten minutes; an account read for the
first time shows its repositories as they come. A copy is
"behind" when its latest commit is older than another copy's. The iOS app
**Myrepos** is the same on a phone.

**Myfiles.** Open `files/` for folders, name search, favorites,
versions, the recycle bin and optional offline copies. Web notes, tasks and
contacts can attach the same file by ID. A note can also show a picture (JPEG, PNG, GIF, WebP or AVIF, 32 MiB at most) in its text. On the web, paste or drop one, or type `/` and choose **Picture**; on iOS, paste one or choose **Picture** in the row of helpers, which opens the photo library (a HEIC photo is kept as a JPEG, so that a browser shows it too). The picture is a file here, attached to the note, and the note's text holds `![name](mysync-file:ID)`, which both editors show as the picture. Taking it out of the note leaves the file; showing it needs the server. A picture that stops on its way, because the server is full, the connection drops or the app is closed, leaves on the device a list of what the server took of it, and the server is asked to remove that: at once, after a sync, and whenever it refuses one, as it does when the account is full. The server removes nothing for a device that has not seen what another device did since; where the sync that would show it is the one refused, the device fetches what is new without sending what waits, and asks again. Files need a storage backend.
See [setup, backup and recovery](server/deploy/files.md) before uploading.

A copy that is behind can be brought up to date with another, on request:
the default branch, moved forward only, and the tags it lacks
(`core/src/repo_update.rs`). The iOS app does it itself, in git's own
protocol over HTTPS: it asks the copy that is ahead for exactly the commits
the other lacks, as one pack, and hands that pack on as it came, so the
phone never holds the repository and no git library is needed. Nothing is
overwritten: the provider that is ahead is first asked whether the other is
only behind. The target's token must be allowed to write (GitHub: Contents
read and write; GitLab: `write_repository`), the source's to read the
contents (GitLab: `read_repository`). A browser may not talk to a provider
that way, so the web app shows the same thing as a line for a terminal, with
no token in it.

**MyFinance.** Open `finance/` or the Myfinance iOS app. The web demo uses
temporary sample data until you sign in. Signed-in records sync encrypted
with your other mysync data. Choose a section in the sidebar, or search for a
record by name, ticker, type or currency. On a phone, use the Finance back
button to open the list. Enter cash balances separately from securities.
Plan income and expenses weekly, monthly, quarterly or yearly without
entering a date. Forecasts spread the annual total evenly over 12 months
(52 weeks or four quarters per year). For example, CHF 12,000 of annual
taxes costs CHF 1,000 per month in the model. Forecasts never move money
or change saved balances.
Choose an account on each payment to direct income and expenses. **Automatic**
uses your only account, or shared cash if you have several or none. Choose
an account explicitly to keep that link when you add another account.
Update all clients before editing payments. Existing recurring payments
keep their amounts and frequencies. The forecast ignores their old start
dates, including future ones. Existing one-time payments appear as events
in Simulations. Older clients can miss new records or drop links on save.

**Payment history.** Open a saved payment to add dated amounts with optional
descriptions. You can edit, reassign or delete individual entries. Multiple
entries in one calendar period are added together. Weeks start on Monday.
The historical average uses completed periods with entries. Missing periods
are unknown. Record an explicit zero for a period with no income or spending.
The chart compares up to six recent totals with the saved plan. **Use
historical average** fills in the amount for review before you save.

**Simulation amounts and events.** Choose planned amounts, historical
averages or actuals from the previous 12 full calendar months. Each payment
falls back to its plan if an average is unavailable or the 12-month window
has fewer than 52 recorded weeks, 12 months, four quarters or one year
at the chosen frequency. The current plan always uses the saved amounts.

Add dated income or expenses under **Simulations → One-time events**.
An included event affects the simulation once at its full value in the
month containing its date. Past events and events outside the horizon
stay editable. Events sync across devices. Inclusion switches and other
simulation assumptions are temporary.

Choose a reporting currency on each device (CHF by default). Each entry
keeps its own currency. For mixed currencies, add the requested rates in
Accounts as CHF per unit. Enter rates manually or fetch them from Frankfurter.
Frankfurter receives only the currency pair when you request a rate.

For investments, enter a name or ticker, the number of units and the price
per unit. Set **Price as of** to the date of the price you used. Set
**Balance as of** for cash accounts and outstanding loan balances. New
entries default to today. Older entries without a date remain undated
until you enter one. When updating a value, check the date too.

These are manual snapshots. Changing the date alone leaves the amount
unchanged. Projections start today using the values you entered, without
reconstructing market moves, transactions or interest since the capture date.

**Apple Pay on iPhone.** Sign in to MyFinance, then set up a personal
automation on the iPhone you pay with (iOS 17 or later).

1. In Shortcuts, open **Automation**, add **Transaction**, choose the
   Wallet card to watch and select **Run Immediately**.
2. Add the MyFinance action **Log Apple Pay Purchase**. Select the
   transaction input for **Amount** and choose its amount property.
   Map **Merchant** the same way if available.
3. Supply the three-letter currency code when available. Leaving it
   blank uses the iPhone's reporting currency, which can be wrong abroad.
   The purchase date defaults to the time the action runs.
4. Optionally set a **Card nickname** (never a card number) and a **Label**
   such as Groceries, or map the transaction category to the label.
   Add **Show Notification** with the action's result to see whether a
   purchase was saved or skipped.

Use **Unique transaction reference** only if the input provides a stable,
unique ID per purchase. Otherwise leave it blank. When both records have
IDs, matching IDs indicate a duplicate. Otherwise MyFinance skips purchases
with the same merchant, card nickname, amount and currency within two
minutes. Two genuine identical taps can match. Missing merchant or card
details make that more likely. The check includes imports already saved on
this device and those synced to it.

Open **Payments → Apple Pay purchases** on iOS or web to review, relabel
or delete purchases. Search by merchant, Apple Pay, card nickname or label.
Assign a purchase to an expense in the same currency to include it in
that expense's history. Each purchase is counted once. **Remember this
merchant** applies the assignment to future imports from that merchant
in that currency. Turn it off on the original purchase to stop matching.
Conflicting assignments leave new purchases unassigned.
Imports save locally and sync with the rest of your records. They leave
balances and planned amounts unchanged. Only events sent by this iPhone's
automation are captured. Check your statement for missed taps, reversals
and final amounts. MyFinance cannot read past Wallet transactions.

**Accounts and loans.** Update MyFinance on all devices before saving a
negative balance. Older clients cannot read accounts with borrowing terms.

Enter the signed cash balance shown by your bank. For example, CHF −40,000
of liquidity and CHF 100,000 of investments give CHF 60,000 of net worth.
Record the investments separately and optionally link them to the account.
Negative liquidity appears as debt in **Loans** automatically. Both views
edit the same record. If you already entered the debt separately, keep
only one copy.

Enter the annual debit rate charged on borrowing and, optionally, the annual
credit rate earned on positive cash. A salary paid into a negative account
reduces borrowing first. Once the balance turns positive it earns credit
interest. Expenses on an account with Lombard borrowing can take it below
zero again. Leave **Monthly principal repayment** at zero if deposits are
your only repayments. A nonzero amount uses other cash or investments for
an additional repayment.

Interest posted to an overdrawn account increases the amount owed.
Add **Accrued interest** and **Interest as of**
only for interest still owed separately. It reduces net worth immediately
and posts once at the next interest payment. **New interest** counts only
interest accruing on debt during the forecast.

For a separate Lombard line, mortgage or personal loan, enter the positive
outstanding principal under **Loans**. Set how the bank collects interest.
Enter zero for monthly principal repayment if no repayment is scheduled.
Any remaining balance falls due in the month containing maturity. Leave
scheduled loan payments out of **Payments** to avoid counting them twice.

In **Simulations**, turn off individual items to leave them out. An account
switch controls its cash and borrowing together. Payments on an excluded
account use shared cash unless you turn them off too. Linked investments
have their own switches. Choose a Lombard line under **Fund living costs** and
leave monthly draw blank to borrow for cash shortfalls, or specify an
amount to transfer to shared cash every month in the loan currency.
An explicit payment account takes priority over this setting. The projection assumes
the bank permits all requested draws until maturity. It does not estimate
lending capacity, collateral requirements or margin calls.

Enter a simulated annual rate for any loan to test a change without editing
the recorded terms. A market drop changes investment values. Both plans use
the same annual return and inflation. Periods start today. Interest accrues
monthly at the annual rate divided by twelve and posts monthly, quarterly
or yearly. Only posted interest compounds. Account interest uses each
month's opening balance. Positive balances earn credit interest monthly.
Shared cash earns no interest. If it runs out, shared costs reduce
positive account balances proportionally.

Recurring expenses rise with inflation. Income and one-time expenses stay
fixed. Investments compound monthly before sales to cover unfunded costs.
The chart ends at the first uncovered cost or the selected horizon.
Estimates omit taxes, fees and exchange-rate changes.

**Account page.** `account/` is the place to create an account (where the server takes new ones), change its
password, turn two-step sign-in on or off, sign out, and sign out every
other device, for all the apps alike. Too many wrong passwords or codes are refused for a while.

**One sign-in.** The three are pages of one site and share its sign-in:
signing in to one signs in to all, in every open tab, and so does signing
out, which first says what has not reached the server yet. The vault opens
with that sign-in and does not lock, so sign out of a browser that is not
yours. The iOS vault locks as before.

**Publishing.** On every change to `main`, the `Web app` workflow publishes
the built site as this repository's GitHub Pages site (see the top of
`.github/workflows/web.yml` for the one-time setup).

## Changes

`main` only takes pull requests. The `CI` workflow tests each one (`Test`),
and the `Server` workflow builds the static binary for those that touch the
server (`Build`). Merging is what publishes: the web apps to GitHub Pages, the
server as a new release.

**Apple CI and TestFlight.** If GitHub reports that no hosted Xcode
runner picked up the job, a Linux workflow retries the same job up to
three times. Manual retries also count towards this automatic retry limit.
TestFlight still starts manually and keeps the selected app. Once a runner
has been assigned or any step has started, automatic retries stop. Build,
test and upload failures need manual review.

## Tests

```sh
cargo test                            # core rules, server, randomised multi-device runs
npm --prefix app-web test             # web sync and recovery tests
node app-web/test/e2e.mjs             # two browsers, web app and server on separate origins
node app-web/test/vault-e2e.mjs       # the password vault, beside the notes app
node app-web/test/tasks-e2e.mjs       # the tasks, beside the notes app
node app-web/test/contacts-e2e.mjs    # the contacts, beside the notes app
node app-web/test/books-e2e.mjs       # the books, with Open Library played by the test
node app-web/test/recipes-e2e.mjs     # recipes with simulated Claude and OpenAI responses
node app-web/test/repos-e2e.mjs       # the repositories, with GitHub and GitLab played by the test
node app-web/test/finance-e2e.mjs     # finance with a simulated exchange rate and a second browser session
node app-web/test/account-e2e.mjs     # the account page, and the apps as one site
```

`server/tests/no_data_loss.rs` drives three devices through hundreds of random
edits, syncs and lost responses, and checks that every line ever typed is
still there and that all devices agree.

## Not there yet

- Sign-ins that expire. A sign-in lasts until it is signed out, here or
  from another device's account page; changing the password ends all the
  others too.
- Sharing between accounts and iOS File Provider integration.
- A calendar.
- Photos of contacts.
