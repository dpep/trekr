//! What a resident process holds on to.
//!
//! The engine is daemon-free: state lives on disk and any process can answer
//! (PLAN §4). A resident front does not own that state — it caches it. Two
//! things are worth caching, and the measurements say so:
//!
//! * **the assembled tree**, 210 ms on rails and 314 ms on discourse, rebuilt
//!   from SQL on every CLI invocation today;
//! * **the parse of an open file**, which `--def` and `--refs` both redo.
//!
//! A `--refs` query pays both — 360–400 ms, of which the tree is over half —
//! which is the whole economic case for this module.
//!
//! The unit is a **checkout**, not the client's workspace. An agent asks about
//! a file wherever that file lives, and the client's root is routinely another
//! repo — or, for Claude Code, whichever directory the session happened to
//! start in. So the session holds a tree per checkout and finds the one a file
//! belongs to (DEC-024).

use super::complete::Members;
use crate::core::Facts;
use crate::extract::vars::{self, Vars};
use crate::query::require::{self, LoadPath, Require};
use crate::store::Store;
use crate::tree::Tree;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

/// One LSP conversation: the store, a tree per checkout it has been asked
/// about, and the documents the editor has open.
pub(crate) struct Session {
    /// The client's own root, from `initialize`. Only a workspace-wide
    /// question consults it; a question about a file consults that file's
    /// checkout instead.
    pub(crate) root: PathBuf,
    store: Store,
    checkouts: HashMap<PathBuf, Checkout>,
    /// Which repository a directory belongs to. `repo_root` forks `git`, so a
    /// miss is expensive and a keystroke must not pay it twice. A directory
    /// outside any repository caches as `None`, so we do not re-ask.
    enclosing: HashMap<PathBuf, Option<PathBuf>>,
    /// Open documents by canonical absolute path — two checkouts can each have
    /// an `app.rb`, so a relative key is not a key.
    open: HashMap<PathBuf, Document>,
    /// Checkouts asked about that the store has never indexed. Drained by the
    /// serve loop into a background index; a question never waits for one.
    unindexed: Vec<PathBuf>,
    /// A checkout's members being listed on another thread (`list_members`).
    listing: Option<Listing>,
    /// Each checkout's load path, and the gem roots it was built from — it is
    /// rebuilt when the bundle moves, and otherwise never re-listed.
    load_paths: HashMap<PathBuf, (Vec<String>, LoadPath)>,
    /// The client takes `LocationLink`s from `definition`, which is what lets
    /// a whole `require` string be the thing clicked.
    pub(crate) definition_links: bool,
    /// The client takes a parameter as offsets into its signature.
    pub(crate) label_offsets: bool,
    /// How many references an answer keeps (`initializationOptions.referenceLimit`).
    pub(crate) reference_limit: usize,
    /// What a definition answers when the call is unresolved
    /// (`initializationOptions.unresolved`).
    pub(crate) unresolved: Unresolved,
    /// The checkout a background index is refilling after an upgrade
    /// dropped the store, and since when: until it ends, answers there are
    /// partial, and a hover says so.
    pub(crate) reindexing: Option<(PathBuf, std::time::Instant)>,
    /// What background indexing is doing, as of the serve loop's last turn.
    pub(crate) background: super::fresh::View,
    /// Checkouts told their navigation answers are partial (DEC-331): once
    /// each, for the life of the session.
    pub(crate) told_warming: std::collections::HashSet<PathBuf>,
    /// A first index's early store is what `store` reads now (DEC-332).
    early: Option<Early>,
    /// Each checkout's stamp, and the store's `data_version` it was read at:
    /// a request re-reads the store's roots only once something has
    /// committed since (DEC-333).
    stamps: HashMap<PathBuf, (i64, Stamp)>,
    /// Checkouts whose first index died with its early store in use: to be
    /// indexed again, as one found cut short at start is (DEC-320).
    resume: Vec<PathBuf>,
    /// How many times the editor's copies have changed: a tree holds the
    /// copies as of one count, and is handed them again when it moves.
    edits: u64,
    /// How many times a document has been asked for (`Document::asked`).
    asks: u64,
}

/// The early store being read in place of the store, and the store, kept for
/// writes and for when the early store is gone.
struct Early {
    path: PathBuf,
    main: Store,
    /// The checkout it was found for, and its index as found.
    root: PathBuf,
    writer: crate::store::Warming,
}

/// A tree built aside, and whether its index was still being written.
type Built = (Tree, Option<crate::store::Warming>);

/// A tree being built aside, from the store as it was at `stamp`.
struct Next {
    stamp: Stamp,
    done: mpsc::Receiver<(anyhow::Result<Built>, crate::usage::Apart)>,
}

/// How long a request waits for something built aside — a partial tree's
/// successor, completion's member listing, git placing a file the editor
/// opened — before it answers without it. A request is answered within a
/// second (DEC-323).
pub(crate) const ASIDE: std::time::Duration = std::time::Duration::from_millis(400);

/// Members in the making, and the tree state they are being listed from.
struct Listing {
    root: PathBuf,
    stamp: Stamp,
    done: mpsc::Receiver<(anyhow::Result<Members>, crate::usage::Apart)>,
}

/// One checkout's assembled namespace, and what it was assembled from.
#[derive(Default)]
struct Checkout {
    /// `None` until first asked, so a client that only opens a file never pays
    /// for it.
    tree: Option<Tree>,
    /// What the tree was assembled from. Cheap to re-read, and it moves
    /// exactly when the assembled tree would differ.
    built_from: Option<Stamp>,
    /// The index was still filling the checkout when the tree was built
    /// (DEC-320): its answers are partial, and its successor is built aside.
    partial: Option<crate::store::Warming>,
    /// That successor, being built on another thread (DEC-323).
    next: Option<Next>,
    /// The tree's namespaces and method table, listed — what completion
    /// reads. Built on first use and dropped with the tree it came from.
    members: Option<Members>,
    /// The listing of the tree this one replaced, until its own is listed.
    stale: Option<Members>,
}

impl Checkout {
    /// Answer from `tree`, assembled from the store at `stamp`. The old
    /// tree's listing still serves completion, said to be old, until this
    /// one's is listed: at scale that is seconds, and the two differ by an
    /// edit's worth.
    fn replace(&mut self, tree: Tree, stamp: Stamp, partial: Option<crate::store::Warming>) {
        self.tree = Some(tree);
        self.built_from = Some(stamp);
        self.partial = partial;
        if let Some(members) = self.members.take() {
            self.stale = Some(members);
        }
    }

    /// The tree's members, listed.
    fn listed(&mut self, members: Members) {
        self.members = Some(members);
        self.stale = None;
    }

    /// What completion lists from, and whether it is the tree's own listing.
    fn listing(&self) -> Option<(&Members, bool)> {
        match (&self.members, &self.stale) {
            (Some(members), _) => Some((members, true)),
            (None, Some(stale)) => Some((stale, false)),
            (None, None) => None,
        }
    }
}

/// A file, placed in the checkout that owns it.
pub(crate) struct Located {
    pub(crate) root: PathBuf,
    /// The path as the index knows it: relative to `root`, or absolute for a
    /// gem's file answered from an app (`locate_query`).
    pub(crate) relative: String,
    pub(crate) absolute: PathBuf,
}

/// A file's text and its parse — either the editor's copy or a read of disk.
pub(crate) struct Document {
    pub(crate) text: String,
    facts: Option<Facts>,
    requires: Option<Vec<Require>>,
    vars: Option<std::rc::Rc<Vars>>,
    /// Which reader takes the text, as the index's does: the path decides.
    path: String,
    /// The tables a schema dump declares, read once per edit.
    tables: Option<std::rc::Rc<[crate::schema::Table]>>,
    /// Where the text came from. The editor's copy is authoritative until it
    /// closes the file; a disk read is only as good as the file it was read
    /// from, and is re-read the moment that file changes.
    origin: Origin,
    /// When it was last asked for, on the session's count of asks: the disk
    /// read asked longest ago is the one let go.
    asked: u64,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Origin {
    /// The editor sent it, at this version.
    Editor { version: i32 },
    /// Read from disk, when the file had this modification time and length.
    Disk {
        modified: std::time::SystemTime,
        len: u64,
    },
}

/// How many disk reads to keep, each with its parse. An agent that walks a
/// codebase would otherwise pin every file it ever asked about in memory for
/// the life of the session; past this, the one asked for longest ago goes,
/// and is read and parsed again if it is asked for again.
const DISK_CACHE: usize = 64;

impl Document {
    fn new(path: &Path, text: String, origin: Origin) -> Document {
        Document {
            text,
            facts: None,
            requires: None,
            vars: None,
            path: path.to_string_lossy().into_owned(),
            tables: None,
            origin,
            asked: 0,
        }
    }

    /// Which text this is: the editor's version, or the disk's stamp.
    pub(crate) fn origin(&self) -> Origin {
        self.origin
    }

    /// The editor's version, when this is the editor's copy.
    pub(crate) fn version(&self) -> Option<i32> {
        match self.origin {
            Origin::Editor { version } => Some(version),
            Origin::Disk { .. } => None,
        }
    }

    /// The Ruby this document runs, at its own offsets: an ERB template's
    /// tags, blanked around (DEC-520), or the text itself.
    pub(crate) fn ruby(&self) -> std::borrow::Cow<'_, [u8]> {
        crate::extract::ruby_source(&self.path, self.text.as_bytes())
    }

    /// Prism's syntax errors for this document.
    pub(crate) fn parse_errors(&self) -> Vec<(u32, u32, String)> {
        let mut errors = crate::extract::syntax_errors(&self.ruby());
        // A template is compiled into a method, where `yield` is the
        // layout's way to its content.
        if matches!(
            crate::scan::Reader::of(&self.path),
            crate::scan::Reader::Erb | crate::scan::Reader::Haml
        ) {
            errors.retain(|(_, _, message)| message != "Invalid yield");
        }
        errors
    }

    /// The parse, made once per edit rather than once per query.
    pub(crate) fn facts(&mut self) -> &Facts {
        if self.facts.is_none() {
            self.facts = Some(crate::extract::extract_file(
                &self.path,
                self.text.as_bytes(),
            ));
        }
        self.facts.as_ref().expect("just set")
    }

    /// The parse beside the text it places its positions in.
    pub(crate) fn facts_and_text(&mut self) -> (&Facts, &str) {
        self.facts();
        (self.facts.as_ref().expect("just set"), &self.text)
    }

    /// The tables this file declares, when it is a schema dump.
    pub(crate) fn tables(&mut self) -> std::rc::Rc<[crate::schema::Table]> {
        let (path, text) = (&self.path, &self.text);
        self.tables
            .get_or_insert_with(|| crate::schema::tables_in(path, text.as_bytes()).into())
            .clone()
    }

    /// The file's `require`s whose path is written literally — its own parse,
    /// since facts do not keep string arguments; also once per edit.
    pub(crate) fn requires(&mut self) -> &[Require] {
        if self.requires.is_none() {
            self.requires = Some(require::requires_in(&self.ruby()));
        }
        self.requires.as_deref().expect("just set")
    }

    /// The character a caret here reads (DEC-036 addendum): see
    /// [`crate::query::position::caret_reads`].
    pub(crate) fn reads(&mut self, caret: lsp_types::Position) -> crate::core::Pos {
        let right = super::convert::to_pos(&self.text, caret);
        let vars = self.vars();
        crate::query::position::caret_reads(self.text.as_bytes(), &vars, right)
    }

    /// The variable a caret here reads, and the file's variables it is one of.
    pub(crate) fn variable_read(
        &mut self,
        caret: lsp_types::Position,
    ) -> Option<(std::rc::Rc<Vars>, vars::Occurrence)> {
        let at = self.reads(caret);
        let vars = self.vars();
        self.facts();
        let facts = self.facts.as_ref().expect("just read");
        let found = crate::query::position::variable_at(
            facts,
            self.text.as_bytes(),
            &vars,
            at.line,
            at.col,
        )?;
        Some((vars.clone(), found.clone()))
    }

    /// Its variables and what each read of a local can see — once per edit,
    /// and shared, since an ivar answer reads several files' at once.
    /// A string of code the file evaluates contributes its locals, where
    /// its bytes are the file's (DEC-167).
    pub(crate) fn vars(&mut self) -> std::rc::Rc<Vars> {
        if let Some(vars) = &self.vars {
            return vars.clone();
        }
        let strings = self.facts().strings.clone();
        let vars = std::rc::Rc::new(vars::of_file(&self.ruby(), &strings));
        self.vars = Some(vars.clone());
        vars
    }
}

/// A cheap fingerprint of what a tree was assembled from — the key its
/// snapshot is filed under: the store's schema version (which DEC-013 makes
/// cover the extractor), and the surface key of the checkout *and of every gem
/// its bundle names*. The checkout's alone missed a bundle moving to another
/// gem version, which changes no Ruby file in the checkout (DEC-065).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp([u8; 20]);

impl Session {
    pub(crate) fn open(root: PathBuf, store: Store) -> Session {
        Session {
            root,
            store,
            checkouts: HashMap::new(),
            enclosing: HashMap::new(),
            open: HashMap::new(),
            unindexed: Vec::new(),
            listing: None,
            load_paths: HashMap::new(),
            definition_links: false,
            label_offsets: false,
            reference_limit: super::gather::DEFAULT_LIMIT,
            unresolved: Unresolved::default(),
            reindexing: None,
            background: super::fresh::View::default(),
            told_warming: std::collections::HashSet::new(),
            early: None,
            stamps: HashMap::new(),
            resume: Vec::new(),
            edits: 0,
            asks: 0,
        }
    }

    pub(crate) fn store(&self) -> &Store {
        &self.store
    }

    /// The store itself, never an early store: the one that can be replaced
    /// underneath the session (DEC-300). An early store's removal is its
    /// index's cleanup, and `follow_early` notices it.
    pub(crate) fn main_store(&self) -> &Store {
        match &self.early {
            Some(early) => &early.main,
            None => &self.store,
        }
    }

    /// The store, to write to: never an early store. Its own writes do not
    /// move its `data_version`, so every stamp is read again after one.
    pub(crate) fn store_mut(&mut self) -> &mut Store {
        self.stamps.clear();
        match &mut self.early {
            Some(early) => &mut early.main,
            None => &mut self.store,
        }
    }

    /// Answer from `store` in place of one that was replaced underneath the
    /// session (DEC-300). Every tree was assembled from the old one.
    pub(crate) fn replace_store(&mut self, store: Store) {
        self.store = store;
        self.early = None;
        self.stamps.clear();
        self.checkouts.clear();
        self.listing = None;
    }

    /// Checkouts whose first index died mid-session, since the last call.
    pub(crate) fn take_resume(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.resume)
    }

    /// Found unindexed since the loop last asked: it is about to index it.
    pub(crate) fn will_index(&self, root: &Path) -> bool {
        self.unindexed.iter().any(|r| r == root)
    }

    /// Checkouts found unindexed since the last call.
    pub(crate) fn take_unindexed(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.unindexed)
    }

    /// This checkout's first index, while it is still filling the store
    /// (DEC-320): answers from it are partial, and say so. Whether they are is
    /// the answering tree's, which may be older than the store; how far the
    /// index has got is the store's mark as of now, so every surface — and
    /// every session — gives the same count. An early store's copy of the
    /// mark lags the store's, so the store's is read.
    pub(crate) fn warming(&self, root: &Path) -> Option<crate::store::Warming> {
        let current = || {
            self.main_store()
                .warming(&root.to_string_lossy())
                .ok()
                .flatten()
        };
        let warming = match self.checkouts.get(root) {
            // The index ended after this tree was built, and its successor is
            // not in yet: still partial, at the count it was built from.
            Some(checkout) if checkout.tree.is_some() => {
                let built = checkout.partial.clone()?;
                current().unwrap_or(built)
            }
            _ => current()?,
        };
        Some(warming.now())
    }

    /// Is this checkout in the store at all?
    /// A file opened while another process's first index fills its
    /// checkout — an agent's query got there first — is that index's to
    /// read next, as this server's own would be told (DEC-512).
    pub(crate) fn hand_to_another_index(&mut self, path: &Path) {
        let Some(located) = self.locate(path) else {
            return;
        };
        let main = self.main_store();
        let (Some(db), Ok(Some(warming))) =
            (main.path(), main.warming(&located.root.to_string_lossy()))
        else {
            return;
        };
        if !warming.interrupted {
            let _ = crate::store::early::hint(db, warming.pid, &[located.absolute]);
        }
    }

    pub(crate) fn indexed(&self, root: &Path) -> bool {
        self.store
            .has_checkout(&root.to_string_lossy())
            .unwrap_or(false)
    }

    /// The checkout a file belongs to, and its path within it. `None` for a
    /// file outside it — a gem's, which is answered from an app but is not
    /// that app's to write (see `locate_query`).
    ///
    /// Both sides are canonicalized before comparing: the store keys checkouts
    /// on git's real path, and an editor sends the one the user typed — which
    /// on macOS differ by `/var` being a symlink to `/private/var`. Comparing
    /// them textually silently matches nothing.
    pub(crate) fn locate(&mut self, path: &Path) -> Option<Located> {
        let (root, absolute) = self.answering(path)?;
        let relative = absolute.strip_prefix(&root).ok()?.to_string_lossy();
        Some(Located {
            relative: relative.into_owned(),
            absolute,
            root,
        })
    }

    /// Where a question about a file is answered: `locate`, and for a gem's
    /// file the app whose bundle holds it, with the path absolute — as the
    /// tree names a gem's sites.
    pub(crate) fn locate_query(&mut self, path: &Path) -> Option<Located> {
        let (root, absolute) = self.answering(path)?;
        let relative = match absolute.strip_prefix(&root) {
            Ok(inside) => inside.to_string_lossy().into_owned(),
            Err(_) => absolute.to_string_lossy().into_owned(),
        };
        Some(Located {
            relative,
            absolute,
            root,
        })
    }

    /// The checkout that answers for a file, and the file's canonical path.
    fn answering(&mut self, path: &Path) -> Option<(PathBuf, PathBuf)> {
        let absolute = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let directory = absolute.parent()?.to_path_buf();
        let root = match self.enclosing.get(&directory) {
            Some(cached) => cached.clone(),
            None => {
                let gem = self
                    .store
                    .gem_containing(&absolute.to_string_lossy())
                    .ok()
                    .flatten();
                let found = match gem {
                    // A gem on its own is a tree of one gem plus core, so a
                    // position inside it is answered from an app whose bundle
                    // has the rest (DEC-029). Asked before git: a git gem's
                    // checkout is a clone of its own (DEC-150).
                    Some(gem) => Some(PathBuf::from(self.app_for_gem(gem))),
                    None => match crate::scan::repo_root(&absolute) {
                        Ok(root) => Some(std::fs::canonicalize(&root).unwrap_or(root)),
                        // Indexed, not a git repository, and not a gem: its
                        // own context.
                        Err(_) => self
                            .store
                            .checkout_containing(&absolute.to_string_lossy())
                            .ok()
                            .flatten()
                            .map(PathBuf::from),
                    },
                };
                self.enclosing.insert(directory, found.clone());
                found
            }
        }?;
        Some((root, absolute))
    }

    /// The app a gem's file is answered from: the workspace's own when its
    /// bundle holds the gem, since that is the app the person is working in,
    /// and otherwise the store's pick (DEC-029). The gem itself when no app has
    /// it.
    fn app_for_gem(&self, gem: String) -> String {
        let root = std::fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
        let root = root.to_string_lossy().into_owned();
        // The workspace is usually the checkout itself, which `containing`
        // does not count as containing.
        let workspace = match self.store.has_checkout(&root) {
            Ok(true) => Some(root),
            _ => self.store.checkout_containing(&root).ok().flatten(),
        };
        if let Some(app) = workspace
            && self
                .store
                .gems_used(&app)
                .is_ok_and(|gems| gems.contains(&gem))
        {
            return app;
        }
        self.store.app_for_gem(&gem).ok().flatten().unwrap_or(gem)
    }

    /// A checkout's assembled namespace, rebuilt only when the index beneath it
    /// moved.
    ///
    /// DEC-007 chose whole rebuilds over incremental patching; what decides
    /// *whether* to rebuild is the tree's stamp, which folds every root's
    /// surface key — each file's path and tree-relevant facts, as one number
    /// per checkout at index time — with its snapshot's key. A rebuild after
    /// a method edit maps the same snapshot again (DEC-194). The file count
    /// it replaced could not see an edit at all.
    ///
    /// A tree built while the index was still filling the checkout keeps
    /// answering while its successor is built on another thread, and a
    /// request waits for that at most `ASIDE` (DEC-323): at scale a build is
    /// seconds, and a first index moves the store several times.
    pub(crate) fn tree(&mut self, root: &Path) -> anyhow::Result<&Tree> {
        self.follow_early(root);
        let key = root.to_string_lossy().into_owned();
        let stamp = self.stamp(root)?;
        self.collect_tree(root, None);
        let checkout = self.checkouts.entry(root.to_path_buf()).or_default();
        // An index can end without moving the stamp — a checkout small
        // enough to be read whole ahead of the rest — and its tree must stop
        // calling itself partial.
        let finished = checkout.partial.is_some() && self.store.warming(&key)?.is_none();
        if checkout.built_from != Some(stamp) || finished {
            // Partial is normal: answer from core and gems alone, and ask for
            // the index rather than wait for it.
            if !self.store.has_checkout(&key)? && !self.unindexed.iter().any(|r| r == root) {
                self.unindexed.push(root.to_path_buf());
            }
            let aside = checkout.tree.is_some() && checkout.partial.is_some();
            let building = checkout
                .next
                .as_ref()
                .is_some_and(|next| next.stamp == stamp);
            // No second connection — an in-memory store — builds it here.
            let second = match aside {
                true => self.store.reopen().ok().flatten(),
                false => None,
            };
            match second {
                Some(_) if building => self.collect_tree(root, Some(ASIDE)),
                Some(store) => {
                    let (send, done) = mpsc::channel();
                    crate::stack::spawn(move || {
                        let built = crate::usage::apart(|| {
                            Tree::build(&store, &key)
                                .and_then(|tree| Ok((tree, store.warming(&key)?)))
                        });
                        let _ = send.send(built);
                    });
                    let checkout = self.checkouts.get_mut(root).expect("placed above");
                    checkout.next = Some(Next { stamp, done });
                    self.collect_tree(root, Some(ASIDE));
                }
                None => {
                    let tree = Tree::build(&self.store, &key)?;
                    let partial = self.store.warming(&key)?;
                    let checkout = self.checkouts.get_mut(root).expect("placed above");
                    checkout.replace(tree, stamp, partial);
                    checkout.next = None;
                }
            }
        }
        let tree = self.checkouts[root].tree.as_ref().expect("built or kept");
        // What a template's answer reads of another file — the render that
        // hands a partial its locals, a controller's writes — is the editor's
        // copy where it has one.
        if !tree.open_at(self.edits) {
            let texts = self
                .open
                .iter()
                .filter(|(_, d)| matches!(d.origin, Origin::Editor { .. }))
                .filter_map(|(path, d)| {
                    let relative = path.strip_prefix(root).ok()?.to_string_lossy();
                    let at = format!("{}/{relative}", tree.checkout_root());
                    Some((at, Arc::from(d.text.as_bytes())))
                })
                .collect();
            tree.set_open(self.edits, texts);
        }
        crate::usage::checkout_files(tree.checkout_files());
        Ok(tree)
    }

    /// The checkout's stamp, read again only when the store has moved since
    /// it was last read (DEC-333): reading it is most of a warm request.
    fn stamp(&mut self, root: &Path) -> anyhow::Result<Stamp> {
        let version = self.store.data_version()?;
        if let Some((at, stamp)) = self.stamps.get(root)
            && *at == version
        {
            return Ok(*stamp);
        }
        let stamp = Stamp(Tree::stamp(&self.store, &root.to_string_lossy())?);
        self.stamps.insert(root.to_path_buf(), (version, stamp));
        Ok(stamp)
    }

    /// Read a first index's early store while it is there, and the store once
    /// the index has removed it (DEC-332) — or has died, when nothing will
    /// remove it and the store holds what was saved since. A tree built from
    /// either keeps answering until its successor is built aside, as for any
    /// partial tree.
    fn follow_early(&mut self, root: &Path) {
        if let Some(early) = &self.early {
            let running = !early.writer.clone().now().interrupted;
            if running && early.path.exists() {
                return;
            }
            let early = self.early.take().expect("checked above");
            self.store = early.main;
            self.stamps.clear();
            if running {
                return;
            }
            if let Some(main) = self.store.path() {
                crate::store::early::sweep(main);
            }
            // An index that ended has cleared its mark; one that died has not.
            let cut_short = self
                .store
                .warming(&early.root.to_string_lossy())
                .ok()
                .flatten()
                .is_some_and(|warming| warming.interrupted);
            if cut_short {
                self.resume.push(early.root);
            }
            return;
        }
        let whole = self
            .checkouts
            .get(root)
            .is_some_and(|checkout| checkout.tree.is_some() && checkout.partial.is_none());
        let Some(main) = self.store.path().filter(|_| !whole) else {
            return;
        };
        let Ok(Some(warming)) = self.store.warming(&root.to_string_lossy()) else {
            return;
        };
        let path = crate::store::early::path(main, warming.pid);
        if warming.interrupted || !path.exists() {
            return;
        }
        let Ok(early) = Store::open_existing(&path) else {
            return;
        };
        let main = std::mem::replace(&mut self.store, early);
        self.early = Some(Early {
            path,
            main,
            root: root.to_path_buf(),
            writer: warming,
        });
        self.stamps.clear();
    }

    /// Put a tree built aside in place once it is done, waiting up to `wait`
    /// for it, or not at all.
    fn collect_tree(&mut self, root: &Path, wait: Option<std::time::Duration>) {
        let Some(checkout) = self.checkouts.get_mut(root) else {
            return;
        };
        let Some(next) = &checkout.next else {
            return;
        };
        // Disconnected is a build that panicked: as finished as one that
        // failed, or `next` would keep its stamp and nothing would rebuild.
        let built = match wait {
            Some(wait) => match next.done.recv_timeout(wait) {
                Ok(built) => Some(built),
                Err(mpsc::RecvTimeoutError::Timeout) => return,
                Err(mpsc::RecvTimeoutError::Disconnected) => None,
            },
            None => match next.done.try_recv() {
                Ok(built) => Some(built),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => None,
            },
        };
        let next = checkout.next.take().expect("checked above");
        // A build that failed leaves the tree that answers; the next question
        // tries again.
        if let Some((Ok((tree, partial)), apart)) = built {
            apart.hand_over();
            checkout.replace(tree, next.stamp, partial);
        }
    }

    /// Every tree built aside that is done, put in place: the serve loop's
    /// quiet moments.
    pub(crate) fn collect_trees(&mut self) {
        let roots: Vec<PathBuf> = self
            .checkouts
            .iter()
            .filter(|(_, checkout)| checkout.next.is_some())
            .map(|(root, _)| root.clone())
            .collect();
        for root in roots {
            self.collect_tree(&root, None);
        }
    }

    /// The tree and the store together, for a scan that reads the index as
    /// it goes while consulting the tree.
    pub(crate) fn tree_and_store(&mut self, root: &Path) -> anyhow::Result<(&Tree, &Store)> {
        self.tree(root)?;
        let tree = self.checkouts[root].tree.as_ref().expect("just built");
        Ok((tree, &self.store))
    }

    /// The tree beside one of its checkout's documents, borrowed together so
    /// a question about one file copies neither. `None` when the file
    /// cannot be read.
    pub(crate) fn tree_and_document(
        &mut self,
        root: &Path,
        path: &Path,
    ) -> anyhow::Result<Option<(&Tree, &mut Document)>> {
        self.tree(root)?;
        if self.document(path).is_none() {
            return Ok(None);
        }
        let tree = self.checkouts[root].tree.as_ref().expect("just built");
        Ok(self.open.get_mut(path).map(|document| (tree, document)))
    }

    /// A checkout's load path, as `require` searches it — built once and
    /// kept until the checkout's bundle moves. Outside a checkout it is empty,
    /// and only a path relative to the requiring file resolves.
    pub(crate) fn load_path(&mut self, root: Option<&Path>) -> &LoadPath {
        static NONE: LoadPath = LoadPath {
            dirs: Vec::new(),
            own: Vec::new(),
        };
        let Some(root) = root else {
            return &NONE;
        };
        let gems = self
            .store
            .gems_used(&root.to_string_lossy())
            .unwrap_or_default();
        let current = self
            .load_paths
            .get(root)
            .is_some_and(|(from, _)| *from == gems);
        if !current {
            let stdlib = self
                .store
                .tree_roots(&root.to_string_lossy())
                .ok()
                .and_then(|roots| roots.stdlib);
            let built = LoadPath::for_checkout(root, &gems, stdlib.as_deref());
            self.load_paths.insert(root.to_path_buf(), (gems, built));
        }
        &self.load_paths[root].1
    }

    /// A checkout's tree together with its listed members, for completion,
    /// and whether they are this tree's — while listing them takes longer
    /// than `ASIDE`, the last tree's, or `None` when there were none: at
    /// scale it is seconds, and the client asks again as the word grows
    /// (DEC-323).
    pub(crate) fn members(
        &mut self,
        root: &Path,
    ) -> anyhow::Result<(&Tree, Option<(&Members, bool)>)> {
        self.tree(root)?;
        if self.checkouts[root].members.is_none() {
            match self.store.path() {
                // Being listed already: waiting for it beats starting over.
                // With the last tree's listing to answer from, not at all.
                Some(_) => {
                    self.list_members(root)?;
                    let wait = match self.checkouts[root].stale {
                        Some(_) => std::time::Duration::ZERO,
                        None => ASIDE,
                    };
                    self.collect_members(Some((root, wait)));
                }
                // No second connection to list on: here, whatever it takes.
                None => {
                    let checkout = self.checkouts.get_mut(root).expect("tree() placed it");
                    let tree = checkout.tree.as_ref().expect("tree() built it");
                    let members = Members::of(tree);
                    checkout.listed(members);
                }
            }
        }
        let checkout = &self.checkouts[root];
        let tree = checkout.tree.as_ref().expect("tree() built it");
        Ok((tree, checkout.listing()))
    }

    /// Start listing a checkout's members on another thread, so the idle
    /// moment that prepares completion does not hold up the next request.
    ///
    /// Listing reads every method in the checkout — a third of a second on
    /// discourse — which on the serve loop's thread was time that any request
    /// arriving meanwhile waited. The worker assembles its own tree from its
    /// own connection to list from, and hands back only the listing: its tree
    /// is dropped there, off the thread that answers requests.
    pub(crate) fn list_members(&mut self, root: &Path) -> anyhow::Result<()> {
        self.tree(root)?;
        let checkout = &self.checkouts[root];
        let stamp = checkout.built_from.expect("tree() just stamped it");
        let listing = self
            .listing
            .as_ref()
            .is_some_and(|l| l.root == root && l.stamp == stamp);
        if checkout.members.is_some() || listing {
            return Ok(());
        }
        // An in-memory store has no second connection; it lists on demand.
        let Some(store) = self.store.reopen()? else {
            return Ok(());
        };
        let key = root.to_string_lossy().into_owned();
        let (send, done) = mpsc::channel();
        crate::stack::spawn(move || {
            let listed =
                crate::usage::apart(|| Tree::build(&store, &key).map(|tree| Members::of(&tree)));
            let _ = send.send(listed);
        });
        self.listing = Some(Listing {
            root: root.to_path_buf(),
            stamp,
            done,
        });
        Ok(())
    }

    /// Take a finished listing, if there is one — or wait for it, when it is
    /// the checkout asked about. A listing made from a tree that has since
    /// moved is dropped.
    pub(crate) fn collect_members(&mut self, waiting_for: Option<(&Path, std::time::Duration)>) {
        let Some(listing) = &self.listing else {
            return;
        };
        let waited = waiting_for.filter(|(root, _)| *root == listing.root.as_path());
        let result = if let Some((_, wait)) = waited {
            match listing.done.recv_timeout(wait) {
                Ok(result) => Some(result),
                Err(mpsc::RecvTimeoutError::Timeout) => return,
                Err(mpsc::RecvTimeoutError::Disconnected) => None,
            }
        } else {
            match listing.done.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => None,
            }
        };
        let listing = self.listing.take().expect("checked above");
        if let (Some((Ok(members), apart)), Some(checkout)) =
            (result, self.checkouts.get_mut(&listing.root))
            && checkout.built_from == Some(listing.stamp)
        {
            apart.hand_over();
            checkout.listed(members);
        }
    }

    /// The editor's copy of a file, replacing whatever was held for it. Used
    /// for both open and change: sync is FULL, so each carries the whole text.
    pub(crate) fn did_open(&mut self, path: PathBuf, text: String, version: i32) {
        let document = Document::new(&path, text, Origin::Editor { version });
        self.open.insert(path, document);
        self.edits += 1;
    }

    /// The files the editor has open.
    pub(crate) fn open_paths(&self) -> impl Iterator<Item = &Path> {
        self.open
            .iter()
            .filter(|(_, document)| document.version().is_some())
            .map(|(path, _)| path.as_path())
    }

    pub(crate) fn did_close(&mut self, path: &Path) {
        self.open.remove(path);
        self.edits += 1;
    }

    /// The editor's copy if it has one, else what is on disk. The editor's copy
    /// is the one the user is looking at.
    ///
    /// A disk read is kept only while the file is unchanged. It used to be kept
    /// forever, which served an agent the file as it was the first time it
    /// asked — after the agent itself had edited it.
    pub(crate) fn document(&mut self, path: &Path) -> Option<&mut Document> {
        let fresh = match self.open.get(path).map(|d| d.origin) {
            Some(Origin::Editor { .. }) => true,
            Some(Origin::Disk { modified, len }) => {
                disk_stamp(path).is_some_and(|now| now == (modified, len))
            }
            None => false,
        };
        if !fresh {
            let (modified, len) = disk_stamp(path)?;
            let text = String::from_utf8(crate::scan::read_source(path).ok()?).ok()?;
            let disk = self
                .open
                .values()
                .filter(|d| matches!(d.origin, Origin::Disk { .. }))
                .count();
            if disk >= DISK_CACHE
                && let Some(oldest) = self
                    .open
                    .iter()
                    .filter(|(_, d)| matches!(d.origin, Origin::Disk { .. }))
                    .min_by_key(|(_, d)| d.asked)
                    .map(|(path, _)| path.clone())
            {
                self.open.remove(&oldest);
            }
            self.open.insert(
                path.to_path_buf(),
                Document::new(path, text, Origin::Disk { modified, len }),
            );
        }
        self.asks += 1;
        let document = self.open.get_mut(path)?;
        document.asked = self.asks;
        Some(document)
    }

    /// The editor's text for a file, if the editor has it open — and only
    /// then. A question that reads many files from disk asks this first, so an
    /// unsaved edit is answered as the user sees it.
    pub(crate) fn editor_text(&self, path: &Path) -> Option<&str> {
        self.open
            .get(path)
            .filter(|d| matches!(d.origin, Origin::Editor { .. }))
            .map(|d| d.text.as_str())
    }

    /// The editor's copies, for a successor process to restore.
    pub(crate) fn editor_buffers(&self) -> Vec<super::reload::Buffer> {
        self.open
            .iter()
            .filter_map(|(path, d)| match d.origin {
                Origin::Editor { version } => Some(super::reload::Buffer {
                    path: path.clone(),
                    version,
                    text: d.text.clone(),
                }),
                Origin::Disk { .. } => None,
            })
            .collect()
    }

    /// Every file the editor has open under `root`, with its text.
    pub(crate) fn editor_documents_under(&self, root: &Path) -> Vec<(PathBuf, String)> {
        self.open
            .iter()
            .filter(|(path, d)| matches!(d.origin, Origin::Editor { .. }) && path.starts_with(root))
            .map(|(path, d)| (path.clone(), d.text.clone()))
            .collect()
    }
}

fn disk_stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replaced_tree_s_listing_serves_until_its_own_is_listed() {
        let store = Store::open_in_memory().unwrap();
        let tree = || Tree::build(&store, "/app").unwrap();
        let mut checkout = Checkout::default();
        checkout.replace(tree(), Stamp([0; 20]), None);
        assert!(checkout.listing().is_none(), "nothing listed yet");
        let members = Members::of(checkout.tree.as_ref().unwrap());
        checkout.listed(members);
        assert!(matches!(checkout.listing(), Some((_, true))));

        checkout.replace(tree(), Stamp([1; 20]), None);
        assert!(
            matches!(checkout.listing(), Some((_, false))),
            "the last tree's listing, said to be the last tree's"
        );
        let members = Members::of(checkout.tree.as_ref().unwrap());
        checkout.listed(members);
        assert!(matches!(checkout.listing(), Some((_, true))));
    }

    #[test]
    fn opening_an_unchanged_file_keeps_every_stamp() {
        let dir = std::env::temp_dir().join(format!("trekr-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let file = root.join("w.rb");
        let source = b"class Widget\nend\n";
        std::fs::write(&file, source).unwrap();
        let oid = crate::scan::hash_blob(source);
        let mut store = Store::open_in_memory().unwrap();
        store
            .write(
                &root.to_string_lossy(),
                &crate::scan::Files::from([("w.rb".to_string(), oid.clone())]),
                vec![(oid, crate::extract::extract(source))],
                0,
            )
            .unwrap();
        let mut session = Session::open(root.clone(), store);
        let mut indexer = crate::serve::fresh::Indexer::new(false, false);
        session.tree(&root).unwrap();

        indexer.refresh(&mut session, &file, ASIDE);
        assert!(session.stamps.contains_key(&root), "the bytes it had");

        std::fs::write(&file, "class Widget\n  def go; end\nend\n").unwrap();
        indexer.refresh(&mut session, &file, ASIDE);
        assert!(!session.stamps.contains_key(&root), "bytes it had not");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn past_the_disk_cache_the_read_asked_for_longest_ago_goes() {
        let dir = std::env::temp_dir().join(format!("trekr-disk-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let files: Vec<PathBuf> = (0..=DISK_CACHE)
            .map(|i| {
                let file = root.join(format!("f{i}.rb"));
                std::fs::write(&file, format!("class F{i}\nend\n")).unwrap();
                file
            })
            .collect();
        let mut session = Session::open(root.clone(), Store::open_in_memory().unwrap());
        for file in &files[..DISK_CACHE] {
            session.document(file).unwrap();
        }
        // The first file, asked again, is no longer the oldest.
        session.document(&files[0]).unwrap();
        session.document(&files[DISK_CACHE]).unwrap();
        assert_eq!(session.open.len(), DISK_CACHE);
        assert!(session.open.contains_key(&files[0]), "asked for lately");
        assert!(
            !session.open.contains_key(&files[1]),
            "asked for longest ago"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_build_aside_that_panicked_is_given_up_so_the_next_request_rebuilds() {
        let root = PathBuf::from("/app");
        let mut session = Session::open(root.clone(), Store::open_in_memory().unwrap());
        for wait in [None, Some(ASIDE)] {
            // A panicking build thread drops its sender without sending.
            let (send, done) = mpsc::channel();
            drop(send);
            let checkout = session.checkouts.entry(root.clone()).or_default();
            checkout.next = Some(Next {
                stamp: Stamp([0; 20]),
                done,
            });
            session.collect_tree(&root, wait);
            assert!(session.checkouts[&root].next.is_none(), "waiting {wait:?}");
        }
    }
}

/// What go-to-definition returns for a residue — a call trekr could not
/// resolve, whose ranked candidates it still has (DEC-443). An editor shows
/// a location the same whether it was resolved or guessed, so this is where
/// the guess is let through or held back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Unresolved {
    /// Every candidate, best first, as a peek list.
    Peek,
    /// The first candidate only.
    Best,
    /// The candidates, when the first's confidence is at least
    /// [`Unresolved::THRESHOLD`]; otherwise nothing.
    #[default]
    Confident,
    /// Nothing.
    None,
}

impl Unresolved {
    /// Between the two grades a residue's first candidate gets (DEC-442).
    pub(crate) const THRESHOLD: f64 = 0.5;

    /// The setting as the client spells it; `None` for anything else.
    pub(crate) fn parse(value: &serde_json::Value) -> Option<Unresolved> {
        match value.as_str()? {
            "peek" => Some(Unresolved::Peek),
            "best" => Some(Unresolved::Best),
            "confident" => Some(Unresolved::Confident),
            "none" => Some(Unresolved::None),
            _ => None,
        }
    }

    /// Why a residue's guesses were held back, as a miss logs it.
    pub(crate) fn withheld(self) -> &'static str {
        match self {
            Unresolved::None => "an unresolved call, and `unresolved` is `none`",
            _ => "an unresolved call whose first guess is below `confident`'s bar",
        }
    }

    /// How many of a residue's candidates to return, given its confidence.
    pub(crate) fn keep(self, confidence: f64) -> usize {
        match self {
            Unresolved::Peek => usize::MAX,
            Unresolved::Best => 1,
            Unresolved::Confident if confidence >= Self::THRESHOLD => usize::MAX,
            Unresolved::Confident | Unresolved::None => 0,
        }
    }
}
