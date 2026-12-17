//! The controller actions a checkout's routes reach, which `--dead` cannot
//! otherwise see call a public action (DEC-344), and the helper each route is
//! named by, which no source defines: `post_path` (DEC-902).
//!
//! A reading of Rails' routing DSL in `config/routes.rb` and the files it
//! `draw`s, not a run of it: `get 'x', to: 'c#a'`, `'x' => 'c#a'`,
//! `controller:`/`action:`, a bare path `'c/a'`, `resources`/`resource` with
//! their default actions less `only:`/`except:`, `member`/`collection`,
//! `concern`/`concerns`, `with_options`, and the module `namespace` and
//! `scope module:` nest a controller in. A route it cannot read — a name built at runtime, a
//! `:controller` segment — is listed, so a row can say routes were not all
//! read rather than that none reaches it.

// Scans Ruby as text: a str slice must say why its offset is a char boundary (DEC-835).
#![deny(clippy::string_slice)]

use crate::core::Pos;
use crate::extract::line_index::LineIndex;
use crate::inflect::{plural, singular};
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
    /// Routes that could not be read, and why.
    pub(crate) unread: Vec<(At, &'static str)>,
    /// Each named route, the first of a name in its route set the one.
    helpers: Vec<Helper>,
    /// The routes files read.
    pub(crate) files: usize,
    /// Each `concern` of the route set being read, by name: the file it is
    /// written in, and that file's source up to the block's end with every
    /// byte before the block blanked, so a re-read keeps its lines. A route
    /// set's, not a file's: the files it `draw`s use them too.
    concerns: HashMap<String, (String, Vec<u8>)>,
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
}

/// How a checkout's file is read: its bytes, by its relative path.
type Source<'a> = &'a dyn Fn(&str) -> Option<Vec<u8>>;

const RESOURCES: [&str; 7] = [
    "index", "create", "new", "edit", "show", "update", "destroy",
];
/// Devise's routes (`ActionDispatch::Routing::Mapper#devise_for`): each
/// helper's name around the model's, its controller and action.
const DEVISE: [(&str, &str, &str, &str); 14] = [
    ("new_", "session", "sessions", "new"),
    ("", "session", "sessions", "create"),
    ("destroy_", "session", "sessions", "destroy"),
    ("new_", "password", "passwords", "new"),
    ("edit_", "password", "passwords", "edit"),
    ("", "password", "passwords", "update"),
    ("cancel_", "registration", "registrations", "cancel"),
    ("new_", "registration", "registrations", "new"),
    ("edit_", "registration", "registrations", "edit"),
    ("", "registration", "registrations", "update"),
    ("new_", "confirmation", "confirmations", "new"),
    ("", "confirmation", "confirmations", "show"),
    ("new_", "unlock", "unlocks", "new"),
    ("", "unlock", "unlocks", "show"),
];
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

    /// Those of `files` that are a `config/routes.rb`, and what they draw.
    pub(crate) fn of(files: &[String], source: Source<'_>) -> Routes {
        let mut routes = Routes::default();
        for path in files {
            let is_routes = Path::new(path).ends_with("config/routes.rb");
            // A dummy app's routes are a test's (`spec/dummy`, `test/dummy`).
            if !is_routes || crate::core::paths::in_tests(path) {
                continue;
            }
            routes.concerns.clear();
            routes.read_file(source, path, &Scope::default(), 0);
        }
        routes
    }

    /// The routes a helper is named by, `post_path` and `post_url`: one for
    /// each route set that has the name.
    pub(crate) fn helpers(&self, method: &str) -> Vec<&Helper> {
        let Some(name) = route_name(method) else {
            return Vec::new();
        };
        self.helpers.iter().filter(|h| h.name == name).collect()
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
        let parsed = ruby_prism::parse(source);
        let lines = LineIndex::new(source);
        let mut reader = Reader {
            routes: self,
            files,
            path,
            source,
            lines: &lines,
            scopes: vec![scope.clone()],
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
    /// Is it in the route set `engine` names, as a call spells it: the proxy
    /// `billing` for `Billing::Engine`?
    pub(crate) fn in_engine(&self, engine: &str) -> bool {
        self.engine
            .as_deref()
            .is_some_and(|own| mounted_name(own).as_deref() == Some(engine))
    }

    /// The action a request to it runs, where this checkout defines it.
    pub(crate) fn action(&self, tree: &Tree) -> Option<MethodDef> {
        let engine = self.engine.as_deref();
        Controllers::of(tree).action(tree, &self.controllers, engine, &self.action)
    }
}

/// Of the routes one helper name has, the one a call written in `path` on
/// `receiver` means: the engine it is sent to, else the route set drawn
/// nearest the file, which is an engine's own for its code, else the app's.
pub(crate) fn meant<'h>(
    mut helpers: Vec<&'h Helper>,
    receiver: Option<&str>,
    path: &str,
) -> Option<&'h Helper> {
    match receiver {
        Some("main_app") => helpers.retain(|h| h.engine.is_none()),
        Some(receiver) if helpers.iter().any(|h| h.in_engine(receiver)) => {
            helpers.retain(|h| h.in_engine(receiver));
        }
        _ => {}
    }
    let shared = |helper: &Helper| {
        let home = helper.path.split("config/").next().unwrap_or_default();
        path.starts_with(home).then_some(home.len())
    };
    helpers.sort_by_key(|h| (std::cmp::Reverse(shared(h)), h.engine.is_some()));
    helpers.into_iter().next()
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
        if self.resource.is_some() && given.is_none() && action.is_none() {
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

/// The name an engine's `mount` and its proxy take: `Billing::Engine` is
/// `billing`, `Sidekiq::Web` is `sidekiq_web`.
fn mounted_name(constant: &str) -> Option<String> {
    let constant = constant.trim_start_matches("::");
    let constant = constant.strip_suffix("::Engine").unwrap_or(constant);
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
    /// The engine whose `routes.draw` this is (`Billing::Engine`).
    engine: Option<String>,
    /// The options a `with_options` block hands every route in it, which
    /// its nested blocks share: their `self` is still its option merger.
    options: HashMap<String, Value>,
    naming: Naming,
    /// What a block's parameter is in this turn of a literal list's `each`.
    bound: HashMap<String, String>,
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
    depth: usize,
}

/// A path with no parameter in it, which names its route and its action.
fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/'))
}

/// The controllers a `devise_for` names in place of Devise's, by its own.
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
        self.routes.unread.push((at, why));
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

    /// Name a route drawn here, unless its route set has the name already: a
    /// request to it runs `reached`.
    fn helper(
        &mut self,
        call: &ruby_prism::CallNode<'pr>,
        name: Option<String>,
        reached: Option<(Vec<String>, String)>,
    ) {
        let engine = self.scope().engine.clone();
        let Some(name) = name else {
            return;
        };
        let known = |h: &Helper| h.name == name && h.engine == engine;
        if self.routes.helpers.iter().any(known) {
            return;
        }
        let (controllers, action) = reached.unwrap_or_default();
        self.routes.helpers.push(Helper {
            name,
            controllers,
            action,
            engine,
            via: String::from_utf8_lossy(call.name().as_slice()).into_owned(),
            path: self.path.to_string(),
            pos: self.lines.pos(call.location().start_offset()),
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
            self.helper(call, name, reached);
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
        // `root 'home#index'` writes its target where a verb writes its path.
        let to = options
            .get("to")
            .or(options.get("=>"))
            .cloned()
            .or(first.filter(|_| root).map(|to| self.scope().value(to)));
        if let Some(to) = to {
            // A Rack app, a `redirect`, a lambda: no action.
            let Value::String(to) = to else {
                return None;
            };
            let (controller, action) = to.split_once('#')?;
            let controller = match controller {
                "" => self.scope().around(),
                written => Some(self.controller(written)),
            };
            return Some((controller?, action.to_string()));
        }
        let controller = options
            .get("controller")
            .and_then(Value::literal)
            .map(|c| self.controller(&c))
            .or_else(|| self.scope().around())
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
            None => Some((controller?, path.replace('-', "_"))),
        }
    }

    /// `resources :widgets` and `resource :profile`.
    fn resources(&mut self, call: &ruby_prism::CallNode<'pr>, node: &Node<'pr>, plural_form: bool) {
        let at = self.at(node);
        let options = self.options(call);
        let mut names: Vec<String> = Vec::new();
        for arg in Self::positional(call) {
            match self.scope().text(&arg) {
                Some(name) => names.push(name),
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
            let called = options
                .get("as")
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
                self.concern(concern, inner.clone());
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
                self.helper(call, naming.name(None, Some(action)), reached);
            }
        }
    }

    /// `devise_for :users`: the helpers Devise's own controllers are reached
    /// by, or those `controllers:` names in their place.
    fn devise(&mut self, call: &ruby_prism::CallNode<'pr>) {
        let options = self.options(call);
        let own = devise_controllers(call);
        for name in Self::positional(call).iter().filter_map(literal) {
            let given = options.get("as").and_then(Value::literal);
            let prefix = given.or_else(|| self.scope().naming.prefix.clone());
            let Some(scoped) = joined(prefix.as_deref(), Some(&singular(&name))) else {
                continue;
            };
            let scoped = options
                .get("singular")
                .and_then(Value::literal)
                .unwrap_or(scoped);
            for (before, after, controller, action) in DEVISE {
                let name = format!("{before}{scoped}_{after}");
                let controller = match own.get(controller) {
                    Some(own) => self.controller(own),
                    None => vec![format!("devise/{controller}")],
                };
                self.helper(call, Some(name), Some((controller, action.to_string())));
            }
        }
    }

    /// `mount Billing::Engine => '/billing'`: named by `as:` or its constant.
    fn mount(&mut self, call: &ruby_prism::CallNode<'pr>) {
        let given = self.options(call).get("as").and_then(Value::literal);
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
        let name = given.or_else(|| {
            let at = rocket?.location();
            let written = self.source.get(at.start_offset()..at.end_offset())?;
            mounted_name(std::str::from_utf8(written).ok()?)
        });
        if let Some(name) = name {
            let naming = self.scope().naming.verb();
            self.helper(call, naming.name(Some(&name), None), None);
        }
    }

    /// A `concern`'s block, read again in `scope`, where it is written.
    fn concern(&mut self, name: &str, scope: Scope) {
        let Some((path, source)) = self.routes.concerns.get(name).cloned() else {
            return;
        };
        // A concern that uses itself.
        if self.depth > 8 {
            return;
        }
        let parsed = ruby_prism::parse(&source);
        let lines = LineIndex::new(&source);
        let mut reader = Reader {
            routes: self.routes,
            files: self.files,
            path: &path,
            source: &source,
            lines: &lines,
            scopes: vec![scope],
            depth: self.depth + 1,
        };
        reader.visit(&parsed.node());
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
        if self.depth > 8 {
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
                if let Some(engine) = receiver
                    .as_deref()
                    .and_then(|r| r.strip_suffix("::Engine.routes"))
                {
                    scope.engine = Some(engine.trim_start_matches("::").to_string());
                }
                self.within(call, scope);
                return;
            }
            if let Some((parameter, values)) = literal_loop(call, &name) {
                for value in values {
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
                    None => self.unread(&node, "a namespace named at runtime"),
                }
                scope.naming = scope.naming.outside();
                let own = Self::positional(call)
                    .first()
                    .and_then(|name| self.scope().text(name));
                scope.enter(&options, own);
                self.within(call, scope);
            }
            "scope" => {
                let options = self.options(call);
                let mut scope = self.scope().clone();
                if let Some(module) = options.get("module").and_then(Value::literal) {
                    scope.module.push(module);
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
                    self.concern(&name, scope.clone());
                }
            }
            "draw" => self.draw(call, &node),
            "devise_for" => self.devise(call),
            "mount" => self.mount(call),
            "direct" => {
                let name = Self::positional(call)
                    .first()
                    .and_then(|name| self.scope().text(name));
                self.helper(call, name, None);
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
                &["billing #", "sidekiq_web #", "homepage #", "old #"],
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
    }
}
