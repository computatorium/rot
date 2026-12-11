# Editors

The `editors` group installs code editors set up for your configuration:
the [nixd](https://github.com/nix-community/nixd) language server knows
your host flake, so every option completes with its type, default and
description while you edit `/etc/nixos` (`rot.*`, `services.*`, everything),
and package names complete from your system's Nixpkgs. rot.json is checked
against its JSON Schema as you type.

```
rot group enable editors
```

`rot.groups.editors.programs` chooses the editors. The default is Neovim
and Helix, plus VSCodium on graphical desktops:

```nix
rot.groups.editors.programs = [ "neovim" "zed" ];
```

| Id | Editor | Set up |
|---|---|---|
| `neovim` | Neovim | system-wide |
| `helix` | Helix | `rot agents setup helix` |
| `vscodium` | VSCodium (graphical desktops) | `rot agents setup vscodium` |
| `vscode` | Visual Studio Code, unfree (graphical desktops) | `rot agents setup vscode` |
| `zed` | Zed (graphical desktops) | `rot agents setup zed` |

The group also installs `nixd`, `nixfmt` (formatting) and
`vscode-json-languageserver`.

## Neovim

`programs.neovim` is enabled with two language server configurations in
`/etc/xdg/nvim/lsp/` (`nixd.lua`, `jsonls.lua`) and
`/etc/xdg/nvim/plugin/rot-lsp.lua`, which enables both with Neovim's
built-in client (`vim.lsp.enable`). Your own `vim.lsp.config('nixd', {…})`
calls extend or override them; `vim.g.rot_lsp = false` in your `init.lua`
turns them off.

## Helix

Helix starts nixd for Nix files by itself. `rot agents setup helix` appends
a `[language-server.nixd.config.nixd]` section with your host's settings to
`~/.config/helix/languages.toml` unless the file already configures nixd.

## VSCodium and Visual Studio Code

`rot agents setup vscodium` (or `vscode`) installs the Nix IDE extension
(`jnoortheen.nix-ide`) into your own extensions, so you keep installing and
updating extensions as usual, and writes to `settings.json` in
`~/.config/VSCodium/User` (or `~/.config/Code/User`):

```json
{
  "nix.enableLanguageServer": true,
  "nix.serverPath": "nixd",
  "nix.serverSettings": { "nixd": { … } }
}
```

It also registers Rot's MCP server in `mcp.json` of the same directory, for
the editor's agent mode (docs/agents.md). A `settings.json` with comments
cannot be merged safely; setup then shows the lines to add.

## Zed

`rot agents setup zed` sets, in `~/.config/zed/settings.json`:
`auto_install_extensions.nix` (Zed installs its Nix extension on the next
start), `languages.Nix.language_servers` (nixd first), the nixd settings
under `lsp.nixd.settings`, and Rot's MCP server under
`context_servers.rot`.

## What nixd is told

Every editor gets the same settings, built from `rot.host.flake` and
`rot.host.name`:

```json
{
  "nixpkgs": { "expr": "(builtins.getFlake \"/etc/nixos\").nixosConfigurations.\"<host>\".pkgs" },
  "options": { "nixos": { "expr": "(builtins.getFlake \"/etc/nixos\").nixosConfigurations.\"<host>\".options" } },
  "formatting": { "command": [ "nixfmt" ] }
}
```

nixd evaluates your host flake in the background, so completion follows
your configuration, including options of your own modules, after each save.
A configuration that does not evaluate gives no option completion until it
does again; `rot doctor` shows why.

## rot.json

`/etc/rot/rot.schema.json` describes rot.json: every key, the desktops,
groups, palettes, accents, fonts and machines of your system. Add the line
the `rot` command keeps:

```json
{
  "$schema": "file:///etc/rot/rot.schema.json",
  "desktop": "sway"
}
```

Any editor with a JSON language server then validates and completes the
file offline. Neovim's configuration above also associates the schema with
every file named `rot.json`.
