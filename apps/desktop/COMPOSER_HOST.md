# Codex composer commands and desktop host

Type `/` in a RAW conversation to see commands available for the current workspace, chat, model, and account. The command names follow the [Codex slash-command reference](https://learn.chatgpt.com/docs/reference/slash-commands).

| Commands | Where they operate |
| --- | --- |
| `/new`, `/fork`, `/rename`, `/archive`, `/pin`, `/project` | RAW conversations and workspaces |
| `/model`, `/reasoning`, `/fast`, `/plan`, `/goal`, `/init` | The current Codex model and composer. Fast availability comes from the model catalog. |
| `/status`, `/usage`, `/mcp`, `/feedback` | Chat status, account usage, workspace MCP settings, and the feedback form |
| `/compact`, `/review`, `/side`, `/worktree` | Native context compaction, review, a temporary side chat, and a new detached remote Git worktree |
| `/approve`, `/memories`, `/ide-context` | A recorded automatic review denial, native chat-scoped memory settings, and the active RAW editor's path or selection |
| `/cloud-environment`, `/cloud`, `/local`, `/chat`, `/pet` | Capabilities advertised by a configured desktop companion |

RAW also offers `/permissions`, `/mention`, and user-defined `/prompts:<name>`. Type `$` to choose a skill. Type `@` to choose workspace files or folders, skills, apps, plugins, MCP resources, subagents, and chats in the same workspace and account. A connected companion can supply ChatGPT history, Space objects, and live browser tabs. Pasted native tab references require the matching enabled browser plugin.

## Companion protocol

RAW can delegate desktop-only actions to a companion supplied by the operator. Set `RAW_COMPOSER_HOST` to its absolute executable path when launching RAW. Each call starts that executable with the sole argument `--raw-composer-stdio`. An unconfigured client offers commands and references from its own workspace and Codex runtime.

The companion receives one UTF-8 JSON object on standard input, followed by EOF. Write one JSON response to standard output and exit. A success response contains `version: 1` and a `result` object. A failure response contains `version: 1` and a user-readable `error`. A message exchange has a 120-second timeout. Other requests have a 20-second timeout. The response limit is 1 MiB. RAW passes through platform path and temporary-directory variables. Authentication and account selection belong to the companion.

Every request has the shape `{"version":1,"scope":"opaque RAW scope","request":{...}}`. The scope can be null before selecting a workspace. Use the supplied scope for every operation on a chat.

| Request | Companion response |
| --- | --- |
| `{"action":"catalog"}` | Return `commands`, `environments`, `projects` and `items`. Commands can include `cloud`, `cloud-environment`, `local`, `chat` and `pet`. Targets have `id` and `name`. |
| `{"action":"open","mode":"cloud","target":"env-id"}` | Open the selected environment and return a `chat` ID and an optional opening `text`. The local mode takes a project ID. Projectless chat takes a null target. |
| `{"action":"send","chat":"id","text":"..."}` | Send to the opened chat and return the assistant reply as `text`. |
| `{"action":"close","chat":"id"}` | Release the chat and return an empty object. |
| `{"action":"pet"}` | Toggle the host's desktop pet and return its resulting `awake` boolean. |
| `{"action":"resolve","reference":{"kind":"host","name":"…","path":"…"}}` | Resolve the explicitly selected object. Return its exact `path` and its textual `text` context, up to 64 KiB. |

Advertise only actions and objects the connected account can use. Each object has `kind: "host"`, a display name and a stable URI. Examples include a ChatGPT conversation, a Space page and a browser tab snapshot. Recheck access and identity on resolve. For a tab, match its owning browser, tab ID, title and URL. Report a stale or closed tab as an error. RAW preserves the draft so the user can choose again. RAW issues a separate chat handle for each window and checks ownership when sending and closing.

## Isolated acceptance

The macOS WebDriver test copies [the synthetic companion](tests/fixtures/composer-host.py) into the run directory and starts a loopback model and execution service. Its cloud environments, chats, Space objects, browser tab and pet state are fixtures. Run the dedicated E2E build with `REMOTE_CODEX_E2E_SHELL_DIFFS=1`, then set `REMOTE_CODEX_E2E_COMPOSER=1` and `REMOTE_CODEX_E2E_CODEX` to the absolute test CLI binary when running the `tests/shell-diff.e2e.ts` spec.
