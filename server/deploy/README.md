# Running the server on myos

The server is one static binary and one database file. On myos it runs in
the Alpine root of the Linux layer, next to Caddy, which provides HTTPS.
The same steps work on any Linux machine: drop the `linux --root $A` prefix
and the `$A` in paths.

It can also run as a myos program, with no Linux layer: see "Natively on
myos" at the end.

Everything lives in two places:

| Path (inside the Alpine root) | What |
| --- | --- |
| `/opt/mysync/` | the binary, `run.sh`, `update.sh` |
| `/var/lib/mysync/` | `env` (settings), `mysync.sqlite` (all data), `mysync.log`, `backups/` |

## 1. Install

As root on myos:

```sh
A=/data/alpine
R=https://raw.githubusercontent.com/my2791/mysync/main/server/deploy
umask 077
mkdir -p $A/opt/mysync $A/var/lib/mysync
chmod 755 $A/opt/mysync && chmod 700 $A/var/lib/mysync
cd $A/opt/mysync
curl -fLO https://github.com/my2791/mysync/releases/latest/download/mysync-linux-x86_64
mv mysync-linux-x86_64 mysync && chmod +x mysync
curl -fLO $R/run.sh && curl -fLO $R/update.sh
cat > $A/var/lib/mysync/env <<'EOF'
MYSYNC_LISTEN=127.0.0.1:3100
MYSYNC_ORIGINS=https://myapp.matasci.xyz
EOF
chmod 600 $A/var/lib/mysync/env
```

The database holds what signs your account in, and the settings may hold
an API key: they are the server's alone to read. The server makes its
database and its copies that way (mode 600) whatever the machine's umask,
and `run.sh` and `update.sh` do the same for the settings, the log and the
directory. Files an earlier version left readable by the machine's other
users are closed the next time they are used. On a Linux with other users,
run `run.sh` and `update.sh` as a user of their own rather than as root.

`MYSYNC_ORIGINS` is the address the web app is served from (without a path);
only pages from there may talk to the server from a browser.

## 2. Create your account

Accounts are made here, on the server's machine, not over the network: a
server that is reachable before it has its account would belong to whoever
gets there first. Replace `USERNAME` with the name you want:

```sh
linux --root /data/alpine /opt/mysync/mysync --version
linux --root /data/alpine sh -c 'MYSYNC_DATA=/var/lib/mysync/mysync.sqlite /opt/mysync/mysync create-account USERNAME'
```

It asks for the password twice, without showing it. Where it asks nothing
it is not at a terminal and takes the first line it is given: type the
password and Enter, or pass it in, `printf '%s\n' "$PASSWORD" | linux ...`.

The same command adds a further account later, also while the server runs.
To let people create accounts from the apps instead, set
`MYSYNC_REGISTRATION=open` (anyone who can reach the server) or `first`
(only while there is no account yet) in `/var/lib/mysync/env`.

## 3. Try it

```sh
linux --root /data/alpine sh /opt/mysync/run.sh &
sleep 2; curl -s http://127.0.0.1:3100/v1/info     # {"registration_open":false,...}
```

## 4. HTTPS

DNS: an A record `mysync` pointing at the machine. Then add a block to
`/data/alpine/etc/caddy/Caddyfile` and reload Caddy:

```
mysync.matasci.xyz {
	reverse_proxy 127.0.0.1:3100
}
```

```sh
linux --root /data/alpine caddy reload --config /etc/caddy/Caddyfile
curl -s https://mysync.matasci.xyz/v1/health        # ok
```

Open the web app (https://myapp.matasci.xyz), enter
`https://mysync.matasci.xyz` as the server, and sign in with the account
from step 2.

## 5. Start at boot

Append to `/data/etc/rc.local`, next to the other services:

```sh
linux --root /data/alpine sh /opt/mysync/run.sh > /dev/null 2>&1 &
```

## Updating

Every change to `main` that touches the server publishes a new release.

```sh
linux --root /data/alpine sh /opt/mysync/update.sh
```

It downloads and verifies the latest binary, backs up the database to
`/var/lib/mysync/backups/` (the newest five are kept), swaps the binary,
restarts and checks that the server answers; if not, it puts the old binary
back. `update.sh rollback` does that by hand.

If an OS upgrade leaves the installed server crashing even on `--version`,
leave `run.sh` retrying and run the same updater. When the health check
also fails, the updater uses the verified download to read the database
without migrating it and save a SQLite backup. It leaves the installed
binary in place if the download cannot run or make that backup. The
download must support `backup-before-update`. The next retry starts the
replacement, so the updater need not signal a possibly stale PID.
If recovery times out, the updater exits with an error and leaves the
replacement installed because the old binary cannot start. Check the log
and rerun the updater once the server answers to finish installing scripts.

After the health check, the updater installs its own next version and the
backup scripts bundled in the verified binary. The running shell finishes
the current script. The next invocation uses the replacement. A changed
`update.sh` is saved as `update.sh.previous`, so keep local settings in
`env` rather than editing the script. Running the updater again on the
same release checks health and repairs missing or changed scripts without a restart.
Linux gets `/opt/mysync/files-backup.py`.
For native myos with Alpine see [backup installation](myos/README.md#install).
Rollback switches the server binary only. A failed health check leaves the
old scripts in place. If script installation itself fails, the healthy
server stays running and the updater exits with an error. Fix the reported
problem and rerun the updater.

**Existing installations:** if your updater already installs backup tools,
it also gets the new updater when it installs a release with this feature.
If it skips backup tools (for example on native myos without Alpine), run
`./mysync install-updater .` once in the installation directory after
updating the binary. Subsequent updates work without Alpine.

If the old binary can no longer start and the old updater cannot upgrade it,
install the script from a release with crash recovery. Use `/data/mysync`
on native myos. For example, in the Linux installation directory
(inside Alpine if the server runs there), replace `COMMIT` with the full
release commit from GitHub:

```sh
cd /opt/mysync
R=https://raw.githubusercontent.com/my2791/mysync/COMMIT/server/deploy
curl -fsSL "$R/update.sh" -o update.sh.new && sh -n update.sh.new &&
  cp -p update.sh update.sh.previous && mv update.sh.new update.sh &&
  sh update.sh
```

## Backups

If Files is enabled, also follow [the object backup and restore guide](files.md).
The database alone does not include attachments or file contents.

All data is `/var/lib/mysync/mysync.sqlite`. For a consistent copy while the
server runs:

```sh
linux --root /data/alpine sh -c 'MYSYNC_DATA=/var/lib/mysync/mysync.sqlite /opt/mysync/mysync backup /var/lib/mysync/copy.sqlite'
```

The command replaces the copy that was there, so it can run on a schedule. The copy
is, like the database, readable by the server's user only.
Copy that file off the machine regularly. It holds only encrypted data, but
without it and without a device that still has the notes, they are gone.

To go back to a backup, stop the server and put the copy in the place of
`mysync.sqlite`. Always restore a copy made this way, not a plain copy of the
database file: a backup is marked as a database of its own, which is how the
devices notice that the server went back in time and send again everything
they have.

An older `mysync` refuses to start on a database a newer one has changed. If
`update.sh rollback` ends that way, restore the backup `update.sh` made just
before the update (the newest in `/var/lib/mysync/backups/`).

## Sign-in protection

Too many wrong passwords or codes are refused for a while: 10 from one
address in 15 minutes, 50 on one account in an hour. The server takes the
visitor's address from the `X-Forwarded-For` header, and only when the
connection comes from the machine itself, which is how Caddy's `reverse_proxy`
reaches it. Nothing has to be set up.

Somebody who knows your username can use up the 50 from many addresses. The
account is then closed for the hour to every address but those it is at home
in: where one of your devices signed in, or is signed in and syncs (the
newest 16, kept in the database in a form only this server can match, and
forgotten when the password changes). So you can still sign in from home
while it lasts; from a network none of your devices has used you have to
wait, or restart the server, which forgets the counts. Devices that are
signed in are never affected, and can change the password meanwhile. An
IPv6 address counts as its /64 network.

If the authenticator app for two-step sign-in is lost, turn it off here:

```sh
linux --root /data/alpine sh -c 'MYSYNC_DATA=/var/lib/mysync/mysync.sqlite /opt/mysync/mysync two-step-off USERNAME'
```

## Storage limits

The server removes next to nothing: every version of every note stays, and
every chunk of every file but those of files deleted for good from the
Myfiles bin. Out of the box it also takes as much as it is sent. That is right for a server that is yours alone. Where other people
have accounts, or to keep a device gone wrong from filling the disk, set a
limit in `/var/lib/mysync/env` and restart:

```sh
MYSYNC_ACCOUNT_QUOTA=50G     # the most one account may store
MYSYNC_SERVER_QUOTA=200G     # the most all accounts together may store
```

A number of bytes, or one with `K`, `M`, `G` or `T`. What counts is what
the server keeps: file chunks, every version of every item and the current
ones once more, with 128 bytes for each of them. With a limit set, the
server adds this up once when it starts (it reads the whole database, which
takes a moment on a large one).

An account that reaches its limit is not cut down, and nothing is lost: the
server refuses what does not fit, the apps say that the server has no more
room, keep the changes on the device and send them again later. They go
through once you raise the limit or the account deletes files from the
Myfiles bin for good, the only ways to make room. Choose it with
that in mind, well above what the account holds today, and below what the
disk has left after backups. The log says when a limit was reached, and so
does an email if alerts are on.

## Email alerts

The server can email you when something happens that you would want to
know about:

- a device signs in;
- the password is changed;
- two-step sign-in is turned on or off;
- sign-ins are refused after too many wrong passwords or codes (once an
  hour at most);
- a storage limit is reached (once an hour at most);
- a backup fails (`mysync backup`, which `update.sh` also runs).

The emails say only what the server knows: the account's name, the
visitor's address and browser. It cannot read what it stores.

They are sent through [Resend](https://resend.com). Create an API key there
(one that may only send is enough) and add three lines to the `env` file,
then `run.sh restart`:

```sh
MYSYNC_RESEND_TOKEN=re_...
MYSYNC_ALERT_FROM=mysync@example.org
MYSYNC_ALERT_TO=you@example.com
```

`MYSYNC_ALERT_FROM` must be an address of a domain verified at Resend.
Without a domain, `onboarding@resend.dev` works as long as
`MYSYNC_ALERT_TO` is the address of the Resend account. The key is a
secret: it belongs in `env` only (`chmod 600` it), never in a repository.
Without the three lines nothing is sent.

To check the settings (natively on myos; in the Alpine root, with the
`linux --root /data/alpine` prefix and `/var/lib/mysync/env`):

```sh
sh -c 'set -a; . /data/mysync/data/env; /data/mysync/mysync test-alert'
```

A backup run by hand or on a schedule needs the settings the same way to be
able to report its failure:

```sh
sh -c 'set -a; . /data/mysync/data/env; MYSYNC_DATA=/data/mysync/data/mysync.sqlite /data/mysync/mysync backup FILE'
```

The server sends with `curl`, which myos has. In the Alpine root, install
it once: `linux --root /data/alpine apk add curl`. An email that could not
be sent is noted in `mysync.log` and nothing else is affected.

## Natively on myos, without the Linux layer

The server is also built as a myos program, `mysync-myos-x86_64`
(`server/myos/README.md`). It needs no Alpine root: everything is under
`/data/mysync`, and the scripts find that out themselves on myos.
For S3 and manual encrypted backups, see the [native myos guide](myos/README.md).
That configuration runs rclone and Python inside Alpine while mysync stays native.

| Path | What |
| --- | --- |
| `/data/mysync/` | the binary, `run.sh`, `update.sh` |
| `/data/mysync/data/` | `env` (settings), `mysync.sqlite` (all data), `mysync.log`, `backups/` |

Install, as root on myos:

```sh
R=https://raw.githubusercontent.com/my2791/mysync/main/server/deploy
umask 077
mkdir -p /data/mysync/data && cd /data/mysync
chmod 700 /data/mysync/data
curl -fLO https://github.com/my2791/mysync/releases/latest/download/mysync-myos-x86_64
mv mysync-myos-x86_64 mysync && chmod +x mysync
curl -fLO $R/run.sh && curl -fLO $R/update.sh
printf 'MYSYNC_LISTEN=127.0.0.1:3100\nMYSYNC_ORIGINS=https://myapp.matasci.xyz\n' > data/env
chmod 600 data/env
./mysync --version
MYSYNC_DATA=/data/mysync/data/mysync.sqlite ./mysync create-account USERNAME
sh run.sh &
sleep 2; curl -s http://127.0.0.1:3100/v1/info     # {"registration_open":false,...}
```

To start it at boot, in `/data/etc/rc.local`:

```sh
sh /data/mysync/run.sh > /dev/null 2>&1 &
```

Caddy can stay where it is, in the Alpine root: it reaches the server at
`127.0.0.1:3100` as before. To leave the Linux layer altogether, see
"HTTPS with nginx" below.

Everything else is the same without the `linux --root /data/alpine` prefix:
`sh /data/mysync/update.sh`, `sh /data/mysync/run.sh restart`,
`MYSYNC_DATA=/data/mysync/data/mysync.sqlite /data/mysync/mysync backup FILE`.

### Moving a server from the Linux layer

Move the database itself, not a backup of it: a backup counts as a new
database, and every device would send everything again.

1. Stop the old server for good: take its line out of `/data/etc/rc.local`,
   kill its `run.sh` (the loop that restarts it; `ps` shows it), then the
   server:
   ```sh
   kill "$(cat /data/alpine/var/lib/mysync/mysync.pid)"
   ```
2. Keep a copy to go back to, then copy the database and the settings,
   and check the copy before anything is started:
   ```sh
   umask 077
   A=/data/alpine/var/lib/mysync
   cp $A/mysync.sqlite /data/mysync-before-native.sqlite
   mkdir -p /data/mysync/data
   chmod 700 /data/mysync/data
   ls /data/mysync/data/                 # no mysync.sqlite* may be here yet
   cp $A/mysync.sqlite* $A/env /data/mysync/data/
   chmod 600 /data/mysync-before-native.sqlite /data/mysync/data/*
   cmp $A/mysync.sqlite /data/mysync/data/mysync.sqlite && echo same
   ```
   Only after `same`, put the old files out of the way, so the old server
   cannot start on them again: `mkdir $A/moved && mv $A/mysync.sqlite* $A/moved/`.
3. Install and start as above, without writing `data/env` again and
   without `create-account`: the database you copied has your account.
   Put the new line in `/data/etc/rc.local`.
4. Check that it is the database with your account, not a new one: a
   device that is signed in goes on syncing, and signing in works.
   ```sh
   curl -s http://127.0.0.1:3100/v1/health    # ok
   ```
   "Wrong username or password", or a signed-in device that asks to sign
   in again, means the server made itself an empty database. Stop it,
   replace `/data/mysync/data/mysync.sqlite*` with the copy from step 2
   and start it again.

To go back, stop the native server the same way, move the files back and
start the old one.

### HTTPS with nginx

Caddy is a Linux program. myos has nginx and acme.sh as packages of its
own, and `nginx.conf` here is a configuration for them: port 80 answers
the certificate's challenges and sends everything else to HTTPS, port 443
passes everything on to the server. It is for a machine where mysync is
the only site.

The configuration names a certificate, and nginx does not start without
one, so the first start is with one made on the spot. `NAME` is the
server's name, which must already point at the machine.

```sh
NAME=mysync.example.org
get-myos nginx
get-myos acme                       # and openssl, which it needs
mkdir -p /data/nginx /data/www && cd /data/nginx
curl -fL https://raw.githubusercontent.com/my2791/mysync/main/server/deploy/nginx.conf |
	sed "s/mysync.example.org/$NAME/" > nginx.conf
run-myos openssl ecparam -name prime256v1 -genkey -noout -out mysync.key
run-myos openssl req -new -x509 -key mysync.key -days 1 -subj "/CN=$NAME" -out mysync.crt
run-myos nginx -t -c /data/nginx/nginx.conf
```

Caddy holds ports 80 and 443 until it is stopped, so the name is down
from here until nginx has its certificate, a minute or two:

```sh
linux --root /data/alpine caddy stop
run-myos nginx -c /data/nginx/nginx.conf
run-myos acme --set-default-ca --server letsencrypt
run-myos acme --issue -d $NAME -w /data/www
run-myos acme --install-cert -d $NAME --ecc \
	--key-file /data/nginx/mysync.key \
	--fullchain-file /data/nginx/mysync.crt \
	--reloadcmd "run-myos nginx -c /data/nginx/nginx.conf -s reload"
curl -s https://$NAME/v1/info
```

In `/data/etc/rc.local`, take out Caddy's line and add, after the
server's:

```sh
run-myos nginx -c /data/nginx/nginx.conf
run-myos acme --cron > /dev/null 2>&1 &
```

The second line is the renewal. Caddy renewed by itself; myos has no
cron, and a certificate lasts 90 days. `acme --cron` renews one that is
60 days old, reloads nginx, and does nothing otherwise, so run it at
every boot as above and by hand about every two months if the machine
stays up longer than that.

To go back to Caddy: `run-myos nginx -s quit`, then start Caddy as
before. Its own certificate is still in the Alpine root.
