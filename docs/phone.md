# Phone access

Leo ships with [Tailscale](https://tailscale.com) built in, so the Mac needs nothing else installed. Install the Tailscale app on your phone and sign in. In Leo, turn on **Settings → Phone**, press **Sign in to Tailscale** once, then **Pair a phone** and scan the code with the phone's camera (the link is also copied). Opening the address without that link shows nothing. You can read your agents and captains, send them messages, stop them, approve or deny commands, start new threads, and open or create projects. Approvals need **Command approvals** set to **Ask first**.

The Mac joins your tailnet as its own device named `leo-<computer name>`. Remove it in the Tailscale admin console when you no longer want it.

It is off by default. When on, a bundled helper listens on that device, port 47433, and passes each connection to Leo, which serves the page and the JSON API below. Tailscale encrypts the connection; the listener itself speaks plain HTTP.

The Mac must be awake. macOS may ask you to allow incoming connections.

## Who gets in

- Only devices on your tailnet can reach it.
- Every `/api/` request needs `Authorization: Bearer <token>`. The pairing link carries the token after `#`. **Pair a phone** signs out every phone paired so far.
- Leo keeps only a fingerprint of the token on disk. It blocks commands naming the folder that holds it when the agent has to ask Leo first. Codex runs commands inside its sandbox without asking, and the check reads command text, so it is not a sandbox of its own.
- The link stays on the clipboard until you copy something else, where any program on the Mac can read it.
- Anyone holding the link on your tailnet can read your chats, send messages, approve commands and start agents. They can also see folder names in your home folder and make any of those folders a project, then have an agent work there. Hidden folders and `Library` are refused.

## API

| Request | Body | Result |
| --- | --- | --- |
| `GET /api/threads` | | `{api: 1, threads, projects: [{id, name}], providers: [{id, label}], provider}`. A thread is `{id, parent, home, project, title, provider, engine, status, art, who, captain}`; `project` is a project id |
| `GET /api/threads/{id}?rev=…` | | `{thread, rev, items}`; `items` is null when `rev` has not changed. `thread` adds `busy`, `workers`, `queue` and `crew` (its workers and jobs) |
| `POST /api/threads/{id}/messages` | `{"text": "…", "id": "…"}` | 202; queued if the agent is busy. A repeated `id` (64 characters at most, last 64 messages, until Leo restarts) is not sent twice |
| `POST /api/threads/{id}/stop` | | 202; stops the agent and its workers |
| `POST /api/threads/{id}/approvals/{item}` | `{"allow": true}` or `{"answers": [["…"]]}` | 202; `{"allow": false}` skips a question |
| `POST /api/projects/{id}/threads` | `{"provider": "claude", "text": "…", "id": "…"}` | `{thread}`; uses your saved model and effort, without a worktree. A repeated `id` returns `{}` |
| `POST /api/folders` | `{"path": "code"}` | `{path, folders, add, more}`; paths are relative to your home folder, at most 500 names |
| `POST /api/projects` | `{"path": "code/app"}`, with `"name"` to create a new folder there | `{project}` |

An item is `{id, kind, text, detail, diff, attachments, thread, question, questions, waiting, answer}`. A waiting approval carries everything the Mac shows (providers cut commands at 8 KB); long text elsewhere is cut. Only the newest items are sent, at most 100, plus anything still waiting.

Errors: 400 wrong request or a `/leo:` command, 401 bad token, 403 turned off or a refused folder, 404 no such thread, item, project or folder, 409 already answered, expired, the provider is turned off or the folder already exists, 413 body over 64 KB, 431 headers over 8 KB, 500 a new folder could not be set up.

The API has no terminal and no way to read files, though a thread's items include the diffs and tool output the agent produced. Creating captains, renaming and archiving stay on the Mac.
