# Set up trekr in Claude Code

Two installs: the `trekr` binary, and a plugin that teaches Claude to use it.
The plugin tells you when `trekr` is missing, and can
[install and upgrade it](#upgrading) if you turn that on.

## 1. Install the binary

```sh
brew install dpep/tools/trekr   # or: cargo install trekr
trekr --version
```

`trekr` must be on the `PATH` of the shell you start `claude` from. Cargo
installs to `~/.cargo/bin`.

## 2. Install the plugin

```sh
claude plugin marketplace add dpep/claude
claude plugin install trekr@dpep
```

This also installs [`tools`](https://github.com/dpep/claude/tree/main/plugins/tools),
which checks at session start that `trekr` is there.

Then start a new Claude Code session. The plugin has two parts:

- **A skill** that teaches Claude the `trekr` CLI.
- **An LSP server**, `trekr --lsp`, behind Claude Code's `LSP` tool. It handles
  `.rb`, `.rake`, `.ru`, `.gemspec`, `.rbi`, `.jbuilder`, `.rabl`, `.erb` and
  `.haml` files.

To check it, run `claude plugin details trekr@dpep`. It lists one skill and one
LSP server, both named `trekr`.

**If you use the `ruby-lsp` plugin, disable it.** Claude Code sends each file
extension to one server, so only one of the two answers for `.rb`:

```sh
claude plugin disable ruby-lsp@claude-plugins-official
```

## 3. Tell Claude when to use it

Claude often reaches for `grep` before it thinks of a skill. A line in
`~/.claude/CLAUDE.md`, which Claude Code reads into every session, makes it
pick trekr for a Ruby question. Create the file if you don't have one, and add:

```md
- **`trekr` — Ruby: what does this position mean, and who really calls this
  method.** `trekr --def FILE:LINE:COL` says what a call actually runs;
  `trekr --refs 'Owner#method'` tiers callers confirmed/possible/excluded by
  receiver, which grep cannot. Ruby only; use `rg` for free text.
```

## Indexing

There is no index step. The first question in a checkout indexes it, along with
its gems, and saved edits are picked up as they happen. Worktrees of one repo
share an index.

To index a large repo ahead of its first question:

```sh
trekr --index ~/code/your-app
```

## Troubleshooting

Start with `/plugin` in a session: its **Errors** tab says why a plugin or its
server didn't load.

| Symptom | Cause and fix |
| --- | --- |
| "trekr is not on PATH" at session start, or `Executable not found in $PATH: "trekr"` in the **Errors** tab | Claude Code can't find the binary. Run `which trekr` in the shell you start `claude` from, fix `PATH` or install trekr, then start a new session. |
| "No LSP server available for file type: .rb" | The plugin isn't installed or isn't loaded. If `claude plugin list` doesn't show `trekr@dpep`, repeat [step 2](#2-install-the-plugin). If it does, start a new session. |
| `trekr@dpep` is in `enabledPlugins`, but nothing happens | That setting turns on a plugin that is already installed; it doesn't install one. Run `claude plugin install trekr@dpep`. |
| `LSP server "trekr" is not used for .rb files` in the **Errors** tab | Another plugin's server has claimed the extension. Disable that plugin. |
| "trekr has no whole answer for … yet" | The checkout's first index is still running, and the request waited 30 seconds for it. Ask again when it finishes. If the message says this session won't index it, run `trekr --index` there. |
| `not_indexed`, exit code 2 | `--no-index` or `TREKR_NO_INDEX=1` is set, so queries never index. Unset it, or run `trekr --index`. |
| findReferences returns exactly 1,000 locations | The list was cut, and Claude Code doesn't show the notice. `trekr --refs 'Owner#method'` gives them all. |
| Claude keeps using `grep` | Add the line from [step 3](#3-tell-claude-when-to-use-it). |
| Answers are empty and none of the above fits | Read the server log, below. |

The server log is `~/.local/share/trekr/lsp.log`, one JSON object per line.
Each `request` line has the operation, file, line, duration (`ms`) and number
of results (`answered`). `"answered": 0` in well under a millisecond means
trekr turned the request away before searching.

Set these before you start `claude`; the server reads the environment it is
launched with:

- `TREKR_LOG_LEVEL=debug` adds each request's parameters to the log.
- `TREKR_LOG` moves the log: a path, `-` for stderr, or `off`.

`trekr --help` lists the rest.

## Upgrading

The binary and the plugin upgrade separately:

```sh
brew upgrade trekr              # or: cargo install trekr
claude plugin update trekr@dpep
```

A running server switches to the new binary on its own. A plugin update loads
in the next session.

To have the binary installed and upgraded for you, turn on **Install and upgrade
tools automatically** in `/config`. It covers a `trekr` from Homebrew, checked
once a day at session start; one from Cargo is left alone.

## Reading LSP answers

LSP has no field for confidence, so trekr shows it in other ways:

- **Hover says it in words.** A resolved name shows its signature, docs and
  location. A guess starts "Best guess"; an unresolved call says what trekr
  checked.
- **Definitions may be guesses.** When trekr can't resolve a call,
  goToDefinition returns every candidate, best first. Hover on the call to see
  whether it resolved.
- **"Declared by" is not "Defined in".** "Declared by `belongs_to` in" means a
  macro on that line makes the method; the line isn't its body.
- **References are ordered.** Confirmed callers come before possible ones.

The CLI gives the same answers with status, confidence and tiers spelled out;
the [output reference](../docs/OUTPUT.md) describes every field.

The server answers for the checkout a file lives in, even when the session
started in a different directory. It doesn't rename or format.

## Packaging the plugin yourself

To put trekr in your own plugin, copy [`.lsp.json`](.lsp.json) to the plugin
root and [`trekr-skill.md`](trekr-skill.md) to `skills/trekr/SKILL.md`. Two
mistakes disable the server:

- **Wrapping `.lsp.json` in an `lspServers` key.** Server names go at the top
  level. Claude Code skips a wrapped file, and `claude plugin validate` still
  passes it; the `/plugin` **Errors** tab shows the problem.
- **Declaring the server in `settings.json`.** Claude Code reads LSP servers
  only from plugins.

## In VS Code

VS Code uses its own extension,
[trekr on the Marketplace](https://marketplace.visualstudio.com/items?itemName=dpep.trekr).
[Its README](../editors/vscode/README.md) covers setup and replacing Ruby LSP
and Sorbet.
