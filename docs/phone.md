# Phone access

Leo ships with [Tailscale](https://tailscale.com) built in, so the Mac needs nothing else installed. Install the Tailscale app on your phone and sign in. In Leo, open **Settings → Environments**, turn on **Let other devices connect**, press **Sign in to Tailscale** once, then **Pair a device**, choose what it may do and scan the code with the phone's camera (**Copy link** gives the same link). Opening the address without that link shows nothing. Depending on its level (below), a device can read your agents and captains, browse and read a thread's files (**All files** under Changes) and the log of a failed check, see project icons and the desktop sky background, send messages with attached images or files, switch provider, model, and reasoning effort, stop agents, approve or deny commands, start new threads as a chat, open or create projects, and see and change some settings. Consecutive tool steps fold into a compact summary line that expands on tap. Approvals need **Command approvals** set to **Ask first**.

The Mac joins your tailnet as its own device named `leo-<computer name>`. Remove it in the Tailscale admin console when you no longer want it.

It is off by default. When on, a bundled helper listens on that device, port 47433, and passes each connection to Leo, which serves the page and the JSON API below. Tailscale encrypts the connection; the listener on port 47433 speaks plain HTTP. When your tailnet has MagicDNS and HTTPS Certificates on, the helper also serves HTTPS on port 443 with a Tailscale certificate, and **Pair a device** gives the `https://` link; **Use a plain http:// link** gives the other one if that will not open. Devices paired on the plain address keep working until you remove them.

The Mac must be awake. **Stay reachable while plugged in** (on by default, under **Settings → Environments**) stops it sleeping on mains power while phone access is on; closing the lid still sleeps it. macOS may ask you to allow incoming connections.

Pictures you attach, and pictures and HTML mockups an agent shows in a reply, appear in the chat and open full screen. Mockups run no scripts. Drag down on the thread list, a thread or **Usage** to reload; on **Usage** this also fetches your plan limits again, at most every 15 seconds.

## Notifications

The page shows a banner when another agent needs approval or an answer, finishes or fails, unless this phone has notifications on and so already gets them from the system. Alerts with the page closed need HTTPS:

1. In the Tailscale admin console, open **DNS** and turn on **MagicDNS** and **HTTPS Certificates**. The certificate puts this Mac's Tailscale name, `leo-<computer name>`, in public certificate logs.
2. On the Mac, **Pair a device** again, open the `https://` link, and remove the old entry.
3. On iPhone (iOS 16.4 or later), tap Share, then **Add to Home Screen**, and open Leo from that icon. It normally arrives already paired; if it asks, pair it again from the Mac.
4. On the phone, open **Settings** and tap **Turn on notifications**. Choose among **Needs approval**, **Finished** and **Failed**.

An alert carries the kind, the thread's title and at most 120 characters of detail, such as the command waiting for approval. Detail that looks like it holds a key, password, token or `Authorization` header is left out; this is a pattern match, so it can miss one. Walled threads send the title only. It is encrypted for that phone and sent through the browser's push service (Apple, Google, Mozilla or Microsoft), which sees when alerts are sent but not what they say. There are no alerts for side chats or muted threads, and sub-agents alert only when they need approval. A thread with a goal or with workers still out reports **Finished** once, when all of it is done. The Mac must be awake. Removing a device on the Mac stops its notifications; pairing another one changes nothing for the rest.

## Settings

The **Settings** tab splits phone preferences from Mac settings. Under **This phone**, **Appearance** (color scheme, theme presets setting background and accent together, accent color, background strength, text size, code size and wrap, tool activity, 12/24-hour times, reduce motion), **Chat** (Queue/Steer default following the Mac's setting until changed on the phone, with press-and-hold on Send for the other mode, open at last message, shrink large photos to 2000 px), **Thread rows** (Model, Branch, Plan progress, row height, sort order, swipe left to Archive or Stop), and **Notifications** are saved on the phone and change nothing on the Mac. Under **On this Mac**, reading and layout, Mac notifications, the default model and effort, favorites, reply style, auto-continue, and the Mac sidebar's sort and row fields change the Mac. It can switch **Command approvals** to **Ask first**, never to **Run freely**. Everything else is view only. **About** shows the app version, saved phone data size (tap to reset phone settings without signing out, with confirmation), diagnostics copy (never prompts or tokens), sign out, data and privacy, and open source licenses.

## Who gets in

- Only devices on your tailnet can reach it.
- Every `/api/` request needs `Authorization: Bearer <key>` (except `POST /api/pair/mac`, which accepts an active one-time 8-character code only from a verified Tailscale peer). Each phone pairing link carries a one-time secret after `#` that the phone exchanges once via `POST /api/pair` for a new device key. Pairing signs nobody out; **Remove** signs out that device only. An unused link or code expires after 10 minutes or when you close the dialog.
- Mac-to-Mac pairing links one way: on Mac B, **Pair a device** with **Another Mac** shows an 8-character code (unambiguous alphabet, single use, 10 minutes, at most 5 tries). On Mac A, **Add a Mac** picks a `leo-` Mac discovered on the tailnet (names and online state only) or takes a Tailscale name, sends the code through the helper's dial proxy (gated by a per-run secret and limited to port 47433 on tailnet peers), and stores the returned key in `mcp/env-macs` (mode `0600`). B stores only the key's hash and A's Tailscale machine ID from the helper's `WhoIs` lookup, ignoring any client-supplied machine header, and refuses A's key from any other machine. Removing a Mac on A deletes A's key and calls `POST /api/env/unlink` on B; if B is offline, A says so and B keeps A listed until removed there. Mac-to-Mac requests and thread forwarding are not enabled yet.
- Each device has a level, changed only on the Mac and applied to its next request. A phone paired before this version is listed as **Phone** with **Send and approve**. Going back to an older Leo signs it out.

| Level | May |
| --- | --- |
| Look only | read threads, files, changes, check logs, history, usage and settings; turn its own notifications on or off |
| Send work (default for a new device) | also send messages and attachments, start threads, stop, archive, change a thread's model, Keep working, and ask the agent to fix a pull request |
| Send and approve | also answer approvals and questions, create and merge pull requests, add folders and projects, change favorites and settings |

- **Send work** is not a sandbox. With **Command approvals** set to **Run freely**, a message is enough to run commands.
- On iPhone and iPad, a Safari tab on the `https://` address also keeps the token in a cookie for 10 minutes, renewed when the page loads or its Settings tab opens, because iOS copies only cookies into a Home Screen app. The app removes its copy once it has the token; add Leo after the 10 minutes and it asks for the pairing link. Leo itself never reads the cookie.
- A subscription is accepted only for the push services of Apple, Google, Mozilla and Microsoft, at most 16 of them, belongs to the device that made it, and is dropped when the service says it is gone.
- Leo keeps only a fingerprint of each key on disk. It blocks commands naming the folder that holds it when the agent has to ask Leo first. Codex runs commands inside its sandbox without asking, and the check reads command text, so it is not a sandbox of its own.
- After **Copy link**, the link stays on the clipboard until you copy something else, where any program on the Mac can read it.
- Anyone holding a link on your tailnet can do what its level allows. At **Send and approve** that is to read your chats, upload attachments (images or text/code/PDF files up to 5 MB each, 4 files / 10 MB per message), send messages, change models on idle threads, change the settings listed above, approve commands and start agents. They can also see folder names in your home folder and make any of those folders a project, then have an agent work there. Hidden folders and `Library` are refused.
- Walled threads (global captains and their jobs) stay walled, reject changing their model to Antigravity, and cannot read non-image attachments because the data directory is a denied folder. Uploading or sending a non-image attachment on a walled thread is refused with `403`.

## API

| Request | Body | Result |
| --- | --- | --- |
| `POST /api/pair` | | `{key, level}`; exchanges a pending one-time pairing secret for a new device key (consuming the link), or returns an existing device's own key. `401` if invalid, expired or already used, `500` if the device could not be saved |
| `GET /api/threads/<id>/media/<item>/<index>` | | a picture or HTML mockup that item of that thread refers to (png, jpg, gif, webp or html, 5 MB). `403` for another type or a walled folder |
| `GET /api/usage?refresh=1` | | usage, after asking the providers that are on for their limits again (at most every 15 s) |
| `POST /api/pair/mac` | `{"code": "XXXX-XXXX", "name": "…"}` | `{key, level, id, name, version}`; exchanges an active one-time 8-character Mac pairing code (10 minutes, max 5 tries) for a link key bound to the caller's Tailscale machine ID from the helper (`WhoIs`). `401` if invalid, expired or exhausted, `403` without a verified machine ID |
| `GET /api/env` | | `{api: 1, name, version, level}`; reports this Mac's name, Leo version, and the caller's access level |
| `POST /api/env/unlink` | `{}` | `{removed}`; removes only the device matching the caller's own key and machine ID |
| `GET /api/threads` | | `{api: 1, level: "look"\|"send"\|"approve", threads, alerts: [{seq, kind, thread, title, detail, command}], keepWorking: {mode, at, time, count, running}, projects: [{id, name}], providers: [{id, label, short, models: [{id, label}], efforts: [{id, label}], defaultModel, defaultEffort}], favorites, provider, defaultModel, defaultEffort, background, theme, reduceMotion, steerMidTurn}`. A thread is `{id, parent, home, project, title, provider, engine, model, modelLabel, effort, effortLabel, walled, archived, closed, branch, status, group, groupLabel, statusLabel, activity, lastActive, stepsDone, stepsTotal, queueCount, contextPercent, art, who, captain, keepWorking, keepWorkingAt}`; `project` is a project id |
| `POST /api/keep-working` | `{"mode": "time", "time": "23:00"}`, `{"mode": "review"}` or `{"mode": "off"}` | `{mode, at, time, count, running}`; lets running threads carry on until a local time or until a read-only review passes. Also stops when a reported plan window has 10% or less left. Keeps walled rules and approval settings unchanged, and cannot pause schedules. `409` when turning on with nothing running |
| `GET /api/push` | | `{httpsHost, publicKey}`; either is null until it is known |
| `POST /api/push/status` | `{"endpoint": "…"}` | `{subscribed, prefs: {approval, finished, failed}}` |
| `POST /api/push/subscribe` | `{"endpoint": "…", "keys": {"p256dh": "…", "auth": "…"}, "prefs": {…}}` | `{subscribed, prefs}`; `400` for another host or an oversized field, `409` at 16 phones or if the endpoint belongs to another device with different keys |
| `PATCH /api/push/prefs` | `{"endpoint": "…", "prefs": {"finished": false}}` | `{prefs}` |
| `POST /api/push/unsubscribe` | `{"endpoint": "…"}` | `{subscribed: false}` |
| `GET /api/settings` | | `{api: 1, version, theme, background, backgroundStrength, accent, reduceMotion, steerMidTurn, providers: [{id, label, short, enabled, priority, autoSwitch}], groups: [{label, screens: [{id, title, summary, footer, rows}]}]}`. A row with a `field` can be changed; the others are view only. No pairing token, CLI path, setup command or profile text is sent |
| `PATCH /api/settings` | `{"field": "notify", "value": false, "was": true}` | the same as `GET`, after saving. Only fields `GET` offers are accepted, with one of the offered values; `autonomous` only takes `false`; `model` takes `{provider, model, effort}`. `403` for any other field, `400` for a bad value, `409` when `was` no longer matches |
| `GET /api/usage` | | `{now, providers: [{id, label, short, limits: [{window, label, remaining, resetsAt, paceLeft}]}]}`. Enabled providers and their last reported plan limits only (empty `limits` when none have been reported yet) |
| `POST /api/favorites` | `{"provider": "claude", "model": "…", "favorite": true}` | `{favorites}`; validates provider and model against the enabled catalog and updates the desktop's `settings.favorite_models` list |
| `GET /api/threads/{id}?rev=…` | | `{thread, rev, items, background}`; `items` is null when `rev` has not changed. `thread` adds `busy`, `workers`, `queue`, `crew` (its workers and jobs), `hasRepo` and cached `changes: {added, removed}` |
| `GET /api/threads/{id}/changes` | | `{title, walled, hasRepo, branch, provider, busy, readonly, totals, files, pr, prError, diffError}`; uses the thread's folder on the Mac only (never a path, branch or repo from the request) and reuses the desktop git/gh helpers |
| `GET /api/threads/{id}/files?dir=…&q=…` | | `{title, dir, query, hasRepo, entries: [{path, name, dir, isDir, changed}], more}`; read-only browser for the thread's folder one level at a time or search across it. Resolves paths relative to the thread's folder, refuses `..`/absolute paths/symlinks escaping it, hides and refuses git-ignored files, `.git`, secret-looking files (`.env*`, keys, certificates, credentials), and walls |
| `GET /api/threads/{id}/file?path=…` | | `{title, path, name, dir, size, binary, cut, redacted, changed, readonly, lines}`; read-only text preview capped at 128 KB / 2,000 lines with binary detection and line redaction via the secret filter. Same path, git-ignore, secret, and wall checks as `/files` |
| `GET /api/threads/{id}/pr/check-log?name=…` | | `{name, prNumber, log, cut, outside}`; returns the sanitized tail of a failed GitHub Actions check log on the current branch's pull request |
| `POST /api/threads/{id}/pr/create` | `{"title": "…", "body": "…"}` | `{url, pr}`; pushes the current branch and opens a PR via `gh`. `403` on walled threads, `409` if a PR already exists or outside a git repo |
| `POST /api/threads/{id}/pr/fix` | `{"id": "…"}` | 202; sends failing PR check names to the thread's agent without loosening walled rules |
| `POST /api/threads/{id}/pr/merge` | `{"number": 42, "head": "…", "confirm": true, "settle": true}` | `{merged, number, settled}`; requires explicit `confirm: true` and re-checks PR state, checks and head SHA (`--match-head-commit`). `403` on walled threads, `409` if head moved, not open, draft, conflicting or checks failed/pending |
| `GET /api/projects/{id}/icon` | | `image/png` (up to 64×64) picked from the project folder using the desktop icon rules, or 404 when none exists. Never accepts a path from the client |
| `GET /api/sky/{scene}?tone=light\|dark` | | `image/png` for `constellation`, `galaxy`, `moonrise`, `bamboo` or `temple` rendered with the desktop sky renderer |
| `POST /api/attachments` | Raw file bytes, optional `X-File-Name` and `X-Thread-Id` headers | `{id, name, image, size}`. Authenticates before reading the body. Saves only through Leo's attachment storage with a generated filename. Max 5 MB per file; raster images detected by magic bytes (PNG, JPEG, GIF, WebP), PDFs by magic bytes, valid UTF-8 text files (allowlisted extensions keep their extension, others saved as `.txt`). Non-image uploads with a walled `X-Thread-Id` return `403` |
| `POST /api/threads/{id}/messages` | `{"text": "…", "attachments": ["…"], "id": "…", "mode": "queue"\|"steer"}` | 202; queued by default or steered when `mode` is `"steer"` and no images are attached. `text` may be empty when `attachments` is non-empty (at most 4 files, 10 MB total). Images ride the send path; non-image files are referenced by path. A repeated `id` (64 characters at most, last 64 messages, until Leo restarts) is not sent twice |
| `POST /api/threads/{id}/model` | `{"provider": "claude", "model": "…", "effort": "…"}` | 202; changes an idle thread's provider, model and effort using the same core methods as the desktop. Validated against enabled providers, catalog models and `Provider::efforts` |
| `POST /api/threads/{id}/stop` | | 202; stops the agent and its workers |
| `POST /api/threads/{id}/archive` | | 202; archives a visible top-level non-captain-lead thread and turns its Keep working off (undo with `/unarchive`). Workers and captain leads return `403` |
| `POST /api/threads/{id}/approvals/{item}` | `{"allow": true}` or `{"answers": [["…"]]}` | 202; `{"allow": false}` skips a question |
| `POST /api/projects/{id}/threads` | `{"provider": "claude", "model": "…", "effort": "…", "text": "…", "attachments": ["…"], "id": "…"}` | `{thread}`; `model` and `effort` are optional and validated when present, without a worktree. `text` may be empty when `attachments` is non-empty. A repeated `id` returns `{}` |
| `POST /api/folders` | `{"path": "code"}` | `{path, folders, add, more}`; paths are relative to your home folder, at most 500 names |
| `POST /api/projects` | `{"path": "code/app"}`, with `"name"` to create a new folder there | `{project}` |

An item is `{id, kind, text, detail, diff, attachments, failed, thread, question, questions, waiting, answer}`. A waiting approval carries everything the Mac shows (providers cut commands at 8 KB); long text elsewhere is cut. Only the newest items are sent, at most 100, plus anything still waiting.

A request above the device's level gets `403` with `{needs, error}` and changes nothing; a route Leo does not list counts as **Send and approve**.

Errors: 400 wrong request, unsupported model/effort/file type, too many attachments, or a `/leo:` command, 401 bad or removed key, 403 turned off, level too low, refused folder, Antigravity requested on a walled thread, or non-image attachment on a walled thread, 404 no such thread, item, project, icon, scene or folder, 409 already answered, expired, thread is busy, the provider is turned off or the folder already exists, 413 body over 64 KB (over 5 MB on `POST /api/attachments`, or over 10 MB total attachments per message), 431 headers over 8 KB, 500 a new folder or attachment could not be saved.

The API has no terminal and no way to read arbitrary files, though a thread's items include the diffs and tool output the agent produced. Creating captains and renaming stay on the Mac.
