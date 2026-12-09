# Rot Secrets (`apps/rot-secrets`)

A front end for the Secret Service (`org.freedesktop.secrets`: the
provider is gnome-keyring by default, or KeePassXC with its Secret
Service integration) plus a read-mostly view of SSH and OpenPGP keys.
Parity: Seahorse (Passwords and Keys). Uses: `SplitPane`, `Table`, `TextInput::password()`, `TextArea` (notes);
`rot_desktop::secrets`.

## Features

- Keyrings (collections): sidebar list with lock state icon and item
  count; Unlock / Lock (provider shows its own prompt: Secret Service
  `Prompt` objects are completed with `Prompt.Prompt("")` and the result
  awaited); New keyring (`CreateCollection` with label; provider prompts
  for the password); Delete keyring (confirm naming the item count);
  Set as default (`SetAlias("default", …)`).
- Items: `Table` (label, kind from `xdg:schema` → "Password", "Network
  password", "Chrome safe storage", …, modified), sortable, Ctrl+F filter
  on label and attribute values.
- Item detail pane: label (editable, `TextInput`), secret (masked
  `TextInput::password()`, Show `Switch` reveals for 30 s, Copy puts it on
  the clipboard and clears the clipboard after `secrets.clear_seconds` if
  it still holds the same data), attributes as a two-column `Table`
  (add/edit/remove with in-place cell editing), created/modified, notes
  (an attribute `rot:notes` edited in a `TextArea`). Save writes changed
  fields only (`SetSecret`, `Label`, `Attributes` properties).
- New item: label, secret (with generator: length `SpinBox`, classes
  `Checkbox`es, or passphrase from `/usr/share/dict/words` when present —
  `getrandom` for entropy), attributes; schema `org.freedesktop.Secret.Generic`.
- Delete item(s) with confirm listing labels.
- Lock all (Ctrl+L) and auto-lock-on-quit option (`secrets.lock_on_quit`).
- Keys page (read-only plus safe actions): SSH keys found in `~/.ssh`
  (`*.pub` pairs: type, bits, comment, fingerprint via `ssh-keygen -lf`),
  Copy public key, Generate (opens the user's terminal with `ssh-keygen
  -t ed25519` — passphrases are typed in the terminal, never passed by
  argv); OpenPGP keys from `gpg --list-keys --with-colons` (+
  `--list-secret-keys`): uid, key id, created/expires, trust; Copy/Export
  public key (`gpg --armor --export`), Generate in terminal (`gpg
  --full-generate-key`).
- No secret ever reaches logs, argv or files; `rot_sys::secret::Secret`
  and `rot_ui::wipe` hold and clear values; secret fields never support
  copy except via the explicit Copy button.

Allowed gaps: `secrets-import` (KeePass/CSV import), `secrets-ssh-agent`
(adding keys to an agent).

## Crate layout

```
src/main.rs     argv, run()
src/config.rs   SCHEMA (data/secrets.schema.toml), semantics()
src/service.rs  worker thread: `rot_desktop::secrets` client (collections, items, prompts,
                change watching via CollectionCreated/ItemChanged signals) → Waker messages;
                requests over a channel; one session (DH-encrypted transport)
src/model.rs    Collection/Item models (TableModel) keyed by object path hash
src/detail.rs   item detail pane build/update/save diff
src/generate.rs password/passphrase generator (pure, tested for length/classes)
src/keys.rs     ssh and gpg listing via Cmd (parsers tested on fixtures)
src/app.rs      Secrets: pages, commands, dialogs
```

## Widgets

`MenuBar` · `SidebarStack`[Passwords, Keys] · Passwords page:
`SplitPane`(keyrings `List` | `SplitPane`(items `Table` | detail
column: `TextInput` label, `TextInput::password()` secret + `Switch` +
`Button` Copy, attributes `Table`, `TextArea` notes, `Button` Save /
Revert)) · Keys page: `Tabs`[SSH, OpenPGP] each a `Table` + `Toolbar` ·
`StatusBar`.

## Configuration (`data/secrets.schema.toml`)

The keys and defaults below go into the schema file. Give each key its type,
its range or choices (as the comments say), a label, help text and a group.
Each `[keys]` line becomes a `[[command]]` with that default chord. Several
chords are written `A|B`, and `""` unbinds a standard command.

```toml
schema = 1
[secrets]
clear_seconds = 30      # clipboard cleared after copying a secret (0 = never)
reveal_seconds = 30
lock_on_quit = false
generator_length = 24
[keys]
# new_item="Ctrl+N" new_keyring="Ctrl+Shift+N" delete="Delete" lock_all="Ctrl+L"
# copy_secret="Ctrl+Shift+C" reveal="Ctrl+R" save="Ctrl+S" "page.passwords"="Ctrl+1" "page.keys"="Ctrl+2"
```

## Data, state, errors

- The provider is the source of truth; the app keeps only labels and
  attributes of unlocked collections in memory, secrets only while the
  detail pane shows them (dropped on item change, lock, or hide).
- No provider on the bus → a page-level message: "No Secret Service
  provider is running. Install gnome-keyring (or enable KeePassXC's
  Secret Service integration) and log in again." with no other actions.
- Prompt dismissed → status note "Unlock cancelled", nothing changes.

## Dependencies

Crates (via `rot_desktop::secrets`): `secret-service` (zbus 5, `rt-async-io-crypto-rust`),
plus `getrandom`. Tools: `ssh-keygen` (openssh), `gpg` (gnupg). Arch
`depends`: base set + `dbus`; `optdepends`: `gnome-keyring: default Secret
Service provider`, `keepassxc: alternative provider`, `openssh: SSH keys`,
`gnupg: OpenPGP keys`, `words: passphrase generator`.

## Packaging and catalog

Desktop file `Exec=rot-secrets`, `Categories=Utility;Security;`,
`Keywords=password;keyring;secret;ssh;gpg;`. Append `"rot-secrets"` to
`rot-apps`. Add `gnome-keyring` to the `desktop-base` group only if the
owner agrees (it changes every desktop install): leave it as optdepend and
note it in the Status row.

## Build order and commits

1. Service worker + collections/items listing, lock/unlock with
   prompts, no-provider state. Commit "rot-secrets: keyrings and items".
2. Detail pane edit/save, reveal/copy with clipboard clearing, new item +
   generator, delete, new/delete keyring, default alias. Commit
   "rot-secrets: editing".
3. Keys page (ssh, gpg). Commit "rot-secrets: SSH and OpenPGP keys".
4. Packaging, catalog, ARCHITECTURE. Commit "rot-secrets: package".
