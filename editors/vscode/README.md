# trekr for VS Code

A Ruby language server backed by [trekr](https://github.com/dpep/trekr): Go to
Definition that follows the receiver, Find References narrowed to the method you
asked about, completion from the receiver's actual ancestors, call hierarchy,
outline, and syntax errors as you type. No project Ruby, no `bundle install`,
no bootable app — trekr reads the source and its gems off disk.

ERB and RABL views are served too: a helper, an `@ivar` from the
controller action that renders the template, a `render`'s partial, a
partial's locals, and RABL's `attributes` — under whatever language id an
ERB extension gives a `.erb`, or plain HTML. Templates need trekr 0.8.7 or
newer; an older one is never sent them.

## Install

1. Install the trekr binary, 0.5.0 or newer: `brew install dpep/tools/trekr`
   (or `cargo install trekr`). The extension finds it on your `PATH`; set
   `trekr.path` if VS Code's `PATH` doesn't include it.
2. Install **trekr** from the Extensions view, or
   `code --install-extension dpep.trekr`.

To build the extension from the [trekr repo](https://github.com/dpep/trekr)
instead:

```sh
npm --prefix editors/vscode ci
npm --prefix editors/vscode run package              # writes editors/vscode/trekr-<version>.vsix
code --install-extension editors/vscode/trekr-*.vsix  # or Extensions view → ⋯ → Install from VSIX
```

Open a Ruby project and trekr indexes it in the background the first time
(progress shows in the status bar); after that the index is shared by every
worktree of the repo and kept current as you save.

## What it does

| Feature | What trekr answers |
| --- | --- |
| Go to Definition / Peek | Where the call actually goes: the receiver's type is resolved (`w = Widget.new; w.save` → `Widget#save`). An unresolvable receiver gives a short ranked peek list, never a single confident guess. A call on `self` that a subclass overrides lists the method, then each override. |
| Find All References | Call sites that can reach *this* method — confirmed ones first, then possible ones; ones whose receiver resolves elsewhere are left out. On a class or constant: every reference Ruby's lookup resolves to it. |
| Hover | The definition's signature and doc comment, and where it lives — "Defined in", or "Declared by `belongs_to`" when a macro made the method. A resolved answer carries no caveat; a guess says so in words, never as a number. On an Active Record model: its table's columns (type, null, default), primary key and indexes, linked to the schema; on a column's attribute (`post.title`): the column's type, null and default. Read from `db/schema.rb`, or `db/structure.sql`, without booting the app. |
| `require` strings | Cmd-click or Go to Definition on a `require`, `require_relative`, `load` or `autoload` string opens the file it loads — the checkout's, a gem's, or the standard library's. Several matches give a peek list; hover names the file and gem; a string with one file behind it is underlined as a link (`documentLink`). |
| Variables | Cmd-click a local or parameter: the assignments its value can come from (both branches of an `if`, a loop's own later write, the parameter). Cmd-click an `@ivar` or `@@cvar`: where its class, a reopening of it, or an ancestor sets it — `@x =`, `attr_accessor`, `instance_variable_set` — `initialize` first; nothing when the object could be one of several classes. Find All References lists every read and write; hover says where it was set. `$globals` are not answered. |
| Highlight | On a variable, its other mentions in the file; on a method, its `def` and the calls in the file that go to it — a same-named method of another class stays dark; on a class or constant, the mentions that resolve to it (`documentHighlight`). Where trekr has no confirmed answer, VS Code's word highlight shows. Unsaved edits included. |
| Completion | After `recv.`: the receiver's methods, own first, then inherited. After `Scope::`: its constants. After `@`: the variables the object sets, a template's from its controllers. In a call's arguments: the keywords it still takes. A bare word: locals, the class's methods, constants in scope. |
| Signature help | In a call's arguments: the method it runs, its doc, and the parameter being written. Nothing when the receiver can't be resolved. |
| Outline, breadcrumbs, Go to Symbol | From the file as you have it, unsaved edits included. |
| Go to Implementation | Classes that include a module; overrides of a method. |
| Call Hierarchy | Callers (confirmed only) and callees, walkable in both directions. |
| Problems | Ruby syntax errors, from the same parser. |

## Settings

| Setting | Default | Meaning |
| --- | --- | --- |
| `trekr.path` | `"trekr"` | The trekr binary. Set an absolute path if VS Code's `PATH` lacks it (e.g. `/opt/homebrew/bin/trekr`). |
| `trekr.features` | all | Which features are active: `definition`, `declaration`, `references`, `hover`, `documentSymbol`, `workspaceSymbol`, `implementation`, `callHierarchy`, `completion`, `signatureHelp`, `diagnostics`, `documentLink`, `documentHighlight`. Remove one to leave it to another extension. Takes effect on restart. |
| `trekr.index` | `true` | Index an unindexed checkout in the background. Off: answers come from whatever `trekr --index` last recorded. |
| `trekr.unresolved` | `"confident"` | What Go to Definition shows for a call trekr could not resolve: `confident` its guesses when the first is a fair one, `peek` every guess, `best` the first, `none` nothing. Takes effect on restart. |
| `trekr.referenceLimit` | `1000` | Most locations Find All References returns, confirmed callers first; trekr says when it cut the list and names the `trekr --refs` command for all of them. Takes effect on restart. |

Upgrading trekr (`brew upgrade dpep/tools/trekr`) needs no restart. The running server
switches to the new binary within a couple of seconds and keeps your open
files and unsaved edits.

Commands: **trekr: Restart Language Server**, **trekr: Show Output**. The
server's own log is `lsp.log` beside trekr's database; `trekr --usage`
counts which features the editor used.

## Replacing Ruby LSP and Sorbet

trekr is meant to be *the* Ruby language server. Two servers answering the
same request show every definition and reference twice, so disable the others
for Ruby: in the Extensions view, disable **Ruby LSP** (`shopify.ruby-lsp`) and
**Sorbet** (`sorbet.sorbet-vscode-extension`) — per workspace if you still want
them elsewhere.

What that gives up, and where to get it instead:

| Ruby LSP / Sorbet feature | After switching |
| --- | --- |
| RuboCop diagnostics, formatting, quick fixes | A RuboCop extension (e.g. `rubocop.vscode-rubocop`) — unaffected by this switch. |
| Syntax highlighting | VS Code's built-in Ruby grammar. Semantic highlighting (Ruby LSP's token colouring on top of it) is gone. |
| Auto-inserting `end` | An `endwise` extension. |
| Run/debug test code lenses, Test Explorer | A test-runner extension, or the terminal. Debugging (`rdbg`) is a separate extension and is unaffected. |
| Rename, inlay hints, folding/selection ranges | Not provided by trekr. VS Code still folds by indentation and expands selection by word and bracket. |
| Sorbet type errors and typed hover | Run `srb tc` in CI or the terminal. trekr *reads* `sig`s to resolve receivers but does not type-check. |
| ruby-lsp-rails (routes, schema hover) | Schema hover is provided, from `db/schema.rb` or `db/structure.sql` with no running app. Routes are not. trekr resolves `has_many`, `belongs_to`, schema columns and `delegate` for definitions and completion. |

## With the rq extension

The [rq](https://github.com/dpep/rq) extension's default `fallback` mode only
answers Go to Definition where no other provider does. With trekr installed,
trekr answers Ruby precisely and rq fills in where trekr has nothing — leave rq
in `fallback`.
