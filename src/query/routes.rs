//! The controller actions a checkout's routes reach, which `--dead` cannot
//! otherwise see call a public action (DEC-344), and the helper each route is
//! named by, which no source defines: `post_path` (DEC-902).
//!
//! A reading of Rails' routing DSL in `config/routes.rb` and the files it
//! `draw`s, not a run of it: `get 'x', to: 'c#a'`, `'x' => 'c#a'`,
//! `controller:`/`action:`, a bare path `'c/a'`, `resources`/`resource` with
//! their default actions less `only:`/`except:`, `member`/`collection`,
//! `concern`/`concerns`, `with_options`, and the module `namespace` and
//! `scope module:` nest a controller in. A route it cannot read — a name built
//! at runtime, a `:controller` segment — is listed, so a row can say routes
//! were not all read rather than that none reaches it.

// Scans Ruby as text: a str slice must say why its offset is a char boundary (DEC-835).
#![deny(clippy::string_slice)]

use crate::core::Pos;
use crate::extract::line_index::LineIndex;
use crate::inflect::{plural, singular};
use crate::prism::Offsets as _;
use crate::tree::{MethodDef, Tree};
use ruby_prism::{Node, Visit};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Where a route is written: the file, relative to the checkout, and line.
pub(crate) type At = (String, u32);

#[derive(Default)]
pub(crate) struct Routes {
    /// Each route: its controller's path (`api/v1/widgets`), the engine
    /// whose routes it is (`Billing`), its action, where it is written.
    pub(crate) routes: Vec<Route>,
    /// Routes that could not be read, why, and the engine whose they are.
    pub(crate) unread: Vec<Unread>,
    /// Each named route, the first of a name in its route set the one.
    helpers: Vec<Helper>,
    /// The routes files read.
    pub(crate) files: usize,
    /// Each `concern` of the route set being read, by name: the file it is
    /// written in, and that file's source up to the block's end with every
    /// byte before the block blanked, so a re-read keeps its lines. A route
    /// set's, not a file's: the files it `draw`s use them too.
    concerns: HashMap<String, (String, Vec<u8>)>,
    /// Where each app whose routes were read is: one, or several in one
    /// repository.
    apps: Vec<String>,
    /// Each engine whose routes were drawn (`Billing`), with where it is.
    engines: Vec<(String, String)>,
    /// Each engine (`Billing`) with a name it is mounted under.
    mounts: Vec<(String, String)>,
    /// Each namespace an engine isolates (`Admin`), with the engine (`Shop`):
    /// only the namespace's code has the engine's routes' helpers, and it has
    /// no others.
    isolated: HashMap<String, String>,
    /// The concerns, drawn files and turns of a loop read so far.
    rereads: usize,
}

/// A route that could not be read.
pub(crate) struct Unread {
    pub(crate) at: At,
    pub(crate) why: &'static str,
    /// The engine whose routes it is.
    engine: Option<String>,
}

pub(crate) struct Route {
    /// The controller's path, and what else it may be, in order: the first
    /// that names a controller is the one (a singular resource's plural, and
    /// its name as written for an app's own inflection).
    pub(crate) controllers: Vec<String>,
    pub(crate) engine: Option<String>,
    pub(crate) action: String,
    pub(crate) at: At,
}

/// A named route: what `post_path` and `post_url` are generated from.
pub(crate) struct Helper {
    /// The route's name: `post`.
    name: String,
    /// As a [`Route`]'s; empty where it reaches no action this file names: a
    /// `redirect`, an engine's `mount`.
    controllers: Vec<String>,
    action: String,
    engine: Option<String>,
    /// The call that draws it: `resources`, `get`.
    pub(crate) via: String,
    /// The routes file, relative to the checkout, and where in it.
    pub(crate) path: String,
    pub(crate) pos: Pos,
    /// The branches it is drawn in.
    arms: Vec<Arm>,
    /// Named by `as:` (or `root`), which Rails refuses to draw twice; a name
    /// it makes up is taken by the first route drawn with it.
    given: bool,
}

/// A branch a route is drawn in: the file and offset of the `if`, `case` or
/// the like, which of its arms, and how many it has.
#[derive(Clone, PartialEq)]
struct Arm {
    path: String,
    at: usize,
    arm: usize,
    of: usize,
}

/// How many ways the branches one name's routes are drawn in may go that
/// [`replay`] tries, each one Rails' draw over again.
const MAX_CHOICES: usize = 4_096;

/// Of the routes drawn with one name in one route set, in the order drawn,
/// those a run that boots may make the helper: replayed for each way the
/// branches they are drawn in may go, or past [`MAX_CHOICES`] of those, one
/// no earlier route is drawn whenever it is, nor a later one that gives the
/// name.
fn may_name(drawn: &[&Helper]) -> Vec<usize> {
    let may = replay(drawn).unwrap_or_else(|| pairwise(drawn));
    // None, where Rails refuses whatever runs: the first, as written.
    if may.is_empty() { vec![0] } else { may }
}

/// The routes that make the helper in some way the branches may go that
/// boots: in each, the first route drawn takes the name, and a later one
/// drawn that gives it makes Rails raise (one that makes it up is skipped).
/// `None` past [`MAX_CHOICES`] ways.
fn replay(drawn: &[&Helper]) -> Option<Vec<usize>> {
    let mut points: Vec<(&str, usize, usize)> = Vec::new();
    for arm in drawn.iter().flat_map(|h| &h.arms) {
        if !points
            .iter()
            .any(|&(path, at, _)| path == arm.path && at == arm.at)
        {
            points.push((&arm.path, arm.at, arm.of));
        }
    }
    let ways = points.iter().try_fold(1usize, |ways, &(_, _, of)| {
        ways.checked_mul(of).filter(|&ways| ways <= MAX_CHOICES)
    })?;
    // Each route's arms as (branch, arm): drawn where every branch goes so.
    let needs: Vec<Vec<(usize, usize)>> = drawn
        .iter()
        .map(|h| {
            h.arms
                .iter()
                .filter_map(|arm| {
                    let point = points
                        .iter()
                        .position(|&(path, at, _)| path == arm.path && at == arm.at)?;
                    Some((point, arm.arm))
                })
                .collect()
        })
        .collect();
    let mut may = vec![false; drawn.len()];
    let mut going = vec![0usize; points.len()];
    for _ in 0..ways {
        let mut taken = None;
        let mut boots = true;
        for (i, h) in drawn.iter().enumerate() {
            if !needs[i].iter().all(|&(point, arm)| going[point] == arm) {
                continue;
            }
            match taken {
                None => taken = Some(i),
                Some(_) if h.given => {
                    boots = false;
                    break;
                }
                Some(_) => {}
            }
        }
        if let (true, Some(i)) = (boots, taken) {
            may[i] = true;
        }
        for (point, &(_, _, of)) in points.iter().enumerate() {
            going[point] += 1;
            if going[point] < of {
                break;
            }
            going[point] = 0;
        }
    }
    Some((0..drawn.len()).filter(|&i| may[i]).collect())
}

/// [`may_name`] in closed form, short of a name two branches take between
/// them: one no earlier route is drawn whenever it is, nor a later one that
/// gives the name. A route drawn in no branch is drawn whenever any is.
fn pairwise(drawn: &[&Helper]) -> Vec<usize> {
    let whenever = |of: &Helper, by: &Helper| of.arms.iter().all(|arm| by.arms.contains(arm));
    (0..drawn.len())
        .filter(|&i| {
            let (before, after) = (&drawn[..i], &drawn[i + 1..]);
            !before.iter().any(|b| whenever(b, drawn[i]))
                && !after.iter().any(|a| a.given && whenever(a, drawn[i]))
        })
        .collect()
}

/// How near a route set is to the code that asks it: the longer the home its
/// routes share with the calling file the nearer, then the app's before an
/// engine's.
type Near = (std::cmp::Reverse<Option<usize>>, bool);

/// How a checkout's file is read: its bytes, by its relative path.
type Source<'a> = &'a dyn Fn(&str) -> Option<Vec<u8>>;

const RESOURCES: [&str; 7] = [
    "index", "create", "new", "edit", "show", "update", "destroy",
];
/// One of Devise's routes (`devise_session` and its kin): what its helpers and
/// its controller are named for, each helper's prefix with its action, and the
/// actions no helper is named by.
type DeviseRoute = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static [&'static str],
);
const DEVISE: [DeviseRoute; 5] = [
    (
        "session",
        &[("new_", "new"), ("", "create"), ("destroy_", "destroy")],
        &[],
    ),
    (
        "password",
        &[("new_", "new"), ("edit_", "edit"), ("", "update")],
        &["create"],
    ),
    (
        "registration",
        &[
            ("cancel_", "cancel"),
            ("new_", "new"),
            ("edit_", "edit"),
            ("", "update"),
        ],
        &["create", "destroy"],
    ),
    (
        "confirmation",
        &[("new_", "new"), ("", "show")],
        &["create"],
    ),
    ("unlock", &[("new_", "new"), ("", "show")], &["create"]),
];
/// How many concerns, drawn files and turns of a loop one read goes through:
/// past any real app's, and short of what loops in loops or a concern that uses
/// itself come to.
const MAX_REREADS: usize = 2_000;
const RESOURCE: [&str; 6] = ["create", "new", "edit", "show", "update", "destroy"];

impl Routes {
    /// Every `config/routes.rb` in the checkout at `root` — the app's and
    /// each engine's — and what they draw.
    pub(crate) fn read(root: &Path) -> Routes {
        let files = crate::scan::listed(root, &["config/routes.rb", "*/config/routes.rb"]);
        Routes::of(&files, &|path| {
            crate::scan::read_source(root.join(path)).ok()
        })
    }

    /// Those of `files` that are a `config/routes.rb`, and what they draw;
    /// and the engines the others isolate.
    pub(crate) fn of(files: &[String], source: Source<'_>) -> Routes {
        let mut routes = Routes::default();
        for path in files {
            let is_routes = Path::new(path).ends_with("config/routes.rb");
            // A dummy app's routes are a test's (`spec/dummy`, `test/dummy`).
            if crate::core::paths::in_tests(path) {
                continue;
            }
            if !is_routes {
                routes
                    .isolated
                    .extend(source(path).map_or_else(Vec::new, |s| isolated(&s)));
                continue;
            }
            routes.concerns.clear();
            routes.read_file(source, path, &Scope::default(), 0);
        }
        routes.settle();
        routes
    }

    /// Keep, of the routes drawn with each name in each route set, those that
    /// may be the one that makes its helper ([`may_name`]).
    fn settle(&mut self) {
        let mut sets: HashMap<(&str, Option<&str>, &str), Vec<usize>> = HashMap::new();
        for (i, h) in self.helpers.iter().enumerate() {
            let set = (h.name.as_str(), h.engine.as_deref(), home(&h.path));
            sets.entry(set).or_default().push(i);
        }
        let mut kept = vec![false; self.helpers.len()];
        for drawn in sets.values() {
            let helpers: Vec<&Helper> = drawn.iter().map(|&i| &self.helpers[i]).collect();
            for at in may_name(&helpers) {
                kept[drawn[at]] = true;
            }
        }
        let mut kept = kept.into_iter();
        self.helpers.retain(|_| kept.next().unwrap_or(false));
    }

    /// The route `method` (`post_path`) is named by where a call in the file at
    /// `path` asks `set` for it: the one drawn nearest the file, an engine's own
    /// for its code. An engine's is not there for code outside it, nor is
    /// another app's. Then any other line that draws the name as near: an
    /// `if`'s other branch (`Rails.env.production?`), since Rails refuses a
    /// name drawn twice.
    pub(crate) fn drawn_for(&self, method: &str, set: Set<'_>, path: &str) -> Vec<&Helper> {
        let Some(name) = route_name(method) else {
            return Vec::new();
        };
        let asked = self.asked(set, path);
        let found = self
            .helpers
            .iter()
            .filter(|h| h.name == name)
            .filter_map(|h| Some((asked(h.engine.as_deref(), &h.path)?, h)))
            .collect::<Vec<_>>();
        let Some(best) = found.iter().map(|(key, _)| *key).min() else {
            return Vec::new();
        };
        let mut drawn: Vec<&Helper> = Vec::new();
        for (_, h) in found.into_iter().filter(|(key, _)| *key == best) {
            if !drawn.iter().any(|d| d.path == h.path && d.pos == h.pos) {
                drawn.push(h);
            }
        }
        drawn
    }

    /// The first route not read that may have made a helper in the set a
    /// call in the file at `path` asks for.
    pub(crate) fn unread_for(&self, set: Set<'_>, path: &str) -> Option<&Unread> {
        let asked = self.asked(set, path);
        self.unread
            .iter()
            .find(|unread| asked(unread.engine.as_deref(), &unread.at.0).is_some())
    }

    /// Why a route trekr read may not be all that reaches an action: no
    /// routes file was read, or the first route that was not, and where.
    pub(crate) fn unread_reason(&self) -> Option<String> {
        if self.files == 0 {
            return Some("no routes file read".to_string());
        }
        let Unread { at, why, .. } = self.unread.first()?;
        Some(format!("{why} at {}:{}", at.0, at.1))
    }

    /// Whether a route drawn in `engine`'s set, in the file at `drawn_in`, is
    /// in the set a call in the file at `path` asks for, and if so how near:
    /// the nearest first.
    fn asked<'s>(
        &'s self,
        set: Set<'s>,
        path: &'s str,
    ) -> impl Fn(Option<&str>, &str) -> Option<Near> + 's {
        let app = self
            .apps
            .iter()
            .filter(|app| path.starts_with(app.as_str()))
            .max_by_key(|app| app.len());
        let shared = move |drawn_in: &str| {
            let home = home(drawn_in);
            path.starts_with(home).then_some(home.len())
        };
        // Rails gives a controller the helpers of the first module around it
        // that isolates its namespace, else the app's (`RoutesHelpers.with`).
        // `main_app.` still asks for the app's.
        let isolates =
            |engine: Option<&str>| engine.is_some_and(|e| self.isolated.values().any(|i| i == e));
        let in_engine = self.engines.iter().any(|(engine, home)| {
            isolates(Some(engine)) && !home.is_empty() && path.starts_with(home.as_str())
        });
        let its_app = move |drawn_in: &str| {
            shared(drawn_in).is_some() || app.is_none_or(|app| drawn_in.starts_with(app.as_str()))
        };
        move |engine, drawn_in| {
            let offered = match set {
                Set::App => engine.is_none() && its_app(drawn_in),
                Set::Engine(asked) => engine == Some(asked),
                Set::Enclosing => engine.is_some() && shared(drawn_in).is_some(),
                Set::Here if engine.is_none() => !in_engine && its_app(drawn_in),
                Set::Here => isolates(engine) && shared(drawn_in).is_some(),
            };
            offered.then(|| (std::cmp::Reverse(shared(drawn_in)), engine.is_some()))
        }
    }

    /// The engine whose routes' helpers a controller or mailer `class` is
    /// given as Rails subclasses it: that of the first module around it that
    /// an engine isolates; `None` for the app's.
    pub(crate) fn isolating(&self, class: &str) -> Option<&str> {
        let mut around = class;
        while let Some((outer, _)) = around.rsplit_once("::") {
            if let Some(engine) = self.isolated.get(outer) {
                return Some(engine);
            }
            around = outer;
        }
        None
    }

    /// The engine whose proxy `name` is: `billing` in `billing.invoices_path`,
    /// by the name it is mounted under, or its own where no `mount` is read.
    pub(crate) fn engine_mounted_as(&self, name: &str) -> Option<&str> {
        if let Some((engine, _)) = self.mounts.iter().find(|(_, own)| own == name) {
            return Some(engine);
        }
        let mounted = |engine: &str| self.mounts.iter().any(|(own, _)| own == engine);
        self.helpers
            .iter()
            .filter_map(|h| h.engine.as_deref())
            .find(|engine| mounted_names(engine).iter().any(|own| own == name) && !mounted(engine))
    }

    /// Read one routes file in `scope`. `depth` bounds `draw`s that draw.
    fn read_file(&mut self, files: Source<'_>, path: &str, scope: &Scope, depth: usize) {
        let Some(source) = files(path) else {
            return;
        };
        self.files += 1;
        self.read_source(files, path, &source, scope, depth);
    }

    fn read_source(
        &mut self,
        files: Source<'_>,
        path: &str,
        source: &[u8],
        scope: &Scope,
        depth: usize,
    ) {
        let parsed = crate::prism::parse(source);
        let lines = LineIndex::new(source);
        let mut reader = Reader {
            routes: self,
            files,
            path,
            source,
            lines: &lines,
            scopes: vec![scope.clone()],
            modules: Vec::new(),
            depth,
        };
        reader.visit(&parsed.node());
    }

    /// Write the action of `controllers` (paths, the first that exists the
    /// one) in `scope`.
    fn push(&mut self, scope: &Scope, controllers: Vec<String>, action: &str, at: &At) {
        self.routes.push(Route {
            controllers,
            engine: scope.engine.clone(),
            action: action.replace('-', "_"),
            at: at.clone(),
        });
    }
}

impl Helper {
    /// The module Rails defines the helper on: its route set's `url_helpers`.
    pub(crate) fn defined_on(&self) -> String {
        match &self.engine {
            Some(engine) => format!("{engine}::Engine.routes.url_helpers"),
            None => "Rails.application.routes.url_helpers".to_string(),
        }
    }

    /// The action a request to it runs, where this checkout defines it.
    pub(crate) fn action(&self, tree: &Tree) -> Option<MethodDef> {
        let engine = self.engine.as_deref();
        Controllers::of(tree).action(tree, &self.controllers, engine, &self.action)
    }
}

/// The route set a helper is asked of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Set<'a> {
    /// The app's: `main_app.posts_path`.
    App,
    /// An engine's, by its module: `billing.invoices_path`.
    Engine(&'a str),
    /// That of the engine whose code asks, isolated or not:
    /// `Engine.routes.url_helpers` inside it.
    Enclosing,
    /// Whichever the code written there has.
    Here,
}

/// Where a routes file's app or engine is: what its path has before `config/`.
fn home(path: &str) -> &str {
    path.rsplit_once("config/routes")
        .map_or("", |(home, _)| home)
}

/// The engine a constant names: `Billing` for `Billing::Engine`, or the one
/// around it for a bare `Engine`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum EngineRef<'a> {
    Named(&'a str),
    Enclosing,
}

pub(crate) fn engine_ref(written: &str) -> Option<EngineRef<'_>> {
    match written.trim_start_matches("::") {
        "Engine" => Some(EngineRef::Enclosing),
        written => written.strip_suffix("::Engine").map(EngineRef::Named),
    }
}

/// The route `post_path` and `post_url` are named by.
pub(crate) fn route_name(method: &str) -> Option<&str> {
    method
        .strip_suffix("_path")
        .or_else(|| method.strip_suffix("_url"))
        .filter(|name| !name.is_empty())
}

/// The checkout's controllers, by name compared without case or underscores:
/// `api/v1/oauth` is `Api::V1::OAuthController` under an acronym inflection.
pub(crate) struct Controllers(HashMap<String, String>);

impl Controllers {
    pub(crate) fn of(tree: &Tree) -> Controllers {
        // In name order, so of two that compare alike the same one wins.
        let mut declared = tree.declared();
        declared.sort();
        Controllers(
            declared
                .into_iter()
                .filter(|(fqn, kind)| kind == "class" && fqn.ends_with("Controller"))
                .map(|(fqn, _)| (Self::key(&fqn), fqn))
                .collect(),
        )
    }

    fn key(name: &str) -> String {
        name.replace('_', "").to_lowercase()
    }

    /// The method a route's action runs: what its controller's lookup of the
    /// name finds, which may be a superclass's. The first of `paths` that
    /// names a controller is it, an engine's own ahead of the app's.
    pub(crate) fn action(
        &self,
        tree: &Tree,
        paths: &[String],
        engine: Option<&str>,
        action: &str,
    ) -> Option<MethodDef> {
        let class = paths.iter().find_map(|path| {
            let name = format!("{}controller", path.replace('/', "::"));
            let own = engine.map(|engine| format!("{engine}::{name}"));
            own.iter()
                .chain(std::iter::once(&name))
                .find_map(|name| self.0.get(&Self::key(name)))
        })?;
        tree.lookup(class, false, action)
    }
}

/// What a helper's name is built from: Rails' mapper's own scope, by its names
/// (`ActionDispatch::Routing::Mapper::Scope`).
#[derive(Clone, Default)]
struct Naming {
    /// `as:`, and each `namespace`'s and parent resource's name.
    prefix: Option<String>,
    /// What replaces it where a shallow resource drops its parents.
    shallow_prefix: Option<String>,
    shallow: bool,
    /// The shallow resources around, the current one included.
    shallow_depth: usize,
    level: Level,
    resource: Option<Resource>,
    /// A block around has a name built at runtime, so nothing in it is named.
    unread: bool,
}

/// The mapper's `scope_level`.
#[derive(Clone, Copy, Default, PartialEq)]
enum Level {
    #[default]
    Top,
    Resources,
    Resource,
    Nested,
    Collection,
    Member,
    New,
    Root,
}

#[derive(Clone)]
struct Resource {
    collection: String,
    member: String,
    singleton: bool,
}

/// `parent_child`, or whichever there is.
fn joined(parent: Option<&str>, child: Option<&str>) -> Option<String> {
    let parts: Vec<&str> = parent.into_iter().chain(child).collect();
    (!parts.is_empty()).then(|| parts.join("_"))
}

impl Naming {
    fn at(&self, level: Level) -> Naming {
        Naming {
            level,
            ..self.clone()
        }
    }

    /// A member's scope, which a shallow resource's parents are no part of.
    fn member(&self) -> Naming {
        let mut inner = self.at(Level::Member);
        let shallow = self.shallow && self.resource.as_ref().is_some_and(|r| !r.singleton);
        if shallow {
            inner.prefix.clone_from(&self.shallow_prefix);
        }
        inner
    }

    /// What is written in a resource's block and is not its own: another
    /// resource, a `namespace`, a bare verb.
    fn nested(&self) -> Naming {
        let mut inner = self.at(Level::Nested);
        let Some(resource) = &self.resource else {
            return inner;
        };
        if self.shallow && !resource.singleton && self.shallow_depth >= 1 {
            inner.prefix.clone_from(&self.shallow_prefix);
        }
        inner.prefix = joined(inner.prefix.as_deref(), Some(&resource.member));
        inner
    }

    /// Where a `resources` or `namespace` written here is.
    fn outside(&self) -> Naming {
        match self.level {
            Level::Resources | Level::Resource => self.nested(),
            _ => self.clone(),
        }
    }

    /// Where a bare verb written here is.
    fn verb(&self) -> Naming {
        match self.level {
            Level::Resources => self.nested(),
            Level::Resource => self.member(),
            _ => self.clone(),
        }
    }

    fn resource(&self, name: &str, plural_form: bool) -> Naming {
        let mut inner = self.at(match plural_form {
            true => Level::Resources,
            false => Level::Resource,
        });
        let member = match plural_form {
            true => singular(name),
            false => name.to_string(),
        };
        let collection = match plural_form && member == name {
            true => format!("{name}_index"),
            false => name.to_string(),
        };
        inner.shallow_depth += usize::from(self.shallow && plural_form);
        inner.resource = Some(Resource {
            collection,
            member,
            singleton: !plural_form,
        });
        inner
    }

    /// The name of a route written here: `as:` as written, and `action` the
    /// path or action it would otherwise be named for (`name_for_action`).
    fn name(&self, given: Option<&str>, action: Option<&str>) -> Option<String> {
        if self.unread || (self.resource.is_some() && given.is_none() && action.is_none()) {
            return None;
        }
        let own_level = matches!(self.level, Level::Collection | Level::Member | Level::New);
        // `edit` is named; the others go by the resource alone.
        let unnamed = |action: &&str| own_level && RESOURCES.contains(action) && *action != "edit";
        let own = given
            .or(action.filter(|action| !unnamed(action)))
            .map(|name| name.trim_matches('/').replace(['-', '/'], "_"));
        let own = own.as_deref();
        let prefix = self.prefix.as_deref();
        let (collection, member) = match &self.resource {
            Some(r) => (Some(r.collection.as_str()), Some(r.member.as_str())),
            None => (None, None),
        };
        let parts = match self.level {
            Level::Nested => [prefix, own, None, None],
            Level::Collection => [own, prefix, collection, None],
            Level::New => [own, Some("new"), prefix, member],
            Level::Member => [own, prefix, member, None],
            Level::Root => [prefix, collection, own, None],
            Level::Top | Level::Resources | Level::Resource => [prefix, member, own, None],
        };
        let parts: Vec<&str> = parts
            .into_iter()
            .flatten()
            .filter(|p| !p.is_empty())
            .collect();
        let name = parts.join("_");
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let callable = !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(word);
        (!name.is_empty() && callable).then_some(name)
    }
}

/// The namespaces a file's engines isolate, each with its engine: `Admin`
/// and `Shop` for `isolate_namespace Admin` in `Shop::Engine`. An engine the
/// class it is sent in does not name is taken for the namespace's own.
fn isolated(source: &[u8]) -> Vec<(String, String)> {
    struct Isolates<'s> {
        source: &'s [u8],
        around: Vec<String>,
        found: Vec<(String, String)>,
    }
    impl Isolates<'_> {
        fn text(&self, node: &Node<'_>) -> String {
            let at = node.location();
            let text = &self.source[at.start_offset()..at.end_offset()];
            String::from_utf8_lossy(text)
                .trim_start_matches("::")
                .to_string()
        }
    }
    impl<'pr> Visit<'pr> for Isolates<'_> {
        fn visit_module_node(&mut self, node: &ruby_prism::ModuleNode<'pr>) {
            self.around.push(self.text(&node.constant_path()));
            ruby_prism::visit_module_node(self, node);
            self.around.pop();
        }
        fn visit_class_node(&mut self, node: &ruby_prism::ClassNode<'pr>) {
            self.around.push(self.text(&node.constant_path()));
            ruby_prism::visit_class_node(self, node);
            self.around.pop();
        }
        fn visit_call_node(&mut self, call: &ruby_prism::CallNode<'pr>) {
            let argument = call.arguments().and_then(|a| a.arguments().iter().next());
            if call.name().as_slice() == b"isolate_namespace"
                && call.receiver().is_none()
                && let Some(argument) = argument
            {
                let namespace = self.text(&argument);
                let class = self.around.join("::");
                let engine = match engine_ref(&class) {
                    Some(EngineRef::Named(engine)) => engine.to_string(),
                    _ => namespace.clone(),
                };
                self.found.push((namespace, engine));
            }
            ruby_prism::visit_call_node(self, call);
        }
    }
    if !source
        .windows(b"isolate_namespace".len())
        .any(|w| w == b"isolate_namespace")
    {
        return Vec::new();
    }
    let parsed = crate::prism::parse(source);
    let mut visit = Isolates {
        source,
        around: Vec::new(),
        found: Vec::new(),
    };
    visit.visit(&parsed.node());
    visit.found
}

/// The names the engine `Billing` may be mounted under: `billing` where it
/// isolates its namespace, and `billing_engine`.
fn mounted_names(engine: &str) -> Vec<String> {
    let name = mounted_name(engine);
    name.into_iter()
        .flat_map(|name| [format!("{name}_engine"), name])
        .collect()
}

/// The name a `mount` takes from a constant: `Billing::Engine` is `billing`,
/// `Sidekiq::Web` is `sidekiq_web`.
fn mounted_name(constant: &str) -> Option<String> {
    let constant = match engine_ref(constant) {
        Some(EngineRef::Named(engine)) => engine,
        _ => constant.trim_start_matches("::"),
    };
    let is_constant = constant.starts_with(|c: char| c.is_ascii_uppercase())
        && constant
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':');
    let words = constant.split("::").map(crate::scan::near::underscore);
    is_constant.then(|| words.collect::<Vec<_>>().join("_"))
}

/// What the blocks around a route say about it.
#[derive(Clone, Default)]
struct Scope {
    /// Module path a controller is nested in: `namespace :api`.
    module: Vec<String>,
    /// The controller a bare action goes to: `controller :x`, `scope
    /// controller:`, or the resource whose block this is — as candidates,
    /// the first that exists the one. As written: `module` is put to it where
    /// a route is, as a `namespace` in a resource's block moves its own.
    controller: Option<Vec<String>>,
    /// The action a route that names none runs: `scope action:`.
    action: Option<String>,
    /// A module built at runtime is around: no controller can be named.
    unread_module: bool,
    /// The engine whose `routes.draw` this is (`Billing::Engine`).
    engine: Option<String>,
    /// The options a `with_options` block hands every route in it, which
    /// its nested blocks share: their `self` is still its option merger.
    options: HashMap<String, Value>,
    naming: Naming,
    /// What a block's parameter is in this turn of a literal list's `each`.
    bound: HashMap<String, String>,
    /// The branches around, through the `draw`s and `concerns` that lead here.
    arms: Vec<Arm>,
}

/// An option's value, read once so a scope can carry it.
#[derive(Clone)]
enum Value {
    String(String),
    Symbol(String),
    List(Vec<String>),
    /// `true`, `false`, or `nil`, which is off too.
    Flag(bool),
    /// Built at runtime, or no name: a lambda, a `redirect(…)`.
    Unread,
}

impl Scope {
    /// A name or path as this scope has it: literal, or built from literals
    /// and the parameter of a loop over them.
    fn text(&self, node: &Node<'_>) -> Option<String> {
        if let Some(read) = node.as_local_variable_read_node() {
            let name = String::from_utf8_lossy(read.name().as_slice()).into_owned();
            return self.bound.get(&name).cloned();
        }
        let parts = match (
            node.as_interpolated_string_node(),
            node.as_interpolated_symbol_node(),
        ) {
            (Some(string), _) => string.parts(),
            (_, Some(symbol)) => symbol.parts(),
            _ => return literal(node),
        };
        parts
            .iter()
            .map(|part| match part.as_embedded_statements_node() {
                Some(code) => {
                    let code = code.statements()?;
                    let mut code = code.body().iter();
                    let only = code.next().filter(|_| code.next().is_none())?;
                    self.text(&only)
                }
                None => literal(&part),
            })
            .collect()
    }

    /// The controller of a route that names none.
    fn around(&self) -> Option<Vec<String>> {
        let own = self.controller.as_ref()?.iter();
        Some(own.map(|own| controller_in(&self.module, own)).collect())
    }

    /// An option's value, as this scope has it.
    fn value(&self, node: &Node<'_>) -> Value {
        match Value::of(node) {
            Value::Unread => self.text(node).map_or(Value::Unread, Value::String),
            value => value,
        }
    }

    /// Enter a `scope` or `namespace`, whose own name is `own`: each gives
    /// its `as:` to what a shallow resource keeps too, but not one written
    /// for a resource's nested routes.
    fn enter(&mut self, options: &HashMap<String, Value>, own: Option<String>) {
        let name = match options.get("as") {
            Some(given) => given.name(),
            None => own.clone().map(Some),
        };
        let keeps = own.is_some() || self.naming.level != Level::Nested;
        let shallow = match options.get("shallow_prefix") {
            Some(given) => given.name(),
            None => name.clone().filter(|_| keeps),
        };
        let naming = &mut self.naming;
        naming.unread |= options
            .get("as")
            .is_some_and(|given| given.name().is_none());
        naming.prefix = merged(naming.prefix.take(), name);
        naming.shallow_prefix = merged(naming.shallow_prefix.take(), shallow);
    }
}

/// Rails' `merge_as_scope`: `child` is absent, `nil` or a name, and a `nil`
/// still takes its underscore.
fn merged(parent: Option<String>, child: Option<Option<String>>) -> Option<String> {
    match (parent, child) {
        (parent, None) => parent,
        (None, Some(child)) => child,
        (Some(parent), Some(child)) => Some(format!("{parent}_{}", child.unwrap_or_default())),
    }
}

impl Value {
    /// What an `as:` gives: a name, or none for `nil`. `None` when unread.
    fn name(&self) -> Option<Option<String>> {
        match self {
            Value::Flag(false) => Some(None),
            value => value.literal().map(Some),
        }
    }

    fn of(node: &Node<'_>) -> Value {
        let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).ok();
        if let Some(string) = node.as_string_node() {
            return text(string.unescaped()).map_or(Value::Unread, Value::String);
        }
        if let Some(symbol) = node.as_symbol_node() {
            return text(symbol.unescaped()).map_or(Value::Unread, Value::Symbol);
        }
        if node.as_true_node().is_some() {
            return Value::Flag(true);
        }
        if node.as_false_node().is_some() || node.as_nil_node().is_some() {
            return Value::Flag(false);
        }
        let list = node.as_array_node().and_then(|list| {
            list.elements()
                .iter()
                .map(|e| literal(&e))
                .collect::<Option<Vec<_>>>()
        });
        list.map_or(Value::Unread, Value::List)
    }

    /// A literal name: a symbol's or a string's text.
    fn literal(&self) -> Option<String> {
        match self {
            Value::String(name) | Value::Symbol(name) => Some(name.clone()),
            _ => None,
        }
    }

    /// Literal names, one or a list; `None` when not literal.
    fn literals(&self) -> Option<Vec<String>> {
        match self {
            Value::String(name) | Value::Symbol(name) => Some(vec![name.clone()]),
            Value::List(names) => Some(names.clone()),
            Value::Flag(_) | Value::Unread => None,
        }
    }
}

struct Reader<'r, 'a> {
    routes: &'r mut Routes,
    files: Source<'a>,
    path: &'a str,
    source: &'a [u8],
    lines: &'a LineIndex,
    scopes: Vec<Scope>,
    /// The `module`s around, outermost first: `module Billing` is where
    /// `Engine.routes` is `Billing`'s.
    modules: Vec<String>,
    depth: usize,
}

/// A path with no parameter in it, which names its route and its action.
fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/'))
}

/// The controllers a `devise_for` names in place of its module's, by theirs.
fn devise_controllers(call: &ruby_prism::CallNode<'_>) -> HashMap<String, String> {
    let options = call.arguments().and_then(|args| {
        let args = args.arguments();
        args.iter().find_map(|arg| arg.as_keyword_hash_node())
    });
    let named = options.and_then(|options| {
        options
            .elements()
            .iter()
            .filter_map(|element| element.as_assoc_node())
            .find(|assoc| literal(&assoc.key()).as_deref() == Some("controllers"))
            .and_then(|assoc| assoc.value().as_hash_node())
    });
    named
        .into_iter()
        .flat_map(|hash| hash.elements().iter().collect::<Vec<_>>())
        .filter_map(|element| {
            let assoc = element.as_assoc_node()?;
            Some((literal(&assoc.key())?, literal(&assoc.value())?))
        })
        .collect()
}

/// The path a hash rocket maps: `'x'` in `get 'x' => 'c#a'`.
fn rocket_path(call: &ruby_prism::CallNode<'_>, scope: &Scope) -> Option<String> {
    let args = call.arguments()?.arguments();
    let hash = args.iter().find_map(|arg| arg.as_keyword_hash_node())?;
    hash.elements()
        .iter()
        .filter_map(|element| element.as_assoc_node())
        .find(|assoc| assoc.key().as_symbol_node().is_none())
        .and_then(|assoc| scope.text(&assoc.key()))
}

/// `%w[a b].each do |name|`: the parameter, and what it is in each turn.
fn literal_loop(call: &ruby_prism::CallNode<'_>, name: &str) -> Option<(String, Vec<String>)> {
    if !matches!(name, "each" | "each_with_index") {
        return None;
    }
    let list = call.receiver()?.as_array_node()?;
    let values = list
        .elements()
        .iter()
        .map(|e| literal(&e))
        .collect::<Option<_>>()?;
    let parameters = call.block()?.as_block_node()?.parameters()?;
    let parameters = parameters.as_block_parameters_node()?.parameters()?;
    let first = parameters.requireds().iter().next()?;
    let first = first.as_required_parameter_node()?;
    let first = String::from_utf8(first.name().as_slice().to_vec()).ok()?;
    Some((first, values))
}

/// A literal name: a symbol's or a string's text.
fn literal(node: &Node<'_>) -> Option<String> {
    if let Some(symbol) = node.as_symbol_node() {
        return String::from_utf8(symbol.unescaped().to_vec()).ok();
    }
    node.as_string_node()
        .and_then(|s| String::from_utf8(s.unescaped().to_vec()).ok())
}

/// Literal names, one or a list; `None` when any is not literal.
fn literals(node: &Node<'_>) -> Option<Vec<String>> {
    match node.as_array_node() {
        Some(list) => list.elements().iter().map(|e| literal(&e)).collect(),
        None => literal(node).map(|name| vec![name]),
    }
}

/// A controller written in `module`.
fn controller_in(module: &[String], written: &str) -> String {
    if let Some(top) = written.strip_prefix('/') {
        return top.to_string();
    }
    let mut path = module.join("/");
    if !path.is_empty() {
        path.push('/');
    }
    path.push_str(written);
    path
}

impl<'pr> Reader<'_, '_> {
    fn scope(&self) -> &Scope {
        self.scopes
            .last()
            .expect("a file's own scope is never popped")
    }

    fn at(&self, node: &Node<'_>) -> At {
        let line = self.lines.pos(node.location().start_offset()).line;
        (self.path.to_string(), line)
    }

    fn unread(&mut self, node: &Node<'_>, why: &'static str) {
        let at = self.at(node);
        let engine = self.scope().engine.clone();
        self.routes.unread.push(Unread { at, why, engine });
    }

    /// One more concern, drawn file or turn of a loop to read, unless there have
    /// been too many, which is said once.
    fn reread(&mut self, node: &Node<'_>) -> bool {
        self.routes.rereads += 1;
        if self.routes.rereads == MAX_REREADS + 1 {
            self.unread(node, "more routes than trekr reads");
        }
        self.depth <= 8 && self.routes.rereads <= MAX_REREADS
    }

    /// A controller written in this scope: `users` in `namespace :admin` is
    /// `admin/users`; a leading `/` is from the top.
    fn controller(&self, written: &str) -> Vec<String> {
        vec![controller_in(&self.scope().module, written)]
    }

    /// The options a call is handed, by key: `to:`, `only:`, and a hash
    /// rocket's path key (`'x' => 'c#a'`) as `=>`; over those of the
    /// `with_options` it is in.
    fn options(&self, call: &ruby_prism::CallNode<'pr>) -> HashMap<String, Value> {
        let mut options = HashMap::new();
        let args = call
            .arguments()
            .map(|a| a.arguments().iter().collect::<Vec<_>>());
        for arg in args.unwrap_or_default() {
            let Some(hash) = arg.as_keyword_hash_node() else {
                continue;
            };
            for element in hash.elements().iter() {
                let Some(assoc) = element.as_assoc_node() else {
                    continue;
                };
                let key = assoc.key();
                // Any other key is a path: `"#{root}/x" => "c#a"`.
                let name = match key.as_symbol_node() {
                    Some(symbol) => String::from_utf8_lossy(symbol.unescaped()).into_owned(),
                    None => "=>".to_string(),
                };
                options
                    .entry(name)
                    .or_insert_with(|| self.scope().value(&assoc.value()));
            }
        }
        let mut merged = self.scope().options.clone();
        merged.extend(options);
        merged
    }

    fn positional(call: &ruby_prism::CallNode<'pr>) -> Vec<Node<'pr>> {
        call.arguments()
            .map(|a| {
                a.arguments()
                    .iter()
                    .filter(|arg| arg.as_keyword_hash_node().is_none())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Visit a call's block in `scope`.
    fn within(&mut self, call: &ruby_prism::CallNode<'pr>, scope: Scope) {
        let Some(block) = call.block().and_then(|b| b.as_block_node()) else {
            return;
        };
        self.scopes.push(scope);
        if let Some(body) = block.body() {
            self.visit(&body);
        }
        self.scopes.pop();
    }

    /// Name a route drawn here, by a name `given` or made up: a request to it
    /// runs `reached`.
    fn helper(
        &mut self,
        call: &ruby_prism::CallNode<'pr>,
        name: Option<String>,
        given: bool,
        reached: Option<(Vec<String>, String)>,
    ) {
        let engine = self.scope().engine.clone();
        let Some(name) = name else {
            return;
        };
        let reached = reached.filter(|_| !self.scope().unread_module);
        let (controllers, action) = reached.unwrap_or_default();
        self.routes.helpers.push(Helper {
            name,
            controllers,
            action,
            engine,
            via: String::from_utf8_lossy(call.name().as_slice()).into_owned(),
            path: self.path.to_string(),
            pos: self.lines.pos(call.location().start_offset()),
            arms: self.scope().arms.clone(),
            given,
        });
    }

    /// `get 'path', to: 'c#a'` and its kin, one route for each path.
    fn verb(&mut self, call: &ruby_prism::CallNode<'pr>, node: &Node<'pr>) {
        let options = self.options(call);
        let root = call.name().as_slice() == b"root";
        let mut paths: Vec<Option<Node<'pr>>> =
            Self::positional(call).into_iter().map(Some).collect();
        if paths.is_empty() || root {
            paths.truncate(1);
            paths.resize_with(1, || None);
        }
        let on = options.get("on").and_then(Value::literal);
        let naming = &self.scope().naming;
        let naming = match (on.as_deref(), naming.level) {
            (Some("member"), _) => naming.member(),
            (Some("collection"), _) => naming.at(Level::Collection),
            (Some("new"), _) => naming.at(Level::New),
            (_, Level::Resources) if root => naming.at(Level::Root),
            _ => naming.verb(),
        };
        let rocket = rocket_path(call, self.scope());
        for path in paths {
            let reached = self.reach(node, &options, path.as_ref(), root);
            if let Some((controllers, action)) = &reached {
                let scope = self.scope().clone();
                let at = self.at(node);
                self.routes.push(&scope, controllers.clone(), action, &at);
            }
            let written = match &path {
                Some(path) => self.scope().text(path),
                None => rocket.clone(),
            };
            let name = match (options.get("as"), written) {
                (Some(given), _) => given
                    .literal()
                    .and_then(|given| naming.name(Some(&given), None)),
                (None, _) if root => naming.name(Some("root"), None),
                // A path with a parameter in it does not name its route.
                (None, Some(path)) => {
                    naming.name(None, Some(path.as_str()).filter(|path| plain_path(path)))
                }
                (None, None) => None,
            };
            let given = root || options.contains_key("as");
            self.helper(call, name, given, reached);
        }
    }

    /// The action a verb's route runs: its controller, as candidates, and its
    /// name. `None` where it runs none, or none this can read.
    fn reach(
        &mut self,
        node: &Node<'pr>,
        options: &HashMap<String, Value>,
        first: Option<&Node<'pr>>,
        root: bool,
    ) -> Option<(Vec<String>, String)> {
        // A symbol names the action only as a hash's path key (`get "x" =>
        // :new`): Rails refuses `to: :new`.
        if let Some(Value::Symbol(_)) = options.get("to") {
            return None;
        }
        // `root 'home#index'` writes its target where a verb writes its path.
        let to = options
            .get("to")
            .or(options.get("=>"))
            .cloned()
            .or(first.filter(|_| root).map(|to| self.scope().value(to)));
        if let Some(to) = to {
            let to = match to {
                Value::String(to) => to,
                // `get "signin" => :new` in a `controller :sessions` block.
                Value::Symbol(action) => return Some((self.default_controller(options)?, action)),
                // A Rack app, a `redirect`, a lambda: no action.
                _ => return None,
            };
            let Some((controller, action)) = to.split_once('#') else {
                // `to: 'search', controller: 'posts'`.
                return Some((self.default_controller(options)?, to));
            };
            let controller = match controller {
                "" => self.scope().around(),
                written => Some(self.controller(written)),
            };
            return Some((controller?, action.to_string()));
        }
        let controller = self
            .default_controller(options)
            // A `namespace`'s bare verb runs its module's controller.
            .or_else(|| {
                let module = &self.scope().module;
                (!module.is_empty()).then(|| vec![module.join("/")])
            });
        if let Some(action) = options.get("action") {
            let Some(action) = action.literal() else {
                self.unread(node, "an action built at runtime");
                return None;
            };
            return Some((controller?, action));
        }
        let first = first?;
        let Some(path) = self.scope().text(first) else {
            self.unread(node, "a path built at runtime");
            return None;
        };
        if path.contains(":controller") || path.contains(":action") {
            self.unread(node, "a route whose controller or action is a path segment");
            return None;
        }
        let path = path.trim_matches('/');
        if !plain_path(path) {
            return None;
        }
        match path.rsplit_once('/') {
            // `get 'photos/search'` is `photos#search`, whatever it is in.
            Some((controller, action)) if first.as_symbol_node().is_none() => {
                let controller = self.controller(&controller.replace('-', "_"));
                Some((controller, action.replace('-', "_")))
            }
            Some((_, action)) => Some((controller?, action.replace('-', "_"))),
            // A bare path is its controller's action.
            None => Some((
                controller?,
                self.scope()
                    .action
                    .clone()
                    .unwrap_or_else(|| path.replace('-', "_")),
            )),
        }
    }

    /// The controller of a route whose target names none: its `controller:`,
    /// or that of the block it is in.
    fn default_controller(&self, options: &HashMap<String, Value>) -> Option<Vec<String>> {
        let given = options.get("controller").and_then(Value::literal);
        given
            .map(|given| self.controller(&given))
            .or_else(|| self.scope().around())
    }

    /// `resources :widgets` and `resource :profile`.
    fn resources(&mut self, call: &ruby_prism::CallNode<'pr>, node: &Node<'pr>, plural_form: bool) {
        let at = self.at(node);
        let options = self.options(call);
        let mut names: Vec<String> = Vec::new();
        for arg in Self::positional(call) {
            match self.scope().text(&arg) {
                Some(name) => names.push(name),
                // `resources :posts, options`: a concern's parameter, which
                // its body read alone has as a call.
                None if !names.is_empty()
                    && (arg.as_local_variable_read_node().is_some()
                        || arg.as_call_node().is_some_and(|c| c.is_variable_call())) => {}
                None => {
                    self.unread(node, "a resource named at runtime");
                    return;
                }
            }
        }
        let defaults: &[&str] = if plural_form { &RESOURCES } else { &RESOURCE };
        let mut actions: Vec<&str> = defaults.to_vec();
        if let Some(only) = options.get("only") {
            let Some(only) = only.literals() else {
                self.unread(node, "`only:` built at runtime");
                return;
            };
            actions.retain(|a| only.iter().any(|o| o == a));
        }
        if let Some(except) = options.get("except") {
            let Some(except) = except.literals() else {
                self.unread(node, "`except:` built at runtime");
                return;
            };
            actions.retain(|a| !except.iter().any(|e| e == a));
        }
        let concerns = options
            .get("concerns")
            .and_then(Value::literals)
            .unwrap_or_default();
        for name in names {
            let given = options.get("as");
            let called = given
                .and_then(Value::literal)
                .unwrap_or_else(|| name.clone());
            // An app's own inflection may make the name its own plural.
            let written = match options.get("controller").and_then(Value::literal) {
                Some(controller) => vec![controller],
                None if plural_form => vec![name],
                None if plural(&name) == name => vec![name],
                None => vec![plural(&name), name],
            };
            let mut scope = self.scope().clone();
            if let Some(Value::Flag(shallow)) = options.get("shallow") {
                scope.naming.shallow = *shallow;
            }
            scope.naming = scope.naming.outside();
            if let Some(prefix) = options.get("shallow_prefix") {
                let kept = scope.naming.shallow_prefix.take();
                scope.naming.shallow_prefix = merged(kept, prefix.name());
            }
            scope.naming = scope.naming.resource(&called, plural_form);
            scope.naming.unread |= given.is_some_and(|given| given.name().is_none());
            if let Some(module) = options.get("module").and_then(Value::literal) {
                scope.module.push(module);
            }
            let controller: Vec<String> = written
                .iter()
                .map(|written| controller_in(&scope.module, written))
                .collect();
            for action in &actions {
                self.routes.push(&scope, controller.clone(), action, &at);
            }
            let inner = Scope {
                controller: Some(written),
                ..scope
            };
            for concern in &concerns {
                self.concern(&call.as_node(), concern, inner.clone());
            }
            let naming = inner.naming.clone();
            self.within(call, inner);
            // After the block's own, as Rails draws them; a GET's action is
            // the one its name goes to, where it has one.
            for action in [
                "index", "new", "edit", "show", "update", "destroy", "create",
            ] {
                if !actions.contains(&action) {
                    continue;
                }
                let naming = match action {
                    "index" | "create" => naming.at(Level::Collection),
                    "new" => naming.at(Level::New),
                    _ => naming.member(),
                };
                let reached = Some((controller.clone(), action.to_string()));
                self.helper(call, naming.name(None, Some(action)), false, reached);
            }
        }
    }

    /// `devise_for :users`: the routes of Devise's own controllers, those of
    /// `module:`, or those `controllers:` names, which no module is put to.
    fn devise(&mut self, call: &ruby_prism::CallNode<'pr>) {
        let options = self.options(call);
        let own = devise_controllers(call);
        let around = self.scope().module.join("/");
        let module = match options.get("module").and_then(Value::literal) {
            Some(given) => given,
            None if around.is_empty() => "devise".to_string(),
            None => around,
        };
        // `sessions` or `session`, one or a list; all where none can be read.
        let listed = |key: &str, route: &str| {
            let given = options.get(key)?.literals()?;
            let named = |name: &String| name == "all" || singular(name) == route;
            Some(given.iter().any(named))
        };
        let at = self.at(&call.as_node());
        for name in Self::positional(call).iter().filter_map(literal) {
            let given = options.get("as").and_then(Value::literal);
            let prefix = given.or_else(|| self.scope().naming.prefix.clone());
            let scoped = options
                .get("singular")
                .and_then(Value::literal)
                .or_else(|| joined(prefix.as_deref(), Some(&singular(&name))));
            let Some(scoped) = scoped.filter(|_| !self.scope().naming.unread) else {
                continue;
            };
            for (route, helpers, others) in DEVISE {
                let drawn = listed("only", route)
                    .unwrap_or_else(|| !listed("skip", route).unwrap_or_default());
                if !drawn {
                    continue;
                }
                let controller = format!("{route}s");
                let controller = match own.get(&controller) {
                    Some(own) => own.clone(),
                    None => format!("{module}/{controller}"),
                };
                let scope = self.scope().clone();
                let actions = helpers.iter().map(|(_, action)| action).chain(others);
                for action in actions {
                    self.routes
                        .push(&scope, vec![controller.clone()], action, &at);
                }
                for (before, action) in helpers {
                    let name = format!("{before}{scoped}_{route}");
                    let reached = (vec![controller.clone()], action.to_string());
                    self.helper(call, Some(name), false, Some(reached));
                }
            }
        }
    }

    /// `mount Billing::Engine => '/billing'`: named by `as:` or its constant.
    fn mount(&mut self, call: &ruby_prism::CallNode<'pr>) {
        let options = self.options(call);
        let given = options.get("as");
        let rocket = call
            .arguments()
            .and_then(|a| a.arguments().iter().next())
            .and_then(|arg| match arg.as_keyword_hash_node() {
                Some(hash) => {
                    let first = hash.elements().iter().next()?;
                    Some(first.as_assoc_node()?.key())
                }
                None => Some(arg),
            });
        let written = rocket.and_then(|node| {
            let at = node.location();
            let written = self.source.get(at.start_offset()..at.end_offset())?;
            String::from_utf8(written.to_vec()).ok()
        });
        let engine = written.as_deref().and_then(|w| self.engine(w));
        let names = match (given, &engine, &written) {
            (Some(given), ..) => given.literal().into_iter().collect(),
            (None, Some(engine), _) => mounted_names(engine),
            (None, None, Some(written)) => mounted_name(written).into_iter().collect(),
            (None, None, None) => Vec::new(),
        };
        let naming = self.scope().naming.verb();
        for name in names {
            let name = naming.name(Some(&name), None);
            if let (Some(engine), Some(name)) = (&engine, &name) {
                self.routes.mounts.push((engine.clone(), name.clone()));
            }
            self.helper(call, name, false, None);
        }
    }

    /// The engine `written` names, by its module: `Billing` for
    /// `Billing::Engine`, or for an `Engine` inside `module Billing`.
    fn engine(&self, written: &str) -> Option<String> {
        let engine = match engine_ref(written)? {
            EngineRef::Enclosing => self.modules.join("::"),
            EngineRef::Named(engine) => engine.to_string(),
        };
        (!engine.is_empty()).then_some(engine)
    }

    /// A `concern`'s block, read again in `scope`, where it is written.
    fn concern(&mut self, node: &Node<'pr>, name: &str, scope: Scope) {
        let Some((path, source)) = self.routes.concerns.get(name).cloned() else {
            return;
        };
        if !self.reread(node) {
            return;
        }
        let parsed = crate::prism::parse(&source);
        let lines = LineIndex::new(&source);
        let mut reader = Reader {
            routes: self.routes,
            files: self.files,
            path: &path,
            source: &source,
            lines: &lines,
            scopes: vec![scope],
            modules: self.modules.clone(),
            depth: self.depth + 1,
        };
        reader.visit(&parsed.node());
    }

    /// Visit each arm of a branch at `node`, the routes in it drawn in that arm.
    fn branches(&mut self, node: &Node<'pr>, arms: &[Option<Node<'pr>>]) {
        let at = node.location().start_offset();
        for (arm, body) in arms.iter().enumerate() {
            let Some(body) = body else { continue };
            let mut scope = self.scope().clone();
            scope.arms.push(Arm {
                path: self.path.to_string(),
                at,
                arm,
                of: arms.len(),
            });
            self.scopes.push(scope);
            self.visit(body);
            self.scopes.pop();
        }
    }

    /// `draw :admin` reads `config/routes/admin.rb` in this scope.
    fn draw(&mut self, call: &ruby_prism::CallNode<'pr>, node: &Node<'pr>) {
        let Some(name) = Self::positional(call)
            .first()
            .and_then(|name| self.scope().text(name))
        else {
            self.unread(node, "a `draw` named at runtime");
            return;
        };
        if !self.reread(node) {
            return;
        }
        // Rails' `config/routes/`, beside the app's or engine's routes.rb.
        let config = Path::new(self.path)
            .ancestors()
            .find(|dir| dir.file_name().is_some_and(|n| n == "config"))
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("config"));
        let file = config.join("routes").join(format!("{name}.rb"));
        let scope = self.scope().clone();
        self.routes
            .read_file(self.files, &file.to_string_lossy(), &scope, self.depth + 1);
    }
}

impl<'pr> Visit<'pr> for Reader<'_, '_> {
    fn visit_if_node(&mut self, node: &ruby_prism::IfNode<'pr>) {
        self.visit(&node.predicate());
        let arms = [node.statements().map(|s| s.as_node()), node.subsequent()];
        self.branches(&node.as_node(), &arms);
    }

    fn visit_unless_node(&mut self, node: &ruby_prism::UnlessNode<'pr>) {
        self.visit(&node.predicate());
        let otherwise = node.else_clause().map(|e| e.as_node());
        let arms = [node.statements().map(|s| s.as_node()), otherwise];
        self.branches(&node.as_node(), &arms);
    }

    // `a && get …`, `a || get …`: the right operand runs or it does not.
    fn visit_and_node(&mut self, node: &ruby_prism::AndNode<'pr>) {
        self.visit(&node.left());
        let arms = [Some(node.right()), None];
        self.branches(&node.as_node(), &arms);
    }

    fn visit_or_node(&mut self, node: &ruby_prism::OrNode<'pr>) {
        self.visit(&node.left());
        let arms = [Some(node.right()), None];
        self.branches(&node.as_node(), &arms);
    }

    fn visit_case_node(&mut self, node: &ruby_prism::CaseNode<'pr>) {
        if let Some(predicate) = node.predicate() {
            self.visit(&predicate);
        }
        let whens = node.conditions().iter().map(|when| {
            let when = when.as_when_node()?;
            when.statements().map(|s| s.as_node())
        });
        let otherwise = node.else_clause().map(|e| e.as_node());
        let arms: Vec<_> = whens.chain(std::iter::once(otherwise)).collect();
        self.branches(&node.as_node(), &arms);
    }

    fn visit_module_node(&mut self, module: &ruby_prism::ModuleNode<'pr>) {
        let at = module.constant_path().location();
        let name = &self.source[at.start_offset()..at.end_offset()];
        self.modules
            .push(String::from_utf8_lossy(name).into_owned());
        ruby_prism::visit_module_node(self, module);
        self.modules.pop();
    }

    fn visit_call_node(&mut self, call: &ruby_prism::CallNode<'pr>) {
        let name = String::from_utf8_lossy(call.name().as_slice()).into_owned();
        let node = call.as_node();
        // `Rails.application.routes.draw`, `Billing::Engine.routes.draw`.
        if call.receiver().is_some() {
            if name == "draw" {
                let mut scope = self.scope().clone();
                let receiver = call.receiver().map(|r| {
                    let at = r.location();
                    String::from_utf8_lossy(&self.source[at.start_offset()..at.end_offset()])
                        .into_owned()
                });
                let drawn = receiver.as_deref().and_then(|r| r.strip_suffix(".routes"));
                if let Some(engine) = drawn.and_then(|r| self.engine(r)) {
                    let home = home(self.path).to_string();
                    self.routes.engines.push((engine.clone(), home));
                    scope.engine = Some(engine);
                } else {
                    self.routes.apps.push(home(self.path).to_string());
                }
                self.within(call, scope);
                return;
            }
            if let Some((parameter, values)) = literal_loop(call, &name) {
                for value in values {
                    if !self.reread(&node) {
                        return;
                    }
                    let mut scope = self.scope().clone();
                    scope.bound.insert(parameter.clone(), value);
                    self.within(call, scope);
                }
                return;
            }
            ruby_prism::visit_call_node(self, call);
            return;
        }
        match name.as_str() {
            "get" | "post" | "put" | "patch" | "delete" | "match" | "options" | "root" => {
                self.verb(call, &node);
                // `get :preview, on: :member do … end` takes no block of routes.
            }
            "resources" => self.resources(call, &node, true),
            "resource" => self.resources(call, &node, false),
            "namespace" => {
                let options = self.options(call);
                let mut scope = self.scope().clone();
                let module = options.get("module").and_then(Value::literal).or_else(|| {
                    Self::positional(call)
                        .first()
                        .and_then(|name| self.scope().text(name))
                });
                match module {
                    Some(module) => scope.module.push(module),
                    None => {
                        scope.unread_module = true;
                        self.unread(&node, "a namespace named at runtime");
                    }
                }
                scope.naming = scope.naming.outside();
                let own = Self::positional(call)
                    .first()
                    .and_then(|name| self.scope().text(name));
                scope.naming.unread |= own.is_none() && !options.contains_key("as");
                scope.enter(&options, own);
                self.within(call, scope);
            }
            "scope" => {
                let options = self.options(call);
                let mut scope = self.scope().clone();
                match options.get("module") {
                    Some(Value::Unread) => {
                        scope.unread_module = true;
                        self.unread(&node, "a `scope module:` built at runtime");
                    }
                    given => scope.module.extend(given.and_then(Value::literal)),
                }
                if let Some(action) = options.get("action").and_then(Value::literal) {
                    scope.action = Some(action);
                }
                if let Some(controller) = options.get("controller").and_then(Value::literal) {
                    scope.controller = Some(vec![controller]);
                }
                if let Some(Value::Flag(shallow)) = options.get("shallow") {
                    scope.naming.shallow = *shallow;
                }
                scope.enter(&options, None);
                self.within(call, scope);
            }
            "member" | "collection" | "new" | "nested" | "shallow" => {
                let mut scope = self.scope().clone();
                scope.naming = match name.as_str() {
                    "member" => scope.naming.member(),
                    "collection" => scope.naming.at(Level::Collection),
                    "new" => scope.naming.at(Level::New),
                    "nested" => scope.naming.nested(),
                    _ => Naming {
                        shallow: true,
                        ..scope.naming
                    },
                };
                self.within(call, scope);
            }
            // Its options are every route's in the block, nested ones too.
            "with_options" => {
                let mut scope = self.scope().clone();
                scope.options = self.options(call);
                let block = call.block().and_then(|b| b.as_block_node());
                if block.is_some_and(|b| b.parameters().is_some()) {
                    self.unread(
                        &node,
                        "routes written on a `with_options` block's parameter",
                    );
                }
                self.within(call, scope);
            }
            "controller" => {
                let mut scope = self.scope().clone();
                if let Some(controller) = Self::positional(call)
                    .first()
                    .and_then(|name| self.scope().text(name))
                {
                    scope.controller = Some(vec![controller]);
                }
                self.within(call, scope);
            }
            "concern" => {
                let name = Self::positional(call)
                    .first()
                    .and_then(|name| self.scope().text(name));
                let body = call
                    .block()
                    .and_then(|b| b.as_block_node())
                    .and_then(|b| b.body());
                if let (Some(name), Some(body)) = (name, body) {
                    let at = body.location();
                    let mut source = self.source[..at.end_offset()].to_vec();
                    for byte in &mut source[..at.start_offset()] {
                        if *byte != b'\n' {
                            *byte = b' ';
                        }
                    }
                    self.routes
                        .concerns
                        .insert(name, (self.path.to_string(), source));
                }
            }
            "concerns" => {
                let scope = self.scope().clone();
                for name in Self::positional(call).iter().filter_map(literals).flatten() {
                    self.concern(&node, &name, scope.clone());
                }
            }
            "draw" => self.draw(call, &node),
            "devise_for" => self.devise(call),
            "mount" => self.mount(call),
            "direct" => {
                let name = Self::positional(call)
                    .first()
                    .and_then(|name| self.scope().text(name));
                self.helper(call, name, false, None);
            }
            "resolve" | "redirect" => {}
            // `constraints`, `defaults`, `devise_scope` and the like: their routes are this scope's.
            _ => ruby_prism::visit_call_node(self, call),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(source: &str) -> Vec<String> {
        let mut routes = Routes::default();
        routes.read_source(
            &|_| None,
            "config/routes.rb",
            source.as_bytes(),
            &Scope::default(),
            0,
        );
        routes
            .routes
            .iter()
            .map(|r| format!("{}#{}", r.controllers.join("|"), r.action))
            .collect()
    }

    #[test]
    fn a_verb_reaches_the_action_it_names() {
        let routes = read(
            "Rails.application.routes.draw do\n  post 'w/initiate', to: 'widgets#initiate'\n  \
             get '.well-known/x' => 'api/v1/oauth#discovery'\n  \
             get 'photos/search'\n  root 'home#index'\nend\n",
        );
        assert_eq!(
            routes,
            [
                "widgets#initiate",
                "api/v1/oauth#discovery",
                "photos#search",
                "home#index"
            ]
        );
    }

    #[test]
    fn a_verb_reaches_what_its_scope_and_loop_say() {
        let routes = read(
            "Rails.application.routes.draw do\n  namespace :site do\n    get 'basic-info'\n  \
             end\n  controller(:pages) { get :home, :about }\n  %w[a b].each do |page|\n    \
             get page, controller: :help\n  end\nend\n",
        );
        assert_eq!(
            routes,
            [
                "site#basic_info",
                "pages#home",
                "pages#about",
                "help#a",
                "help#b"
            ]
        );
    }

    #[test]
    fn a_resource_reaches_its_default_actions_and_its_blocks() {
        let routes = read(
            "Rails.application.routes.draw do\n  namespace :admin do\n    \
             resources :widgets, only: [:index, :show] do\n      member do\n        \
             post :archive\n      end\n    end\n    resource :profile, except: :destroy\n  \
             end\nend\n",
        );
        assert_eq!(
            routes,
            [
                "admin/widgets#index",
                "admin/widgets#show",
                "admin/widgets#archive",
                "admin/profiles|admin/profile#create",
                "admin/profiles|admin/profile#new",
                "admin/profiles|admin/profile#edit",
                "admin/profiles|admin/profile#show",
                "admin/profiles|admin/profile#update",
            ]
        );
    }

    #[test]
    fn a_scope_module_and_a_concern_nest_their_routes() {
        let routes = read(
            "Rails.application.routes.draw do\n  concern :pinnable do\n    post :pin\n  end\n  \
             scope module: :api do\n    resources :posts, only: [], concerns: :pinnable\n    \
             controller :health do\n      get :ping\n    end\n  end\nend\n",
        );
        assert_eq!(routes, ["api/posts#pin", "api/health#ping"]);
    }

    #[test]
    fn with_options_hands_its_options_to_the_routes_in_its_block() {
        let routes = read(
            "Rails.application.routes.draw do\n  with_options only: [:index] do\n    \
             resources :gizmos\n    resources :gadgets, only: [:show]\n  end\n  \
             with_options to: 'home#show' do\n    get 'a'\n  end\nend\n",
        );
        assert_eq!(routes, ["gizmos#index", "gadgets#show", "home#show"]);
    }

    #[test]
    fn a_concerns_routes_are_where_it_is_written() {
        let mut routes = Routes::default();
        routes.read_source(
            &|_| None,
            "config/routes.rb",
            b"Rails.application.routes.draw do\n\n  concern :batch do\n    \
              collection { post :batch }\n  end\n  resources :gadgets, only: [], \
              concerns: :batch\nend\n",
            &Scope::default(),
            0,
        );
        let at: Vec<_> = routes.routes.iter().map(|r| r.at.clone()).collect();
        assert_eq!(at, [("config/routes.rb".to_string(), 4)]);
    }

    #[test]
    fn a_singular_resources_controller_is_its_name_pluralized() {
        let plurals: Vec<String> = [
            "settings", "news", "person", "status", "gadget", "category", "box", "wife",
            "analysis", "medium", "sheep", "quiz", "day",
        ]
        .iter()
        .map(|name| plural(name))
        .collect();
        assert_eq!(
            plurals,
            [
                "settings",
                "news",
                "people",
                "statuses",
                "gadgets",
                "categories",
                "boxes",
                "wives",
                "analyses",
                "media",
                "sheep",
                "quizzes",
                "days"
            ]
        );
        assert_eq!(
            read("Rails.application.routes.draw do\n  resource :profile, only: :show\nend\n"),
            ["profiles|profile#show"]
        );
    }

    #[test]
    fn a_route_it_cannot_read_is_listed() {
        let mut routes = Routes::default();
        routes.read_source(
            &|_| None,
            "config/routes.rb",
            b"Rails.application.routes.draw do\n  names.each { |n| resources n }\n  \
              match ':controller(/:action)', via: :get\nend\n",
            &Scope::default(),
            0,
        );
        assert!(routes.routes.is_empty());
        assert_eq!(routes.unread.len(), 2);
    }

    /// Each route's name with the action it runs, as Rails 8.1 draws them.
    fn named(source: &str) -> Vec<String> {
        let source = format!("Rails.application.routes.draw do\n{source}\nend\n");
        let files = ["config/routes.rb".to_string()];
        Routes::of(&files, &|_| Some(source.clone().into_bytes()))
            .helpers
            .iter()
            .map(|h| format!("{} {}#{}", h.name, h.controllers.join("|"), h.action))
            .collect()
    }

    /// The actions of the routes that may make `x_path`, drawn as written:
    /// `g` routes give the name, `m` ones make it up.
    fn may_make_x(source: &str) -> Vec<String> {
        let source = source
            .replace("g(", "get \"g\", as: :x, to: \"p#")
            .replace("m(", "get \"x\", to: \"p#")
            .replace(')', "\"");
        named(&source)
            .into_iter()
            .filter_map(|n| Some(n.strip_prefix("x p#")?.to_string()))
            .collect()
    }

    #[test]
    fn a_name_is_made_by_the_routes_a_booting_draw_may_reach_first() {
        // Each row as Rails draws it: the first route drawn takes the name; a
        // later one that gives it raises, so that way does not boot; a later
        // one that makes it up is skipped. None boots: the first, as written.
        let cases: [(&str, &[&str]); 16] = [
            ("m(a)", &["a"]),
            ("m(a)\nm(b)", &["a"]),
            ("g(a)\ng(b)", &["a"]),
            ("m(a)\ng(b)", &["a"]),
            ("g(a)\nm(b)", &["a"]),
            ("g(a) if A\nm(b)", &["a", "b"]),
            ("m(a) if A\ng(b)", &["b"]),
            ("g(a) if A\ng(b)", &["b"]),
            ("g(a)\ng(b) if A", &["a"]),
            ("if A\n m(a)\n m(b)\nend\nm(c)", &["a", "c"]),
            ("if A\n m(a)\nelse\n m(b)\nend", &["a", "b"]),
            // Neither arm alone is drawn whenever the third is; both are.
            ("if A\n m(a)\nelse\n m(b)\nend\nm(c)", &["a", "b"]),
            ("if A\n m(a)\nelse\n g(b)\nend\nm(c)", &["a", "b"]),
            ("if A\n m(a)\nelse\n m(b)\nend\ng(c)", &["a"]),
            ("g(a) if A\ng(b) if B", &["a", "b"]),
            ("m(a) if A\nm(b) if B\ng(c) unless A", &["a", "b", "c"]),
        ];
        for (source, want) in cases {
            assert_eq!(may_make_x(source), want, "{source}");
        }
    }

    #[test]
    fn past_so_many_ways_a_name_is_settled_in_closed_form() {
        // 2^13 ways: the joint cover goes unseen, and the third is kept.
        let mut source: String = (0..12).map(|n| format!("m(z{n}) if V{n}\n")).collect();
        source.push_str("if A\n m(a)\nelse\n m(b)\nend\nm(c)");
        let kept = may_make_x(&source);
        assert_eq!(kept[12..], ["a", "b", "c"]);
    }

    #[test]
    fn a_route_is_named_as_rails_names_it() {
        let cases: [(&str, &[&str]); 12] = [
            (
                "resources :posts do\n  get :preview, on: :member\n  collection { get 'top-rated' }\n  \
                 get :raw\n  new { get :draft }\nend",
                &[
                    "preview_post posts#preview",
                    "top_rated_posts posts#top_rated",
                    "post_raw posts#raw",
                    "draft_new_post posts#draft",
                    "posts posts#index",
                    "new_post posts#new",
                    "edit_post posts#edit",
                    "post posts#show",
                ],
            ),
            // A name that is its own singular.
            (
                "resources :news, only: %i[index show]",
                &["news_index news#index", "news news#show"],
            ),
            (
                "namespace :admin do\n  root 'home#index'\n  resource :profile, only: :update\nend",
                &[
                    "admin_root admin/home#index",
                    "admin_profile admin/profiles|admin/profile#update",
                ],
            ),
            (
                "resources :posts, only: [] do\n  resources :comments, only: :index, as: :replies\nend",
                &["post_replies comments#index"],
            ),
            // Shallow: a member drops its parents, a collection does not.
            (
                "scope as: :web do\n  resources :posts, shallow: true, only: [] do\n    \
                 resources :comments, only: [:index, :show]\n  end\nend",
                &[
                    "web_post_comments comments#index",
                    "web_comment comments#show",
                ],
            ),
            // A `nil` name still takes its underscore.
            (
                "scope as: :web do\n  namespace(:api, as: nil) { get 'health', to: 'up#show' }\nend",
                &["web__health api/up#show"],
            ),
            // A `namespace` in a resource's block takes its controller along.
            (
                "resources :posts, only: [] do\n  namespace(:admin) { get :stats }\nend",
                &["post_admin_stats admin/posts#stats"],
            ),
            // A path with a parameter names nothing of its own.
            (
                "get 'posts/:id/raw', to: 'posts#raw'\nget 'x/:id', to: 'x#y', as: :short\n\
                 scope(as: :pre) { get ':id', to: 'x#z' }",
                &["short x#y", "pre x#z"],
            ),
            // The first route of a name has it.
            (
                "get 'login', to: 'a#new'\npost 'login', to: 'a#create'",
                &["login a#new"],
            ),
            (
                "%w[home about].each do |page|\n  get page, to: 'pages#show'\n  \
                 get \"#{page}/raw\" => 'pages#raw'\nend",
                &[
                    "home pages#show",
                    "home_raw pages#raw",
                    "about pages#show",
                    "about_raw pages#raw",
                ],
            ),
            (
                "mount Billing::Engine => '/billing'\nmount Sidekiq::Web, at: '/jobs'\n\
                 direct(:homepage) { 'https://example.com' }\nget 'old', to: redirect('/new')",
                &[
                    "billing_engine #",
                    "billing #",
                    "sidekiq_web #",
                    "homepage #",
                    "old #",
                ],
            ),
            // A name built at runtime, and a path that is, give none.
            (
                "get \"#{prefix}/x\", to: 'a#b'\nget 'y', to: 'a#c', as: name",
                &[],
            ),
        ];
        for (source, want) in cases {
            assert_eq!(named(source), want, "{source}");
        }
    }

    #[test]
    fn devise_names_its_routes_by_the_model() {
        let names = named("devise_for :users, controllers: { sessions: 'auth/sessions' }");
        assert!(names.contains(&"new_user_session auth/sessions#new".to_string()));
        assert!(names.contains(&"edit_user_password devise/passwords#edit".to_string()));

        // A module around is Devise's in place of its own; not put to
        // `controllers:`, which are as written.
        let names = named(
            "namespace :admin do\n  devise_for :users, skip: [:passwords], \
             controllers: { sessions: 'auth/sessions' }\nend\n\
             devise_for :clerks, only: :sessions, module: 'desk'",
        );
        let of = |name: &str| {
            let name = format!("{name} ");
            names.iter().find_map(|n| n.strip_prefix(&name))
        };
        assert_eq!(of("new_admin_user_session"), Some("auth/sessions#new"));
        assert_eq!(
            of("edit_admin_user_registration"),
            Some("admin/registrations#edit")
        );
        assert_eq!(of("new_admin_user_password"), None);
        assert_eq!(of("new_clerk_session"), Some("desk/sessions#new"));
        assert_eq!(of("new_clerk_password"), None);
    }

    #[test]
    fn a_name_around_a_route_built_at_runtime_leaves_it_unnamed() {
        let source = "names.each do |n|\n  scope(as: n) { get 'login', to: 'x#y' }\n  \
                      namespace(n) { get 'login', to: 'x#y' }\n  \
                      resources :posts, as: n\nend\n\
                      get 'login', to: 'a#new'\n\
                      scope(module: mod) { get 'out', to: 'a#out' }";
        assert_eq!(named(source), ["login a#new", "out #"]);
    }

    #[test]
    fn a_route_runs_the_action_its_options_and_scope_give() {
        let source = "get 'a', to: 'go', controller: 'cats'\n\
                      scope(controller: :posts, action: :show) { get 'b' }\n\
                      concern(:c) { |options| resources :notes, options }\n\
                      concerns :c, only: :index";
        let names = named(source);
        assert_eq!(
            names[..3],
            ["a cats#go", "b posts#show", "notes notes#index"]
        );
    }

    /// Each loop doubles what is inside it.
    #[test]
    fn loops_in_loops_are_read_so_far_and_say_so() {
        let source = format!(
            "Rails.application.routes.draw do\n{}get 'x', to: 'a#b'\n{}end\n",
            "%w[a b].each do |n|\n".repeat(40),
            "end\n".repeat(40)
        );
        let routes = Routes::of(&["config/routes.rb".to_string()], &|_| {
            Some(source.clone().into_bytes())
        });
        assert!(routes.routes.len() <= MAX_REREADS);
        let why: Vec<&str> = routes.unread.iter().map(|unread| unread.why).collect();
        assert_eq!(why, ["more routes than trekr reads"]);
    }

    #[test]
    fn concerns_that_use_each_other_are_read_so_far() {
        let uses = "concerns :a\n".repeat(6);
        let source = format!("concern(:a) do\n{uses}get 'x', to: 'a#x'\nend\nconcerns :a");
        assert_eq!(named(&source), ["x a#x"]);
    }

    #[test]
    fn a_helper_is_defined_on_its_route_sets_url_helpers() {
        let source = |path: &str| {
            Some(match path {
                "config/routes.rb" => {
                    b"Rails.application.routes.draw { resources :posts }".to_vec()
                }
                _ => b"Billing::Engine.routes.draw { resources :invoices }".to_vec(),
            })
        };
        let files = ["config/routes.rb", "engines/billing/config/routes.rb"].map(String::from);
        let routes = Routes::of(&files, &source);
        let on = |method| routes.drawn_for(method, Set::Here, "app/x.rb")[0].defined_on();
        assert_eq!(on("posts_path"), "Rails.application.routes.url_helpers");
        let engine = routes.drawn_for("invoices_path", Set::Engine("Billing"), "app/x.rb");
        assert_eq!(engine[0].defined_on(), "Billing::Engine.routes.url_helpers");
    }

    /// The route a name means, as `path:line`, over several routes files.
    fn means(files: &[(&str, &str)], set: Set<'_>, path: &str) -> Option<String> {
        let paths: Vec<String> = files.iter().map(|(path, _)| path.to_string()).collect();
        let source = |path: &str| {
            let (_, text) = files.iter().find(|(own, _)| *own == path)?;
            Some(text.as_bytes().to_vec())
        };
        let routes = Routes::of(&paths, &source);
        let helper = routes
            .drawn_for("posts_path", set, path)
            .into_iter()
            .next()?;
        Some(format!("{}:{}", helper.path, helper.pos.line))
    }

    #[test]
    fn a_name_is_its_own_route_sets() {
        let files = [
            (
                "apps/a/config/routes.rb",
                "Rails.application.routes.draw do\n  resources :posts\nend\n",
            ),
            (
                "apps/b/config/routes.rb",
                "Rails.application.routes.draw do\n\n  get 'all', to: 'feed#all', as: :posts\nend\n",
            ),
            (
                "engines/blog/config/routes.rb",
                "module Blog\n  Engine.routes.draw do\n    resources :posts\n  end\nend\n",
            ),
            (
                "engines/blog/lib/blog/engine.rb",
                "module Blog\n  class Engine < ::Rails::Engine\n    isolate_namespace Blog\n  end\nend\n",
            ),
        ];
        let says = |set, path| means(&files, set, path);
        let some = |at: &str| Some(at.to_string());
        assert_eq!(
            says(Set::Here, "apps/b/app/x.rb"),
            some("apps/b/config/routes.rb:3")
        );
        assert_eq!(
            says(Set::Here, "apps/a/app/x.rb"),
            some("apps/a/config/routes.rb:2")
        );
        let in_engine = "engines/blog/app/x.rb";
        assert_eq!(
            says(Set::Here, in_engine),
            some("engines/blog/config/routes.rb:3")
        );
        assert_eq!(says(Set::App, in_engine), some("apps/a/config/routes.rb:2"));
        let engine = Set::Engine("Blog");
        assert_eq!(
            says(engine, "apps/a/app/x.rb"),
            some("engines/blog/config/routes.rb:3")
        );
        // An engine's alone is not there for the app's code, nor one app's for
        // another's.
        assert_eq!(means(&files[2..], Set::Here, "app/x.rb"), None);
        assert_eq!(
            means(&files[2..], Set::Here, in_engine),
            some("engines/blog/config/routes.rb:3")
        );
        let other = (
            "apps/b/config/routes.rb",
            "Rails.application.routes.draw do\nend\n",
        );
        assert_eq!(
            means(&[files[0], other], Set::Here, "apps/b/app/x.rb"),
            None
        );
        // An engine that does not isolate its namespace gives its code the
        // app's helpers, and not its own.
        let shared = [files[0], files[2]];
        assert_eq!(
            means(&shared, Set::Here, in_engine),
            some("apps/a/config/routes.rb:2")
        );
        assert_eq!(means(&shared[1..], Set::Here, in_engine), None);
        assert_eq!(
            means(&shared, engine, in_engine),
            some("engines/blog/config/routes.rb:3")
        );
    }
}
