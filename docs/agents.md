# AI coding agents

Rot describes itself to AI coding agents ("harnesses" such as Claude Code,
Codex or opencode) the same way it describes itself to language servers:
from the option declarations of your own system. An agent can look up every
`rot.*` option and every rot.json key, preview a change, write it, build it
for the next boot and roll it back, through the same code as the `rot`
command and with the same checks.

Three pieces make that work, on every Rot system:

| Piece | Where | What |
|---|---|---|
| MCP server | `rot mcp` | The Model Context Protocol on standard input and output: tools for status, settings, packages, building, generations and clean-up, and the files below as resources. |
| Agent guide and skill | `/etc/rot/agents/AGENTS.md`, `/etc/rot/agents/skills/rot/SKILL.md` | How to manage this system safely, as plain instructions and as an Agent Skill. |
| Schema | `/etc/rot/schema.json`, `/etc/rot/rot.schema.json` | Every documented `rot.*` option with type, default and description; every rot.json key; the desktops, groups, themes, machines, palettes and foreign distributions. The second file is the JSON Schema (draft 2020-12) of rot.json. |

The `ai-tools` group installs harnesses and connects them to these; the
`editors` group does the same for editors (docs/editors.md).

## Turning the group on

```
rot group enable ai-tools
```

The group installs the harnesses listed in `rot.groups.ai-tools.programs`.
The default is Claude Code, Codex, opencode, pi and oh-my-pi. Choose others
in `rot.nix`:

```nix
rot.groups.ai-tools.programs = [ "codex" "opencode" "cursor" "crush" ];
```

| Id | Program | Licence | Rot server and skill |
|---|---|---|---|
| `claude-code` | Claude Code | unfree | `rot agents setup` (runs `claude mcp add --scope user`; skill in `~/.claude/skills`) |
| `codex` | Codex | free | system-wide: `/etc/codex/config.toml`, `/etc/codex/skills` |
| `opencode` | opencode | free | system-wide: `/etc/opencode/opencode.json`, `/etc/opencode/skills` |
| `pi` | pi | free | `rot agents setup` (`~/.pi/agent/mcp.json`, `~/.agents/skills`) |
| `omp` | oh-my-pi | free | `rot agents setup` (`~/.omp/agent/mcp.json`, `~/.agents/skills`) |
| `crush` | Crush | source-available (unfree) | system-wide `/etc/crush/crush.json`; skill with `rot agents setup` |
| `gemini-cli` | Gemini CLI | free | system-wide `/etc/gemini-cli/system-defaults.json`; skill with `rot agents setup` |
| `antigravity` | Antigravity CLI | unfree | `rot agents setup` (`~/.gemini/config/mcp_config.json`) |
| `amp` | Amp | unfree | `rot agents setup` (`~/.config/amp/settings.json`, `~/.agents/skills`) |
| `copilot` | GitHub Copilot CLI | unfree | `rot agents setup` (`~/.copilot/mcp-config.json`) |
| `cursor-agent` | Cursor CLI | unfree | `rot agents setup` (`~/.cursor/mcp.json`) |
| `cursor` | Cursor (graphical desktops) | unfree | `rot agents setup` (`~/.cursor/mcp.json`) |
| `goose` | goose | free | by hand (see below) |
| `aider` | aider | free | none: aider has no MCP support |

Unfree harnesses are allowed by package name only
(`nixpkgs.config.allowUnfreePackages`); nothing else unfree is allowed by
the group. A harness that is not built for your machine's architecture is
skipped with a warning when you apply. Gemini CLI is no longer a default
because Nixpkgs marks it for removal in favour of Antigravity CLI.

The system-wide files are the lowest configuration layer of Codex, Crush
and Gemini CLI, so your own settings override them. opencode's system file
is its highest layer; it holds only the `rot` server entry, and you can
still turn it off with `"disabled": true` under `mcp.servers.rot` in your
own configuration. A host can replace any of these files with
`environment.etc."codex/config.toml".source = …;`.

## `rot agents`

Harnesses without a system-wide configuration are set up once per user:

```
rot agents list            # what is installed and what setup does for each
rot agents setup --dry-run # show the changes
rot agents setup           # all of them
rot agents setup codex pi  # some of them
```

Run it as yourself, not with sudo, after turning the group on and again
after changing `programs`; steps that are done already are skipped.
`setup` adds the `rot` server and links the skill. It changes nothing it
cannot merge cleanly: a configuration file with comments, a file that is a
link (managed by Home Manager, for example) and a skill link that points
elsewhere are left alone, and the message shows what to add by hand. A JSON
file it changes keeps its previous contents next to it as
`<file>.rot.bak`.

## Adding the server to another harness

Any MCP client can start the server. It is a local (stdio) server:

```json
{
  "mcpServers": {
    "rot": { "command": "/run/current-system/sw/bin/rot", "args": [ "mcp" ] }
  }
}
```

For goose, run `goose configure`, choose "Add Extension", then "Command-line
Extension", and enter `/run/current-system/sw/bin/rot mcp`. The skill is
the directory `/etc/rot/agents/skills/rot`; link it into the harness's skill
directory, or point the harness at `/etc/rot/agents/AGENTS.md`.

## What the server offers

The server speaks every protocol revision from 2024-11-05 to 2026-07-28:
the `initialize` handshake of the older revisions and the per-request
metadata (`server/discover`) of 2026-07-28.

Tools (each has a read-only or destructive hint for the harness's
permission prompts):

| Tool | Does | Changes |
|---|---|---|
| `status`, `doctor` | `rot status`, `rot doctor` | nothing |
| `search_options` | searches `/etc/rot/schema.json` | nothing |
| `explain_option` | `rot option <name>` for any NixOS option | nothing |
| `get_settings`, `list` | rot.json, `rot get`, desktops, themes, machines, groups, palettes, installed programs | nothing |
| `search_packages` | `rot search` | nothing |
| `set_settings` | a JSON Merge Patch of rot.json, validated as a whole | rot.json, only with `write: true` |
| `install_packages`, `remove_packages` | `rot install`, `rot remove` | rot.json, only with `write: true` |
| `set_theme` | `rot theme set` | rot.json, only with `write: true` |
| `apply` | `rot apply` (`dry_run`, `now`) | builds and makes the result the next-boot default; `now` also switches |
| `update` | `rot update` (`dry_run`, `now`) | the lock file, then like `apply` |
| `list_generations`, `rollback` | `rot generations`, `rot rollback` | `rollback` changes the next-boot default |
| `clean` | `rot clean` | deletes old generations, only with `confirm: true` |
| `foreign_packages` | `rot pkg` | containers, only with `confirm: true` |

Edits never build; the agent calls `apply` once after them. Every change
takes Rot's lock, like the `rot` command, so an agent and you never edit at
the same time. Each result carries the command's text for the model and the
same data as JSON (`structuredContent`).

Resources: `AGENTS.md`, `schema.json`, `rot.schema.json`, `palettes.json`,
`catalog.json`, your rot.json and Rot's documentation, as `file://`
addresses.

## Passwords

Staging a new generation runs `sudo`. The server has no terminal, so sudo
cannot ask for your password: when a step needs it, the tool fails with the
exact `rot` command to run yourself, in a terminal. Members of `wheel`
whose sudo does not ask for a password (for example with
`security.sudo.wheelNeedsPassword = false`) let agents apply directly; that
is your choice to make, not Rot's.

## Safety

The agent guide tells agents to preview first, to apply only what you asked
for, to change the configuration and never the running system, and to
delete generations only with your consent. The server enforces the parts it
can: previews by default, validation before every write, the lock, and
generations to roll back to. Your harness's own permission settings decide
which tools run without asking you.
